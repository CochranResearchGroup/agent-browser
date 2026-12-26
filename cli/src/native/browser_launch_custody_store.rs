//! Durable process intent before launch and atomic session publication afterward.
#[path = "browser_ordinary_handoff_recovery.rs"]
mod ordinary_handoff_recovery;
use std::collections::{BTreeMap, BTreeSet};

use crate::process_identity::{boot_epoch_status, current_boot_epoch, BootEpochStatus};
use agent_browser_service_model::{
    prepare_remote_view_application_cleanup, BrowserLaunch, BrowserLaunchCustodyRecord,
    BrowserLaunchCustodyStore, BrowserLaunchIntent, BrowserReleaseCustodyStore,
    BrowserSessionState, LaunchCustodyAdmission, LaunchCustodyStoreError,
    PublishedBrowserLaunchCustody, RemoteViewApplicationCleanupPermit,
    RemoteViewApplicationCleanupSnapshot, RemoteViewApplicationReleaseTarget,
    RemoteViewJoinedReleaseOutcome, BROWSER_SESSION_STATE_SCHEMA_V1,
};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::browser_session_store::{
    load_optional_document, save_document, BrowserSessionSqliteStore, SESSION_STATE_DOCUMENT,
};

const DOCUMENT: &str = "browser_launch_custody";
const SCHEMA: &str = "agent-browser.browser-launch-custody.v1";
const OPEN_REQUEST_SCHEMA: &str = "agent-browser.initial-open-request.v1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InitialOpenRequest {
    fingerprint: String,
    owner_request_id: String,
    outcome: Option<InitialOpenOutcome>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "launchStatus",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum InitialOpenOutcome {
    Opened {
        task_id: String,
        profile_id: String,
        browser_id: String,
    },
    Refused {
        code: Option<String>,
    },
    Pending {
        launch_id: String,
    },
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum InitialOpenAdmission {
    New(String),
    Existing {
        owner_request_id: String,
        outcome: Option<InitialOpenOutcome>,
    },
}

pub(crate) fn initial_open_readback(
    request_id: &str,
    owner_request_id: &str,
    outcome: Option<InitialOpenOutcome>,
) -> serde_json::Value {
    use serde_json::json;
    let mut data = outcome.map_or_else(
        || json!({"launchStatus":"pending", "nextAction":"Check the original Open again with the same request ID. A pending receipt does not authorize another launch."}),
        |outcome| serde_json::to_value(outcome).expect("launch outcome serializes"),
    );
    if let Some(launch_id) = data["launchId"].as_str() {
        data["nextAction"] = json!({
            "tool":"browser_command", "action":"launch_status",
            "params":{"launchId":launch_id}
        });
    }
    data["requestId"] = json!(request_id);
    data["ownerRequestId"] = json!(owner_request_id);
    data["replayed"] = json!(true);
    data
}

pub(crate) fn pending_initial_open_outcome(message: &str) -> Option<InitialOpenOutcome> {
    if !message.starts_with("remote_view_session_launch_readback_required:") {
        return None;
    }
    message
        .split("; ")
        .find_map(|field| field.strip_prefix("launchId="))
        .filter(|id| uuid::Uuid::parse_str(id).is_ok())
        .map(|id| InitialOpenOutcome::Pending {
            launch_id: id.into(),
        })
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    records: BTreeMap<String, BrowserLaunchCustodyRecord>,
    #[serde(default)]
    reconciled_absent: BTreeSet<String>,
    #[serde(default)]
    release_fences: BTreeMap<String, RemoteViewApplicationReleaseTarget>,
    #[serde(default)]
    release_outcomes: BTreeMap<String, RemoteViewJoinedReleaseOutcome>,
    #[serde(default)]
    idle_release_fences: BTreeSet<String>,
}

// Separate evidence document: retain immutable launch history and do not invent
// a locally performed joined release. Older readers can still read the ledger.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerRecoveryRelease {
    prior: BrowserLaunchCustodyRecord,
    released: agent_browser_service_model::RemoteViewAssignmentRecord,
}
const OWNER_RELEASE_SCHEMA: &str = "agent-browser.owner-recovery-release.v1";
fn owner_release_kind(prior: &BrowserLaunchCustodyRecord) -> String {
    format!("owner_recovery_release:{}", prior.intent.intent_id)
}
fn exact_owner_release(
    prior: &BrowserLaunchCustodyRecord,
    released: &agent_browser_service_model::RemoteViewAssignmentRecord,
) -> bool {
    let mut expected = prior.intent.assignment.clone();
    expected.state = agent_browser_service_model::RemoteViewAssignmentState::Released;
    *released == expected
}
fn owner_release_observed(
    connection: &Connection,
    prior: &BrowserLaunchCustodyRecord,
) -> Result<bool, LaunchCustodyStoreError> {
    let proof: Option<OwnerRecoveryRelease> =
        load_optional_document(connection, &owner_release_kind(prior), OWNER_RELEASE_SCHEMA)
            .map_err(|_| LaunchCustodyStoreError::InvalidRecord)?;
    match proof {
        None => Ok(false),
        Some(proof) if proof.prior == *prior && exact_owner_release(prior, &proof.released) => {
            Ok(true)
        }
        Some(_) => Err(LaunchCustodyStoreError::InvalidRecord),
    }
}

fn ledger(connection: &Connection) -> Result<Ledger, LaunchCustodyStoreError> {
    let ledger: Ledger = load_optional_document::<Ledger>(connection, DOCUMENT, SCHEMA)
        .map_err(|_| LaunchCustodyStoreError::InvalidRecord)?;
    validate_ledger(connection, ledger)
}

fn validate_ledger(
    connection: &Connection,
    ledger: Ledger,
) -> Result<Ledger, LaunchCustodyStoreError> {
    if ledger
        .records
        .values()
        .any(|record| record.observed_process_identity.is_some())
    {
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|_| LaunchCustodyStoreError::Unavailable)?;
        if !(2..=crate::native::browser_session_store::BROWSER_RUNTIME_DATABASE_MAX_SCHEMA)
            .contains(&version)
        {
            return Err(LaunchCustodyStoreError::InvalidRecord);
        }
    }
    for (id, record) in &ledger.records {
        record
            .validate()
            .map_err(|_| LaunchCustodyStoreError::InvalidRecord)?;
        if id != &record.intent.intent_id {
            return Err(LaunchCustodyStoreError::InvalidRecord);
        }
    }
    if ledger
        .reconciled_absent
        .iter()
        .any(|id| ledger.records.get(id).is_none_or(|record| record.published))
    {
        return Err(LaunchCustodyStoreError::InvalidRecord);
    }
    for (id, target) in &ledger.release_fences {
        if uuid::Uuid::parse_str(id).is_err() || target.validate().is_err() {
            return Err(LaunchCustodyStoreError::InvalidRecord);
        }
    }
    for (id, outcome) in &ledger.release_outcomes {
        ledger
            .release_fences
            .get(id)
            .ok_or(LaunchCustodyStoreError::InvalidRecord)?
            .validate_outcome(outcome)
            .map_err(|_| LaunchCustodyStoreError::InvalidRecord)?;
    }
    if ledger
        .idle_release_fences
        .iter()
        .any(|id| !ledger.release_fences.contains_key(id))
    {
        return Err(LaunchCustodyStoreError::InvalidRecord);
    }
    Ok(ledger)
}
/// Exact terminal retirement evidence, used to advance acquisition request
/// custody. Provider inventory absence alone cannot establish this condition.
pub(super) fn assignment_release_completed(
    connection: &Connection,
    assignment: &agent_browser_service_model::RemoteViewAssignmentRecord,
) -> Result<bool, LaunchCustodyStoreError> {
    let records = ledger(connection)?;
    Ok(records.release_fences.iter().any(|(id, target)| {
        target.assignment == *assignment && records.release_outcomes.contains_key(id)
    }))
}

fn assignment_fenced(
    ledger: &Ledger,
    assignment: &agent_browser_service_model::RemoteViewAssignmentRecord,
) -> bool {
    ledger.release_fences.iter().any(|(id, target)| {
        target.assignment.assignment_id == assignment.assignment_id
            || (target.assignment.desktop_id == assignment.desktop_id
                && (!ledger.release_outcomes.contains_key(id)
                    || assignment.generation < target.assignment.generation))
    })
}

pub(super) fn assignment_available(
    connection: &Connection,
    assignment: &agent_browser_service_model::RemoteViewAssignmentRecord,
) -> Result<bool, LaunchCustodyStoreError> {
    Ok(!assignment_fenced(&ledger(connection)?, assignment))
}

pub(crate) struct IdleReleaseObligation {
    pub release_id: String,
    pub target: RemoteViewApplicationReleaseTarget,
    pub record: Option<agent_browser_service_model::RemoteViewApplicationMutationRecord>,
}

/// A permit cannot submit after another process cancels its unsubmitted fence.
pub(super) fn idle_release_admitted(
    connection: &Connection,
    envelope: &agent_browser_service_model::RemoteViewApplicationEnvelope,
) -> Result<bool, LaunchCustodyStoreError> {
    use agent_browser_service_model::RemoteViewApplicationRequest as Request;
    let Request::ReleaseIdle {
        assignment_id,
        expected_generation,
        idempotency_key,
        expected_retirement,
        cleanup,
        ..
    } = &envelope.request
    else {
        return Ok(false);
    };
    let records = ledger(connection)?;
    Ok(records.idle_release_fences.contains(idempotency_key)
        && records
            .release_fences
            .get(idempotency_key)
            .is_some_and(|target| {
                target.assignment.assignment_id == *assignment_id
                    && target.assignment.generation == *expected_generation
                    && expected_retirement.desktop_id == target.assignment.desktop_id
                    && expected_retirement.generation == *expected_generation
                    && expected_retirement.routes == target.route_ids
                    && expected_retirement.sessions == target.viewer_session_ids
                    && cleanup.validates_target(assignment_id, *expected_generation)
            }))
}

/// Admission concerns this profile's owner and launch inputs. Unrelated task
/// counters, observations and profile operations are independent writers.
fn profile_inputs_match(
    expected: &BrowserSessionState,
    current: &BrowserSessionState,
    profile_id: &str,
) -> bool {
    expected.schema_version == current.schema_version
        && expected.profile_operation_ids.get(profile_id)
            == current.profile_operation_ids.get(profile_id)
        && expected.profile_executables.get(profile_id)
            == current.profile_executables.get(profile_id)
        && expected
            .disposable_profiles
            .get(profile_id)
            .map(|row| &row.profile)
            == current
                .disposable_profiles
                .get(profile_id)
                .map(|row| &row.profile)
}

/// A reused PID is not the original process. Unknown kernel observations remain
/// unresolved; only absence or a positively different recorded epoch qualifies.
fn published_process_has_exited(
    browser: &agent_browser_service_model::ManagedBrowserInstance,
    prior: &[&BrowserLaunchCustodyRecord],
) -> bool {
    let original = match prior {
        [record] => record.observed_process_identity.as_ref(),
        _ => None,
    };
    recorded_launch_process_has_exited(browser.pid, original)
}

fn recorded_launch_process_has_exited(
    pid: u32,
    original: Option<&agent_browser_service_model::RecordedProcessIdentity>,
) -> bool {
    use crate::process_identity::ProcessObservation;
    match crate::process_identity::observe_process(pid) {
        ProcessObservation::Missing => true,
        ProcessObservation::Observed(current) => original.is_some_and(|original| {
            original.pid == pid
                && !original.start_token.is_empty()
                && current
                    .start_token
                    .as_deref()
                    .is_some_and(|token| !token.is_empty() && token != original.start_token)
        }),
        ProcessObservation::Failed { .. } => false,
    }
}

fn initial_open_request_kind(scope: &str, request_id: &str) -> String {
    use sha2::{Digest, Sha256};
    let identity = serde_json::to_vec(&(scope, request_id)).expect("string tuple serializes");
    format!("initial_open_request:{:x}", Sha256::digest(identity))
}

impl BrowserSessionSqliteStore {
    /// Publish the caller's exact Open intent before profile registration or dispatch.
    pub(crate) fn admit_initial_open_request(
        &mut self,
        scope: &str,
        request_id: &str,
        fingerprint: &str,
        owner_request_id: Option<&str>,
    ) -> Result<InitialOpenAdmission, String> {
        let kind = initial_open_request_kind(scope, request_id);
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "Cannot check original Open custody")?;
        let existing: Option<InitialOpenRequest> =
            load_optional_document(&transaction, &kind, OPEN_REQUEST_SCHEMA)?;
        if let Some(existing) = existing {
            if existing.fingerprint != fingerprint {
                return Err("This requestId already identifies a different Open. Reuse the original arguments to inspect its outcome.".into());
            }
            return Ok(InitialOpenAdmission::Existing {
                owner_request_id: existing.owner_request_id,
                outcome: existing.outcome,
            });
        }
        let owner_request_id =
            owner_request_id.map_or_else(|| uuid::Uuid::new_v4().to_string(), str::to_owned);
        let request = InitialOpenRequest {
            fingerprint: fingerprint.into(),
            owner_request_id: owner_request_id.clone(),
            outcome: None,
        };
        save_document(&transaction, &kind, OPEN_REQUEST_SCHEMA, &request)?;
        transaction
            .commit()
            .map_err(|_| "Cannot reserve original Open custody")?;
        Ok(InitialOpenAdmission::New(owner_request_id))
    }

    /// Record only launch metadata, without page URLs, viewer links or credentials.
    pub(crate) fn record_initial_open_outcome(
        &mut self,
        scope: &str,
        request_id: &str,
        fingerprint: &str,
        outcome: InitialOpenOutcome,
    ) -> Result<(), String> {
        let kind = initial_open_request_kind(scope, request_id);
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "Cannot check original Open custody")?;
        let previous: Option<InitialOpenRequest> =
            load_optional_document(&transaction, &kind, OPEN_REQUEST_SCHEMA)?;
        let Some(mut request) = previous
            .filter(|request| request.fingerprint == fingerprint && request.outcome.is_none())
        else {
            return Err(
                "Original Open receipt changed. Inspect it with the same requestId.".into(),
            );
        };
        request.outcome = Some(outcome);
        save_document(&transaction, &kind, OPEN_REQUEST_SCHEMA, &request)?;
        transaction
            .commit()
            .map_err(|_| "Cannot publish original Open outcome".into())
    }
}

impl BrowserSessionSqliteStore {
    /// Settle only unpublished exact-profile occupancy after a current OS absence
    /// proof. Retain every intent as history and preserve all published claims.
    pub(crate) fn settle_unpublished_profile_launch_absence(
        &mut self,
        profile: &agent_browser_service_model::BrowserProfileCatalogEntry,
        expected: &BrowserSessionState,
        expected_browser: Option<&agent_browser_service_model::ManagedBrowserInstance>,
    ) -> Result<(), LaunchCustodyStoreError> {
        self.settle_profile_launch_absence(profile, expected, expected_browser, None)
    }

