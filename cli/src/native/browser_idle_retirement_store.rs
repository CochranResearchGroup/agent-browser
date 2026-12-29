//! Idle retirement custody in the existing Browser Runtime SQLite owner.
use super::browser_session_store::{
    load_optional_document, save_document, BrowserSessionSqliteStore,
    BROWSER_RUNTIME_DATABASE_MAX_SCHEMA, SESSION_STATE_DOCUMENT,
};
use agent_browser_service_model::*;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const DOCUMENT: &str = "browser_idle_retirement_custody";
const SCHEMA: &str = "agent-browser.browser-idle-retirement-custody.v1";
// Legacy window imported by the first activity publication.
const ACTIVITY_PUBLICATIONS: &str = "browser_activity_publications";
const ACTIVITY_PUBLICATIONS_SCHEMA: &str = "agent-browser.browser-activity-publications.v1";
const ACTIVITY_PUBLICATIONS_LIMIT: usize = 4096;

type Error = BrowserIdleRetirementStoreError;
type Result<T> = std::result::Result<T, Error>;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    records: BTreeMap<String, BrowserIdleRetirementRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    activities: BTreeMap<String, BrowserActivityRecord>,
}

fn wire_identity(intent: &BrowserIdleRetirementIntent) -> Result<String> {
    let provider = &intent.provider;
    serde_json::to_vec(&(
        &provider.target,
        &provider.idempotency_key,
        provider.expected_revision,
        &provider.expected_retirement,
    ))
    .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
    .map_err(|_| Error::InvalidRecord)
}
fn conflicts(a: &BrowserIdleRetirementIntent, b: &BrowserIdleRetirementIntent) -> bool {
    a.provider.target.viewing_desktop_id == b.provider.target.viewing_desktop_id
        || a.scopes.iter().any(|a| {
            b.scopes
                .iter()
                .any(|b| a.browser.profile_id == b.browser.profile_id)
        })
}
pub(super) fn retirement_records(
    connection: &Connection,
) -> Result<Vec<BrowserIdleRetirementRecord>> {
    Ok(ledger(connection)?.records.into_values().collect())
}

#[cfg(test)]
thread_local! {
    static CUSTODY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn ledger(connection: &Connection) -> Result<Ledger> {
    read_custody(connection, false, None)
}

fn operation_ledger(connection: &Connection) -> Result<Ledger> {
    read_custody(connection, true, None)
}

// The lifecycle document holds only retirement history. Active projections
// and reservations must come from the same snapshot as each other.
fn read_custody(connection: &Connection, active: bool, profile: Option<&str>) -> Result<Ledger> {
    if connection.is_autocommit() {
        let tx = connection
            .unchecked_transaction()
            .map_err(|_| Error::Unavailable)?;
        let rows = read_custody(&tx, active, profile)?;
        tx.commit().map_err(|_| Error::Unavailable)?;
        return Ok(rows);
    }
    let mut ledger: Ledger = if active {
        let mut rows = Ledger::default();
        let mut stmt = connection
            .prepare_cached(if profile.is_some(){
            "SELECT id,record FROM open_retirements WHERE id IN (SELECT id FROM retiring_profiles WHERE profile=?1)"
        }else{"SELECT id,record FROM open_retirements"})
            .map_err(|_| Error::Unavailable)?;
        let mut query = stmt
            .query(rusqlite::params_from_iter(profile))
            .map_err(|_| Error::Unavailable)?;
        while let Some(row) = query.next().map_err(|_| Error::Unavailable)? {
            let raw: String = row.get(1).map_err(|_| Error::InvalidRecord)?;
            rows.records.insert(
                row.get(0).map_err(|_| Error::InvalidRecord)?,
                serde_json::from_str(&raw).map_err(|_| Error::InvalidRecord)?,
            );
        }
        rows
    } else {
        load_optional_document(connection, DOCUMENT, SCHEMA).map_err(|_| Error::InvalidRecord)?
    };
    let sql = if profile.is_some() {
        "SELECT id,record FROM activity_reservations INDEXED BY active_reservations WHERE coalesce(json_extract(record,'$.originalEnded'),0)=0 AND json_extract(record,'$.browser.profileId')=?1"
    } else if active {
        "SELECT id,record FROM activity_reservations INDEXED BY active_reservations WHERE coalesce(json_extract(record,'$.originalEnded'),0)=0"
    } else {
        "SELECT id,record FROM activity_reservations"
    };
    let mut stmt = connection
        .prepare_cached(sql)
        .map_err(|_| Error::Unavailable)?;
    let mut query = stmt
        .query(rusqlite::params_from_iter(profile))
        .map_err(|_| Error::Unavailable)?;
    while let Some(row) = query.next().map_err(|_| Error::Unavailable)? {
        let raw: String = row.get(1).map_err(|_| Error::InvalidRecord)?;
        ledger.activities.insert(
            row.get(0).map_err(|_| Error::InvalidRecord)?,
            serde_json::from_str(&raw).map_err(|_| Error::InvalidRecord)?,
        );
    }
    validate_ledger(connection, ledger)
}

fn addressed_activities<'a>(
    db: &Connection,
    ids: impl IntoIterator<Item = &'a str>,
) -> Result<Ledger> {
    let mut rows = Ledger::default();
    let mut stmt = db
        .prepare_cached("SELECT record FROM activity_reservations WHERE id=?1")
        .map_err(|_| Error::Unavailable)?;
    for id in ids {
        if let Some(raw) = stmt
            .query_row([id], |r| r.get::<_, String>(0))
            .optional()
            .map_err(|_| Error::Unavailable)?
        {
            rows.activities.insert(
                id.into(),
                serde_json::from_str(&raw).map_err(|_| Error::InvalidRecord)?,
            );
        }
    }
    validate_ledger(db, rows)
}

fn save_activity(db: &Connection, record: &BrowserActivityRecord) -> Result<()> {
    let json = serde_json::to_string(record).map_err(|_| Error::InvalidRecord)?;
    db.execute("INSERT INTO activity_reservations(id,record) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET record=excluded.record",[&record.id,&json]).map_err(|_|Error::Unavailable)?;
    Ok(())
}

fn save_retirements(db: &Connection, records: &Ledger) -> Result<()> {
    save_document(
        db,
        DOCUMENT,
        SCHEMA,
        &serde_json::json!({"records":records.records}),
    )
    .map_err(|_| Error::Unavailable)
}

pub(super) fn validate_migration_ledger(
    connection: &Connection,
    ledger: &serde_json::Value,
) -> std::result::Result<(), String> {
    let ledger =
        Ledger::deserialize(ledger).map_err(|_| "browser_runtime_migration_retirement_invalid")?;
    validate_ledger(connection, ledger)
        .map(|_| ())
        .map_err(|_| "browser_runtime_migration_retirement_invalid".into())
}

fn validate_ledger(connection: &Connection, ledger: Ledger) -> Result<Ledger> {
    #[cfg(test)]
    CUSTODY_READS.set(CUSTODY_READS.get() + 1);
    let version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|_| Error::Unavailable)?;
    // These are document introduction floors. Other browser features can
    // promote the shared database without changing either custody document.
    if !ledger.records.is_empty() && !(2..=BROWSER_RUNTIME_DATABASE_MAX_SCHEMA).contains(&version) {
        return Err(Error::InvalidRecord);
    }
    if !ledger.activities.is_empty()
        && !(3..=BROWSER_RUNTIME_DATABASE_MAX_SCHEMA).contains(&version)
    {
        return Err(Error::InvalidRecord);
    }
    for (id, activity) in &ledger.activities {
        if id != &activity.id
            || uuid::Uuid::parse_str(id).is_err()
            || activity.browser.pid == 0
            || activity.browser.profile_id.is_empty()
            || ((activity.process_identity.is_some() || activity.original_ended) && version < 4)
            || activity.process_identity.as_ref().is_some_and(|identity| {
                identity.pid != activity.browser.pid
                    || identity.start_token.trim().is_empty()
                    || identity
                        .executable_path
                        .as_ref()
                        .is_none_or(|path| path.trim().is_empty())
            })
        {
            return Err(Error::InvalidRecord);
        }
    }
    let mut operations = BTreeSet::new();
    let mut pending: Vec<&BrowserIdleRetirementIntent> = vec![];
    for (id, record) in &ledger.records {
        record.validate()?;
        if record.retained_live && version < 5 {
            return Err(Error::InvalidRecord);
        }
        if id != &record.intent.id || !operations.insert(wire_identity(&record.intent)?) {
            return Err(Error::InvalidRecord);
        }
        if !record.is_terminal() {
            if pending.iter().any(|old| conflicts(old, &record.intent)) {
                return Err(Error::InvalidRecord);
            }
            pending.push(&record.intent);
        }
    }
    Ok(ledger)
}
fn current(connection: &Connection) -> Result<BrowserSessionState> {
    let state = load_optional_document::<Option<BrowserSessionState>>(
        connection,
        SESSION_STATE_DOCUMENT,
        BROWSER_SESSION_STATE_SCHEMA_V1,
    )
    .map_err(|_| Error::InvalidRecord)?
    .ok_or(Error::InvalidRecord)?;
    if state.schema_version != BROWSER_SESSION_STATE_SCHEMA_V1 {
        return Err(Error::InvalidRecord);
    }
    Ok(state)
}

/// Profile retention cannot change while an admitted cleanup can still delete it.
pub(super) fn reject_profile_metadata_mutation(
    connection: &Connection,
    profile_id: &str,
) -> Result<()> {
    let ledger = ledger(connection)?;
    if ledger.records.values().any(|record| {
        !record.is_terminal()
            && record
                .intent
                .scopes
                .iter()
                .any(|scope| scope.browser.profile_id == profile_id)
    }) {
        return Err(Error::Conflict);
    }
    Ok(())
}