    fn settle_profile_launch_absence(
        &mut self,
        profile: &agent_browser_service_model::BrowserProfileCatalogEntry,
        expected: &BrowserSessionState,
        expected_browser: Option<&agent_browser_service_model::ManagedBrowserInstance>,
        exact_claim: Option<&BrowserLaunchCustodyRecord>,
    ) -> Result<(), LaunchCustodyStoreError> {
        use LaunchCustodyStoreError as Error;
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let state = current(&transaction)?;
        if !profile_inputs_match(expected, &state, &profile.id)
            || match expected_browser {
                Some(browser) => {
                    browser.profile_id != profile.id
                        || expected.browsers.get(&browser.id) != Some(browser)
                        || state.browsers.get(&browser.id) != Some(browser)
                }
                None => {
                    state
                        .browsers
                        .values()
                        .any(|browser| browser.profile_id == profile.id)
                        || state
                            .sessions
                            .values()
                            .any(|task| task.profile_id == profile.id)
                }
            }
        {
            return Err(Error::Conflict);
        }
        let catalog: agent_browser_service_model::BrowserProfileCatalog = load_optional_document(
            &transaction,
            "browser_profile_catalog",
            "agent-browser.browser-profile-catalog.v1",
        )
        .map_err(|_| Error::Unavailable)?;
        if catalog.profiles.get(&profile.id).or_else(|| {
            state
                .disposable_profiles
                .get(&profile.id)
                .map(|allocation| &allocation.profile)
        }) != Some(profile)
        {
            return Err(Error::Conflict);
        }
        let mut records = ledger(&transaction)?;
        let claims = records
            .records
            .values()
            .filter(|record| {
                record.intent.profile_id == profile.id
                    && !record.published
                    && !records.reconciled_absent.contains(&record.intent.intent_id)
            })
            .cloned()
            .collect::<Vec<_>>();
        if claims.len() > 1
            || exact_claim.is_some_and(|claim| claims.as_slice() != std::slice::from_ref(claim))
        {
            return Err(Error::Conflict);
        }
        // Check worker exclusion under the same writer transaction as the
        // exact claim and physical absence. Legacy claims can predate worker
        // files, but an existing unreadable or active worker is not absent.
        let _worker_guard = if let [claim] = claims.as_slice() {
            let path = transaction
                .path()
                .map(std::path::Path::new)
                .ok_or(Error::Unavailable)?;
            if exact_claim.is_some() {
                hold_finished_initial_launch_worker(path, &claim.intent.intent_id)
                    .map_err(|()| Error::LaunchPending)?
            } else {
                match open_initial_launch_worker(path, &claim.intent.intent_id) {
                    Ok(worker) => {
                        worker.try_lock_shared().map_err(|_| Error::LaunchPending)?;
                        Some(worker)
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(_) => return Err(Error::Unavailable),
                }
            }
        } else {
            None
        };
        if exact_claim.is_some_and(|claim| {
            claim.observed_pid.is_some_and(|pid| {
                !recorded_launch_process_has_exited(pid, claim.observed_process_identity.as_ref())
            })
        }) {
            return Err(Error::LaunchPending);
        }
        super::browser_session_runtime::prove_profile_launch_absence(profile)
            .map_err(|_| Error::Unavailable)?;
        for record in claims {
            if expected_browser.is_some_and(|browser| {
                record
                    .observed_browser_id
                    .as_ref()
                    .is_some_and(|id| id != &browser.id)
            }) {
                return Err(Error::Conflict);
            }
            records.reconciled_absent.insert(record.intent.intent_id);
        }
        save_document(&transaction, DOCUMENT, SCHEMA, &records).map_err(|_| Error::Unavailable)?;
        transaction.commit().map_err(|_| Error::Unavailable)
    }

    fn reconcile_orphaned_launch_claim(
        &mut self,
        claim: &BrowserLaunchCustodyRecord,
    ) -> Result<(), LaunchCustodyStoreError> {
        use LaunchCustodyStoreError as Error;
        let original = claim
            .observed_process_identity
            .as_ref()
            .ok_or(Error::InvalidRecord)?;
        let profile_id = &claim.intent.profile_id;
        let launch_id = &claim.intent.intent_id;
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let state = current(&transaction)?;
        let catalog: agent_browser_service_model::BrowserProfileCatalog = load_optional_document(
            &transaction,
            "browser_profile_catalog",
            "agent-browser.browser-profile-catalog.v1",
        )
        .map_err(|_| Error::Unavailable)?;
        let mut records = ledger(&transaction)?;
        if catalog.profiles.contains_key(profile_id)
            || state.disposable_profiles.contains_key(profile_id)
            || state.profile_operation_ids.contains_key(profile_id)
            || state
                .browsers
                .values()
                .any(|browser| &browser.profile_id == profile_id)
            || state
                .sessions
                .values()
                .any(|session| &session.profile_id == profile_id)
            || claim.published
            || records.reconciled_absent.contains(launch_id)
            || records.records.get(launch_id) != Some(claim)
            || records.records.values().any(|peer| {
                peer.intent.intent_id != *launch_id
                    && peer.intent.profile_id == *profile_id
                    && !peer.published
                    && !records.reconciled_absent.contains(&peer.intent.intent_id)
            })
        {
            return Err(Error::Conflict);
        }
        let path = transaction
            .path()
            .map(std::path::Path::new)
            .ok_or(Error::Unavailable)?;
        let _worker_guard = hold_finished_initial_launch_worker(path, launch_id)
            .map_err(|()| Error::LaunchPending)?;
        if !recorded_launch_process_has_exited(original.pid, Some(original)) {
            return Err(Error::LaunchPending);
        }
        // Settlement records only that this launch ended. No process, target,
        // or Remote View assignment is affected by orphan reconciliation.
        records.reconciled_absent.insert(launch_id.clone());
        save_document(&transaction, DOCUMENT, SCHEMA, &records).map_err(|_| Error::Unavailable)?;
        transaction.commit().map_err(|_| Error::Unavailable)
    }

    pub(crate) fn idle_release_obligations(
        &mut self,
    ) -> Result<Vec<IdleReleaseObligation>, String> {
        use agent_browser_service_model::RemoteViewApplicationRequest as Request;
        let records = ledger(self.remote_view_mutation_connection())
            .map_err(|_| "remote_view_release_custody_unavailable")?;
        let mutations =
            super::remote_view_pool_request_store::records(self.remote_view_mutation_connection())
                .map_err(|_| "remote_view_release_custody_unavailable")?;
        Ok(records.idle_release_fences.iter().filter(|id| !records.release_outcomes.contains_key(*id)).map(|id|
            IdleReleaseObligation { release_id:id.clone(),target:records.release_fences[id].clone(),
                record:mutations.iter().find(|record| matches!(&record.envelope.request,Request::ReleaseIdle { idempotency_key,.. } if idempotency_key == id)).cloned(),
            }).collect())
    }

    /// Only a never-submitted request or an exact owner deferral can lift this
    /// fence. Ambiguous transport and partial release keep their obligation.
    pub(crate) fn cancel_unsubmitted_or_deferred_idle_release(
        &mut self,
        release_id: &str,
    ) -> Result<(), String> {
        use agent_browser_service_model::{
            RemoteViewApplicationMutationOutcome as Outcome,
            RemoteViewApplicationRequest as Request,
        };
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "remote_view_release_custody_unavailable")?;
        let mut records =
            ledger(&transaction).map_err(|_| "remote_view_release_custody_unavailable")?;
        if !records.idle_release_fences.contains(release_id)
            || records.release_outcomes.contains_key(release_id)
        {
            return Err("remote_view_release_cancellation_invalid".into());
        }
        let mutations = super::remote_view_pool_request_store::records(&transaction)
            .map_err(|_| "remote_view_release_custody_unavailable")?;
        let mutation = mutations.iter().find(|record| matches!(&record.envelope.request,Request::ReleaseIdle { idempotency_key,.. } if idempotency_key == release_id));
        if mutation.is_some_and(|record| record.outcome != Some(Outcome::ReleaseIdleDeferred)) {
            return Err("remote_view_release_readback_required".into());
        }
        records.release_fences.remove(release_id);
        records.idle_release_fences.remove(release_id);
        save_document(&transaction, DOCUMENT, SCHEMA, &records)
            .map_err(|_| "remote_view_release_custody_unavailable")?;
        transaction
            .commit()
            .map_err(|_| "remote_view_release_custody_unavailable".to_string())
    }
}
fn current(connection: &Connection) -> Result<BrowserSessionState, LaunchCustodyStoreError> {
    load_optional_document::<Option<BrowserSessionState>>(
        connection,
        SESSION_STATE_DOCUMENT,
        BROWSER_SESSION_STATE_SCHEMA_V1,
    )
    .map_err(|_| LaunchCustodyStoreError::InvalidRecord)?
    .ok_or(LaunchCustodyStoreError::InvalidRecord)
}

/// Retirement admission must see process claims that won the same SQLite
/// writer lock first, including claims whose physical outcome is still unknown.
/// Do not change retention while a launch still owns an unpublished profile effect.
pub(super) fn reject_profile_metadata_mutation(
    connection: &Connection,
    profile_id: &str,
) -> Result<(), LaunchCustodyStoreError> {
    let ledger = ledger(connection)?;
    if ledger.records.values().any(|record| {
        record.intent.profile_id == profile_id
            && !record.published
            && !ledger.reconciled_absent.contains(&record.intent.intent_id)
    }) {
        return Err(LaunchCustodyStoreError::Conflict);
    }
    Ok(())
}

pub(super) fn reject_pending_launch_for_retirement(
    connection: &Connection,
    intent: &agent_browser_service_model::BrowserIdleRetirementIntent,
) -> Result<(), LaunchCustodyStoreError> {
    let records = ledger(connection)?;
    if records.records.values().any(|record| {
        !record.published
            && !records.reconciled_absent.contains(&record.intent.intent_id)
            && (record.intent.assignment.desktop_id == intent.provider.assignment.desktop_id
                || intent
                    .scopes
                    .iter()
                    .any(|scope| scope.browser.profile_id == record.intent.profile_id))
    }) {
        return Err(LaunchCustodyStoreError::Conflict);
    }
    Ok(())
}

pub(super) fn published_assignment(
    connection: &Connection,
    browser: &agent_browser_service_model::ManagedBrowserInstance,
) -> Result<agent_browser_service_model::RemoteViewAssignmentRecord, LaunchCustodyStoreError> {
    Ok(published_launch_record(connection, browser)?
        .intent
        .assignment)
}

// Headless launches have no Native desktop assignment, so they cannot use a
// BrowserLaunchCustodyRecord. Retain the same owner-captured immutable process
// evidence as a per-launch document in this store, without granting desktop or
// lifecycle authority. The launcher calls this while holding its unreaped child.
const HEADLESS_PROCESS_SCHEMA: &str = "agent-browser.headless-launch-process.v1";
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HeadlessLaunchProcess {
    browser_id: String,
    profile_id: String,
    cdp_endpoint: String,
    process: agent_browser_service_model::RecordedProcessIdentity,
}
fn headless_process_kind(browser_id: &str, pid: u32, endpoint: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    let pid_bytes = pid.to_le_bytes();
    for value in [browser_id.as_bytes(), &pid_bytes, endpoint.as_bytes()] {
        digest.update((value.len() as u64).to_le_bytes());
        digest.update(value);
    }
    format!("headless_launch_process:{:x}", digest.finalize())
}
impl BrowserSessionSqliteStore {
    /// Retain only an original launch observation, never a later live-process read.
    pub(crate) fn retain_headless_launch_process(
        &mut self,
        profile_id: &str,
        launch: &BrowserLaunch,
    ) -> Result<(), String> {
        if launch.desktop.is_some() {
            return Ok(());
        }
        let Some(process) = &launch.process_identity else {
            return Ok(());
        };
        if process.pid != launch.pid
            || process.start_token.is_empty()
            || process.executable_path.as_deref().is_none_or(str::is_empty)
        {
            return Err("browser_session_headless_launch_identity_invalid".into());
        }
        let record = HeadlessLaunchProcess {
            browser_id: launch.browser_id.clone(),
            profile_id: profile_id.into(),
            cdp_endpoint: launch.cdp_endpoint.clone(),
            process: process.clone(),
        };
        let kind = headless_process_kind(&record.browser_id, launch.pid, &record.cdp_endpoint);
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "browser_session_headless_launch_identity_store_busy")?;
        let previous: Option<HeadlessLaunchProcess> =
            load_optional_document(&transaction, &kind, HEADLESS_PROCESS_SCHEMA)?;
        if previous
            .as_ref()
            .is_some_and(|previous| previous != &record)
        {
            return Err("browser_session_headless_launch_identity_conflict".into());
        }
        save_document(&transaction, &kind, HEADLESS_PROCESS_SCHEMA, &record)?;
        let version: i64 = transaction
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|_| "browser_session_headless_launch_identity_schema_unavailable")?;
        if version < 2 {
            transaction
                .execute_batch("PRAGMA user_version=2;")
                .map_err(|_| "browser_session_headless_launch_identity_schema_unavailable")?;
        }
        transaction
            .commit()
            .map_err(|_| "browser_session_headless_launch_identity_publication_failed".into())
    }
}
fn published_headless_process(
    connection: &Connection,
    browser: &agent_browser_service_model::ManagedBrowserInstance,
) -> Result<Option<agent_browser_service_model::RecordedProcessIdentity>, LaunchCustodyStoreError> {
    if selected_launch_browser(connection, browser)?
        .browsers
        .get(&browser.id)
        != Some(browser)
    {
        return Err(LaunchCustodyStoreError::Conflict);
    }
    let record: Option<HeadlessLaunchProcess> = load_optional_document(
        connection,
        &headless_process_kind(&browser.id, browser.pid, &browser.cdp_endpoint),
        HEADLESS_PROCESS_SCHEMA,
    )
    .map_err(|_| LaunchCustodyStoreError::InvalidRecord)?;
    let Some(record) = record else {
        return Ok(None);
    };
    if record.browser_id != browser.id
        || record.profile_id != browser.profile_id
        || record.cdp_endpoint != browser.cdp_endpoint
        || record.process.pid != browser.pid
        || record.process.start_token.is_empty()
        || record
            .process
            .executable_path
            .as_deref()
            .is_none_or(str::is_empty)
    {
        return Err(LaunchCustodyStoreError::Conflict);
    }
    Ok(Some(record.process))
}

pub(super) fn published_process_identity(
    connection: &Connection,
    browser: &agent_browser_service_model::ManagedBrowserInstance,
) -> Result<Option<agent_browser_service_model::RecordedProcessIdentity>, LaunchCustodyStoreError> {
    if browser.desktop.is_none() {
        return published_headless_process(connection, browser);
    }
    Ok(published_launch_record(connection, browser)?.observed_process_identity)
}

fn published_launch_record(
    connection: &Connection,
    browser: &agent_browser_service_model::ManagedBrowserInstance,
) -> Result<BrowserLaunchCustodyRecord, LaunchCustodyStoreError> {
    if !connection.is_autocommit() {
        return read_published_launch_record(connection, browser);
    }
    let transaction = connection
        .unchecked_transaction()
        .map_err(|_| LaunchCustodyStoreError::Unavailable)?;
    let record = read_published_launch_record(&transaction, browser)?;
    transaction
        .commit()
        .map_err(|_| LaunchCustodyStoreError::Unavailable)?;
    Ok(record)
}

fn read_published_launch_record(
    connection: &Connection,
    browser: &agent_browser_service_model::ManagedBrowserInstance,
) -> Result<BrowserLaunchCustodyRecord, LaunchCustodyStoreError> {
    let state = selected_launch_browser(connection, browser)?;
    published_launch_record_in(&state, &ledger(connection)?, browser)
}

fn selected_launch_browser(
    connection: &Connection,
    browser: &agent_browser_service_model::ManagedBrowserInstance,
) -> Result<BrowserSessionState, LaunchCustodyStoreError> {
    let json: String = connection
        .query_row(
            "SELECT json_object('schemaVersion',json_extract(s.json,'$.schemaVersion'),
             'browsers',json_object(b.key,json(b.value)))
         FROM selection_live s, json_each(s.json,'$.browsers') b
         WHERE s.kind=?1 AND s.schema_version=?2 AND b.key=?3",
            rusqlite::params![
                SESSION_STATE_DOCUMENT,
                BROWSER_SESSION_STATE_SCHEMA_V1,
                browser.id
            ],
            |row| row.get(0),
        )
        .map_err(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => LaunchCustodyStoreError::Conflict,
            _ => LaunchCustodyStoreError::Unavailable,
        })?;
    serde_json::from_str(&json).map_err(|_| LaunchCustodyStoreError::InvalidRecord)
}

/// The presentation path joins one retained launch with release evidence for
/// that assignment or desktop. Mutation and process custody use the full ledger.
fn indexed_presentation_assignment(
    connection: &Connection,
    browser: &agent_browser_service_model::ManagedBrowserInstance,
) -> Result<agent_browser_service_model::RemoteViewAssignmentRecord, LaunchCustodyStoreError> {
    use LaunchCustodyStoreError as Error;
    if !super::browser_session_store::selection_index::presentation_installed(connection)
        .map_err(|_| Error::Unavailable)?
    {
        return published_assignment(connection, browser);
    }
    let read = |db: &Connection| {
        let state = selected_launch_browser(db, browser)?;
        let selected: String = db
            .query_row(
                include_str!("published_presentation_lookup.sql"),
                rusqlite::params![browser.id, browser.pid],
                |row| row.get(0),
            )
            .map_err(|_| Error::Unavailable)?;
        let records = validate_ledger(
            db,
            serde_json::from_str(&selected).map_err(|_| Error::InvalidRecord)?,
        )?;
        Ok(published_launch_record_in(&state, &records, browser)?
            .intent
            .assignment)
    };
    if !connection.is_autocommit() {
        return read(connection);
    }
    let tx = connection
        .unchecked_transaction()
        .map_err(|_| Error::Unavailable)?;
    let result = read(&tx)?;
    tx.commit().map_err(|_| Error::Unavailable)?;
    Ok(result)
}

fn published_launch_record_in(
    state: &BrowserSessionState,
    ledger: &Ledger,
    browser: &agent_browser_service_model::ManagedBrowserInstance,
) -> Result<BrowserLaunchCustodyRecord, LaunchCustodyStoreError> {
    if state.browsers.get(&browser.id) != Some(browser) {
        return Err(LaunchCustodyStoreError::Conflict);
    }
    let records = ledger
        .records
        .values()
        .filter(|record| {
            record.published
                && record.observed_browser_id.as_deref() == Some(browser.id.as_str())
                && record.observed_pid == Some(browser.pid)
        })
        .collect::<Vec<_>>();
    let mut record = match records.as_slice() {
        [record] => (*record).clone(),
        _ => return Err(LaunchCustodyStoreError::Conflict),
    };
    record
        .confirm_publication(state)
        .map_err(|_| LaunchCustodyStoreError::Conflict)?;
    let release_completed = ledger.release_fences.iter().any(|(id, target)| {
        target.assignment == record.intent.assignment && ledger.release_outcomes.contains_key(id)
    });
    if assignment_fenced(ledger, &record.intent.assignment) && !release_completed {
        return Err(LaunchCustodyStoreError::ReleaseFenced);
    }
    Ok(record)
}

/// One read transaction joins current ownership, validated launch history and
/// release outcomes. It is dropped before provider reads or retirement effects.
fn published_launch_records(
    connection: &Connection,
    browsers: &[agent_browser_service_model::ManagedBrowserInstance],
) -> Result<BTreeMap<String, BrowserLaunchCustodyRecord>, LaunchCustodyStoreError> {
    if browsers.is_empty() {
        return Ok(BTreeMap::new());
    }
    let transaction = connection
        .unchecked_transaction()
        .map_err(|_| LaunchCustodyStoreError::Unavailable)?;
    let state = current(&transaction)?;
    let ledger = ledger(&transaction)?;
    let records = browsers
        .iter()
        .map(|browser| {
            Ok((
                browser.id.clone(),
                published_launch_record_in(&state, &ledger, browser)?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>, LaunchCustodyStoreError>>()?;
    transaction
        .commit()
        .map_err(|_| LaunchCustodyStoreError::Unavailable)?;
    Ok(records)
}

fn initial_launch_worker_path(database: &std::path::Path, launch_id: &str) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};
    database.with_file_name(format!(
        "initial-launch-worker-{:x}.lock",
        Sha256::digest(launch_id.as_bytes())
    ))
}

// This marker is written through the held descriptor only after new custody commits.
const INITIAL_WORKER_ADMITTED: &[u8] = b"agent-browser.initial-launch-worker-admitted.v1\n";
const INITIAL_WORKER_BOOT_PREFIX: &str = "agent-browser.initial-launch-worker-admitted.v2\n";

struct InitialLaunchBoot {
    host: String,
    epoch: String,
}

impl InitialLaunchBoot {
    fn current() -> Option<Self> {
        use sha2::{Digest, Sha256};
        let machine = std::fs::read_to_string("/etc/machine-id").ok()?;
        let machine = machine.trim();
        if machine.len() != 32
            || !machine.bytes().all(|byte| byte.is_ascii_hexdigit())
            || machine.bytes().all(|byte| byte == b'0')
        {
            return None;
        }
        let epoch = current_boot_epoch()?;
        uuid::Uuid::parse_str(epoch.strip_prefix("linux:")?).ok()?;
        Some(Self {
            host: format!(
                "{:x}",
                Sha256::digest(machine.to_ascii_lowercase().as_bytes())
            ),
            epoch,
        })
    }

    fn marker(&self) -> String {
        format!(
            "{INITIAL_WORKER_BOOT_PREFIX}{}\n{}\n",
            self.host, self.epoch
        )
    }
}

fn initial_worker_boot_status(
    worker: &std::fs::File,
    current: Option<&InitialLaunchBoot>,
) -> Option<BootEpochStatus> {
    use std::io::Read;
    let mut marker = Vec::new();
    worker.take(256).read_to_end(&mut marker).ok()?;
    if marker == INITIAL_WORKER_ADMITTED {
        return Some(BootEpochStatus::Missing);
    }
    let marker = std::str::from_utf8(&marker).ok()?;
    let (host, epoch) = marker
        .strip_prefix(INITIAL_WORKER_BOOT_PREFIX)?
        .strip_suffix('\n')?
        .split_once('\n')?;
    if host.len() != 64 || !host.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    uuid::Uuid::parse_str(epoch.strip_prefix("linux:")?).ok()?;
    let current = current.filter(|current| current.host == host);
    Some(boot_epoch_status(
        Some(epoch),
        current.map(|boot| boot.epoch.as_str()),
    ))
}

fn open_initial_launch_worker(
    database: &std::path::Path,
    launch_id: &str,
) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let worker = options.open(initial_launch_worker_path(database, launch_id))?;
    if !worker.metadata()?.is_file() {
        return Err(std::io::Error::other(
            "launch worker guard is not a regular file",
        ));
    }
    Ok(worker)
}

fn hold_finished_initial_launch_worker(
    database: &std::path::Path,
    launch_id: &str,
) -> Result<Option<std::fs::File>, ()> {
    let worker = match open_initial_launch_worker(database, launch_id) {
        Ok(worker) => worker,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    worker.try_lock_shared().map_err(|_| ())?;
    let boot = InitialLaunchBoot::current();
    match initial_worker_boot_status(&worker, boot.as_ref()) {
        Some(BootEpochStatus::Current | BootEpochStatus::Prior | BootEpochStatus::Missing) => {
            Ok(Some(worker))
        }
        _ => Err(()),
    }
}

/// Recheck qualified initial claims without admitting or starting a browser.
pub(super) fn reap_initial_launch_claims() -> Result<(), String> {
    let path = BrowserSessionSqliteStore::default_sqlite_path()?;
    if !path.is_file() {
        return Ok(());
    }
    let Some(directory) = path.parent() else {
        return Ok(());
    };
    let mut store = BrowserSessionSqliteStore::open(directory)?;
    reap_launch_claims_in_store(&mut store)
}

fn reap_launch_claims_in_store(store: &mut BrowserSessionSqliteStore) -> Result<(), String> {
    let records = store
        .unpublished_launch_records()
        .map_err(|_| "remote_view_session_launch_readback_required")?;
    if records.is_empty() {
        return Ok(());
    }
    let state = store.load_session_state()?;
    let catalog = store.load_profile_catalog()?.catalog;
    for record in records {
        let id = &record.intent.profile_id;
        let profile = catalog.profiles.get(id).or_else(|| {
            state
                .disposable_profiles
                .get(id)
                .map(|allocation| &allocation.profile)
        });
        if let Some(profile) = profile {
            // Occupied, disputed and unverified claims remain available for exact Open readback.
            let _ = store.reconcile_absent_initial_launch(&record, &state, profile);
        } else if record.observed_process_identity.is_some() {
            let _ = store.reconcile_orphaned_launch_claim(&record);
        }
    }
    Ok(())
}

fn inspect_initial_launch_worker(
    database: &std::path::Path,
    launch_id: &str,
) -> (bool, BootEpochStatus) {
    let worker = match open_initial_launch_worker(database, launch_id) {
        Ok(worker) => worker,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (false, BootEpochStatus::Missing);
        }
        Err(_) => return (false, BootEpochStatus::Unavailable),
    };
    match worker.try_lock_shared() {
        Ok(()) => (
            false,
            initial_worker_boot_status(&worker, InitialLaunchBoot::current().as_ref())
                .unwrap_or(BootEpochStatus::Unavailable),
        ),
        Err(std::fs::TryLockError::WouldBlock) => (true, BootEpochStatus::Unavailable),
        Err(std::fs::TryLockError::Error(_)) => (false, BootEpochStatus::Unavailable),
    }
}

/// Inspect one original launch without attaching or publishing an effect.
pub(crate) fn initial_launch_status(launch_id: &str) -> Result<serde_json::Value, String> {
    let path = BrowserSessionSqliteStore::default_sqlite_path()?;
    let mut store = BrowserSessionSqliteStore::open_read_only(&path)?;
    let records = ledger(store.remote_view_mutation_connection())
        .map_err(|_| "remote_view_session_launch_readback_required")?;
    let record = records
        .records
        .get(launch_id)
        .ok_or("browser_session_launch_record_missing")?;
    let profile_id = &record.intent.profile_id;
    let (worker_active, worker_boot) = inspect_initial_launch_worker(&path, launch_id);
    let status = if record.published {
        "published"
    } else if records.reconciled_absent.contains(launch_id) {
        "settled_absent"
    } else if worker_active {
        "in_flight"
    } else {
        "outcome_unresolved"
    };
    let state = store.load_session_state()?;
    let catalog = store.load_profile_catalog()?.catalog;
    let profile = catalog.profiles.get(profile_id).or_else(|| {
        state
            .disposable_profiles
            .get(profile_id)
            .map(|row| &row.profile)
    });
    #[cfg(target_os = "linux")]
    let occupant = profile.map(|profile| {
        super::browser_session_profile_reuse::current_profile_browser_identity(
            std::path::Path::new(&profile.user_data_dir),
        )
    });
    #[cfg(not(target_os = "linux"))]
    let occupant: Option<
        Result<Option<crate::process_identity::ObservedProcessIdentity>, String>,
    > = profile.map(|_| Err("browser_session_profile_process_identity_unavailable".into()));
    let (profile_status, pid, evidence_error) = match occupant {
        Some(Ok(Some(identity))) => ("occupied", Some(identity.pid), None),
        Some(Ok(None)) => ("no_current_lock_holder", None, None),
        Some(Err(error)) => ("unverified", None, Some(error)),
        None => (
            "unverified",
            None,
            Some("browser_session_recovery_profile_missing".into()),
        ),
    };
    Ok(serde_json::json!({
        "launchId": launch_id,
        "profileId": profile_id,
        "launchStatus": status,
        "profileStatus": profile_status,
        "workerBootStatus": worker_boot,
        "occupantPid": pid,
        "evidenceError": evidence_error,
        "nextAction": if profile_status == "occupied" {
            "Keep the current browser open, or close that exact window and check this launch again."
        } else if worker_active {
            "Wait for the original launch worker to finish, then check this launch again."
        } else if status == "outcome_unresolved"
            && profile_status == "no_current_lock_holder"
            && worker_boot != BootEpochStatus::Unavailable
        {
            "Use a distinct Open for the same profile to verify vacancy and reconcile this launch."
        } else {
            "Inspect the original launch with the browser owner. This observation does not settle the claim."
        }
    }))
}

impl BrowserLaunchCustodyStore for BrowserSessionSqliteStore {
    fn hold_initial_launch_worker(
        &mut self,
        intent: &BrowserLaunchIntent,
    ) -> Result<Box<dyn std::any::Any + Send>, LaunchCustodyStoreError> {
        let database = self
            .remote_view_mutation_connection()
            .path()
            .map(std::path::Path::new)
            .ok_or(LaunchCustodyStoreError::Unavailable)?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let worker = options
            .open(initial_launch_worker_path(database, &intent.intent_id))
            .map_err(|_| LaunchCustodyStoreError::Unavailable)?;
        worker
            .try_lock()
            .map_err(|_| LaunchCustodyStoreError::Conflict)?;
        Ok(Box::new(worker))
    }

    fn record_initial_launch_worker(
        &mut self,
        worker: &mut (dyn std::any::Any + Send),
    ) -> Result<(), LaunchCustodyStoreError> {
        use std::io::Write;
        let worker = worker
            .downcast_mut::<std::fs::File>()
            .ok_or(LaunchCustodyStoreError::InvalidRecord)?;
        let marker = InitialLaunchBoot::current().map(|boot| boot.marker());
        worker
            .write_all(
                marker
                    .as_deref()
                    .map_or(INITIAL_WORKER_ADMITTED, str::as_bytes),
            )
            .and_then(|()| worker.sync_data())
            .map_err(|_| LaunchCustodyStoreError::Unavailable)
    }

    fn reconcile_absent_initial_launch(
        &mut self,
        claim: &BrowserLaunchCustodyRecord,
        expected: &BrowserSessionState,
        profile: &agent_browser_service_model::BrowserProfileCatalogEntry,
    ) -> Result<bool, LaunchCustodyStoreError> {
        match self.settle_profile_launch_absence(profile, expected, None, Some(claim)) {
            Ok(()) => Ok(true),
            Err(LaunchCustodyStoreError::LaunchPending) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn retain_owner_released_assignment(
        &mut self,
        browser: &agent_browser_service_model::ManagedBrowserInstance,
        expected: &BrowserSessionState,
        released: &agent_browser_service_model::RemoteViewAssignmentRecord,
    ) -> Result<(), LaunchCustodyStoreError> {
        use LaunchCustodyStoreError as Error;
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let state = current(&transaction)?;
        if !profile_inputs_match(expected, &state, &browser.profile_id)
            || expected.browsers.get(&browser.id) != Some(browser)
            || state.browsers.get(&browser.id) != Some(browser)
        {
            return Err(Error::Conflict);
        }
        let prior = read_published_launch_record(&transaction, browser)?;
        if !exact_owner_release(&prior, released) {
            return Err(Error::Conflict);
        }
        let kind = owner_release_kind(&prior);
        // Never overwrite conflicting historical custody under a reused identity.
        owner_release_observed(&transaction, &prior)?;
        save_document(
            &transaction,
            &kind,
            OWNER_RELEASE_SCHEMA,
            &OwnerRecoveryRelease {
                prior,
                released: released.clone(),
            },
        )
        .map_err(|_| Error::Unavailable)?;
        transaction.commit().map_err(|_| Error::Unavailable)
    }
    fn assignment_release_confirmed(
        &mut self,
        assignment: &agent_browser_service_model::RemoteViewAssignmentRecord,
    ) -> Result<bool, LaunchCustodyStoreError> {
        assignment_release_completed(self.remote_view_mutation_connection(), assignment)
    }
    fn published_launch_assignment(
        &mut self,
        browser: &agent_browser_service_model::ManagedBrowserInstance,
    ) -> Result<agent_browser_service_model::RemoteViewAssignmentRecord, LaunchCustodyStoreError>
    {
        published_assignment(self.remote_view_mutation_connection(), browser)
    }

    fn published_launch_assignments(
        &mut self,
        browsers: &[agent_browser_service_model::ManagedBrowserInstance],
    ) -> Result<
        BTreeMap<String, agent_browser_service_model::RemoteViewAssignmentRecord>,
        LaunchCustodyStoreError,
    > {
        Ok(
            published_launch_records(self.remote_view_mutation_connection(), browsers)?
                .into_iter()
                .map(|(id, record)| (id, record.intent.assignment))
                .collect(),
        )
    }

    fn published_launch_custody(
        &mut self,
        browsers: &[agent_browser_service_model::ManagedBrowserInstance],
    ) -> Result<BTreeMap<String, PublishedBrowserLaunchCustody>, LaunchCustodyStoreError> {
        Ok(
            published_launch_records(self.remote_view_mutation_connection(), browsers)?
                .into_iter()
                .map(|(id, record)| {
                    (
                        id,
                        PublishedBrowserLaunchCustody {
                            assignment: record.intent.assignment,
                            process_identity: record.observed_process_identity,
                        },
                    )
                })
                .collect(),
        )
    }

    fn published_presentation_assignment(
        &mut self,
        browser: &agent_browser_service_model::ManagedBrowserInstance,
    ) -> Result<agent_browser_service_model::RemoteViewAssignmentRecord, LaunchCustodyStoreError>
    {
        // Only the addressed attachment and browser establish presentation custody.
        // History, task receipts and other windows are unrelated to this read.
        let (attached, current): (Option<String>, Option<String>) = self
            .remote_view_mutation_connection()
            .query_row(
                "SELECT (SELECT value FROM json_each(s.json,'$.appBrowserAttachments') WHERE key=?1),
                        (SELECT value FROM json_each(s.json,'$.browsers') WHERE key=?1)
                 FROM selection_live AS s WHERE kind=?2 AND schema_version=?3",
                rusqlite::params![browser.id, SESSION_STATE_DOCUMENT, BROWSER_SESSION_STATE_SCHEMA_V1],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|_| LaunchCustodyStoreError::Unavailable)?;
        if let Some(attached) = attached {
            let attached: agent_browser_service_model::BrowserAppAttachment =
                serde_json::from_str(&attached)
                    .map_err(|_| LaunchCustodyStoreError::Unavailable)?;
            let current = current
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(|_| LaunchCustodyStoreError::Unavailable)?;
            if current.as_ref() != Some(browser)
                || attached.profile_id != browser.profile_id
                || attached.request.process.pid != browser.pid
                || attached.request.cdp_endpoint != browser.cdp_endpoint
                || browser.desktop.as_ref() != Some(&attached.desktop)
            {
                return Err(LaunchCustodyStoreError::Conflict);
            }
            return attached
                .assignment
                .clone()
                .ok_or(LaunchCustodyStoreError::Unavailable);
        }
        indexed_presentation_assignment(self.remote_view_mutation_connection(), browser)
    }

    fn published_launch_process_identity(
        &mut self,
        browser: &agent_browser_service_model::ManagedBrowserInstance,
    ) -> Result<Option<agent_browser_service_model::RecordedProcessIdentity>, LaunchCustodyStoreError>
    {
        published_process_identity(self.remote_view_mutation_connection(), browser)
    }

    fn unpublished_launch_records(
        &mut self,
    ) -> Result<Vec<BrowserLaunchCustodyRecord>, LaunchCustodyStoreError> {
        let records = ledger(self.remote_view_mutation_connection())?;
        Ok(records
            .records
            .values()
            .filter(|record| {
                !record.published && !records.reconciled_absent.contains(&record.intent.intent_id)
            })
            .cloned()
            .collect())
    }
    fn admit_launch_intent(
        &mut self,
        intent: &BrowserLaunchIntent,
        expected: &BrowserSessionState,
    ) -> Result<LaunchCustodyAdmission, LaunchCustodyStoreError> {
        self.admit_launch_with_recovery(intent, expected, None)
    }
    fn admit_recovery_launch_intent(
        &mut self,
        intent: &BrowserLaunchIntent,
        expected: &BrowserSessionState,
        browser: &agent_browser_service_model::ManagedBrowserInstance,
    ) -> Result<LaunchCustodyAdmission, LaunchCustodyStoreError> {
        self.admit_launch_with_recovery(intent, expected, Some(browser))
    }
    /// Called only after the runtime proves the exact retained profile absent.
    /// Preserve the claim as history while retiring its occupancy.
    fn reconcile_absent_recovery(
        &mut self,
        claim: &BrowserLaunchCustodyRecord,
        expected: &BrowserSessionState,
        browser: &agent_browser_service_model::ManagedBrowserInstance,
    ) -> Result<(), LaunchCustodyStoreError> {
        use LaunchCustodyStoreError as Error;
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let state = current(&transaction)?;
        let mut records = ledger(&transaction)?;
        if !profile_inputs_match(expected, &state, &browser.profile_id)
            || expected.browsers.get(&browser.id) != Some(browser)
            || state.browsers.get(&browser.id) != Some(browser)
            || claim.published
            || claim.intent.profile_id != browser.profile_id
            || records.records.get(&claim.intent.intent_id) != Some(claim)
        {
            return Err(Error::Conflict);
        }
        records
            .reconciled_absent
            .insert(claim.intent.intent_id.clone());
        save_document(&transaction, DOCUMENT, SCHEMA, &records).map_err(|_| Error::Unavailable)?;
        transaction.commit().map_err(|_| Error::Unavailable)
    }

    fn observe_launch_intent(
        &mut self,
        intent: &BrowserLaunchIntent,
        launch: &BrowserLaunch,
    ) -> Result<(), LaunchCustodyStoreError> {
        use LaunchCustodyStoreError as Error;
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let mut records = ledger(&transaction)?;
        if assignment_fenced(&records, &intent.assignment) {
            return Err(Error::ReleaseFenced);
        }
        let record = records
            .records
            .get_mut(&intent.intent_id)
            .ok_or(Error::InvalidRecord)?;
        if record.intent != *intent {
            return Err(Error::Conflict);
        }
        record.observe(launch).map_err(|_| Error::Conflict)?;
        if launch.process_identity.is_some() {
            // The original kernel evidence and reader fence commit together.
            transaction
                .pragma_update(
                    None,
                    "user_version",
                    transaction
                        .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                        .map_err(|_| Error::Unavailable)?
                        .max(2),
                )
                .map_err(|_| Error::Unavailable)?;
        }
        save_document(&transaction, DOCUMENT, SCHEMA, &records).map_err(|_| Error::Unavailable)?;
        transaction.commit().map_err(|_| Error::Unavailable)
    }
    fn publish_launch_intent(
        &mut self,
        intent: &BrowserLaunchIntent,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
    ) -> Result<(), LaunchCustodyStoreError> {
        use LaunchCustodyStoreError as Error;
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let actual = current(&transaction)?;
        let mut records = ledger(&transaction)?;
        if assignment_fenced(&records, &intent.assignment) {
            return Err(Error::ReleaseFenced);
        }
        let record = records
            .records
            .get_mut(&intent.intent_id)
            .ok_or(Error::InvalidRecord)?;
        if record.intent != *intent {
            return Err(Error::Conflict);
        }
        // An identical completed publication is idempotent. Otherwise reconcile
        // metadata under this writer transaction before checking launch custody.
        if actual != *expected && record.published && actual == *state {
            record
                .confirm_publication(&actual)
                .map_err(|_| Error::Conflict)?;
            return Ok(());
        }
        if !profile_inputs_match(expected, &actual, &intent.profile_id) {
            return Err(Error::Conflict);
        }
        let merged = super::browser_session_host::reconciliation::reconcile_and_record(
            &transaction,
            expected,
            state,
            &actual,
        )
        .map_err(|_| Error::Unavailable)?;
        let expected = &actual;
        let state = &merged;
        super::browser_idle_retirement_store::reject_retirement_publication(
            &transaction,
            expected,
            state,
            &[],
            &[],
        )
        .map_err(|_| Error::Conflict)?;
        confirm_launch_publication(&transaction, intent, state)?;
        record_handoff_recovery_bindings(&transaction, intent, expected, state)
            .map_err(|_| Error::Conflict)?;

        save_document(
            &transaction,
            SESSION_STATE_DOCUMENT,
            BROWSER_SESSION_STATE_SCHEMA_V1,
            state,
        )
        .map_err(|_| Error::Unavailable)?;
        transaction.commit().map_err(|_| Error::Unavailable)
    }
}

impl BrowserReleaseCustodyStore for BrowserSessionSqliteStore {
    fn admit_idle_assignment_release(
        &mut self,
        target: &RemoteViewApplicationReleaseTarget,
        snapshot: &RemoteViewApplicationCleanupSnapshot,
        release_id: &str,
    ) -> Result<RemoteViewApplicationCleanupPermit, LaunchCustodyStoreError> {
        self.admit_release(target, snapshot, release_id, true)
    }
    fn complete_assignment_release(
        &mut self,
        target: &RemoteViewApplicationReleaseTarget,
        release_id: &str,
        outcome: &RemoteViewJoinedReleaseOutcome,
    ) -> Result<(), LaunchCustodyStoreError> {
        use LaunchCustodyStoreError as Error;
        target
            .validate_outcome(outcome)
            .map_err(|_| Error::Conflict)?;
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let mut records = ledger(&transaction)?;
        if records.release_fences.get(release_id) != Some(target) {
            return Err(Error::Conflict);
        }
        if let Some(existing) = records.release_outcomes.get(release_id) {
            if existing != outcome {
                return Err(Error::Conflict);
            }
            return Ok(());
        }
        records
            .release_outcomes
            .insert(release_id.into(), outcome.clone());
        save_document(&transaction, DOCUMENT, SCHEMA, &records).map_err(|_| Error::Unavailable)?;
        transaction.commit().map_err(|_| Error::Unavailable)
    }
    fn admit_assignment_release(
        &mut self,
        target: &RemoteViewApplicationReleaseTarget,
        snapshot: &RemoteViewApplicationCleanupSnapshot,
        release_id: &str,
    ) -> Result<RemoteViewApplicationCleanupPermit, LaunchCustodyStoreError> {
        self.admit_release(target, snapshot, release_id, false)
    }
}

impl BrowserSessionSqliteStore {
    fn admit_release(
        &mut self,
        target: &RemoteViewApplicationReleaseTarget,
        snapshot: &RemoteViewApplicationCleanupSnapshot,
        release_id: &str,
        idle: bool,
    ) -> Result<RemoteViewApplicationCleanupPermit, LaunchCustodyStoreError> {
        use LaunchCustodyStoreError as Error;
        if uuid::Uuid::parse_str(release_id).is_err() || target.validate().is_err() {
            return Err(Error::InvalidRecord);
        }
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        super::browser_idle_retirement_store::reject_retirement_admission(
            &transaction,
            "",
            &target.assignment,
        )
        .map_err(|_| Error::Conflict)?;
        let state = current(&transaction)?;
        let mut records = ledger(&transaction)?;
        if let Some(existing) = records.release_fences.get(release_id) {
            if existing != target {
                return Err(Error::Conflict);
            }
        }
        if records.release_fences.iter().any(|(id, other)| {
            id != release_id
                && (other.assignment.assignment_id == target.assignment.assignment_id
                    || (other.assignment.desktop_id == target.assignment.desktop_id
                        && (!records.release_outcomes.contains_key(id)
                            || target.assignment.generation < other.assignment.generation)))
        }) {
            return Err(Error::Conflict);
        }
        if records.records.values().any(|record| {
            !record.published
                && !records.reconciled_absent.contains(&record.intent.intent_id)
                && (record.intent.assignment.assignment_id == target.assignment.assignment_id
                    || record.intent.assignment.desktop_id == target.assignment.desktop_id)
        }) {
            return Err(Error::LaunchPending);
        }
        let permit = prepare_remote_view_application_cleanup(&state, target, snapshot)
            .map_err(|_| Error::CleanupBlocked)?;
        records
            .release_fences
            .insert(release_id.into(), target.clone());
        if idle {
            records.idle_release_fences.insert(release_id.into());
        }
        save_document(&transaction, DOCUMENT, SCHEMA, &records).map_err(|_| Error::Unavailable)?;
        transaction.commit().map_err(|_| Error::Unavailable)?;
        Ok(permit)
    }
}

fn validate_browser_publication(
    records: &Ledger,
    state: &BrowserSessionState,
) -> Result<(), LaunchCustodyStoreError> {
    // Launch history does not veto ordinary state publication. New process
    // effects use publish_launch_intent; current desktop retirement fences below
    // protect only the exact resources being retired.
    if state.browsers.values().any(|browser| {
        if state.idle_closed_browsers.contains_key(&browser.id) {
            return false;
        }
        browser.desktop.as_ref().is_some_and(|desktop| {
            records.release_fences.iter().any(|(id, target)| {
                if target.assignment.desktop_id != desktop.desktop_id {
                    return false;
                }
                if !records.release_outcomes.contains_key(id)
                    || desktop.generation < target.assignment.generation
                {
                    return true;
                }
                !records.records.values().any(|record| {
                    record.published
                        && record.intent.assignment.assignment_id != target.assignment.assignment_id
                        && record.intent.assignment.desktop_id == desktop.desktop_id
                        && record.intent.assignment.generation == desktop.generation
                        && record.intent.profile_id == browser.profile_id
                        && record.observed_browser_id.as_ref() == Some(&browser.id)
                        && record.observed_pid == Some(browser.pid)
                })
            })
        })
    }) {
        return Err(LaunchCustodyStoreError::ReleaseFenced);
    }

    Ok(())
}

/// Join launch acknowledgement to the caller's existing aggregate transaction.
pub(super) fn confirm_launch_publication(
    connection: &Connection,
    intent: &BrowserLaunchIntent,
    state: &BrowserSessionState,
) -> Result<(), LaunchCustodyStoreError> {
    use LaunchCustodyStoreError as Error;
    let mut records = ledger(connection)?;
    if assignment_fenced(&records, &intent.assignment) {
        return Err(Error::ReleaseFenced);
    }
    let record = records
        .records
        .get_mut(&intent.intent_id)
        .ok_or(Error::InvalidRecord)?;
    if record.intent != *intent {
        return Err(Error::Conflict);
    }
    record
        .confirm_publication(state)
        .map_err(|_| Error::Conflict)?;
    validate_browser_publication(&records, state)?;
    save_document(connection, DOCUMENT, SCHEMA, &records).map_err(|_| Error::Unavailable)
}

/// Ordinary publication reads current retirement fences independently of
/// historical launch records. Destructive effects retain the complete ledger.
#[derive(Default, Deserialize)]
struct PublicationReleaseState {
    #[serde(default)]
    release_fences: BTreeMap<String, RemoteViewApplicationReleaseTarget>,
    #[serde(default)]
    release_outcomes: BTreeMap<String, RemoteViewJoinedReleaseOutcome>,
}

pub(super) fn reject_fenced_browser_publication(
    connection: &Connection,
    expected: &BrowserSessionState,
    state: &BrowserSessionState,
) -> Result<(), LaunchCustodyStoreError> {
    let changed_desktops = state
        .browsers
        .iter()
        .filter_map(|(id, browser)| {
            if state.idle_closed_browsers.contains_key(id) {
                return None;
            }
            let desktop = browser.desktop.as_ref()?;
            let changed = expected.browsers.get(id).is_none_or(|previous| {
                previous.profile_id != browser.profile_id
                    || previous.pid != browser.pid
                    || previous.cdp_endpoint != browser.cdp_endpoint
                    || previous
                        .desktop
                        .as_ref()
                        .map(|d| (&d.desktop_id, d.generation))
                        != Some((&desktop.desktop_id, desktop.generation))
                    || expected.idle_closed_browsers.contains_key(id)
            });
            changed.then_some(desktop)
        })
        .collect::<Vec<_>>();
    if changed_desktops.is_empty() {
        return Ok(());
    }
    let releases: PublicationReleaseState = load_optional_document(connection, DOCUMENT, SCHEMA)
        .map_err(|_| LaunchCustodyStoreError::InvalidRecord)?;
    for desktop in changed_desktops {
        for (id, target) in &releases.release_fences {
            if target.assignment.desktop_id != desktop.desktop_id
                || target.assignment.generation != desktop.generation
            {
                continue;
            }
            let completed = releases
                .release_outcomes
                .get(id)
                .is_some_and(|outcome| target.validate_outcome(outcome).is_ok());
            if !completed {
                return Err(LaunchCustodyStoreError::ReleaseFenced);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_browser_service_model::{ManagedBrowserInstance, RemoteViewFixedDesktop};
    struct Fixture(std::path::PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("p220-launch-custody-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn open(&self, initialize: bool) -> BrowserSessionSqliteStore {
            BrowserSessionSqliteStore::launch_custody_fixture(
                Connection::open(self.0.join("runtime.sqlite3")).unwrap(),
                initialize,
            )
            .unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
    fn intent() -> BrowserLaunchIntent {
        let f: serde_json::Value = serde_json::from_str(include_str!(
            "../../../docs/dev/contracts/remote-view-application-r3.v1.fixture.json"
        ))
        .unwrap();
        BrowserLaunchIntent {
            intent_id: uuid::Uuid::new_v4().to_string(),
            profile_id: "profile-a".into(),
            assignment: serde_json::from_value(f["assignment"].clone()).unwrap(),
        }
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn scheduled_claim_reconciliation_preserves_qualified_missing_worker_history() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let profile = agent_browser_service_model::BrowserProfileCatalogEntry {
            id: "profile-a".into(),
            name: "Synthetic vacant profile".into(),
            user_data_dir: fixture.0.to_string_lossy().into_owned(),
            kind: agent_browser_service_model::BrowserProfileKind::Named,
            manual_login_url: None,
        };
        let catalog = agent_browser_service_model::BrowserProfileCatalog {
            profiles: std::collections::BTreeMap::from([(profile.id.clone(), profile)]),
            ..Default::default()
        };
        save_document(
            store.remote_view_mutation_connection(),
            "browser_profile_catalog",
            "agent-browser.browser-profile-catalog.v1",
            &catalog,
        )
        .unwrap();
        let baseline = store.load_session_state().unwrap();
        let cataloged = intent();
        let mut orphan = intent();
        orphan.profile_id = "removed-profile".into();
        let mut unknown = intent();
        unknown.profile_id = "unknown-profile".into();
        let mut active = intent();
        active.profile_id = "active-profile".into();
        let mut live = intent();
        live.profile_id = "live-profile".into();
        for claim in [&cataloged, &orphan, &unknown, &active, &live] {
            store.admit_launch_intent(claim, &baseline).unwrap();
        }
        let original = BrowserLaunch {
            process_identity: Some(agent_browser_service_model::RecordedProcessIdentity {
                pid: u32::MAX,
                start_token: "linux:synthetic:original".into(),
                executable_path: Some("/synthetic/chrome".into()),
                browser_family: None,
            }),
            browser_id: "orphaned-original".into(),
            pid: u32::MAX,
            cdp_endpoint: "ws://127.0.0.1:9222/devtools/browser/original".into(),
            desktop: Some(RemoteViewFixedDesktop {
                desktop_id: orphan.assignment.desktop_id.clone(),
                generation: orphan.assignment.generation,
                friendly_route_label: "original".into(),
            }),
        };
        store.observe_launch_intent(&orphan, &original).unwrap();
        store.observe_launch_intent(&active, &original).unwrap();
        let pid = std::process::id();
        let crate::process_identity::ProcessObservation::Observed(current) =
            crate::process_identity::observe_process(pid)
        else {
            panic!("cannot observe the current test process");
        };
        let live_launch = BrowserLaunch {
            pid,
            process_identity: Some(agent_browser_service_model::RecordedProcessIdentity {
                pid,
                start_token: current.start_token.unwrap(),
                executable_path: current.executable_path,
                browser_family: None,
            }),
            browser_id: "live-original".into(),
            ..original
        };
        store.observe_launch_intent(&live, &live_launch).unwrap();
        let worker = store.hold_initial_launch_worker(&active).unwrap();
        let before = ledger(store.remote_view_mutation_connection()).unwrap();
        reap_launch_claims_in_store(&mut store).unwrap();
        let after = ledger(store.remote_view_mutation_connection()).unwrap();
        assert_eq!(after.records, before.records);
        assert_eq!(
            after.reconciled_absent,
            BTreeSet::from([cataloged.intent_id, orphan.intent_id])
        );
        assert_eq!(store.load_session_state().unwrap(), baseline);
        drop(worker);
    }

    #[test]
    fn exact_absent_unpublished_launch_settlement_preserves_history_and_checks_state() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let profile = agent_browser_service_model::BrowserProfileCatalogEntry {
            id: "profile-a".into(),
            name: "Synthetic destination".into(),
            user_data_dir: fixture.0.to_string_lossy().into_owned(),
            kind: agent_browser_service_model::BrowserProfileKind::Named,
            manual_login_url: None,
        };
        let catalog = agent_browser_service_model::BrowserProfileCatalog {
            profiles: std::collections::BTreeMap::from([(profile.id.clone(), profile.clone())]),
            ..Default::default()
        };
        save_document(
            store.remote_view_mutation_connection(),
            "browser_profile_catalog",
            "agent-browser.browser-profile-catalog.v1",
            &catalog,
        )
        .unwrap();
        let expected = current(store.remote_view_mutation_connection()).unwrap();
        let retained = intent();
        let mut worker = store.hold_initial_launch_worker(&retained).unwrap();
        store.admit_launch_intent(&retained, &expected).unwrap();
        let claim = store.unpublished_launch_records().unwrap().pop().unwrap();
        store.record_initial_launch_worker(worker.as_mut()).unwrap();
        assert_eq!(
            fixture
                .open(false)
                .reconcile_absent_initial_launch(&claim, &expected, &profile),
            Ok(false)
        );
        assert_eq!(
            store.settle_unpublished_profile_launch_absence(&profile, &expected, None),
            Err(LaunchCustodyStoreError::LaunchPending)
        );
        drop(worker);
        // A service restart retains the same boot. An exact prior boot still
        // needs a fresh, vacant profile before it can release its claim.
        let database = fixture.0.join("runtime.sqlite3");
        let marker = initial_launch_worker_path(&database, &retained.intent_id);
        let boot = InitialLaunchBoot::current().expect("Linux boot identity for custody test");
        assert_eq!(
            initial_worker_boot_status(&std::fs::File::open(&marker).unwrap(), Some(&boot)),
            Some(BootEpochStatus::Current)
        );
        let mut store = fixture.open(false);
        let prior_epoch = format!("linux:{}", uuid::Uuid::new_v4());
        let foreign = InitialLaunchBoot {
            host: "f".repeat(64),
            epoch: prior_epoch.clone(),
        };
        std::fs::write(&marker, foreign.marker()).unwrap();
        assert_eq!(
            store.reconcile_absent_initial_launch(&claim, &expected, &profile),
            Ok(false)
        );
        let prior = InitialLaunchBoot {
            host: boot.host.clone(),
            epoch: prior_epoch,
        };
        std::fs::write(&marker, prior.marker()).unwrap();
        assert_eq!(
            initial_worker_boot_status(&std::fs::File::open(&marker).unwrap(), Some(&boot)),
            Some(BootEpochStatus::Prior)
        );
        let mut occupied = expected.clone();
        occupied.browsers.insert(
            "post-boot-browser".into(),
            ManagedBrowserInstance {
                id: "post-boot-browser".into(),
                profile_id: profile.id.clone(),
                pid: 42,
                cdp_endpoint: "ws://127.0.0.1:9222".into(),
                desktop: None,
                active_session_ids: Vec::new(),
            },
        );
        save_document(
            store.remote_view_mutation_connection(),
            SESSION_STATE_DOCUMENT,
            BROWSER_SESSION_STATE_SCHEMA_V1,
            &occupied,
        )
        .unwrap();
        assert_eq!(
            store.reconcile_absent_initial_launch(&claim, &occupied, &profile),
            Err(LaunchCustodyStoreError::Conflict)
        );
        assert_eq!(
            store.unpublished_launch_records().unwrap(),
            vec![claim.clone()]
        );
        save_document(
            store.remote_view_mutation_connection(),
            SESSION_STATE_DOCUMENT,
            BROWSER_SESSION_STATE_SCHEMA_V1,
            &expected,
        )
        .unwrap();
        assert_eq!(
            store.reconcile_absent_initial_launch(&claim, &expected, &profile),
            Ok(true)
        );
        assert!(matches!(
            store.admit_launch_intent(&retained, &expected),
            Ok(LaunchCustodyAdmission::Existing(original)) if original.as_ref() == &claim
        ));
        let mut stale = expected.clone();
        stale
            .profile_operation_ids
            .insert("foreign".into(), "foreign-operation".into());
        assert_eq!(
            store.settle_unpublished_profile_launch_absence(&profile, &stale, None),
            Ok(())
        );
        assert!(store.unpublished_launch_records().unwrap().is_empty());
        let stale_profile = agent_browser_service_model::BrowserProfileCatalogEntry {
            name: "stale catalog name".into(),
            ..profile.clone()
        };
        assert_eq!(
            store.settle_unpublished_profile_launch_absence(&stale_profile, &expected, None),
            Err(LaunchCustodyStoreError::Conflict)
        );
        assert!(store.unpublished_launch_records().unwrap().is_empty());
        store
            .settle_unpublished_profile_launch_absence(&profile, &expected, None)
            .unwrap();
        assert!(store.unpublished_launch_records().unwrap().is_empty());
        let history = ledger(store.remote_view_mutation_connection()).unwrap();
        assert_eq!(history.records[&retained.intent_id].intent, retained);
        assert!(history.reconciled_absent.contains(&retained.intent_id));
        store
            .settle_unpublished_profile_launch_absence(&profile, &expected, None)
            .unwrap();
        let fresh = intent();
        assert_eq!(
            store.admit_launch_intent(&fresh, &expected).unwrap(),
            LaunchCustodyAdmission::New
        );
        let legacy = store.unpublished_launch_records().unwrap().pop().unwrap();
        assert_eq!(
            store.reconcile_absent_initial_launch(&legacy, &expected, &profile),
            Ok(true)
        );
        assert!(store.unpublished_launch_records().unwrap().is_empty());
    }

    #[test]
    fn original_initial_open_replays_pending_or_recorded_outcome_after_restart() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let InitialOpenAdmission::New(owner_request_id) = store
            .admit_initial_open_request("actor-and-profile", "open-1", "intent", None)
            .unwrap()
        else {
            panic!("first Open must be admitted");
        };
        drop(store);
        let mut store = fixture.open(false);
        assert_eq!(
            store.admit_initial_open_request("actor-and-profile", "open-1", "intent", None),
            Ok(InitialOpenAdmission::Existing {
                owner_request_id: owner_request_id.clone(),
                outcome: None,
            })
        );
        assert!(store
            .admit_initial_open_request("actor-and-profile", "open-1", "another-intent", None)
            .is_err());
        let outcome = InitialOpenOutcome::Opened {
            browser_id: "browser-original".into(),
            profile_id: "profile-original".into(),
            task_id: "task-original".into(),
        };
        store
            .record_initial_open_outcome("actor-and-profile", "open-1", "intent", outcome.clone())
            .unwrap();
        assert_eq!(
            store.admit_initial_open_request("actor-and-profile", "open-1", "intent", None),
            Ok(InitialOpenAdmission::Existing {
                owner_request_id,
                outcome: Some(outcome),
            })
        );
        assert!(matches!(
            store.admit_initial_open_request("other-scope", "open-1", "intent", None),
            Ok(InitialOpenAdmission::New(_)),
        ));
    }

    fn release_evidence(
        intent: &BrowserLaunchIntent,
    ) -> (
        RemoteViewApplicationReleaseTarget,
        RemoteViewApplicationCleanupSnapshot,
    ) {
        use agent_browser_service_model::RemoteViewApplicationObligationInventory as Inventory;
        (
            RemoteViewApplicationReleaseTarget {
                assignment: intent.assignment.clone(),
                route_ids: vec![],
                viewer_session_ids: vec![],
            },
            RemoteViewApplicationCleanupSnapshot {
                schema_version: 1,
                assignment_id: intent.assignment.assignment_id.clone(),
                desktop_id: intent.assignment.desktop_id.clone(),
                lifecycle_generation: intent.assignment.generation,
                pending_recovery: Inventory::Complete(vec![]),
                foreground_leases: Inventory::Complete(vec![]),
                cleanup_tasks: Inventory::Complete(vec![]),
            },
        )
    }
    #[test]
    fn profile_properties_refuse_unpublished_launch_and_allow_unrelated_profiles() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let expected = store.load_session_state().unwrap();
        let launch = intent();
        store.admit_launch_intent(&launch, &expected).unwrap();
        assert_eq!(
            reject_profile_metadata_mutation(store.remote_view_mutation_connection(), "profile-a"),
            Err(LaunchCustodyStoreError::Conflict)
        );
        assert!(reject_profile_metadata_mutation(
            store.remote_view_mutation_connection(),
            "unrelated-profile"
        )
        .is_ok());
    }

    #[test]
    fn ordinary_remote_startup_ignores_malformed_history() {
        struct NoProcessEffects;
        impl agent_browser_service_model::RemoteViewBrowserProcessEffects for NoProcessEffects {
            fn launch(
                &mut self,
                _: &agent_browser_service_model::BrowserProfileCatalogEntry,
                _: &BrowserLaunchIntent,
                _: agent_browser_service_model::RemoteViewPrivateLaunchEnvironment,
                _: &agent_browser_service_model::RemoteViewAssignmentObservation,
            ) -> Result<BrowserLaunch, agent_browser_service_model::RemoteViewBrowserProcessError>
            {
                panic!("startup must not launch a process");
            }
        }
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        store
            .remote_view_mutation_connection()
            .execute(
                "INSERT INTO state_documents(kind, schema_version, json) VALUES (?1, ?2, ?3)",
                rusqlite::params![
                    DOCUMENT,
                    SCHEMA,
                    r#"{"records":{"broken":{"old":"history"}}}"#
                ],
            )
            .unwrap();
        super::super::browser_session_remote_view::reconcile_pending_recoveries(
            &mut NoProcessEffects,
            &mut store,
        )
        .expect("historical diagnostics must not block native host startup");
        assert!(ledger(store.remote_view_mutation_connection()).is_err());
    }

    #[test]
    fn ordinary_rebinding_ignores_completed_release_history() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let initial = store.load_session_state().unwrap();
        let intent = intent();
        let (target, snapshot) = release_evidence(&intent);
        let release_id = uuid::Uuid::new_v4().to_string();
        store
            .admit_assignment_release(&target, &snapshot, &release_id)
            .unwrap();
        let mut released = target.assignment.clone();
        released.state = agent_browser_service_model::RemoteViewAssignmentState::Released;
        let outcome = RemoteViewJoinedReleaseOutcome {
            assignment: released,
            retirement: agent_browser_service_model::RemoteViewDesktopViewingRetirement {
                schema_version: 1,
                desktop_id: target.assignment.desktop_id.clone(),
                generation: target.assignment.generation,
                routes: vec![],
                sessions: vec![],
            },
        };
        store
            .complete_assignment_release(&target, &release_id, &outcome)
            .unwrap();
        let mut observed = initial.clone();
        observed.browsers.insert(
            "observed".into(),
            ManagedBrowserInstance {
                id: "observed".into(),
                profile_id: "current-profile".into(),
                pid: 91,
                cdp_endpoint: "http://127.0.0.1:9222".into(),
                desktop: Some(RemoteViewFixedDesktop {
                    desktop_id: target.assignment.desktop_id,
                    generation: target.assignment.generation,
                    friendly_route_label: "current observation".into(),
                }),
                active_session_ids: vec![],
            },
        );
        store
            .compare_and_save_session_state(&initial, &observed)
            .expect("completed release history must not require old launch publication proof");
    }

    #[test]
    fn ordinary_publication_ignores_malformed_history() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let initial = store.load_session_state().unwrap();
        store
            .remote_view_mutation_connection()
            .execute(
                "INSERT INTO state_documents(kind, schema_version, json) VALUES (?1, ?2, ?3)",
                rusqlite::params![
                    DOCUMENT,
                    SCHEMA,
                    r#"{"records":{"broken":{"old":"history"}}}"#
                ],
            )
            .unwrap();
        let mut changed = initial.clone();
        changed.next_session_sequence += 1;
        store
            .compare_and_save_session_state(&initial, &changed)
            .expect("historical custody must not veto an ordinary task update");
        assert_eq!(store.load_session_state().unwrap(), changed);
        let mut observed = changed.clone();
        observed.browsers.insert(
            "current".into(),
            ManagedBrowserInstance {
                id: "current".into(),
                profile_id: "profile-current".into(),
                pid: 91,
                cdp_endpoint: "http://127.0.0.1:9222".into(),
                desktop: Some(RemoteViewFixedDesktop {
                    desktop_id: uuid::Uuid::new_v4().to_string(),
                    generation: 1,
                    friendly_route_label: "current".into(),
                }),
                active_session_ids: vec![],
            },
        );
        store
            .compare_and_save_session_state(&changed, &observed)
            .expect("current observations must not need historical launch proof");
        assert_eq!(store.load_session_state().unwrap(), observed);
        assert!(ledger(store.remote_view_mutation_connection()).is_err());
    }

    #[test]
    fn ordinary_publication_preserves_peer_with_release_fence() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let intent = intent();
        let mut initial = store.load_session_state().unwrap();
        initial.browsers.insert(
            "peer".into(),
            ManagedBrowserInstance {
                id: "peer".into(),
                profile_id: "peer-profile".into(),
                pid: 42,
                cdp_endpoint: "http://127.0.0.1:9222".into(),
                desktop: Some(RemoteViewFixedDesktop {
                    desktop_id: intent.assignment.desktop_id.clone(),
                    generation: intent.assignment.generation,
                    friendly_route_label: "peer".into(),
                }),
                active_session_ids: vec![],
            },
        );
        store.save_session_state(&initial).unwrap();
        let (target, _) = release_evidence(&intent);
        let history = Ledger {
            release_fences: BTreeMap::from([(uuid::Uuid::new_v4().to_string(), target)]),
            ..Ledger::default()
        };
        save_document(
            store.remote_view_mutation_connection(),
            DOCUMENT,
            SCHEMA,
            &history,
        )
        .unwrap();
        let mut changed = initial.clone();
        changed.next_session_sequence += 1;
        store
            .compare_and_save_session_state(&initial, &changed)
            .expect("a peer desktop fence must not veto this task update");
        assert_eq!(store.load_session_state().unwrap(), changed);
    }

    #[test]
    fn sqlite_release_completion_retains_exact_history_and_allows_fresh_same_generation_assignment()
    {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let old = intent();
        let (target, snapshot) = release_evidence(&old);
        let release_id = uuid::Uuid::new_v4().to_string();
        let initial = store.load_session_state().unwrap();
        store
            .admit_assignment_release(&target, &snapshot, &release_id)
            .unwrap();
        let mut released = target.assignment.clone();
        released.state = agent_browser_service_model::RemoteViewAssignmentState::Released;
        let outcome = RemoteViewJoinedReleaseOutcome {
            assignment: released,
            retirement: agent_browser_service_model::RemoteViewDesktopViewingRetirement {
                schema_version: 1,
                desktop_id: target.assignment.desktop_id.clone(),
                generation: target.assignment.generation,
                routes: vec![],
                sessions: vec![],
            },
        };
        let mut invalid = outcome.clone();
        invalid.retirement.generation += 1;
        assert_eq!(
            store
                .complete_assignment_release(&target, &release_id, &invalid)
                .unwrap_err(),
            LaunchCustodyStoreError::Conflict
        );
        assert_eq!(
            store.admit_launch_intent(&old, &initial).unwrap_err(),
            LaunchCustodyStoreError::ReleaseFenced
        );
        store
            .complete_assignment_release(&target, &release_id, &outcome)
            .unwrap();
        store
            .complete_assignment_release(&target, &release_id, &outcome)
            .unwrap();
        assert_eq!(
            store.admit_launch_intent(&old, &initial).unwrap_err(),
            LaunchCustodyStoreError::ReleaseFenced
        );
        let mut fresh = old.clone();
        fresh.intent_id = uuid::Uuid::new_v4().to_string();
        fresh.assignment.assignment_id = "fresh-assignment".into();
        assert_eq!(
            store.admit_launch_intent(&fresh, &initial).unwrap(),
            LaunchCustodyAdmission::New
        );
        let launch = BrowserLaunch {
            process_identity: None,
            browser_id: "fresh-browser".into(),
            pid: 42,
            cdp_endpoint: "http://127.0.0.1:9222".into(),
            desktop: Some(RemoteViewFixedDesktop {
                desktop_id: fresh.assignment.desktop_id.clone(),
                generation: fresh.assignment.generation,
                friendly_route_label: "synthetic".into(),
            }),
        };
        store.observe_launch_intent(&fresh, &launch).unwrap();
        let mut second = fresh.clone();
        second.assignment.assignment_id = "other-assignment".into();
        second.assignment.desktop_id = uuid::Uuid::new_v4().to_string();
        let (other_target, other_snapshot) = release_evidence(&second);
        store
            .admit_assignment_release(
                &other_target,
                &other_snapshot,
                &uuid::Uuid::new_v4().to_string(),
            )
            .unwrap();
        let mut proposed = initial.clone();
        proposed.browsers.insert(
            launch.browser_id.clone(),
            ManagedBrowserInstance {
                id: launch.browser_id,
                profile_id: fresh.profile_id.clone(),
                pid: launch.pid,
                cdp_endpoint: launch.cdp_endpoint,
                desktop: launch.desktop,
                active_session_ids: vec![],
            },
        );
        let mut rogue = proposed.browsers["fresh-browser"].clone();
        rogue.id = "rogue-browser".into();
        rogue.desktop.as_mut().unwrap().desktop_id = second.assignment.desktop_id;
        proposed.browsers.insert(rogue.id.clone(), rogue);
        assert_eq!(
            store
                .publish_launch_intent(&fresh, &initial, &proposed)
                .unwrap_err(),
            LaunchCustodyStoreError::ReleaseFenced
        );
        assert_eq!(store.load_session_state().unwrap(), initial);
        proposed.browsers.remove("rogue-browser");
        store
            .publish_launch_intent(&fresh, &initial, &proposed)
            .unwrap();
        store
            .compare_and_save_session_state(&proposed, &proposed)
            .unwrap();
        drop(store);
        let mut reopened = fixture.open(false);
        let browser = &proposed.browsers["fresh-browser"];
        assert_eq!(
            reopened.published_presentation_assignment(browser).unwrap(),
            fresh.assignment
        );
        assert_eq!(
            reopened.admit_launch_intent(&old, &proposed).unwrap_err(),
            LaunchCustodyStoreError::ReleaseFenced
        );
        assert_eq!(
            ledger(reopened.remote_view_mutation_connection())
                .unwrap()
                .release_outcomes[&release_id],
            outcome
        );
        let (target, _) = release_evidence(&fresh);
        let exact_release = uuid::Uuid::new_v4().to_string();
        reopened.remote_view_mutation_connection().execute(
            "UPDATE state_documents SET json=json_set(json, '$.release_fences.' || ?1, json(?2)) WHERE kind=?3",
            rusqlite::params![exact_release, serde_json::to_string(&target).unwrap(), DOCUMENT],
        ).unwrap();
        assert_eq!(
            reopened
                .published_presentation_assignment(browser)
                .unwrap_err(),
            LaunchCustodyStoreError::ReleaseFenced
        );
    }

    #[test]
    fn sqlite_release_custody_excludes_unknown_launch_and_survives_restart() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let intent = intent();
        let initial = store.load_session_state().unwrap();
        let (target, snapshot) = release_evidence(&intent);
        let release_id = uuid::Uuid::new_v4().to_string();
        store.admit_launch_intent(&intent, &initial).unwrap();
        assert_eq!(
            store
                .admit_assignment_release(&target, &snapshot, &release_id)
                .unwrap_err(),
            LaunchCustodyStoreError::LaunchPending
        );
        // A separate fixture proves the opposite admission order.
        let second = Fixture::new();
        let mut clear = second.open(true);
        let permit = clear
            .admit_assignment_release(&target, &snapshot, &release_id)
            .unwrap();
        assert!(permit.acknowledgement().application_references_clear);
        drop(clear);
        let mut reopened = second.open(false);
        assert_eq!(
            reopened.admit_launch_intent(&intent, &initial).unwrap_err(),
            LaunchCustodyStoreError::ReleaseFenced
        );
        assert!(reopened
            .admit_assignment_release(&target, &snapshot, &release_id)
            .is_ok());
        assert_eq!(
            reopened
                .admit_assignment_release(&target, &snapshot, &uuid::Uuid::new_v4().to_string())
                .unwrap_err(),
            LaunchCustodyStoreError::Conflict
        );
        let mut changed = target.clone();
        changed.assignment.generation += 1;
        assert_eq!(
            reopened
                .admit_assignment_release(&changed, &snapshot, &release_id)
                .unwrap_err(),
            LaunchCustodyStoreError::Conflict
        );
        let mut proposed = initial.clone();
        proposed.browsers.insert(
            "browser-a".into(),
            ManagedBrowserInstance {
                id: "browser-a".into(),
                profile_id: intent.profile_id,
                pid: 42,
                cdp_endpoint: "http://127.0.0.1:9222".into(),
                desktop: Some(RemoteViewFixedDesktop {
                    desktop_id: intent.assignment.desktop_id,
                    generation: intent.assignment.generation,
                    friendly_route_label: "synthetic".into(),
                }),
                active_session_ids: vec![],
            },
        );
        assert_eq!(
            reopened
                .compare_and_save_session_state(&initial, &proposed)
                .unwrap_err(),
            "browser_session_publication_release_fenced"
        );
        assert_eq!(reopened.load_session_state().unwrap(), initial);
    }

    #[test]
    fn sqlite_published_launch_keeps_original_kernel_identity_after_restart() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let intent = intent();
        let initial = store.load_session_state().unwrap();
        store.admit_launch_intent(&intent, &initial).unwrap();
        let original = agent_browser_service_model::RecordedProcessIdentity {
            pid: 42,
            start_token: "linux:boot:original".into(),
            executable_path: Some("/synthetic/chrome".into()),
            browser_family: None,
        };
        let launch = BrowserLaunch {
            process_identity: Some(original.clone()),
            browser_id: "retained-browser".into(),
            pid: 42,
            cdp_endpoint: "http://127.0.0.1:9222".into(),
            desktop: Some(RemoteViewFixedDesktop {
                desktop_id: intent.assignment.desktop_id.clone(),
                generation: intent.assignment.generation,
                friendly_route_label: "synthetic".into(),
            }),
        };
        let mut invalid = launch.clone();
        invalid
            .process_identity
            .as_mut()
            .unwrap()
            .start_token
            .clear();
        assert_eq!(
            store.observe_launch_intent(&intent, &invalid).unwrap_err(),
            LaunchCustodyStoreError::Conflict
        );
        let before_version: i64 = store
            .remote_view_mutation_connection()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            before_version, 1,
            "failed identity observation must not promote the reader version"
        );
        assert!(store.unpublished_launch_records().unwrap()[0]
            .observed_process_identity
            .is_none());
        store.observe_launch_intent(&intent, &launch).unwrap();
        let version: i64 = store
            .remote_view_mutation_connection()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 2);
        let browser = ManagedBrowserInstance {
            id: launch.browser_id.clone(),
            profile_id: intent.profile_id.clone(),
            pid: launch.pid,
            cdp_endpoint: launch.cdp_endpoint.clone(),
            desktop: launch.desktop.clone(),
            active_session_ids: vec![],
        };
        let mut state = initial.clone();
        state.browsers.insert(browser.id.clone(), browser.clone());
        store
            .publish_launch_intent(&intent, &initial, &state)
            .unwrap();
        drop(store);
        let mut restarted = fixture.open(false);
        assert_eq!(
            restarted
                .published_launch_process_identity(&browser)
                .unwrap(),
            Some(original.clone())
        );
        let mut reused = launch;
        reused.process_identity.as_mut().unwrap().start_token = "linux:boot:replacement".into();
        assert_eq!(
            restarted
                .observe_launch_intent(&intent, &reused)
                .unwrap_err(),
            LaunchCustodyStoreError::Conflict
        );
        assert_eq!(
            restarted
                .published_launch_process_identity(&browser)
                .unwrap(),
            Some(original)
        );
        assert_eq!(restarted.load_session_state().unwrap(), state);
        // Describing the live desktop must still work when an unrelated, retired
        // launch has unreadable historical metadata.
        restarted.remote_view_mutation_connection().execute(
            "UPDATE state_documents SET json=json_set(json,'$.records.unrelated',json('{}')) WHERE kind=?1",
            [DOCUMENT],
        ).unwrap();
        assert_eq!(
            restarted
                .published_presentation_assignment(&browser)
                .unwrap(),
            intent.assignment
        );
    }

    #[test]
    fn sqlite_absent_unobserved_recovery_retains_history_and_unblocks_exact_profile() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let old = intent();
        let initial = store.load_session_state().unwrap();
        store.admit_launch_intent(&old, &initial).unwrap();
        let launch = BrowserLaunch {
            process_identity: None,
            browser_id: "retained-browser".into(),
            pid: 42,
            cdp_endpoint: "http://127.0.0.1:9222".into(),
            desktop: Some(RemoteViewFixedDesktop {
                desktop_id: old.assignment.desktop_id.clone(),
                generation: old.assignment.generation,
                friendly_route_label: "synthetic".into(),
            }),
        };
        store.observe_launch_intent(&old, &launch).unwrap();
        let browser = ManagedBrowserInstance {
            id: launch.browser_id.clone(),
            profile_id: old.profile_id.clone(),
            pid: launch.pid,
            cdp_endpoint: launch.cdp_endpoint.clone(),
            desktop: launch.desktop.clone(),
            active_session_ids: vec![],
        };
        let mut retained = initial.clone();
        retained
            .browsers
            .insert(browser.id.clone(), browser.clone());
        store
            .publish_launch_intent(&old, &initial, &retained)
            .unwrap();
        let mut interrupted = old.clone();
        interrupted.intent_id = uuid::Uuid::new_v4().to_string();
        store
            .admit_recovery_launch_intent(&interrupted, &retained, &browser)
            .unwrap();
        let claim = store.unpublished_launch_records().unwrap().pop().unwrap();
        assert!(store
            .reconcile_absent_recovery(&claim, &initial, &browser)
            .is_err());
        let mut observed = claim.clone();
        observed.observe(&launch).unwrap();
        assert!(store
            .reconcile_absent_recovery(&observed, &retained, &browser)
            .is_err());
        store
            .reconcile_absent_recovery(&claim, &retained, &browser)
            .unwrap();
        store
            .reconcile_absent_recovery(&claim, &retained, &browser)
            .unwrap();
        drop(store);
        let mut store = fixture.open(false);
        assert!(store.unpublished_launch_records().unwrap().is_empty());
        let history = ledger(store.remote_view_mutation_connection()).unwrap();
        assert_eq!(history.records[&interrupted.intent_id], claim);
        assert!(history.reconciled_absent.contains(&interrupted.intent_id));
        assert_eq!(store.load_session_state().unwrap(), retained);
        let mut fresh = old;
        fresh.intent_id = uuid::Uuid::new_v4().to_string();
        assert!(matches!(
            store
                .admit_recovery_launch_intent(&fresh, &retained, &browser)
                .unwrap(),
            LaunchCustodyAdmission::New
        ));
    }

    #[test]
    fn exited_browser_restart_rebinds_assignment_on_same_desktop() {
        restart_peer_case("admit");
    }

    #[test]
    fn restart_peer_changes_do_not_veto_owner_release() {
        restart_peer_case("release");
    }

    #[test]
    fn restart_peer_changes_do_not_veto_absent_reconciliation() {
        restart_peer_case("reconcile");
    }

    #[test]
    fn owner_restart_with_hosted_consumers_uses_its_profile_operation() {
        restart_peer_case("hosted");
    }

    #[test]
    fn restart_publication_rejects_a_changed_profile_owner_atomically() {
        restart_peer_case("publish");
    }

    #[test]
    fn reused_browser_pid_does_not_veto_its_exited_identity() {
        restart_peer_case("reused");
    }

    #[test]
    fn live_original_browser_still_prevents_replacement() {
        restart_peer_case("live");
    }

    fn restart_peer_case(action: &str) {
        for peer_change in [false, true] {
            let fixture = Fixture::new();
            let mut store = fixture.open(true);
            let old = intent();
            let initial = store.load_session_state().unwrap();
            store.admit_launch_intent(&old, &initial).unwrap();
            let mut launch = BrowserLaunch {
                process_identity: None,
                browser_id: "alice-browser".into(),
                pid: u32::MAX,
                cdp_endpoint: "http://127.0.0.1:9222".into(),
                desktop: Some(RemoteViewFixedDesktop {
                    desktop_id: old.assignment.desktop_id.clone(),
                    generation: old.assignment.generation,
                    friendly_route_label: "synthetic".into(),
                }),
            };
            if matches!(action, "reused" | "live") {
                let mut identity = crate::process_identity::capture_process_identity(
                    std::process::id(),
                    None,
                    None,
                )
                .unwrap();
                if action == "reused" {
                    identity.start_token.push_str("-old-epoch");
                }
                launch.pid = identity.pid;
                launch.process_identity = Some(identity);
            }
            store.observe_launch_intent(&old, &launch).unwrap();
            let mut browser = ManagedBrowserInstance {
                id: launch.browser_id.clone(),
                profile_id: old.profile_id.clone(),
                pid: launch.pid,
                cdp_endpoint: launch.cdp_endpoint.clone(),
                desktop: launch.desktop.clone(),
                active_session_ids: vec![],
            };
            let mut retained = initial.clone();
            if action == "hosted" {
                browser.active_session_ids.push("hosted-task".into());
                retained.sessions.insert(
                    "hosted-task".into(),
                    serde_json::from_value(serde_json::json!({
                        "id":"hosted-task", "name":"Bob", "profileId":browser.profile_id,
                        "browserId":browser.id, "createdAtMs":1,"lastActivityAtMs":1,
                        "expiresAtMs":u64::MAX,"currentTabId":null
                    }))
                    .unwrap(),
                );
                let desktop = browser.desktop.clone().unwrap();
                retained.host_bindings.insert(
                    "hosted-task".into(),
                    agent_browser_service_model::BrowserHostTaskBinding {
                        request: agent_browser_service_model::BrowserHostBinding {
                            version: 1,
                            host_id: "app".into(),
                            participant_id: "Bob".into(),
                            session_id: "hosted-task".into(),
                            placement: agent_browser_service_model::BrowserPlacement::Required {
                                desktop: agent_browser_service_model::BrowserDesktopBinding {
                                    desktop_id: desktop.desktop_id.clone(),
                                    generation: desktop.generation,
                                },
                            },
                        },
                        desktop,
                    },
                );
                retained
                    .profile_operation_ids
                    .insert(browser.profile_id.clone(), "owner-mode-operation".into());
            }
            retained
                .browsers
                .insert(browser.id.clone(), browser.clone());
            store
                .publish_launch_intent(&old, &initial, &retained)
                .unwrap();
            let mut replacement = old.clone();
            replacement.intent_id = uuid::Uuid::new_v4().to_string();
            replacement.assignment.assignment_id = "replacement-assignment".into();
            replacement.assignment.generation += 1;
            let claim = if matches!(action, "reconcile" | "publish") {
                store
                    .admit_recovery_launch_intent(&replacement, &retained, &browser)
                    .unwrap();
                Some(store.unpublished_launch_records().unwrap().pop().unwrap())
            } else {
                None
            };
            let mut after = retained.clone();
            if action == "publish" {
                let mut launched = launch.clone();
                launched.pid = u32::MAX - 1;
                launched.desktop.as_mut().unwrap().generation = replacement.assignment.generation;
                store
                    .observe_launch_intent(&replacement, &launched)
                    .unwrap();
                let current = after.browsers.get_mut(&browser.id).unwrap();
                current.pid = launched.pid;
                current.desktop = launched.desktop;
            }
            if peer_change {
                let mut current = retained.clone();
                current.next_session_sequence += 1;
                store.save_session_state(&current).unwrap();
            }
            let observed = store.load_session_state().unwrap();
            let mut other_owner = observed.clone();
            other_owner
                .profile_operation_ids
                .insert(browser.profile_id.clone(), "different-operation".into());
            store.save_session_state(&other_owner).unwrap();
            let mut released = old.assignment.clone();
            released.state = agent_browser_service_model::RemoteViewAssignmentState::Released;
            let changed_owner = match action {
                "publish" => store.publish_launch_intent(&replacement, &retained, &after),
                "admit" | "hosted" | "reused" | "live" => store
                    .admit_recovery_launch_intent(&replacement, &retained, &browser)
                    .map(|_| ()),
                "release" => store.retain_owner_released_assignment(&browser, &retained, &released),
                "reconcile" => {
                    store.reconcile_absent_recovery(claim.as_ref().unwrap(), &retained, &browser)
                }
                _ => unreachable!(),
            };
            assert_eq!(
                changed_owner,
                Err(LaunchCustodyStoreError::Conflict),
                "a changed operation on this profile remains a real conflict"
            );
            store.save_session_state(&observed).unwrap();
            match action {
                "live" => assert_eq!(
                    store.admit_recovery_launch_intent(&replacement, &retained, &browser),
                    Err(LaunchCustodyStoreError::Conflict)
                ),
                "publish" => store
                    .publish_launch_intent(&replacement, &retained, &after)
                    .unwrap(),
                "admit" | "hosted" | "reused" => assert_eq!(
                    store.admit_recovery_launch_intent(&replacement, &retained, &browser),
                    Ok(LaunchCustodyAdmission::New),
                    "an exited browser's old desktop assignment must not veto its replacement"
                ),
                "release" => {
                    let mut released = old.assignment.clone();
                    released.state =
                        agent_browser_service_model::RemoteViewAssignmentState::Released;
                    store
                        .retain_owner_released_assignment(&browser, &retained, &released)
                        .unwrap();
                }
                "reconcile" => store
                    .reconcile_absent_recovery(claim.as_ref().unwrap(), &retained, &browser)
                    .unwrap(),
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn sqlite_recovery_launch_preserves_prior_custody_and_fences_competing_replay() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let old = intent();
        let initial = store.load_session_state().unwrap();
        store.admit_launch_intent(&old, &initial).unwrap();
        let launch = BrowserLaunch {
            process_identity: None,
            browser_id: "retained-browser".into(),
            pid: 42,
            cdp_endpoint: "http://127.0.0.1:9222".into(),
            desktop: Some(RemoteViewFixedDesktop {
                desktop_id: old.assignment.desktop_id.clone(),
                generation: old.assignment.generation,
                friendly_route_label: "synthetic".into(),
            }),
        };
        store.observe_launch_intent(&old, &launch).unwrap();
        let browser = ManagedBrowserInstance {
            id: launch.browser_id.clone(),
            profile_id: old.profile_id.clone(),
            pid: launch.pid,
            cdp_endpoint: launch.cdp_endpoint.clone(),
            desktop: launch.desktop.clone(),
            active_session_ids: vec![],
        };
        let mut retained = initial.clone();
        retained
            .browsers
            .insert(browser.id.clone(), browser.clone());
        store
            .publish_launch_intent(&old, &initial, &retained)
            .unwrap();
        let old_record = ledger(store.remote_view_mutation_connection())
            .unwrap()
            .records[&old.intent_id]
            .clone();
        let mut replacement = old.clone();
        replacement.intent_id = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            store
                .admit_launch_intent(&replacement, &retained)
                .unwrap_err(),
            LaunchCustodyStoreError::ProfileOccupied
        );
        // A new desktop is ordinary replacement demand, not an assignment release.
        replacement.assignment.desktop_id = "33333333-3333-4333-8333-333333333333".into();
        let mut stale = browser.clone();
        stale.pid += 1;
        assert_eq!(
            store
                .admit_recovery_launch_intent(&replacement, &retained, &stale)
                .unwrap_err(),
            LaunchCustodyStoreError::Conflict
        );
        assert_eq!(
            store
                .admit_recovery_launch_intent(&replacement, &retained, &browser)
                .unwrap(),
            LaunchCustodyAdmission::New
        );
        let mut competing = replacement.clone();
        competing.intent_id = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            store
                .admit_recovery_launch_intent(&competing, &retained, &browser)
                .unwrap_err(),
            LaunchCustodyStoreError::ProfileOccupied
        );
        // Pending history must not veto ordinary state or heartbeat updates.
        store
            .compare_and_save_session_state(&retained, &retained)
            .unwrap();
        drop(store);
        let mut store = fixture.open(false);
        assert_eq!(store.unpublished_launch_records().unwrap().len(), 1);
        assert!(matches!(
            store
                .admit_recovery_launch_intent(&replacement, &retained, &browser)
                .unwrap(),
            LaunchCustodyAdmission::Existing(_)
        ));
        let mut new_launch = launch.clone();
        new_launch.pid = 43;
        new_launch.desktop.as_mut().unwrap().desktop_id = replacement.assignment.desktop_id.clone();
        new_launch.cdp_endpoint = "http://127.0.0.1:9322".into();
        store
            .observe_launch_intent(&replacement, &new_launch)
            .unwrap();
        let mut recovered = retained.clone();
        let current = recovered.browsers.get_mut(&browser.id).unwrap();
        current.pid = new_launch.pid;
        current.cdp_endpoint = new_launch.cdp_endpoint;
        current.desktop = new_launch.desktop;
        store
            .publish_launch_intent(&replacement, &retained, &recovered)
            .unwrap();
        assert_eq!(
            ledger(store.remote_view_mutation_connection())
                .unwrap()
                .records[&old.intent_id],
            old_record
        );
        assert_eq!(
            store
                .published_launch_assignment(&recovered.browsers[&browser.id])
                .unwrap(),
            replacement.assignment
        );
        assert!(store.unpublished_launch_records().unwrap().is_empty());
    }

    #[test]
    fn sqlite_launch_custody_retains_unknown_claim_across_connections_and_restart() {
        let fixture = Fixture::new();
        let mut first = fixture.open(true);
        let mut peer = fixture.open(false);
        let intent = intent();
        let state = first.load_session_state().unwrap();
        assert_eq!(
            first.admit_launch_intent(&intent, &state).unwrap(),
            LaunchCustodyAdmission::New
        );
        assert!(matches!(
            peer.admit_launch_intent(&intent, &state).unwrap(),
            LaunchCustodyAdmission::Existing(_)
        ));
        let mut different = intent.clone();
        different.intent_id = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            peer.admit_launch_intent(&different, &state).unwrap_err(),
            LaunchCustodyStoreError::ProfileOccupied
        );
        let mut peer_profile = intent.clone();
        peer_profile.intent_id = uuid::Uuid::new_v4().to_string();
        peer_profile.profile_id = "profile-b".into();
        peer_profile.assignment.generation += 1;
        assert_eq!(
            peer.admit_launch_intent(&peer_profile, &state).unwrap_err(),
            LaunchCustodyStoreError::Conflict
        );
        peer_profile.assignment.generation -= 1;
        assert_eq!(
            peer.admit_launch_intent(&peer_profile, &state).unwrap(),
            LaunchCustodyAdmission::New
        );
        different = intent.clone();
        different.assignment.generation += 1;
        assert_eq!(
            peer.admit_launch_intent(&different, &state).unwrap_err(),
            LaunchCustodyStoreError::Conflict
        );
        drop(first);
        drop(peer);
        let mut reopened = fixture.open(false);
        let LaunchCustodyAdmission::Existing(record) =
            reopened.admit_launch_intent(&intent, &state).unwrap()
        else {
            panic!("restart lost claim");
        };
        assert_eq!(record.observed_pid, None);
        assert!(!record.published);
        save_document(
            reopened.remote_view_mutation_connection(),
            DOCUMENT,
            SCHEMA,
            &serde_json::Value::Null,
        )
        .unwrap();
        assert_eq!(
            reopened.admit_launch_intent(&intent, &state).unwrap_err(),
            LaunchCustodyStoreError::InvalidRecord
        );
    }
    #[test]
    fn sqlite_launch_custody_publishes_session_and_observation_atomically() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let intent = intent();
        let initial = store.load_session_state().unwrap();
        store.admit_launch_intent(&intent, &initial).unwrap();
        let launch = BrowserLaunch {
            process_identity: None,
            browser_id: "browser-a".into(),
            pid: 42,
            cdp_endpoint: "http://127.0.0.1:9222".into(),
            desktop: Some(RemoteViewFixedDesktop {
                desktop_id: intent.assignment.desktop_id.clone(),
                generation: intent.assignment.generation,
                friendly_route_label: "synthetic".into(),
            }),
        };
        store.observe_launch_intent(&intent, &launch).unwrap();
        let mut changed = launch.clone();
        changed.pid += 1;
        assert_eq!(
            store.observe_launch_intent(&intent, &changed).unwrap_err(),
            LaunchCustodyStoreError::Conflict
        );
        let mut published = initial.clone();
        published.browsers.insert(
            launch.browser_id.clone(),
            ManagedBrowserInstance {
                id: launch.browser_id,
                profile_id: intent.profile_id.clone(),
                pid: launch.pid,
                cdp_endpoint: launch.cdp_endpoint,
                desktop: launch.desktop,
                active_session_ids: vec![],
            },
        );
        let mut newer = initial.clone();
        newer.next_session_sequence = 7;
        store
            .compare_and_save_session_state(&initial, &newer)
            .unwrap();
        store
            .publish_launch_intent(&intent, &initial, &published)
            .unwrap();
        published.next_session_sequence = newer.next_session_sequence;
        assert_eq!(store.load_session_state().unwrap(), published);
        let LaunchCustodyAdmission::Existing(record) =
            store.admit_launch_intent(&intent, &published).unwrap()
        else {
            panic!("claim missing");
        };
        assert!(record.published);
        published.next_session_sequence = newer.next_session_sequence;
        store
            .publish_launch_intent(&intent, &newer, &published)
            .unwrap();
        drop(store);
        let mut reopened = fixture.open(false);
        assert_eq!(reopened.load_session_state().unwrap(), published);
        // A second publisher replays the same observed outcome after the first
        // transaction committed, retaining the exact result without a new effect.
        reopened
            .publish_launch_intent(&intent, &newer, &published)
            .unwrap();
        let LaunchCustodyAdmission::Existing(record) =
            reopened.admit_launch_intent(&intent, &published).unwrap()
        else {
            panic!("claim missing");
        };
        assert!(record.published);
        assert_eq!(record.observed_pid, Some(42));
    }
    #[test]
    fn hosted_reconnect_sqlite_exact_recovery_target_preserves_original_custody_and_peer_fences() {
        use agent_browser_service_model::*;
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let old = intent();
        let initial = store.load_session_state().unwrap();
        store.admit_launch_intent(&old, &initial).unwrap();
        let identity = RecordedProcessIdentity {
            pid: u32::MAX,
            start_token: "linux:synthetic:original".into(),
            executable_path: Some("/synthetic/chrome".into()),
            browser_family: None,
        };
        let desktop = RemoteViewFixedDesktop {
            desktop_id: old.assignment.desktop_id.clone(),
            generation: old.assignment.generation,
            friendly_route_label: "original".into(),
        };
        let launch = BrowserLaunch {
            process_identity: Some(identity.clone()),
            browser_id: "hosted-original".into(),
            pid: u32::MAX,
            cdp_endpoint: "ws://127.0.0.1:9222/devtools/browser/original".into(),
            desktop: Some(desktop.clone()),
        };
        store.observe_launch_intent(&old, &launch).unwrap();
        let browser = ManagedBrowserInstance {
            id: launch.browser_id.clone(),
            profile_id: old.profile_id.clone(),
            pid: launch.pid,
            cdp_endpoint: launch.cdp_endpoint.clone(),
            desktop: Some(desktop.clone()),
            active_session_ids: vec!["task".into()],
        };
        let mut retained = initial.clone();
        retained
            .browsers
            .insert(browser.id.clone(), browser.clone());
        retained.sessions.insert(
            "task".into(),
            ManagedBrowserSession {
                id: "task".into(),
                name: "hosted".into(),
                profile_id: old.profile_id.clone(),
                browser_id: browser.id.clone(),
                created_at_ms: 0,
                last_activity_at_ms: 0,
                expires_at_ms: u64::MAX,
                current_tab_id: None,
            },
        );
        retained.host_bindings.insert(
            "task".into(),
            BrowserHostTaskBinding {
                request: BrowserHostBinding {
                    version: 1,
                    host_id: "app".into(),
                    participant_id: "participant".into(),
                    session_id: "session".into(),
                    placement: BrowserPlacement::Required {
                        desktop: BrowserDesktopBinding {
                            desktop_id: desktop.desktop_id.clone(),
                            generation: desktop.generation,
                        },
                    },
                },
                desktop: desktop.clone(),
            },
        );
        store
            .publish_launch_intent(&old, &initial, &retained)
            .unwrap();
        let mut proposed = old.clone();
        proposed.intent_id = uuid::Uuid::new_v4().to_string();
        proposed.assignment.generation += 1;
        assert_eq!(
            store
                .admit_recovery_launch_intent(&proposed, &retained, &browser)
                .unwrap_err(),
            LaunchCustodyStoreError::Conflict
        );
        let mut target = retained.clone();
        let continuity = target.hosted_continuity.entry("task".into()).or_default();
        continuity.recovery_desktop = Some(RemoteViewFixedDesktop {
            generation: proposed.assignment.generation,
            ..desktop.clone()
        });
        continuity.state = BrowserHostedConnectionState::BrowserLost;
        store
            .compare_and_save_session_state(&retained, &target)
            .unwrap();
        assert_eq!(
            store
                .admit_recovery_launch_intent(&proposed, &target, &browser)
                .unwrap_err(),
            LaunchCustodyStoreError::Conflict
        );
        let mut pending = target.clone();
        let continuity = pending.hosted_continuity.get_mut("task").unwrap();
        continuity.state = BrowserHostedConnectionState::Pending;
        continuity.record("reopen", "fingerprint", "reopen", true);
        store
            .compare_and_save_session_state(&target, &pending)
            .unwrap();
        assert!(explicit_hosted_recovery_target(
            &pending,
            &browser,
            &proposed.assignment
        ));
        let mut foreign = browser.clone();
        foreign.pid = std::process::id();
        assert!(!explicit_hosted_recovery_target(
            &pending,
            &foreign,
            &proposed.assignment
        ));
        let mut peer_state = pending.clone();
        let mut peer = browser.clone();
        peer.id = "unrelated-peer".into();
        peer.profile_id = "other-profile".into();
        peer.pid = u32::MAX - 1;
        peer_state.browsers.insert(peer.id.clone(), peer);
        store
            .compare_and_save_session_state(&pending, &peer_state)
            .unwrap();
        assert_eq!(
            store
                .admit_recovery_launch_intent(&proposed, &peer_state, &browser)
                .unwrap_err(),
            LaunchCustodyStoreError::Conflict
        );
        store
            .compare_and_save_session_state(&peer_state, &pending)
            .unwrap();
        assert!(matches!(
            store
                .admit_recovery_launch_intent(&proposed, &pending, &browser)
                .unwrap(),
            LaunchCustodyAdmission::New
        ));
        assert_eq!(
            store.load_session_state().unwrap().browsers[&browser.id],
            browser
        );
        assert_eq!(
            store.published_launch_process_identity(&browser).unwrap(),
            Some(identity)
        );
        let records = store.unpublished_launch_records().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].intent.assignment, proposed.assignment);
    }
}