/// Pool selection cannot reuse a desktop while retirement still owns it.
/// Final launch admission rechecks this reservation under its transaction.
pub(super) fn assignment_available(
    connection: &Connection,
    assignment: &RemoteViewAssignmentRecord,
) -> Result<bool> {
    Ok(!ledger(connection)?.records.values().any(|record| {
        !record.is_terminal()
            && record.intent.provider.assignment.desktop_id == assignment.desktop_id
    }))
}

/// Check under the caller's immediate transaction, before admitting a launch
/// or release. Pending native completion still protects its original profile.
pub(super) fn reject_retirement_admission(
    connection: &Connection,
    profile_id: &str,
    assignment: &RemoteViewAssignmentRecord,
) -> Result<()> {
    if ledger(connection)?
        .activities
        .values()
        .any(|activity| !activity.original_ended && activity.browser.profile_id == profile_id)
    {
        return Err(Error::ActivityActive);
    }
    if ledger(connection)?.records.values().any(|record| {
        !record.is_terminal()
            && (record.intent.provider.assignment.desktop_id == assignment.desktop_id
                || record
                    .intent
                    .scopes
                    .iter()
                    .any(|scope| scope.browser.profile_id == profile_id))
    }) {
        return Err(Error::Conflict);
    }
    Ok(())
}

/// Admission needs a current browser and its retirement marker. A pure
/// acknowledgment checks the same roots for other outstanding reservations.
/// Neither operation publishes session or tab changes.
fn activity_ownership<'a>(
    connection: &Connection,
    browsers: impl IntoIterator<Item = &'a str>,
) -> Result<BrowserSessionState> {
    use super::browser_session_store::task_store::load_row;
    let valid: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM session_metadata WHERE kind=?1 AND schema_version=?2)",
            rusqlite::params![SESSION_STATE_DOCUMENT, BROWSER_SESSION_STATE_SCHEMA_V1],
            |r| r.get(0),
        )
        .map_err(|_| Error::Unavailable)?;
    if !valid {
        return Err(Error::InvalidRecord);
    }
    let mut current = BrowserSessionState::default();
    load_row(connection, &mut current, "field", "sharedBrowserIds")
        .map_err(|_| Error::InvalidRecord)?;
    for id in browsers {
        if !current.browsers.contains_key(id) {
            for collection in ["browsers", "idleClosedBrowsers"] {
                load_row(connection, &mut current, collection, id)
                    .map_err(|_| Error::InvalidRecord)?;
            }
        }
    }
    Ok(current)
}

pub(super) fn reject_retirement_publication(
    connection: &Connection,
    before: &BrowserSessionState,
    after: &BrowserSessionState,
    admitted_ids: &[String],
    activity_ids: &[String],
) -> Result<()> {
    check_retirement_publication(
        &ledger(connection)?,
        before,
        after,
        admitted_ids,
        activity_ids,
    )
}

/// Timestamp-only updates cannot replace browser ownership or shared status.
/// Check the projected session and tab rows against every active retirement.
pub(super) fn check_activity_rows(
    connection: &Connection,
    before: &BrowserSessionState,
    after: &BrowserSessionState,
) -> Result<()> {
    let mut records = operation_ledger(connection)?;
    records.activities.clear();
    check_retirement_publication(&records, before, after, &[], &[])
}

fn check_retirement_publication(
    records: &Ledger,
    before: &BrowserSessionState,
    after: &BrowserSessionState,
    admitted_ids: &[String],
    activity_ids: &[String],
) -> Result<()> {
    for activity in records
        .activities
        .values()
        .filter(|activity| !activity.original_ended && !activity_ids.contains(&activity.id))
    {
        let root = &activity.browser;
        if after.browsers.get(&root.id).is_none_or(|candidate| {
            candidate.pid != root.pid
                || candidate.cdp_endpoint != root.cdp_endpoint
                || candidate.profile_id != root.profile_id
                || candidate.desktop != root.desktop
        }) || before.idle_closed_browsers.get(&root.id)
            != after.idle_closed_browsers.get(&root.id)
            || before.shared_browser_ids.contains(&root.id)
                != after.shared_browser_ids.contains(&root.id)
        {
            return Err(Error::ActivityActive);
        }
    }
    for record in records
        .records
        .values()
        .filter(|record| !record.is_terminal() && !admitted_ids.contains(&record.intent.id))
    {
        let profiles = record
            .intent
            .scopes
            .iter()
            .map(|scope| &scope.browser.profile_id)
            .collect::<BTreeSet<_>>();
        let mut browser_ids = record
            .intent
            .scopes
            .iter()
            .map(|scope| scope.browser.id.clone())
            .collect::<BTreeSet<_>>();
        for browser in before.browsers.values().chain(after.browsers.values()) {
            if profiles.contains(&browser.profile_id)
                || browser.desktop.as_ref().is_some_and(|desktop| {
                    desktop.desktop_id == record.intent.provider.assignment.desktop_id
                })
            {
                browser_ids.insert(browser.id.clone());
            }
        }
        let tab_ids = record
            .intent
            .scopes
            .iter()
            .flat_map(|scope| &scope.tabs)
            .map(|tab| &tab.id)
            .collect::<BTreeSet<_>>();
        let session_ids = record
            .intent
            .scopes
            .iter()
            .flat_map(|scope| &scope.tabs)
            .map(|tab| &tab.session_id)
            .collect::<BTreeSet<_>>();
        let browsers = |state: &BrowserSessionState| {
            state
                .browsers
                .iter()
                .filter(|(id, _)| browser_ids.contains(*id))
                .map(|(id, browser)| (id.clone(), browser.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        let tabs = |state: &BrowserSessionState| {
            state
                .tabs
                .iter()
                .filter(|(id, tab)| tab_ids.contains(*id) || browser_ids.contains(&tab.browser_id))
                .map(|(id, tab)| (id.clone(), tab.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        let sessions = |state: &BrowserSessionState| {
            state
                .sessions
                .iter()
                .filter(|(id, session)| {
                    session_ids.contains(*id)
                        || profiles.contains(&session.profile_id)
                        || browser_ids.contains(&session.browser_id)
                })
                .map(|(id, session)| (id.clone(), session.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        let closed = |state: &BrowserSessionState| {
            state
                .idle_closed_browsers
                .iter()
                .filter(|(id, _)| browser_ids.contains(*id))
                .map(|(id, at)| (id.clone(), *at))
                .collect::<BTreeMap<_, _>>()
        };
        if browsers(before) != browsers(after)
            || tabs(before) != tabs(after)
            || sessions(before) != sessions(after)
            || closed(before) != closed(after)
        {
            return Err(Error::Conflict);
        }
    }
    Ok(())
}

impl BrowserIdleRetirementCustodyStore for BrowserSessionSqliteStore {
    fn browser_operation_custody(
        &mut self,
    ) -> std::result::Result<BrowserOperationCustody, &'static str> {
        let records = operation_ledger(self.remote_view_mutation_connection())
            .map_err(|_| "browser_session_activity_readback_unavailable")?;
        Ok(BrowserOperationCustody {
            activities: records.activities.into_values().collect(),
            retirements: records.records.into_values().collect(),
        })
    }

    fn profile_operation_custody(
        &mut self,
        profile: &str,
    ) -> std::result::Result<BrowserOperationCustody, &'static str> {
        let records = read_custody(self.remote_view_mutation_connection(), true, Some(profile))
            .map_err(|_| "browser_session_activity_readback_unavailable")?;
        Ok(BrowserOperationCustody {
            activities: records.activities.into_values().collect(),
            retirements: records.records.into_values().collect(),
        })
    }

    fn browser_activity_records(&mut self) -> Result<Vec<BrowserActivityRecord>> {
        Ok(ledger(self.remote_view_mutation_connection())?
            .activities
            .into_values()
            .collect())
    }
    fn settle_browser_activity_resource(&mut self, previous: &BrowserActivityRecord) -> Result<()> {
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let mut records = addressed_activities(&transaction, [previous.id.as_str()])?;
        let record = records
            .activities
            .get_mut(&previous.id)
            .ok_or(Error::Conflict)?;
        if record != previous {
            return Err(Error::Conflict);
        }
        record.original_ended = true;
        save_activity(&transaction, record)?;
        let version: i64 = transaction
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|_| Error::Unavailable)?;
        transaction
            .pragma_update(None, "user_version", version.max(4))
            .map_err(|_| Error::Unavailable)?;
        transaction.commit().map_err(|_| Error::Unavailable)
    }
    fn admit_browser_activity(
        &mut self,
        id: &str,
        browser: &ManagedBrowserInstance,
        expected: &BrowserSessionState,
    ) -> Result<()> {
        if uuid::Uuid::parse_str(id).is_err() {
            return Err(Error::InvalidRecord);
        }
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let records = addressed_activities(&transaction, [id])?;
        let actual = activity_ownership(&transaction, [browser.id.as_str()])?;
        // Metadata publication is independent of physical browser use. A peer
        // counter, tab timestamp or session membership update must not veto a
        // command on the same browser. Bind admission to the current resource
        // inside this writer transaction, while preserving lifecycle exclusion.
        let same_browser = |state: &BrowserSessionState| {
            state.browsers.get(&browser.id).is_some_and(|root| {
                root.id == browser.id
                    && root.pid == browser.pid
                    && root.cdp_endpoint == browser.cdp_endpoint
                    && root.profile_id == browser.profile_id
                    && root
                        .desktop
                        .as_ref()
                        .map(|desktop| (&desktop.desktop_id, desktop.generation))
                        == browser
                            .desktop
                            .as_ref()
                            .map(|desktop| (&desktop.desktop_id, desktop.generation))
            })
        };
        use agent_browser_service_model::BrowserActivityAdmissionConflict as Cause;
        let conflict = if !same_browser(expected) {
            Some(Cause::ExpectedIdentityChanged)
        } else if !same_browser(&actual) {
            Some(match actual.browsers.get(&browser.id) {
                None => Cause::CurrentBrowserMissing,
                Some(root) if root.pid != browser.pid => Cause::CurrentProcessChanged,
                Some(root) if root.cdp_endpoint != browser.cdp_endpoint => {
                    Cause::CurrentEndpointChanged
                }
                Some(root) if root.profile_id != browser.profile_id => Cause::CurrentProfileChanged,
                Some(root)
                    if root.desktop.as_ref().map(|d| (&d.desktop_id, d.generation))
                        != browser
                            .desktop
                            .as_ref()
                            .map(|d| (&d.desktop_id, d.generation)) =>
                {
                    Cause::CurrentDesktopChanged
                }
                _ => Cause::CurrentIdentityChanged,
            })
        } else if actual.idle_closed_browsers.contains_key(&browser.id) {
            Some(Cause::BrowserRetired)
        } else if records.activities.contains_key(id) {
            Some(Cause::RequestAlreadyRecorded)
        } else if transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM retiring_profiles WHERE profile=?1)",
                [&browser.profile_id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|_| Error::Unavailable)?
        {
            Some(Cause::RetirementActive)
        } else {
            None
        };
        if let Some(cause) = conflict {
            return Err(Error::ActivityAdmission(cause));
        }
        let root = actual.browsers.get(&browser.id).ok_or(Error::Conflict)?;
        let process_identity =
            if root.desktop.is_none() || actual.shared_browser_ids.contains(&root.id) {
                None
            } else {
                match super::browser_launch_custody_store::published_process_identity(
                    &transaction,
                    root,
                ) {
                    Ok(identity) => identity,
                    // Current browser identity was checked above. Missing or
                    // malformed history cannot veto ordinary activity or
                    // manufacture original-process evidence for retirement.
                    Err(
                        LaunchCustodyStoreError::InvalidRecord | LaunchCustodyStoreError::Conflict,
                    ) => None,
                    Err(_) => return Err(Error::Unavailable),
                }
            };
        let minimum_version = if process_identity.is_some() { 4 } else { 3 };
        let record = BrowserActivityRecord {
            id: id.into(),
            browser: browser.clone(),
            acknowledged: false,
            process_identity,
            original_ended: false,
        };
        save_activity(&transaction, &record)?;
        transaction
            .pragma_update(
                None,
                "user_version",
                transaction
                    .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                    .map_err(|_| Error::Unavailable)?
                    .max(minimum_version),
            )
            .map_err(|_| Error::Unavailable)?;
        transaction.commit().map_err(|_| Error::Unavailable)
    }
    fn acknowledge_browser_activity(&mut self, id: &str) -> Result<()> {
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let mut records = addressed_activities(&transaction, [id])?;
        let record = records.activities.get_mut(id).ok_or(Error::Conflict)?;
        if record.original_ended {
            return Err(Error::Conflict);
        }
        record.acknowledged = true;
        save_activity(&transaction, record)?;
        transaction.commit().map_err(|_| Error::Unavailable)
    }

    fn idle_retirement_records(&mut self) -> Result<Vec<BrowserIdleRetirementRecord>> {
        Ok(ledger(self.remote_view_mutation_connection())?
            .records
            .into_values()
            .collect())
    }
    fn claim_idle_retirement(
        &mut self,
        intent: &BrowserIdleRetirementIntent,
        expected: &BrowserSessionState,
    ) -> Result<BrowserIdleRetirementAdmission> {
        intent.validate()?;
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let mut records = ledger(&transaction)?;
        if let Some(existing) = records.records.get(&intent.id) {
            if existing.intent != *intent {
                return Err(Error::Conflict);
            }
            return Ok(BrowserIdleRetirementAdmission::Existing(Box::new(
                existing.clone(),
            )));
        }
        if current(&transaction)? != *expected {
            return Err(Error::Conflict);
        }
        intent.matches_baseline(expected)?;
        if records.activities.values().any(|activity| {
            !activity.original_ended
                && intent
                    .scopes
                    .iter()
                    .any(|scope| scope.browser.profile_id == activity.browser.profile_id)
        }) {
            return Err(Error::ActivityActive);
        }
        super::browser_launch_custody_store::reject_pending_launch_for_retirement(
            &transaction,
            intent,
        )
        .map_err(|_| Error::Conflict)?;
        let identity = wire_identity(intent)?;
        for existing in records.records.values() {
            if wire_identity(&existing.intent)? == identity
                || (!existing.is_terminal() && conflicts(&existing.intent, intent))
            {
                return Err(Error::Conflict);
            }
        }
        for scope in &intent.scopes {
            if super::browser_launch_custody_store::published_assignment(
                &transaction,
                &scope.browser,
            )
            .map_err(|_| Error::Conflict)?
                != intent.provider.assignment
                || super::browser_launch_custody_store::published_process_identity(
                    &transaction,
                    &scope.browser,
                )
                .map_err(|_| Error::Conflict)?
                    != scope.process_identity
            {
                return Err(Error::Conflict);
            }
        }
        records.records.insert(
            intent.id.clone(),
            BrowserIdleRetirementRecord::new(intent.clone())?,
        );
        save_retirements(&transaction, &records)?;
        // This marker and the first obligation commit together. Earlier
        // binaries reject schema 2 rather than ignoring pending close custody.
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
        transaction.commit().map_err(|_| Error::Unavailable)?;
        Ok(BrowserIdleRetirementAdmission::New)
    }
    fn update_idle_retirement(
        &mut self,
        previous: &BrowserIdleRetirementRecord,
        next: &BrowserIdleRetirementRecord,
    ) -> Result<()> {
        previous.validate_successor(next)?;
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let mut records = ledger(&transaction)?;
        let current = records
            .records
            .get(&previous.intent.id)
            .ok_or(Error::Conflict)?;
        if current == next {
            return Ok(());
        }
        if current != previous {
            return Err(Error::Conflict);
        }
        records.records.insert(next.intent.id.clone(), next.clone());
        save_retirements(&transaction, &records)?;
        if next.retained_live {
            let version: i64 = transaction
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .map_err(|_| Error::Unavailable)?;
            transaction
                .pragma_update(None, "user_version", version.max(5))
                .map_err(|_| Error::Unavailable)?;
        }
        transaction.commit().map_err(|_| Error::Unavailable)
    }
    fn admit_idle_retirement_preparation(
        &mut self,
        intent: &BrowserIdleRetirementIntent,
    ) -> Result<(BrowserIdleRetirementRecord, bool)> {
        intent.validate()?;
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let mut records = ledger(&transaction)?;
        let record = records.records.get_mut(&intent.id).ok_or(Error::Conflict)?;
        if record.intent != *intent
            || record.is_terminal()
            || record.published_state_digest.is_some()
        {
            return Err(Error::Conflict);
        }
        let admitted = !record.preparation_started();
        if admitted {
            record.begin_preparation()?;
        }
        let current = record.clone();
        if admitted {
            save_retirements(&transaction, &records)?;
        }
        transaction.commit().map_err(|_| Error::Unavailable)?;
        Ok((current, admitted))
    }
    fn admit_idle_retirement_effect(
        &mut self,
        intent: &BrowserIdleRetirementIntent,
        effect: BrowserIdleRetirementEffect,
    ) -> Result<(
        BrowserIdleRetirementRecord,
        BrowserIdleRetirementEffectAdmission,
    )> {
        intent.validate()?;
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        let mut records = ledger(&transaction)?;
        let record = records.records.get_mut(&intent.id).ok_or(Error::Conflict)?;
        if record.intent != *intent {
            return Err(Error::Conflict);
        }
        let admission = record.begin_effect(effect)?;
        let admitted = record.clone();
        if admission == BrowserIdleRetirementEffectAdmission::New {
            save_retirements(&transaction, &records)?;
        }
        transaction.commit().map_err(|_| Error::Unavailable)?;
        Ok((admitted, admission))
    }
    fn publish_idle_retirement_state(
        &mut self,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
        ids: &[String],
    ) -> Result<()> {
        self.publish_session_retirements(expected, state, ids, None, &[])
    }
}

impl BrowserSessionSqliteStore {
    /// Atomically publish launch, retirement custody and session state when
    /// one command retires old work before starting an unrelated profile.
    pub(super) fn publish_session_retirements(
        &mut self,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
        ids: &[String],
        launch: Option<&BrowserLaunchIntent>,
        activity_ids: &[String],
    ) -> Result<()> {
        if (ids.is_empty() && activity_ids.is_empty())
            || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
            || state.schema_version != BROWSER_SESSION_STATE_SCHEMA_V1
        {
            return Err(Error::InvalidRecord);
        }
        let transaction = self
            .remote_view_mutation_connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Unavailable)?;
        Self::stage_session_retirements(&transaction, expected, state, ids, launch, activity_ids)?;
        transaction.commit().map_err(|_| Error::Unavailable)
    }

    /// A page owner already holds the writer transaction for its outcome.
    /// Use the same custody checks as standalone lifecycle publication.
    pub(super) fn stage_session_retirements(
        transaction: &Connection,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
        ids: &[String],
        launch: Option<&BrowserLaunchIntent>,
        activity_ids: &[String],
    ) -> Result<()> {
        let activity_only = ids.is_empty() && launch.is_none() && expected == state;
        let mut records = if activity_only {
            addressed_activities(transaction, activity_ids.iter().map(String::as_str))?
        } else {
            ledger(transaction)?
        };
        if activity_ids.iter().collect::<BTreeSet<_>>().len() != activity_ids.len() {
            return Err(Error::InvalidRecord);
        }
        if !activity_ids.is_empty() {
            ensure_activity_receipts(transaction)?;
        }
        let mut retries = BTreeMap::new();
        for id in activity_ids {
            if !records.activities.contains_key(id) {
                retries.insert(id, published_activity_receipt(transaction, id)?);
            }
        }
        let actual = if activity_only {
            let live = records
                .activities
                .values()
                .filter(|record| !record.original_ended);
            activity_ownership(
                transaction,
                live.chain(retries.values())
                    .map(|record| record.browser.id.as_str()),
            )?
        } else {
            current(transaction)?
        };
        let merged = if activity_only {
            None
        } else {
            Some(
                super::browser_session_host::reconciliation::reconcile_and_record(
                    transaction,
                    expected,
                    state,
                    &actual,
                )
                .map_err(|_| Error::Unavailable)?,
            )
        };
        let expected = &actual;
        let state = merged.as_ref().unwrap_or(expected);
        check_retirement_publication(&records, expected, state, ids, activity_ids)?;
        for id in activity_ids {
            if let Some(record) = records.activities.get(id) {
                if !record.acknowledged && !record.original_ended {
                    return Err(Error::Conflict);
                }
            } else {
                // Absence is not completion evidence. Only this exact receipt,
                // committed with the original publication, permits idempotency.
                let receipt = retries.get(id).ok_or(Error::Conflict)?;
                let same_root = |candidate: Option<&ManagedBrowserInstance>| {
                    candidate.is_some_and(|root| {
                        root.id == receipt.browser.id
                            && root.pid == receipt.browser.pid
                            && root.profile_id == receipt.browser.profile_id
                            && root.cdp_endpoint == receipt.browser.cdp_endpoint
                            && root.desktop == receipt.browser.desktop
                    })
                };
                if !receipt.acknowledged
                    || receipt.original_ended
                    || !same_root(expected.browsers.get(&receipt.browser.id))
                    || !same_root(state.browsers.get(&receipt.browser.id))
                {
                    return Err(Error::Conflict);
                }
                if let Some(identity) = &receipt.process_identity {
                    if super::browser_launch_custody_store::published_process_identity(
                        transaction,
                        &receipt.browser,
                    )
                    .map_err(|_| Error::Conflict)?
                    .as_ref()
                        != Some(identity)
                    {
                        return Err(Error::Conflict);
                    }
                }
            }
        }

        for id in ids {
            let record = records.records.get(id).ok_or(Error::Conflict)?;
            for scope in &record.intent.scopes {
                if expected.idle_closed_browsers.get(&scope.browser.id)
                    != state.idle_closed_browsers.get(&scope.browser.id)
                    && !record.has_settled_browser_close(&scope.browser.id)
                {
                    return Err(Error::Conflict);
                }
            }
        }
        if let Some(intent) = launch {
            super::browser_launch_custody_store::confirm_launch_publication(
                transaction,
                intent,
                state,
            )
            .map_err(|_| Error::Conflict)?;
            super::browser_launch_custody_store::record_handoff_recovery_bindings(
                transaction,
                intent,
                expected,
                state,
            )
            .map_err(|_| Error::Conflict)?;
        } else {
            super::browser_launch_custody_store::reject_fenced_browser_publication(
                transaction,
                expected,
                state,
            )
            .map_err(|_| Error::Conflict)?;
        }
        if !activity_only {
            save_document(
                transaction,
                SESSION_STATE_DOCUMENT,
                BROWSER_SESSION_STATE_SCHEMA_V1,
                state,
            )
            .map_err(|_| Error::Unavailable)?;
        }
        let mut finished = Vec::new();
        for id in activity_ids {
            // Resource-ended history is immutable outcome evidence, not a
            // transient reservation to delete. A delayed publisher can still
            // discard its local ID without erasing the retained record.
            if records
                .activities
                .get(id)
                .is_some_and(|record| !record.original_ended)
            {
                let receipt = records.activities.remove(id).ok_or(Error::Conflict)?;
                transaction
                    .execute("DELETE FROM activity_reservations WHERE id=?1", [id])
                    .map_err(|_| Error::Unavailable)?;
                finished.push(receipt);
            }
        }
        append_activity_receipts(transaction, &finished)?;
        // History projection may archive terminal rows in this transaction.
        // Bind custody to the actual retained session document, not a pre-archive copy.
        if !ids.is_empty() {
            let published = current(transaction)?;
            for id in ids {
                records
                    .records
                    .get_mut(id)
                    .ok_or(Error::Conflict)?
                    .record_publication(&published)?;
            }
        }
        if !ids.is_empty() {
            save_retirements(transaction, &records)?;
        }
        Ok(())
    }
}

/// Create the ordered receipt window once, inside the publication transaction.
/// Import opaque legacy entries without interpreting their browser identities.
/// The index serves exact retries. The counter avoids walking the window to
/// find its length on every append.
pub(super) fn ensure_activity_receipts(connection: &Connection) -> Result<()> {
    let installed: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='browser_activity_receipts')",
        [], |row|row.get(0)).map_err(|_|Error::Unavailable)?;
    if installed {
        return Ok(());
    }
    let legacy: Vec<serde_json::Value> = load_optional_document(
        connection,
        ACTIVITY_PUBLICATIONS,
        ACTIVITY_PUBLICATIONS_SCHEMA,
    )
    .map_err(|_| Error::Unavailable)?;
    connection.execute_batch(
        "CREATE TABLE browser_activity_receipts(
            sequence INTEGER PRIMARY KEY, receipt TEXT NOT NULL,
            id TEXT GENERATED ALWAYS AS (json_extract(receipt,'$.id')) VIRTUAL);
         CREATE INDEX browser_activity_by_id ON browser_activity_receipts(id);
         CREATE TABLE browser_activity_window(singleton INTEGER PRIMARY KEY CHECK(singleton=1), size INTEGER NOT NULL);
         INSERT INTO browser_activity_window VALUES(1,0);
         CREATE TRIGGER browser_activity_added AFTER INSERT ON browser_activity_receipts
             BEGIN UPDATE browser_activity_window SET size=size+1; END;
         CREATE TRIGGER browser_activity_removed AFTER DELETE ON browser_activity_receipts
             BEGIN UPDATE browser_activity_window SET size=size-1; END;"
    ).map_err(|_|Error::Unavailable)?;
    let mut insert = connection
        .prepare("INSERT INTO browser_activity_receipts(receipt) VALUES(?1)")
        .map_err(|_| Error::Unavailable)?;
    for row in &legacy[legacy.len().saturating_sub(ACTIVITY_PUBLICATIONS_LIMIT)..] {
        insert
            .execute([row.to_string()])
            .map_err(|_| Error::Unavailable)?;
    }
    connection
        .execute(
            "DELETE FROM state_documents WHERE kind=?1",
            [ACTIVITY_PUBLICATIONS],
        )
        .map_err(|_| Error::Unavailable)?;
    Ok(())
}

fn published_activity_receipt(connection: &Connection, id: &str) -> Result<BrowserActivityRecord> {
    let row: Option<String> = connection
        .query_row(
            "SELECT receipt FROM browser_activity_receipts WHERE id=?1 ORDER BY sequence LIMIT 1",
            [id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| Error::Unavailable)?;
    serde_json::from_str(&row.ok_or(Error::Conflict)?).map_err(|_| Error::InvalidRecord)
}

fn append_activity_receipts(
    connection: &Connection,
    finished: &[BrowserActivityRecord],
) -> Result<()> {
    if finished.is_empty() {
        return Ok(());
    }
    for receipt in finished {
        let encoded = serde_json::to_string(receipt).map_err(|_| Error::InvalidRecord)?;
        connection
            .execute(
                "DELETE FROM browser_activity_receipts WHERE id=?1",
                [&receipt.id],
            )
            .map_err(|_| Error::Unavailable)?;
        connection
            .execute(
                "INSERT INTO browser_activity_receipts(receipt) VALUES(?1)",
                [encoded],
            )
            .map_err(|_| Error::Unavailable)?;
    }
    let size: i64 = connection
        .query_row(
            "SELECT size FROM browser_activity_window WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .map_err(|_| Error::Unavailable)?;
    if size > ACTIVITY_PUBLICATIONS_LIMIT as i64 {
        connection
            .execute(
                "DELETE FROM browser_activity_receipts WHERE sequence IN
            (SELECT sequence FROM browser_activity_receipts ORDER BY sequence LIMIT ?1)",
                [size - ACTIVITY_PUBLICATIONS_LIMIT as i64],
            )
            .map_err(|_| Error::Unavailable)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::browser_session_store::BrowserSessionSqliteStore;
    use super::{
        reject_profile_metadata_mutation, Error, ACTIVITY_PUBLICATIONS,
        ACTIVITY_PUBLICATIONS_SCHEMA,
    };
    use agent_browser_service_model::*;
    use rusqlite::Connection;
    use serde_json::{json, Value};

    struct Fixture(std::path::PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir()
                .join(format!("p237-retirement-custody-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            Self(root)
        }
        fn open(&self, initialize: bool) -> BrowserSessionSqliteStore {
            let connection = Connection::open(self.0.join("runtime.sqlite3")).unwrap();
            connection
                .busy_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            BrowserSessionSqliteStore::launch_custody_fixture(connection, initialize).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn desktop_activity_setup_ignores_unrelated_profile_records() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let (state, intent, _) = setup(&mut owner);
        let id = uuid::Uuid::new_v4().to_string();
        owner
            .admit_browser_activity(&id, &intent.scopes[0].browser, &state)
            .unwrap();
        owner.remote_view_mutation_connection().execute_batch(
            "INSERT INTO activity_reservations VALUES('peer',json_object('browser',json_object('profileId','peer')));
             INSERT INTO open_retirements VALUES('other',json_object('intent',json_object('scopes',json_array(json_object('browser',json_object('profileId','peer'))))));").unwrap();
        let own = owner.profile_operation_custody("profile-a").unwrap();
        assert_eq!(own.activities.len(), 1);
        assert_eq!(own.activities[0].id, id);
        assert!(own.retirements.is_empty());
        assert!(owner.profile_operation_custody("peer").is_err());
    }

    #[test]
    fn operation_setup_reads_the_shared_custody_document_once() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let (state, intent, _) = setup(&mut owner);
        let id = uuid::Uuid::new_v4().to_string();
        owner
            .admit_browser_activity(&id, &intent.scopes[0].browser, &state)
            .unwrap();
        super::CUSTODY_READS.set(0);
        let custody = owner.browser_operation_custody().unwrap();
        assert_eq!(custody.activities[0].id, id);
        assert!(custody.retirements.is_empty());
        assert_eq!(super::CUSTODY_READS.get(), 1);
    }

    // Exercise the additional storage work for a click with a retained Native
    // desktop. No browser input or provider is needed for this store test.
    #[test]
    fn desktop_click_storage_does_not_scale_with_history() {
        use crate::native::browser_host_control;
        use crate::test_utils::EnvGuard;
        let home = Fixture::new();
        let guard = EnvGuard::new(&[
            "HOME",
            "AGENT_BROWSER_HOME",
            "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
        ]);
        guard.set("HOME", home.0.to_str().unwrap());
        guard.set("AGENT_BROWSER_HOME", home.0.to_str().unwrap());
        guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
        let fixture = Fixture(home.0.join(".agent-browser/service"));
        std::fs::create_dir_all(&fixture.0).unwrap();
        assert_eq!(
            BrowserSessionSqliteStore::default_sqlite_path().unwrap(),
            fixture.0.join("runtime.sqlite3")
        );
        let mut owner = fixture.open(true);
        owner
            .remote_view_mutation_connection()
            .execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
            .unwrap();
        let (state, intent, _) = setup_with_identity(
            &mut owner,
            Some(RecordedProcessIdentity {
                pid: 42,
                start_token: "original".into(),
                executable_path: Some("/synthetic/chrome".into()),
                browser_family: None,
            }),
        );
        let browser = &intent.scopes[0].browser;
        let measure = |owner: &mut BrowserSessionSqliteStore| {
            let id = uuid::Uuid::new_v4().to_string();
            let wal = fixture.0.join("runtime.sqlite3-wal");
            let size = || std::fs::metadata(&wal).unwrap().len();
            let start = size();
            let steps = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let count = steps.clone();
            owner
                .remote_view_mutation_connection()
                .progress_handler(
                    100,
                    Some(move || {
                        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        false
                    }),
                )
                .unwrap();
            assert!(owner
                .profile_operation_custody(&browser.profile_id)
                .unwrap()
                .activities
                .is_empty());
            browser_host_control::check(&browser.id, "click").unwrap();
            owner.admit_browser_activity(&id, browser, &state).unwrap();
            browser_host_control::admit(&browser.id, "click", &format!("r1~1~{id}"))
                .unwrap()
                .unwrap()
                .finish(true)
                .unwrap();
            owner.acknowledge_browser_activity(&id).unwrap();
            owner
                .publish_session_retirements(&state, &state, &[], None, &[id])
                .unwrap();
            owner
                .remote_view_mutation_connection()
                .progress_handler(0, None::<fn() -> bool>)
                .unwrap();
            (
                steps.load(std::sync::atomic::Ordering::Relaxed) * 100,
                size() - start,
            )
        };
        measure(&mut owner);
        owner
            .remote_view_mutation_connection()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        let small = measure(&mut owner);
        let db = owner.remote_view_mutation_connection();
        db.execute_batch("BEGIN;
            WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<4094)
            INSERT INTO browser_activity_receipts(receipt)
                SELECT json_object('id',i,'padding',hex(zeroblob(500))) FROM n;
            UPDATE browser_control_audit SET audit=json_array(hex(zeroblob(52500)));
            INSERT INTO state_documents(kind,schema_version,json) VALUES('browser_idle_retirement_custody','agent-browser.browser-idle-retirement-custody.v1',
                json_object('records',json_object('old',json_object('deferred',json('true'),'padding',hex(zeroblob(500000))))));
            UPDATE state_documents SET json=json_set(json,'$.records.other',json_object('padding',hex(zeroblob(600000)))) WHERE kind='browser_launch_custody';
            COMMIT; PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
        let large = measure(&mut owner);
        eprintln!("Desktop custody (SQLite VM steps rounded to hundreds, WAL bytes) small {small:?} large {large:?}");
        // Allow index splits and one eviction, while catching any ledger scan
        // or rewrite. The 64 KiB goal is diagnostic.
        assert!(large.0 <= small.0 + 3000 && large.1 <= small.1 + 64 * 1024);
        assert_eq!(db_count(&mut owner), 4096);
        fn db_count(owner: &mut BrowserSessionSqliteStore) -> i64 {
            owner
                .remote_view_mutation_connection()
                .query_row("SELECT count(*) FROM browser_activity_receipts", [], |r| {
                    r.get(0)
                })
                .unwrap()
        }
    }

    #[test]
    fn desktop_activity_publication_does_not_assemble_live_session_state() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let (state, intent, _) = setup(&mut owner);
        let id = uuid::Uuid::new_v4().to_string();
        owner
            .remote_view_mutation_connection()
            .execute_batch("DROP VIEW selection_live")
            .unwrap();
        owner
            .admit_browser_activity(&id, &intent.scopes[0].browser, &state)
            .unwrap();
        owner.acknowledge_browser_activity(&id).unwrap();
        for _ in 0..2 {
            owner
                .publish_session_retirements(&state, &state, &[], None, std::slice::from_ref(&id))
                .unwrap();
        }
    }

    #[test]
    fn publishing_acknowledged_activity_reads_custody_once() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let (state, intent, _) = setup(&mut owner);
        let id = uuid::Uuid::new_v4().to_string();
        owner
            .admit_browser_activity(&id, &intent.scopes[0].browser, &state)
            .unwrap();
        owner.acknowledge_browser_activity(&id).unwrap();
        super::CUSTODY_READS.set(0);
        owner
            .publish_session_retirements(&state, &state, &[], None, &[id])
            .unwrap();
        assert_eq!(super::CUSTODY_READS.get(), 1);
    }

    #[test]
    fn ordinary_activity_survives_unrelated_metadata_publication() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let (baseline, intent, _) = setup(&mut owner);
        let mut peer = fixture.open(false);
        let mut metadata = baseline.clone();
        metadata.next_session_sequence += 1;
        metadata
            .browsers
            .get_mut("browser-a")
            .unwrap()
            .desktop
            .as_mut()
            .unwrap()
            .friendly_route_label = "Current friendly label".into();
        peer.compare_and_save_session_state(&baseline, &metadata)
            .unwrap();
        owner
            .admit_browser_activity(
                &uuid::Uuid::new_v4().to_string(),
                &intent.scopes[0].browser,
                &baseline,
            )
            .expect("unrelated metadata must not block activity on the unchanged browser");
        assert_eq!(owner.load_session_state().unwrap(), metadata);
    }

    #[test]
    fn ordinary_activity_rechecks_current_browser_identity_after_peer_publication() {
        for change in ["pid", "endpoint", "profile", "desktop", "removed"] {
            let fixture = Fixture::new();
            let mut owner = fixture.open(true);
            let (baseline, intent, _) = setup(&mut owner);
            let mut peer = fixture.open(false);
            let mut replacement = baseline.clone();
            let browser = replacement.browsers.get_mut("browser-a").unwrap();
            match change {
                "pid" => browser.pid += 1,
                "endpoint" => browser.cdp_endpoint.push_str("/replacement"),
                "profile" => browser.profile_id = "replacement-profile".into(),
                "desktop" => browser.desktop.as_mut().unwrap().generation += 1,
                "removed" => {
                    replacement.browsers.remove("browser-a");
                }
                _ => unreachable!(),
            }
            peer.compare_and_save_session_state(&baseline, &replacement)
                .unwrap();
            assert_eq!(
                owner.admit_browser_activity(
                    &uuid::Uuid::new_v4().to_string(),
                    &intent.scopes[0].browser,
                    &baseline,
                ),
                Err(Error::ActivityAdmission(match change {
                    "pid" => BrowserActivityAdmissionConflict::CurrentProcessChanged,
                    "endpoint" => BrowserActivityAdmissionConflict::CurrentEndpointChanged,
                    "profile" => BrowserActivityAdmissionConflict::CurrentProfileChanged,
                    "desktop" => BrowserActivityAdmissionConflict::CurrentDesktopChanged,
                    "removed" => BrowserActivityAdmissionConflict::CurrentBrowserMissing,
                    _ => unreachable!(),
                })),
                "must reject changed current {change}"
            );
            assert!(owner.browser_activity_records().unwrap().is_empty());
            assert_eq!(owner.load_session_state().unwrap(), replacement);
        }
    }

    #[test]
    fn ordinary_activity_preserves_malformed_launch_history_without_using_it_as_authority() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let (state, intent, _) = setup(&mut owner);
        let malformed = r#"{"records":{"broken":{"old":"history"}}}"#;
        let changed = owner
            .remote_view_mutation_connection()
            .execute(
                "UPDATE state_documents SET json=?1 WHERE kind='browser_launch_custody'",
                [malformed],
            )
            .unwrap();
        assert_eq!(changed, 1);
        let id = uuid::Uuid::new_v4().to_string();
        owner
            .admit_browser_activity(&id, &intent.scopes[0].browser, &state)
            .expect("historical launch metadata must not veto current ordinary activity");
        assert!(owner.browser_activity_records().unwrap()[0]
            .process_identity
            .is_none());
        let retained: String = owner
            .remote_view_mutation_connection()
            .query_row(
                "SELECT json FROM state_documents WHERE kind='browser_launch_custody'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(retained, malformed);
        // Missing positive original identity does not qualify destructive retirement.
        assert!(owner.claim_idle_retirement(&intent, &state).is_err());
    }

    #[test]
    fn browser_activity_and_retirement_admission_are_mutually_exclusive() {
        let fixture = Fixture::new();
        let mut activity_owner = fixture.open(true);
        let (state, intent, _) = setup(&mut activity_owner);
        let mut retirement_owner = fixture.open(false);
        let id = uuid::Uuid::new_v4().to_string();
        let browser = &intent.scopes[0].browser;
        activity_owner
            .admit_browser_activity(&id, browser, &state)
            .unwrap();
        assert_eq!(
            retirement_owner.claim_idle_retirement(&intent, &state),
            Err(BrowserIdleRetirementStoreError::ActivityActive)
        );
        activity_owner.acknowledge_browser_activity(&id).unwrap();
        drop(activity_owner);
        assert_eq!(
            retirement_owner.claim_idle_retirement(&intent, &state),
            Err(BrowserIdleRetirementStoreError::ActivityActive)
        );

        let other = Fixture::new();
        let mut retirement_owner = other.open(true);
        let (state, intent, _) = setup(&mut retirement_owner);
        retirement_owner
            .claim_idle_retirement(&intent, &state)
            .unwrap();
        let mut activity_owner = other.open(false);
        assert_eq!(
            activity_owner.admit_browser_activity(
                &uuid::Uuid::new_v4().to_string(),
                &intent.scopes[0].browser,
                &state
            ),
            Err(BrowserIdleRetirementStoreError::ActivityAdmission(
                BrowserActivityAdmissionConflict::RetirementActive,
            ))
        );
    }

    #[test]
    fn unrelated_historical_receipt_does_not_veto_new_activity_or_its_exact_retry() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let (state, intent, _) = setup(&mut owner);
        let id = uuid::Uuid::new_v4().to_string();
        let unrelated_id = uuid::Uuid::new_v4().to_string();
        let unrelated = json!({"id":unrelated_id,"unknownLegacyShape":true});
        owner
            .remote_view_mutation_connection()
            .execute(
                "INSERT INTO state_documents VALUES(?1,?2,?3)",
                rusqlite::params![
                    ACTIVITY_PUBLICATIONS,
                    ACTIVITY_PUBLICATIONS_SCHEMA,
                    json!([unrelated]).to_string()
                ],
            )
            .unwrap();
        owner
            .admit_browser_activity(&id, &intent.scopes[0].browser, &state)
            .unwrap();
        owner.acknowledge_browser_activity(&id).unwrap();
        for _ in 0..2 {
            owner
                .publish_session_retirements(&state, &state, &[], None, std::slice::from_ref(&id))
                .unwrap();
        }
        let db = owner.remote_view_mutation_connection();
        let legacy: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM state_documents WHERE kind=?1)",
                [ACTIVITY_PUBLICATIONS],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            !legacy,
            "publishing an activity still rewrote the whole receipt array"
        );
        let document:String=db.query_row("SELECT json_group_array(json(receipt)) FROM (SELECT receipt FROM browser_activity_receipts ORDER BY sequence)",[],|r|r.get(0)).unwrap();
        let rows: Vec<Value> = serde_json::from_str(&document).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], unrelated);
        assert_eq!(rows[1]["id"], id);
        assert!(owner
            .publish_session_retirements(&state, &state, &[], None, &[unrelated_id])
            .is_err());
    }

    #[test]
    fn activity_release_is_atomic_with_successful_session_publication() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let (state, intent, _) = setup(&mut owner);
        let id = uuid::Uuid::new_v4().to_string();
        owner
            .admit_browser_activity(&id, &intent.scopes[0].browser, &state)
            .unwrap();
        assert_eq!(
            owner.publish_session_retirements(&state, &state, &[], None, std::slice::from_ref(&id)),
            Err(BrowserIdleRetirementStoreError::Conflict)
        );
        owner.acknowledge_browser_activity(&id).unwrap();
        let mut next = state.clone();
        next.next_session_sequence += 1;
        owner
            .remote_view_mutation_connection()
            .execute_batch(
                "CREATE TRIGGER reject_activity_publication BEFORE DELETE ON activity_reservations
             BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;",
            )
            .unwrap();
        assert!(owner
            .publish_session_retirements(&state, &next, &[], None, std::slice::from_ref(&id))
            .is_err());
        assert_eq!(owner.load_session_state().unwrap(), state);
        let mut peer = fixture.open(false);
        assert_eq!(
            peer.claim_idle_retirement(&intent, &state),
            Err(BrowserIdleRetirementStoreError::ActivityActive)
        );
        owner
            .remote_view_mutation_connection()
            .execute_batch("DROP TRIGGER reject_activity_publication;")
            .unwrap();
        owner
            .publish_session_retirements(&state, &next, &[], None, &[id])
            .unwrap();
        assert_eq!(peer.load_session_state().unwrap(), next);
        let next_intent = BrowserIdleRetirementIntent::new(
            &intent.id,
            intent.provider.clone(),
            &next,
            &[intent.scopes[0].browser.id.clone()],
        )
        .unwrap();
        assert_eq!(
            peer.claim_idle_retirement(&next_intent, &next).unwrap(),
            BrowserIdleRetirementAdmission::New
        );
    }

    #[test]
    fn unresolved_activity_fences_physical_replacement_but_allows_metadata() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let (state, intent, _) = setup(&mut owner);
        owner
            .admit_browser_activity(
                &uuid::Uuid::new_v4().to_string(),
                &intent.scopes[0].browser,
                &state,
            )
            .unwrap();
        let mut replacement = state.clone();
        replacement.browsers.get_mut("browser-a").unwrap().pid += 1;
        assert!(
            owner
                .compare_and_save_session_state(&state, &replacement)
                .is_err(),
            "ordinary publication replaced a root with an unresolved command"
        );
        let mut metadata = state.clone();
        metadata.next_session_sequence += 1;
        owner
            .compare_and_save_session_state(&state, &metadata)
            .unwrap();
        assert_eq!(owner.load_session_state().unwrap(), metadata);
    }

    #[test]
    fn desktop_activity_keeps_original_identity_when_unrelated_launch_history_is_opaque() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let original = RecordedProcessIdentity {
            pid: 42,
            start_token: "original-kernel".into(),
            executable_path: Some("/synthetic/chrome".into()),
            browser_family: None,
        };
        let (state, intent, _) = setup_with_identity(&mut owner, Some(original.clone()));
        owner.remote_view_mutation_connection().execute_batch(
            "UPDATE state_documents SET json=json_set(json,'$.records.unrelated',json('{}')) WHERE kind='browser_launch_custody'").unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        owner
            .admit_browser_activity(&id, &intent.scopes[0].browser, &state)
            .unwrap();
        assert_eq!(
            owner.browser_activity_records().unwrap()[0].process_identity,
            Some(original)
        );
    }

    #[test]
    fn desktop_activity_uses_its_own_reservation_row() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let (state, intent, _) = setup(&mut owner);
        let id = uuid::Uuid::new_v4().to_string();
        owner
            .admit_browser_activity(&id, &intent.scopes[0].browser, &state)
            .unwrap();
        owner.remote_view_mutation_connection().execute_batch(
            "CREATE TEMP TRIGGER no_ledger_rewrite BEFORE UPDATE ON state_documents
             WHEN NEW.kind='browser_idle_retirement_custody' BEGIN SELECT RAISE(ABORT,'whole ledger write'); END;").unwrap();
        owner.acknowledge_browser_activity(&id).unwrap();
        owner
            .publish_session_retirements(&state, &state, &[], None, &[id])
            .unwrap();
    }

    #[test]
    fn activity_original_evidence_is_immutable_and_resource_settlement_is_retained() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let original = RecordedProcessIdentity {
            pid: 42,
            start_token: "original-kernel".into(),
            executable_path: Some("/synthetic/chrome".into()),
            browser_family: None,
        };
        let (state, intent, _) = setup_with_identity(&mut owner, Some(original.clone()));
        let id = uuid::Uuid::new_v4().to_string();
        owner
            .admit_browser_activity(&id, &intent.scopes[0].browser, &state)
            .unwrap();
        let record = owner.browser_activity_records().unwrap().remove(0);
        assert_eq!(record.process_identity, Some(original));
        let mut substituted = record.clone();
        substituted.process_identity.as_mut().unwrap().start_token = "replacement-kernel".into();
        assert_eq!(
            owner.settle_browser_activity_resource(&substituted),
            Err(BrowserIdleRetirementStoreError::Conflict)
        );
        assert_eq!(
            owner.browser_activity_records().unwrap(),
            vec![record.clone()]
        );
        owner.settle_browser_activity_resource(&record).unwrap();
        drop(owner);
        let mut restarted = fixture.open(false);
        let retained = restarted.browser_activity_records().unwrap().remove(0);
        assert!(retained.original_ended);
        assert!(
            restarted
                .browser_operation_custody()
                .unwrap()
                .activities
                .is_empty(),
            "completed activity leaked into live operation setup"
        );
        assert!(!retained.acknowledged);
        assert_eq!(retained.process_identity, record.process_identity);
        assert_eq!(
            restarted.acknowledge_browser_activity(&id),
            Err(BrowserIdleRetirementStoreError::Conflict)
        );
        assert_eq!(
            restarted.claim_idle_retirement(&intent, &state).unwrap(),
            BrowserIdleRetirementAdmission::New
        );
    }

    fn setup(
        store: &mut BrowserSessionSqliteStore,
    ) -> (
        BrowserSessionState,
        BrowserIdleRetirementIntent,
        RemoteViewIdleRetirementReceipt,
    ) {
        setup_with_identity(store, None)
    }

    fn setup_with_identity(
        store: &mut BrowserSessionSqliteStore,
        process_identity: Option<RecordedProcessIdentity>,
    ) -> (
        BrowserSessionState,
        BrowserIdleRetirementIntent,
        RemoteViewIdleRetirementReceipt,
    ) {
        let f: Value = serde_json::from_str(include_str!(
            "../../../docs/dev/contracts/remote-view-application-r3.v1.fixture.json"
        ))
        .unwrap();
        let assignment: RemoteViewAssignmentRecord =
            serde_json::from_value(f["assignment"].clone()).unwrap();
        let initial = store.load_session_state().unwrap();
        let launch = BrowserLaunchIntent {
            intent_id: uuid::Uuid::new_v4().to_string(),
            profile_id: "profile-a".into(),
            assignment: assignment.clone(),
        };
        store.admit_launch_intent(&launch, &initial).unwrap();
        let process = BrowserLaunch {
            process_identity: process_identity.clone(),
            browser_id: "browser-a".into(),
            pid: 42,
            cdp_endpoint: "http://127.0.0.1:9222".into(),
            desktop: Some(RemoteViewFixedDesktop {
                desktop_id: assignment.desktop_id.clone(),
                generation: assignment.generation,
                friendly_route_label: "fixture".into(),
            }),
        };
        store.observe_launch_intent(&launch, &process).unwrap();
        let mut state = initial.clone();
        state.browsers.insert(
            "browser-a".into(),
            ManagedBrowserInstance {
                id: process.browser_id,
                profile_id: "profile-a".into(),
                pid: process.pid,
                cdp_endpoint: process.cdp_endpoint,
                desktop: process.desktop,
                active_session_ids: vec![],
            },
        );
        for id in ["tab-a", "tab-b"] {
            state.tabs.insert(
                id.into(),
                ManagedBrowserTab {
                    id: id.into(),
                    target_id: format!("target-{id}"),
                    browser_id: "browser-a".into(),
                    session_id: "session-a".into(),
                    created_at_ms: 1,
                    last_activity_at_ms: 1,
                },
            );
        }
        store
            .publish_launch_intent(&launch, &initial, &state)
            .unwrap();
        let provider = serde_json::from_value(json!({"schemaVersion":1,"assignment":assignment,
            "target":f["assignmentObservation"]["target"],"idempotencyKey":"close-one","expectedRevision":0,
            "expectedRetirement":{"schemaVersion":1,"desktopId":assignment.desktop_id,"generation":assignment.generation,"routes":[],"sessions":[]}})).unwrap();
        let mut intent = BrowserIdleRetirementIntent::new(
            "11111111-1111-4111-8111-111111111111",
            provider,
            &state,
            &["browser-a".into()],
        )
        .unwrap();
        let prepared = serde_json::from_value(json!({"schemaVersion":1,"target":f["assignmentObservation"]["target"],
            "readinessScope":"native_admission","state":"prepared","fence":{"schema_version":1,"installation_id":"0123456789abcdef",
                "config_hash":"a".repeat(64),"slot":2,"generation":19,"operation_id":"5deb7e63650d881f18b5d68f85ec45bcd7523255499618982a3c2995400637cc","revision":1}})).unwrap();
        intent.scopes[0].process_identity = process_identity;
        (state, intent, prepared)
    }

    #[test]
    fn retirement_claim_binds_original_kernel_identity_inside_its_transaction() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let original = RecordedProcessIdentity {
            pid: 42,
            start_token: "linux:boot:original".into(),
            executable_path: Some("/synthetic/chrome".into()),
            browser_family: None,
        };
        let (state, intent, _) = setup_with_identity(&mut store, Some(original.clone()));
        intent.matches_baseline(&state).unwrap();
        let mut replacement = intent.clone();
        replacement.scopes[0]
            .process_identity
            .as_mut()
            .unwrap()
            .start_token = "linux:boot:replacement".into();
        assert_eq!(
            store
                .claim_idle_retirement(&replacement, &state)
                .unwrap_err(),
            BrowserIdleRetirementStoreError::Conflict
        );
        let mut missing = intent.clone();
        missing.scopes[0].process_identity = None;
        assert_eq!(
            store.claim_idle_retirement(&missing, &state).unwrap_err(),
            BrowserIdleRetirementStoreError::Conflict
        );
        assert!(store.idle_retirement_records().unwrap().is_empty());
        store.claim_idle_retirement(&intent, &state).unwrap();
        assert_eq!(
            reject_profile_metadata_mutation(store.remote_view_mutation_connection(), "profile-a"),
            Err(Error::Conflict)
        );
        assert!(reject_profile_metadata_mutation(
            store.remote_view_mutation_connection(),
            "unrelated-profile"
        )
        .is_ok());
        drop(store);
        let mut restarted = fixture.open(false);
        let retained = restarted.idle_retirement_records().unwrap();
        assert_eq!(
            retained[0].intent.scopes[0].process_identity,
            Some(original)
        );
        assert_eq!(
            restarted
                .claim_idle_retirement(&replacement, &state)
                .unwrap_err(),
            BrowserIdleRetirementStoreError::Conflict
        );
        assert_eq!(restarted.idle_retirement_records().unwrap(), retained);
    }

    #[test]
    fn sqlite_idle_retirement_blocks_conflicting_writers_but_allows_unrelated_progress() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let (baseline, intent, _) = setup(&mut owner);
        owner.claim_idle_retirement(&intent, &baseline).unwrap();
        let mut peer = fixture.open(false);
        let mut erased = baseline.clone();
        erased.tabs.remove("tab-a");
        assert!(
            peer.compare_and_save_session_state(&baseline, &erased)
                .is_err(),
            "ordinary publication must not bypass an unresolved close operation"
        );
        assert_eq!(owner.load_session_state().unwrap(), baseline);
        let recovery = BrowserLaunchIntent {
            intent_id: "55555555-5555-4555-8555-555555555555".into(),
            profile_id: "profile-a".into(),
            assignment: intent.provider.assignment.clone(),
        };
        assert!(
            peer.admit_recovery_launch_intent(
                &recovery,
                &baseline,
                &baseline.browsers["browser-a"]
            )
            .is_err(),
            "a competing recovery must not borrow a profile with unresolved retirement custody"
        );
        assert!(peer.unpublished_launch_records().unwrap().is_empty());
        let mut unrelated = baseline.clone();
        unrelated.next_session_sequence += 1;
        peer.compare_and_save_session_state(&baseline, &unrelated)
            .unwrap();
        assert_eq!(owner.load_session_state().unwrap(), unrelated);
        let mut other_assignment = intent.provider.assignment.clone();
        other_assignment.assignment_id = "assignment-other".into();
        other_assignment.desktop_id = "66666666-6666-4666-8666-666666666666".into();
        let launch = BrowserLaunchIntent {
            intent_id: "77777777-7777-4777-8777-777777777777".into(),
            profile_id: "profile-b".into(),
            assignment: other_assignment,
        };
        assert_eq!(
            peer.admit_launch_intent(&launch, &unrelated).unwrap(),
            LaunchCustodyAdmission::New
        );
        let process = BrowserLaunch {
            process_identity: None,
            browser_id: "browser-b".into(),
            pid: 43,
            cdp_endpoint: "http://127.0.0.1:9223".into(),
            desktop: Some(RemoteViewFixedDesktop {
                desktop_id: launch.assignment.desktop_id.clone(),
                generation: launch.assignment.generation,
                friendly_route_label: "other".into(),
            }),
        };
        peer.observe_launch_intent(&launch, &process).unwrap();
        let mut published = unrelated.clone();
        published.browsers.insert(
            "browser-b".into(),
            ManagedBrowserInstance {
                id: process.browser_id,
                profile_id: "profile-b".into(),
                pid: process.pid,
                cdp_endpoint: process.cdp_endpoint,
                desktop: process.desktop,
                active_session_ids: vec![],
            },
        );
        peer.publish_launch_intent(&launch, &unrelated, &published)
            .unwrap();
        assert_eq!(owner.load_session_state().unwrap(), published);
        assert_eq!(owner.idle_retirement_records().unwrap()[0].intent, intent);
    }

    #[test]
    fn sqlite_idle_retirement_and_recovery_admissions_exclude_each_other() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let (baseline, intent, _) = setup(&mut owner);
        let recovery = BrowserLaunchIntent {
            intent_id: "55555555-5555-4555-8555-555555555555".into(),
            profile_id: "profile-a".into(),
            assignment: intent.provider.assignment.clone(),
        };
        let mut peer = fixture.open(false);
        peer.admit_recovery_launch_intent(&recovery, &baseline, &baseline.browsers["browser-a"])
            .unwrap();
        assert_eq!(owner.claim_idle_retirement(&intent, &baseline).unwrap_err(),
            BrowserIdleRetirementStoreError::Conflict,
            "retirement must observe an already admitted competing launch under its own transaction");
        assert!(owner.idle_retirement_records().unwrap().is_empty());
        for _ in 0..8 {
            let fixture = Fixture::new();
            let mut owner = fixture.open(true);
            let (baseline, intent, _) = setup(&mut owner);
            let recovery = BrowserLaunchIntent {
                assignment: intent.provider.assignment.clone(),
                ..recovery.clone()
            };
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
            let mut threads = Vec::new();
            for retiring in [true, false] {
                let path = fixture.0.join("runtime.sqlite3");
                let baseline = baseline.clone();
                let intent = intent.clone();
                let recovery = recovery.clone();
                let barrier = barrier.clone();
                threads.push(std::thread::spawn(move || {
                    let connection = Connection::open(path).unwrap();
                    connection
                        .busy_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                    let mut store =
                        BrowserSessionSqliteStore::launch_custody_fixture(connection, false)
                            .unwrap();
                    barrier.wait();
                    if retiring {
                        match store.claim_idle_retirement(&intent, &baseline) {
                            Ok(BrowserIdleRetirementAdmission::New) => true,
                            Err(BrowserIdleRetirementStoreError::Conflict) => false,
                            other => panic!("unexpected retirement admission: {other:?}"),
                        }
                    } else {
                        match store.admit_recovery_launch_intent(
                            &recovery,
                            &baseline,
                            &baseline.browsers["browser-a"],
                        ) {
                            Ok(LaunchCustodyAdmission::New) => true,
                            Err(LaunchCustodyStoreError::Conflict) => false,
                            other => panic!("unexpected recovery admission: {other:?}"),
                        }
                    }
                }));
            }
            barrier.wait();
            let admitted = threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .filter(|admitted| *admitted)
                .count();
            assert_eq!(
                admitted, 1,
                "one original profile cannot admit both operations"
            );
            assert_eq!(
                owner.idle_retirement_records().unwrap().len()
                    + owner.unpublished_launch_records().unwrap().len(),
                1
            );
        }
    }

    #[test]
    fn sqlite_idle_retirement_publication_requires_evidence_for_idle_closed_marker() {
        let fixture = Fixture::new();
        let mut owner = fixture.open(true);
        let (baseline, intent, prepared) = setup(&mut owner);
        owner.claim_idle_retirement(&intent, &baseline).unwrap();
        let admitted = owner
            .browser_operation_custody()
            .unwrap()
            .retirements
            .pop()
            .unwrap();
        let mut started = admitted.clone();
        started.begin_preparation().unwrap();
        owner.update_idle_retirement(&admitted, &started).unwrap();
        let mut ready = started.clone();
        ready.record_prepared(prepared).unwrap();
        owner.update_idle_retirement(&started, &ready).unwrap();
        let mut invented = baseline.clone();
        invented
            .idle_closed_browsers
            .insert("browser-a".into(), 100);
        assert!(owner.publish_idle_retirement_state(&baseline, &invented, std::slice::from_ref(&intent.id)).is_err(),
            "a prepared fence cannot invent browser closure without an attempted and settled effect");
        assert_eq!(owner.load_session_state().unwrap(), baseline);
        assert_eq!(owner.idle_retirement_records().unwrap(), vec![ready]);
    }

    #[test]
    fn sqlite_idle_retirement_concurrent_claim_has_one_effect_admission() {
        let fixture = Fixture::new();
        let mut initial = fixture.open(true);
        let (baseline, intent, _) = setup(&mut initial);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let mut threads = vec![];
        for _ in 0..2 {
            let path = fixture.0.join("runtime.sqlite3");
            let expected = baseline.clone();
            let intent = intent.clone();
            let barrier = barrier.clone();
            threads.push(std::thread::spawn(move || {
                let connection = Connection::open(path).unwrap();
                connection
                    .busy_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                let mut store =
                    BrowserSessionSqliteStore::launch_custody_fixture(connection, false).unwrap();
                barrier.wait();
                store.claim_idle_retirement(&intent, &expected).unwrap()
            }));
        }
        barrier.wait();
        let results = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            results
                .iter()
                .filter(|result| **result == BrowserIdleRetirementAdmission::New)
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(result, BrowserIdleRetirementAdmission::Existing(_)))
                .count(),
            1
        );
        assert_eq!(initial.idle_retirement_records().unwrap().len(), 1);
    }

    #[test]
    fn sqlite_idle_retirement_failed_claim_does_not_promote_reader_version() {
        let fixture = Fixture::new();
        let mut store = fixture.open(true);
        let (baseline, intent, _) = setup(&mut store);
        store
            .remote_view_mutation_connection()
            .execute_batch(
                "CREATE TRIGGER reject_idle_custody BEFORE INSERT ON state_documents
             WHEN NEW.kind='browser_idle_retirement_custody'
             BEGIN SELECT RAISE(ABORT,'fixture'); END;",
            )
            .unwrap();
        assert_eq!(
            store.claim_idle_retirement(&intent, &baseline).unwrap_err(),
            BrowserIdleRetirementStoreError::Unavailable
        );
        assert!(store.idle_retirement_records().unwrap().is_empty());
        assert_eq!(store.load_session_state().unwrap(), baseline);
        store
            .remote_view_mutation_connection()
            .execute_batch("DROP TRIGGER reject_idle_custody")
            .unwrap();
        assert_eq!(
            store.claim_idle_retirement(&intent, &baseline).unwrap(),
            BrowserIdleRetirementAdmission::New
        );
    }

    #[test]
    fn sqlite_idle_retirement_custody_cas_restart_and_atomic_publication() {
        let fixture = Fixture::new();
        let mut first = fixture.open(true);
        let (baseline, intent, prepared) = setup(&mut first);
        assert_eq!(
            first.claim_idle_retirement(&intent, &baseline).unwrap(),
            BrowserIdleRetirementAdmission::New
        );
        let mut peer = fixture.open(false);
        assert!(matches!(
            peer.claim_idle_retirement(&intent, &baseline).unwrap(),
            BrowserIdleRetirementAdmission::Existing(_)
        ));
        let mut conflicting = intent.clone();
        conflicting.id = uuid::Uuid::new_v4().to_string();
        conflicting.provider.idempotency_key = "another-close".into();
        assert_eq!(
            peer.claim_idle_retirement(&conflicting, &baseline)
                .unwrap_err(),
            BrowserIdleRetirementStoreError::Conflict
        );
        let admitted = first.idle_retirement_records().unwrap().pop().unwrap();
        let mut started = admitted.clone();
        started.begin_preparation().unwrap();
        first.update_idle_retirement(&admitted, &started).unwrap();
        peer.update_idle_retirement(&admitted, &started).unwrap();
        let mut stale = started.clone();
        stale.defer_preparation().unwrap();
        assert_eq!(
            peer.update_idle_retirement(&admitted, &stale).unwrap_err(),
            BrowserIdleRetirementStoreError::Conflict
        );
        let mut ready = started.clone();
        ready.record_prepared(prepared.clone()).unwrap();
        first.update_idle_retirement(&started, &ready).unwrap();
        let effect = BrowserIdleRetirementEffect::CloseTab {
            browser_id: "browser-a".into(),
            tab_id: "tab-a".into(),
            target_id: "target-tab-a".into(),
        };
        let mut attempted = ready.clone();
        assert_eq!(
            attempted.begin_effect(effect.clone()).unwrap(),
            BrowserIdleRetirementEffectAdmission::New
        );
        first.update_idle_retirement(&ready, &attempted).unwrap();
        let mut closed = baseline.clone();
        closed.tabs.remove("tab-a");
        assert!(first
            .publish_idle_retirement_state(&baseline, &closed, std::slice::from_ref(&intent.id))
            .is_err());
        assert_eq!(peer.load_session_state().unwrap(), baseline);
        drop(first);
        let mut restarted = fixture.open(false);
        assert_eq!(
            restarted.idle_retirement_records().unwrap(),
            vec![attempted.clone()]
        );
        let mut settled = attempted.clone();
        settled.settle_effect(&effect).unwrap();
        restarted
            .update_idle_retirement(&attempted, &settled)
            .unwrap();
        let mut forged_publication = settled.clone();
        forged_publication.record_publication(&closed).unwrap();
        assert!(restarted
            .update_idle_retirement(&settled, &forged_publication)
            .is_err());
        assert!(restarted
            .publish_idle_retirement_state(&baseline, &baseline, std::slice::from_ref(&intent.id))
            .is_err());
        assert_eq!(peer.load_session_state().unwrap(), baseline);
        // Fail after the session write, at the custody write. Both documents
        // must roll back so another process cannot observe a partial publish.
        restarted
            .remote_view_mutation_connection()
            .execute_batch(
                "CREATE TRIGGER reject_idle_publication BEFORE INSERT ON state_documents
                 WHEN NEW.kind='browser_idle_retirement_custody'
                 BEGIN SELECT RAISE(ABORT,'fixture'); END;",
            )
            .unwrap();
        assert_eq!(
            restarted
                .publish_idle_retirement_state(
                    &baseline,
                    &closed,
                    std::slice::from_ref(&intent.id),
                )
                .unwrap_err(),
            BrowserIdleRetirementStoreError::Unavailable
        );
        assert_eq!(peer.load_session_state().unwrap(), baseline);
        assert_eq!(peer.idle_retirement_records().unwrap(), vec![settled]);
        restarted
            .remote_view_mutation_connection()
            .execute_batch("DROP TRIGGER reject_idle_publication")
            .unwrap();
        restarted
            .publish_idle_retirement_state(&baseline, &closed, std::slice::from_ref(&intent.id))
            .unwrap();
        assert_eq!(peer.load_session_state().unwrap(), closed);
        assert!(closed.tabs.contains_key("tab-b"));
        let published = peer.idle_retirement_records().unwrap().pop().unwrap();
        assert!(published.published_state_digest.is_some());
        let mut value = serde_json::to_value(prepared).unwrap();
        value["state"] = json!("completed");
        let mut completed = published.clone();
        completed
            .record_completed(serde_json::from_value(value).unwrap())
            .unwrap();
        restarted
            .update_idle_retirement(&published, &completed)
            .unwrap();
        assert!(peer.idle_retirement_records().unwrap()[0].is_terminal());
    }
}