/// A new Native generation is recovery intent, never a rewrite of the original
/// browser/launch proof. Only a current hosted task's published pending reopen
/// may select it, and the exact original PID must be absent at admission.
fn explicit_hosted_recovery_target(
    state: &BrowserSessionState,
    browser: &agent_browser_service_model::ManagedBrowserInstance,
    assignment: &agent_browser_service_model::RemoteViewAssignmentRecord,
) -> bool {
    if !matches!(
        crate::process_identity::observe_process(browser.pid),
        crate::process_identity::ProcessObservation::Missing
    ) {
        return false;
    }
    state
        .sessions
        .values()
        .filter(|task| task.browser_id == browser.id)
        .any(|task| {
            let Some(binding) = state.host_bindings.get(&task.id) else {
                return false;
            };
            if binding.request.validate().is_err() {
                return false;
            }
            let Some(continuity) = state.hosted_continuity.get(&task.id) else {
                return false;
            };
            if continuity.state
                != agent_browser_service_model::BrowserHostedConnectionState::Pending
            {
                return false;
            }
            let Some(desktop) = continuity.recovery_desktop.as_ref() else {
                return false;
            };
            if desktop.desktop_id != assignment.desktop_id
                || desktop.generation != assignment.generation
            {
                return false;
            }
            continuity
                .last_request_id
                .as_ref()
                .and_then(|id| continuity.requests.get(id))
                .is_some_and(|request| {
                    request.pending
                        && request.operation == "reopen"
                        && request.revision == continuity.revision
                        && !request.fingerprint.is_empty()
                })
        })
}

impl BrowserSessionSqliteStore {
    fn admit_launch_with_recovery(
        &mut self,
        intent: &BrowserLaunchIntent,
        expected: &BrowserSessionState,
        recovery: Option<&agent_browser_service_model::ManagedBrowserInstance>,
    ) -> Result<LaunchCustodyAdmission, LaunchCustodyStoreError> {
        use LaunchCustodyStoreError as Error;
        let pending = BrowserLaunchCustodyRecord::pending(intent.clone())
            .map_err(|_| Error::InvalidRecord)?;
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let state = current(&transaction)?;
        if !profile_inputs_match(expected, &state, &intent.profile_id)
            || recovery.is_some_and(|browser| expected.browsers.get(&browser.id) != Some(browser))
        {
            return Err(Error::Conflict);
        }
        super::browser_idle_retirement_store::reject_retirement_admission(
            &transaction,
            &intent.profile_id,
            &intent.assignment,
        )
        .map_err(|_| Error::Conflict)?;
        let mut records = ledger(&transaction)?;
        if assignment_fenced(&records, &intent.assignment) {
            return Err(Error::ReleaseFenced);
        }

        let mut owner_terminal_replacement = false;
        let mut ordinary_replacement = false;
        if let Some(browser) = recovery {
            let prior = records
                .records
                .values()
                .filter(|record| {
                    record.published
                        && record.observed_browser_id.as_ref() == Some(&browser.id)
                        && record.observed_pid == Some(browser.pid)
                })
                .collect::<Vec<_>>();
            let explicit_target =
                explicit_hosted_recovery_target(&state, browser, &intent.assignment);
            // The old process has exited. Its desktop assignment is history,
            // including when Native gives the same desktop a new generation.
            // Recheck absence inside the writer transaction before rebinding.
            ordinary_replacement = !state.app_browser_attachments.contains_key(&browser.id)
                && (state
                    .profile_operation_ids
                    .contains_key(&browser.profile_id)
                    || !state.sessions.values().any(|task| {
                        task.browser_id == browser.id && state.host_bindings.contains_key(&task.id)
                    }))
                && published_process_has_exited(browser, &prior);
            let prior_conflict = if let [prior] = prior.as_slice() {
                owner_terminal_replacement = owner_release_observed(&transaction, prior)?;
                (prior.intent.assignment != intent.assignment
                    && !owner_terminal_replacement
                    && !explicit_target
                    && !ordinary_replacement
                    && (!state.idle_closed_browsers.contains_key(&browser.id)
                        || !assignment_release_completed(&transaction, &prior.intent.assignment)?))
                    || (*prior).clone().confirm_publication(&state).is_err()
            } else {
                !prior.is_empty()
                    || (browser.desktop.is_some()
                        && !state.shared_browser_ids.contains(&browser.id))
            };
            if state.browsers.get(&browser.id) != Some(browser)
                || browser.profile_id != intent.profile_id
                || prior_conflict
            {
                return Err(Error::Conflict);
            }
        }
        if let Some(record) = records.records.get(&intent.intent_id) {
            if record.intent != *intent {
                return Err(Error::Conflict);
            }
            return Ok(LaunchCustodyAdmission::Existing(Box::new(record.clone())));
        }
        if records.records.values().any(|record| {
            !record.published
                && !records.reconciled_absent.contains(&record.intent.intent_id)
                && (record.intent.assignment.assignment_id == intent.assignment.assignment_id
                    || record.intent.assignment.desktop_id == intent.assignment.desktop_id)
                && record.intent.assignment != intent.assignment
        }) || state.browsers.values().any(|browser| {
            if state.idle_closed_browsers.contains_key(&browser.id)
                || (recovery == Some(browser)
                    && (owner_terminal_replacement
                        || ordinary_replacement
                        || explicit_hosted_recovery_target(&state, browser, &intent.assignment)))
            {
                return false;
            }
            browser.desktop.as_ref().is_some_and(|desktop| {
                desktop.desktop_id == intent.assignment.desktop_id
                    && desktop.generation != intent.assignment.generation
            })
        }) {
            return Err(Error::Conflict);
        }
        if state
            .browsers
            .values()
            .any(|browser| browser.profile_id == intent.profile_id && recovery != Some(browser))
            || records.records.values().any(|record| {
                !record.published
                    && !records.reconciled_absent.contains(&record.intent.intent_id)
                    && record.intent.profile_id == intent.profile_id
            })
        {
            return Err(Error::ProfileOccupied);
        }
        records.records.insert(intent.intent_id.clone(), pending);
        save_document(&transaction, DOCUMENT, SCHEMA, &records).map_err(|_| Error::Unavailable)?;
        transaction.commit().map_err(|_| Error::Unavailable)?;
        Ok(LaunchCustodyAdmission::New)
    }
}

/// Qualify only one completed physical recovery of the exact retained scope.
/// Retirement admission excludes pending launches; launch admission excludes
/// nonterminal retirement. With exactly two immutable publications, these fences
/// establish old-publication -> terminal-retirement -> replacement-publication.
fn single_retirement_recovery_proof(
    connection: &Connection,
    state: &BrowserSessionState,
    handoff_id: &str,
    previous_digest: &str,
) -> Result<serde_json::Value, String> {
    use agent_browser_service_model::{
        remote_view_native_target_digest, resolve_remote_view_tab_handoff,
        RemoteViewTabHandoffTarget,
    };
    let refused = || "browser_handoff_recovery_chain_unconfirmed".to_string();
    let target = resolve_remote_view_tab_handoff(state, handoff_id)?;
    let browser = &target.browser;
    if state.idle_closed_browsers.contains_key(&browser.id)
        || state.shared_browser_ids.contains(&browser.id)
        || state.app_browser_attachments.contains_key(&browser.id)
        || state
            .profile_operation_ids
            .contains_key(&browser.profile_id)
        || state
            .browsers
            .values()
            .any(|other| other.profile_id == browser.profile_id && other.id != browser.id)
    {
        return Err(refused());
    }
    let retirements = super::browser_idle_retirement_store::retirement_records(connection)
        .map_err(|_| refused())?;
    let matching = retirements
        .iter()
        // A completed owner decision to retain the live process is not a
        // physical recovery step. Keep its uncertain effect history intact.
        .filter(|record| {
            !(record.retained_live && record.completed.is_some() && record.has_owner_resolution())
        })
        .filter(|record| {
            record
                .intent
                .scopes
                .iter()
                .any(|scope| scope.browser.profile_id == browser.profile_id)
        })
        .collect::<Vec<_>>();
    let [retirement] = matching.as_slice() else {
        return Err(refused());
    };
    if retirement.completed.is_none()
        || retirement.published_state_digest.is_none()
        || !retirement.has_settled_browser_close(&browser.id)
    {
        return Err(refused());
    }
    let scopes = retirement
        .intent
        .scopes
        .iter()
        .filter(|scope| scope.browser.id == browser.id)
        .collect::<Vec<_>>();
    let [scope] = scopes.as_slice() else {
        return Err(refused());
    };
    let mut expected_browser = scope.browser.clone();
    expected_browser.pid = browser.pid;
    expected_browser.cdp_endpoint = browser.cdp_endpoint.clone();
    // Recovery may claim a new desktop. Both immutable launch records below
    // must confirm their own exact assignments before this mapping is trusted.
    expected_browser.desktop = browser.desktop.clone();
    if expected_browser != *browser
        || scope.browser.pid == browser.pid
        || scope.tabs.len()
            != state
                .tabs
                .values()
                .filter(|tab| tab.browser_id == browser.id)
                .count()
    {
        return Err(refused());
    }
    for original in &scope.tabs {
        let Some(current) = state.tabs.get(&original.id) else {
            return Err(refused());
        };
        let mut expected_tab = original.clone();
        expected_tab.target_id = current.target_id.clone();
        expected_tab.last_activity_at_ms = current.last_activity_at_ms;
        if expected_tab != *current {
            return Err(refused());
        }
    }
    let original_tab = scope
        .tabs
        .iter()
        .find(|tab| tab.id == target.tab.id)
        .ok_or_else(refused)?;
    let original_target = RemoteViewTabHandoffTarget {
        session: target.session.clone(),
        tab: original_tab.clone(),
        browser: scope.browser.clone(),
    };
    if remote_view_native_target_digest(handoff_id, &original_target)? != previous_digest
        || !scope
            .browser
            .active_session_ids
            .contains(&target.session.id)
        || original_tab.session_id != target.session.id
    {
        return Err(refused());
    }
    let records = ledger(connection).map_err(|_| refused())?;
    let matching = records
        .records
        .values()
        .filter(|record| record.intent.profile_id == browser.profile_id)
        .collect::<Vec<_>>();
    if matching.len() != 2
        || matching.iter().any(|record| {
            !record.published
                || record.observed_browser_id.as_deref() != Some(browser.id.as_str())
                || record.observed_process_identity.is_none()
        })
    {
        return Err(refused());
    }
    let prior = matching
        .iter()
        .copied()
        .filter(|record| record.observed_pid == Some(scope.browser.pid))
        .collect::<Vec<_>>();
    let current = matching
        .iter()
        .copied()
        .filter(|record| record.observed_pid == Some(browser.pid))
        .collect::<Vec<_>>();
    let ([prior], [current]) = (prior.as_slice(), current.as_slice()) else {
        return Err(refused());
    };
    if prior.observed_process_identity != scope.process_identity
        || assignment_fenced(&records, &current.intent.assignment)
    {
        return Err(refused());
    }
    let mut original_state = state.clone();
    original_state
        .browsers
        .insert(browser.id.clone(), scope.browser.clone());
    for tab in &scope.tabs {
        original_state.tabs.insert(tab.id.clone(), tab.clone());
    }
    (**prior)
        .clone()
        .confirm_publication(&original_state)
        .map_err(|_| refused())?;
    (**current)
        .clone()
        .confirm_publication(state)
        .map_err(|_| refused())?;
    // A live or reused PID and unavailable kernel evidence stay fenced. The
    // replacement's physical/process proof is freshly checked by Native focus
    // and again by its private input callback; this check concerns the original.
    if !matches!(
        crate::process_identity::observe_process(scope.browser.pid),
        crate::process_identity::ProcessObservation::Missing
    ) {
        return Err(refused());
    }
    Ok(
        serde_json::json!({"retirementId":retirement.intent.id,"priorLaunchIntentId":prior.intent.intent_id,"launchIntentId":current.intent.intent_id}),
    )
}

const HANDOFF_RECOVERY_SCHEMA: &str = "agent-browser.handoff-recovery-binding.v1";

/// Admission for a new reconstruction, never evidence of an old tab mapping.
pub(super) fn qualify_unmapped_handoff_reconstruction(
    connection: &Connection,
    state: &BrowserSessionState,
    id: &str,
) -> Result<(), String> {
    ordinary_handoff_recovery::qualify_reconstruction(connection, state, id)
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HandoffRecoveryBinding {
    handoff_id: String,
    previous_target_digest: String,
    target_digest: String,
    recovery: serde_json::Value,
}
fn handoff_recovery_kind(id: &str, digest: &str) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "handoff_recovery_binding:{:x}",
        Sha256::digest(format!("{id}:{digest}").as_bytes())
    )
}

/// Record the exact per-tab physical mapping only in the replacement launch's
/// own state/custody publication transaction. Legacy state is never backfilled.
pub(super) fn record_handoff_recovery_bindings(
    connection: &Connection,
    intent: &BrowserLaunchIntent,
    before: &BrowserSessionState,
    after: &BrowserSessionState,
) -> Result<(), String> {
    use agent_browser_service_model::{
        remote_view_native_target_digest, resolve_remote_view_tab_handoff,
    };
    for id in before.remote_view_tab_handoffs.keys() {
        let (Ok(previous), Ok(current)) = (
            resolve_remote_view_tab_handoff(before, id),
            resolve_remote_view_tab_handoff(after, id),
        ) else {
            continue;
        };
        if previous.browser.pid == current.browser.pid {
            continue;
        }
        let previous_target_digest = remote_view_native_target_digest(id, &previous)?;
        let target_digest = remote_view_native_target_digest(id, &current)?;
        let Ok(recovery) =
            single_retirement_recovery_proof(connection, after, id, &previous_target_digest)
        else {
            ordinary_handoff_recovery::record(connection, intent, before, after, id)?;
            continue;
        };
        if recovery["launchIntentId"] != intent.intent_id {
            continue;
        }
        let binding = HandoffRecoveryBinding {
            handoff_id: id.clone(),
            previous_target_digest,
            target_digest: target_digest.clone(),
            recovery,
        };
        let kind = handoff_recovery_kind(id, &target_digest);
        let recorded: Option<HandoffRecoveryBinding> =
            load_optional_document(connection, &kind, HANDOFF_RECOVERY_SCHEMA)?;
        if recorded
            .as_ref()
            .is_some_and(|recorded| recorded != &binding)
        {
            return Err("browser_handoff_recovery_binding_conflict".into());
        }
        save_document(connection, &kind, HANDOFF_RECOVERY_SCHEMA, &binding)?;
    }
    Ok(())
}

/// A valid browser chain cannot invent the per-tab mapping. Require the receipt
/// created with that exact replacement publication, then freshly requalify it.
pub(super) fn retained_handoff_recovery_proof(
    connection: &Connection,
    state: &BrowserSessionState,
    handoff_id: &str,
    previous_digest: &str,
) -> Result<serde_json::Value, String> {
    use agent_browser_service_model::{
        remote_view_native_target_digest, resolve_remote_view_tab_handoff,
    };
    let target = resolve_remote_view_tab_handoff(state, handoff_id)?;
    let digest = remote_view_native_target_digest(handoff_id, &target)?;
    let receipt: Option<HandoffRecoveryBinding> = load_optional_document(
        connection,
        &handoff_recovery_kind(handoff_id, &digest),
        HANDOFF_RECOVERY_SCHEMA,
    )?;
    let Some(receipt) = receipt else {
        return ordinary_handoff_recovery::proof(connection, state, handoff_id, previous_digest);
    };
    if receipt.handoff_id != handoff_id
        || receipt.previous_target_digest != previous_digest
        || receipt.target_digest != digest
    {
        return Err("browser_handoff_recovery_mapping_changed".into());
    }
    let recovery =
        single_retirement_recovery_proof(connection, state, handoff_id, previous_digest)?;
    if receipt.recovery != recovery {
        return Err("browser_handoff_recovery_chain_changed".into());
    }
    Ok(recovery)
}
