//! Bounded reads and writes for one page action.
//!
//! A click names one task. Everything here reads or writes the rows that task
//! needs and never loads or saves the whole session. A caller falls back to the
//! full path when a function reports that it cannot decide from those rows.
use super::*;
use agent_browser_service_model::BrowserTaskOperation;
use session_records::Identity;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

const DOCUMENT: &str = "document";

/// One stored record to replace, with the value it must still have.
pub(crate) struct RowEdit {
    pub(crate) collection: &'static str,
    pub(crate) key: String,
    pub(crate) expected: Option<String>,
    pub(crate) next: String,
}

/// Records are stored compactly with sorted keys, as `Value` writes them.
pub(crate) fn stored_json(record: &impl Serialize) -> Result<String, String> {
    serde_json::to_value(record)
        .map(|value| value.to_string())
        .map_err(|error| format!("browser_session_record_serialize_failed:{error}"))
}

fn record<T: DeserializeOwned>(json: &str, collection: &str) -> Result<T, String> {
    serde_json::from_str(json).map_err(|_| format!("browser_session_record_invalid:{collection}"))
}

fn set<T: DeserializeOwned>(
    map: &mut std::collections::BTreeMap<String, T>,
    key: &str,
    json: Option<&str>,
) -> Result<(), String> {
    match json {
        Some(json) => map.insert(key.into(), record(json, key)?),
        None => map.remove(key),
    };
    Ok(())
}

/// Apply one changed row. `false` means only a full read can apply it.
fn apply_row(
    state: &mut BrowserSessionState,
    (collection, owner, key): &Identity,
    json: Option<&str>,
) -> Result<bool, String> {
    macro_rules! maps {
        ($($name:literal => $field:ident),* $(,)?) => {
            match collection.as_str() {
                $($name => set(&mut state.$field, key, json)?,)*
                _ => return Ok(false),
            }
        };
    }
    macro_rules! fields {
        ($($name:literal => $field:ident),* $(,)?) => {
            match key.as_str() {
                $($name => state.$field = json.map(|json| record(json, key)).transpose()?.unwrap_or_default(),)*
                _ => return Ok(false),
            }
        };
    }
    if collection == "field" {
        fields! {
            "schemaVersion" => schema_version,
            "retentionPolicy" => retention_policy,
            "lastRemoteViewDesktopId" => last_remote_view_desktop_id,
            "nextSessionSequence" => next_session_sequence,
            "nextDisposableSequence" => next_disposable_sequence,
            "sharedBrowserIds" => shared_browser_ids,
            "leaveOpenSessionIds" => leave_open_session_ids,
            "normalExpiryTabIds" => normal_expiry_tab_ids,
        }
        return Ok(true);
    }
    if collection == session_records::ACTIONS {
        if key.is_empty() {
            if json.is_some() {
                state.task_operations.entry(owner.clone()).or_default();
            } else if state
                .task_operations
                .get(owner)
                .is_some_and(|rows| rows.is_empty())
            {
                state.task_operations.remove(owner);
            }
            return Ok(true);
        }
        let rows = state.task_operations.entry(owner.clone()).or_default();
        set(rows, key, json)?;
        // An emptied task keeps no entry, as a full load would show.
        if rows.is_empty() {
            state.task_operations.remove(owner);
        }
        return Ok(true);
    }
    if !owner.is_empty() {
        return Ok(false);
    }
    maps! {
        "profileOperationIds" => profile_operation_ids,
        "hostedContinuity" => hosted_continuity,
        "appBrowserAttachments" => app_browser_attachments,
        "attachedTaskTargets" => attached_task_targets,
        "hostBindings" => host_bindings,
        "expiryObservations" => expiry_observations,
        "browsers" => browsers,
        "adoptedBrowserProcessIdentities" => adopted_browser_process_identities,
        "profileExecutables" => profile_executables,
        "idleClosedBrowsers" => idle_closed_browsers,
        "remoteViewPresentations" => remote_view_presentations,
        "remoteViewTabHandoffs" => remote_view_tab_handoffs,
        "managedTabRequests" => managed_tab_requests,
        "sessions" => sessions,
        "retentionClaims" => retention_claims,
        "disposableProfiles" => disposable_profiles,
        "tabs" => tabs,
        "tabLifetimes" => tab_lifetimes,
        "tabLifetimePolicySources" => tab_lifetime_policy_sources,
        "tabMetadata" => tab_metadata,
        "pendingHumanTabs" => pending_human_tabs,
    }
    Ok(true)
}

/// Retention can leave ordinal gaps. Replace the affected suffix by position
/// so a cursor sampled just before a snapshot can safely replay the same delta.
struct HistorySuffix {
    collection: String,
    owner: String,
    prefix: usize,
    rows: Vec<String>,
}

impl HistorySuffix {
    fn read(
        db: &Connection,
        collection: String,
        owner: String,
        first: i64,
    ) -> Result<Self, String> {
        let failed = |error| format!("browser_session_history_read_failed:{error}");
        let prefix = db.query_row(
            "SELECT count(*) FROM session_history_rows WHERE collection=?1 AND owner=?2 AND ordinal<?3",
            rusqlite::params![collection,owner,first], |row| row.get::<_, i64>(0)).map_err(failed)?;
        let prefix = usize::try_from(prefix).map_err(|_| "session_history_prefix_invalid")?;
        let rows = db.prepare_cached(
            "SELECT json FROM session_history_rows WHERE collection=?1 AND owner=?2 AND ordinal>=?3 ORDER BY ordinal")
            .map_err(failed)?.query_map(rusqlite::params![collection,owner,first], |row| row.get(0))
            .map_err(failed)?.collect::<Result<_,_>>().map_err(failed)?;
        Ok(Self {
            collection,
            owner,
            prefix,
            rows,
        })
    }

    fn replace<T: DeserializeOwned>(&self, items: &mut Vec<T>) -> Result<bool, String> {
        if items.len() < self.prefix {
            return Ok(false);
        }
        items.truncate(self.prefix);
        for json in &self.rows {
            items.push(record(json, &self.collection)?);
        }
        Ok(true)
    }

    fn apply(&self, state: &mut BrowserSessionState) -> Result<bool, String> {
        match self.collection.as_str() {
            "navigationHistory" => self.replace(&mut state.navigation_history),
            "navigationDailySummaries" => self.replace(&mut state.navigation_daily_summaries),
            "sessionHistory" => self.replace(&mut state.session_history),
            "tabHistory" => self.replace(&mut state.tab_history),
            "historyCompactionEvents" => self.replace(&mut state.history_compaction_events),
            "taskArtifactReferences" => self.replace(
                state
                    .task_artifact_references
                    .entry(self.owner.clone())
                    .or_default(),
            ),
            _ => Ok(false),
        }
    }
}

/// Changes since a cursor, ready to apply to a state that was current then.
pub(crate) struct StateChanges {
    pub(crate) cursor: i64,
    pub(crate) catalog: Option<BrowserProfileCatalog>,
    policies: Option<agent_browser_service_model::BrowserHostPolicies>,
    history: Vec<HistorySuffix>,
    rows: Vec<(Identity, Option<String>)>,
}

impl StateChanges {
    /// On `false` or an error the state may be part applied and must be reloaded.
    pub(crate) fn apply(&self, state: &mut BrowserSessionState) -> Result<bool, String> {
        for suffix in &self.history {
            if !suffix.apply(state)? {
                return Ok(false);
            }
        }
        for (id, json) in &self.rows {
            if !apply_row(state, id, json.as_deref())? {
                return Ok(false);
            }
        }
        if let Some(policies) = &self.policies {
            state.host_policies.clone_from(policies);
        }
        Ok(true)
    }
}

impl BrowserSessionSqliteStore {
    fn snapshot<T>(
        &self,
        read: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let failed = |error| format!("browser_session_records_read_failed:{error}");
        let transaction = self.connection.unchecked_transaction().map_err(failed)?;
        let result = read(&transaction)?;
        transaction.commit().map_err(failed)?;
        Ok(result)
    }

    /// Sample before a full read. Applying a change twice is harmless.
    pub(crate) fn change_cursor(&self) -> Result<i64, String> {
        session_records::cursor(&self.connection)
    }

    /// `None` means the log no longer reaches back to `cursor`, or that the
    /// shape of the stored state changed.
    pub(crate) fn changes_since(&self, cursor: i64) -> Result<Option<StateChanges>, String> {
        self.snapshot(|db| {
            let Some((latest, ids)) = session_records::changed(db, cursor)? else {
                return Ok(None);
            };
            let mut changes = StateChanges {
                cursor: latest,
                catalog: None,
                policies: None,
                rows: Vec::new(),
                history: Vec::new(),
            };
            let mut history = std::collections::BTreeMap::new();
            for id in ids {
                if id.0 == DOCUMENT {
                    if id.2 != PROFILE_CATALOG_DOCUMENT {
                        return Ok(None);
                    }
                    changes.catalog = Some(load_document(
                        db,
                        PROFILE_CATALOG_DOCUMENT,
                        BROWSER_PROFILE_CATALOG_SCHEMA_V1,
                    )?);
                } else if session_records::is_history(&id.0) {
                    let ordinal =
                        id.2.parse::<i64>()
                            .map_err(|_| "session_history_ordinal_invalid")?;
                    let first = history.entry((id.0, id.1)).or_insert(ordinal);
                    *first = (*first).min(ordinal);
                } else if id.0 == "hostPolicies" {
                    if changes.policies.is_none() {
                        changes.policies = Some(host_policies(db)?);
                    }
                } else {
                    let json = session_records::get(db, &id.0, &id.1, &id.2)?;
                    changes.rows.push((id, json));
                }
            }
            for ((collection, owner), first) in history {
                changes
                    .history
                    .push(HistorySuffix::read(db, collection, owner, first)?);
            }
            Ok(Some(changes))
        })
    }

    /// Identity for mode inspection and command admission only. Authorization
    /// still requires the worker's independent policy and control checks.
    pub(crate) fn load_task_identity(&self, task: &str) -> Result<LiveSessionState, String> {
        self.snapshot(|db| task_identity(db, task).map(LiveSessionState))
    }

    /// The live records that decide whether one task may act: its browser, the
    /// peers for hosted reconnects, and tabs and links for desktop control.
    /// Actions and history are absent. Do not infer other tasks' absence.
    pub(crate) fn load_task_scope(&self, task: &str) -> Result<LiveSessionState, String> {
        self.snapshot(|db| task_scope(db, task).map(LiveSessionState))
    }

    /// Transport address of one live task: its session name and profile.
    pub(crate) fn task_address(&self, task: &str) -> Result<Option<(String, String)>, String> {
        let row = session_records::get(&self.connection, "sessions", "", task)?;
        row.map(|json| {
            let task: agent_browser_service_model::ManagedBrowserSession =
                record(&json, "sessions")?;
            Ok((task.name, task.profile_id))
        })
        .transpose()
    }

    pub(super) fn stored_browser(
        &self,
        browser: &str,
    ) -> Result<Option<agent_browser_service_model::ManagedBrowserInstance>, String> {
        session_records::get(&self.connection, "browsers", "", browser)?
            .map(|json| record(&json, "browsers"))
            .transpose()
    }

    /// One active or archived action, unless its receipt has expired.
    pub(crate) fn recorded_task_operation(
        &self,
        task: &str,
        request: &str,
    ) -> Result<Option<BrowserTaskOperation>, String> {
        self.snapshot(|db| recorded_action(db, task, request))
    }

    /// Replace a few live records if each is unchanged. `false` leaves the
    /// store untouched, so the caller can merge through the full path.
    pub(crate) fn publish_rows(&mut self, edits: &[RowEdit]) -> Result<bool, String> {
        self.write_rows(|db| replace_rows(db, edits))
    }

    /// One immediate transaction. Only `Ok(true)` commits.
    pub(crate) fn write_rows(
        &mut self,
        write: impl FnOnce(&Connection) -> Result<bool, String>,
    ) -> Result<bool, String> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("browser_session_mutation_begin_failed:{error}"))?;
        if !write(&transaction)? {
            return Ok(false);
        }
        transaction
            .commit()
            .map_err(|error| format!("browser_session_mutation_commit_failed:{error}"))?;
        Ok(true)
    }
}

pub(crate) fn active_action(
    db: &Connection,
    task: &str,
    request: &str,
) -> Result<Option<BrowserTaskOperation>, String> {
    session_records::get(db, session_records::ACTIONS, task, request)?
        .map(|json| {
            serde_json::from_str(&json)
                .map_err(|_| "browser_task_operation_document_invalid".to_string())
        })
        .transpose()
        .and_then(|row: Option<BrowserTaskOperation>| {
            if row
                .as_ref()
                .is_some_and(|row| row.task_id != task || row.request_id != request)
            {
                return Err("browser_task_operation_identity_conflict".into());
            }
            Ok(row)
        })
}

/// The original with its retention fence. The caller holds one transaction.
pub(crate) fn recorded_action(
    db: &Connection,
    task: &str,
    request: &str,
) -> Result<Option<BrowserTaskOperation>, String> {
    let original = match active_action(db, task, request)? {
        Some(active) => Some(active),
        None => task_operation_archive::archived(db, task, request)?,
    };
    crate::native::browser_task_operation_retention::check(db, task, request, original.is_some())?;
    Ok(original)
}

pub(crate) fn put_action(db: &Connection, row: &BrowserTaskOperation) -> Result<(), String> {
    session_records::put(
        db,
        session_records::ACTIONS,
        &row.task_id,
        &row.request_id,
        &stored_json(row)?,
    )
}

/// An unfinished retirement can fence any record of its browsers and profiles.
/// The full path knows the exact rules, so leave the save to it.
pub(crate) fn replace_rows(db: &Connection, edits: &[RowEdit]) -> Result<bool, String> {
    if edits.is_empty() {
        return Ok(true);
    }
    let fenced: bool = db
        .query_row("SELECT EXISTS(SELECT 1 FROM open_retirements)", [], |row| {
            row.get(0)
        })
        .map_err(|error| format!("browser_session_records_read_failed:{error}"))?;
    if fenced {
        return Ok(false);
    }
    compare_and_replace(db, edits)
}

/// Only timestamps of existing sessions and tabs can change here. If
/// retirement is active, validate its actual scope before publishing.
pub(crate) fn replace_activity(db: &Connection, edits: &[RowEdit]) -> Result<bool, String> {
    if edits.is_empty() {
        return Ok(true);
    }
    let fenced: bool = db
        .query_row("SELECT EXISTS(SELECT 1 FROM open_retirements)", [], |r| {
            r.get(0)
        })
        .map_err(|error| format!("browser_session_records_read_failed:{error}"))?;
    if fenced {
        let mut before = BrowserSessionState::default();
        for edit in edits {
            if !matches!(edit.collection, "sessions" | "tabs") {
                return Ok(false);
            }
            load_row(db, &mut before, edit.collection, &edit.key)?;
        }
        let browsers: BTreeSet<_> = before
            .sessions
            .values()
            .map(|s| s.browser_id.clone())
            .chain(before.tabs.values().map(|t| t.browser_id.clone()))
            .collect();
        for id in browsers {
            load_row(db, &mut before, "browsers", &id)?;
            if !before.browsers.contains_key(&id) {
                return Ok(false);
            }
        }
        let mut after = before.clone();
        for edit in edits {
            apply_row(
                &mut after,
                &(edit.collection.into(), String::new(), edit.key.clone()),
                Some(&edit.next),
            )?;
        }
        if super::super::browser_idle_retirement_store::check_activity_rows(db, &before, &after)
            .is_err()
        {
            return Ok(false);
        }
    }
    compare_and_replace(db, edits)
}

fn compare_and_replace(db: &Connection, edits: &[RowEdit]) -> Result<bool, String> {
    for edit in edits {
        if session_records::get(db, edit.collection, "", &edit.key)? != edit.expected {
            return Ok(false);
        }
    }
    for edit in edits {
        // A source row can guard an expiry observation without changing.
        if edit.expected.as_ref() != Some(&edit.next) {
            session_records::put(db, edit.collection, "", &edit.key, &edit.next)?;
        }
    }
    Ok(true)
}

fn host_policies(
    db: &Connection,
) -> Result<agent_browser_service_model::BrowserHostPolicies, String> {
    match session_records::collection(db, "hostPolicies")? {
        Some(value) => serde_json::from_value(value)
            .map_err(|_| "browser_session_record_invalid:hostPolicies".into()),
        None => Ok(Default::default()),
    }
}

pub(in crate::native) fn load_row(
    db: &Connection,
    state: &mut BrowserSessionState,
    collection: &str,
    key: &str,
) -> Result<(), String> {
    if let Some(json) = session_records::get(db, collection, "", key)? {
        let id = (collection.into(), String::new(), key.into());
        apply_row(state, &id, Some(&json))?;
    }
    Ok(())
}

pub(crate) fn task_identity(db: &Connection, task: &str) -> Result<BrowserSessionState, String> {
    let mut state = task_browser(db, task)?;
    if let Some(tab) = state
        .sessions
        .get(task)
        .and_then(|session| session.current_tab_id.clone())
    {
        load_row(db, &mut state, "tabs", &tab)?;
    }
    Ok(state)
}

fn task_browser(db: &Connection, task: &str) -> Result<BrowserSessionState, String> {
    let mut state = BrowserSessionState::default();
    load_row(db, &mut state, "field", "sharedBrowserIds")?;
    load_row(db, &mut state, "sessions", task)?;
    let Some(session) = state.sessions.get(task) else {
        return Ok(state);
    };
    let browser = session.browser_id.clone();
    for collection in [
        "browsers",
        "appBrowserAttachments",
        "adoptedBrowserProcessIdentities",
    ] {
        load_row(db, &mut state, collection, &browser)?;
    }
    Ok(state)
}

fn task_scope(db: &Connection, task: &str) -> Result<BrowserSessionState, String> {
    let mut state = task_browser(db, task)?;
    let Some(session) = state.sessions.get(task) else {
        return Ok(state);
    };
    let browser = session.browser_id.clone();
    let profile = session.profile_id.clone();
    load_row(db, &mut state, "idleClosedBrowsers", &browser)?;
    load_row(db, &mut state, "profileOperationIds", &profile)?;
    let desktop = state
        .browsers
        .get(&browser)
        .is_some_and(|b| b.desktop.is_some());
    // A reconnect can fence a whole browser. With no bindings anywhere
    // the covering index proves that no peer can impose that fence.
    let bound: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM session_records WHERE collection='hostBindings')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| format!("browser_session_records_read_failed:{error}"))?;
    if !desktop {
        if !bound {
            return Ok(state);
        }
        // Probe the binding keys only. A hosted browser elsewhere has
        // no authority over this browser.
        let peers = state.browsers.get(&browser).map(|b| &b.active_session_ids);
        let relevant: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM json_each(?1) p CROSS JOIN session_records b
             WHERE b.collection='hostBindings' AND b.owner='' AND b.key=p.value)",
                [stored_json(&peers)?],
                |row| row.get(0),
            )
            .map_err(|error| format!("browser_session_records_read_failed:{error}"))?;
        if !relevant && session_records::get(db, "hostBindings", "", task)?.is_none() {
            return Ok(state);
        }
    }
    state.host_policies = host_policies(db)?;
    // The browser lists its sessions, so a peer is read by key as well.
    let mut peers: BTreeSet<String> = BTreeSet::from([task.to_owned()]);
    if let Some(browser) = state.browsers.get(&browser) {
        peers.extend(browser.active_session_ids.iter().cloned());
    }
    for peer in &peers {
        if peer != task {
            load_row(db, &mut state, "sessions", peer)?;
        }
        load_row(db, &mut state, "hostBindings", peer)?;
        load_row(db, &mut state, "hostedContinuity", peer)?;
    }
    if let Some(desktop) = state
        .browsers
        .get(&browser)
        .and_then(|b| b.desktop.as_ref())
    {
        for (key, json) in session_records::desktop_bindings(db, &desktop.desktop_id, &browser)? {
            set(&mut state.remote_view_tab_handoffs, &key, Some(&json))?;
        }
    }
    Ok(state)
}

/// One long-lived connection for this process and database.
///
/// Opening a connection reads the header and schema again, and a commit through
/// any other connection empties its page cache. Page actions therefore share
/// this one. Each call holds the lock only for that store operation.
#[derive(Clone)]
pub(crate) struct SharedSessionStore(Arc<Mutex<BrowserSessionSqliteStore>>);

pub(in crate::native) type FileIdentity = (PathBuf, u64, u64);
static SHARED: Mutex<Option<(FileIdentity, SharedSessionStore)>> = Mutex::new(None);
thread_local! {
    static HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(in crate::native) fn file_identity(path: &Path) -> Result<FileIdentity, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("browser_runtime_database_read_only_unavailable:{error}"))?;
    if !metadata.file_type().is_file() {
        return Err("browser_runtime_database_read_only_invalid_type".into());
    }
    #[cfg(unix)]
    let (device, file) = {
        use std::os::unix::fs::MetadataExt;
        (metadata.dev(), metadata.ino())
    };
    #[cfg(not(unix))]
    let (device, file) = (0, 0);
    Ok((path.to_path_buf(), device, file))
}

impl SharedSessionStore {
    /// Reuse the actor's page cache for a control check or dispatch. The
    /// caller may hold the control lock, so never wait for the session mutex.
    pub(in crate::native) fn try_cached_control<T>(
        identity: &FileIdentity,
        run: &mut Option<impl FnOnce(&mut Connection) -> Result<T, String>>,
    ) -> Result<Option<T>, String> {
        if HELD.get() {
            return Ok(None);
        }
        let Some(shared) = SHARED.try_lock().ok().and_then(|cache| {
            cache
                .as_ref()
                .filter(|(key, _)| key == identity)
                .map(|(_, owner)| owner.clone())
        }) else {
            return Ok(None);
        };
        let Ok(mut store) = shared.0.try_lock() else {
            return Ok(None);
        };
        let db = store.remote_view_mutation_connection();
        if !db.is_autocommit() {
            return Ok(None);
        }
        run.take().ok_or("browser_control_update_missing")?(db).map(Some)
    }

    /// The default runtime database, which must exist. A replaced file gets a
    /// new connection.
    pub(crate) fn existing() -> Result<Self, String> {
        let path = BrowserSessionSqliteStore::default_sqlite_path()?;
        let identity = file_identity(&path)?;
        let mut shared = SHARED
            .lock()
            .map_err(|_| "browser_session_store_lock_poisoned")?;
        if let Some((_, store)) = shared.as_ref().filter(|(known, _)| *known == identity) {
            return Ok(store.clone());
        }
        let directory = path
            .parent()
            .ok_or("browser_session_service_directory_missing")?;
        let store = BrowserSessionSqliteStore::open(directory)?;
        let store = Self(Arc::new(Mutex::new(store)));
        *shared = Some((identity, store.clone()));
        Ok(store)
    }

    /// The same, creating or migrating the database first when needed.
    pub(crate) fn default_sqlite() -> Result<Self, String> {
        if !BrowserSessionSqliteStore::default_sqlite_path()?.exists() {
            BrowserSessionSqliteStore::default_sqlite()?;
        }
        Self::existing()
    }

    /// A cursor is meaningful only on the database that issued it. Check the
    /// actual cached connection too, since the same path can be reopened.
    pub(in crate::native) fn owns_database(&self, identity: &FileIdentity) -> bool {
        SHARED.try_lock().is_ok_and(|cache| {
            cache
                .as_ref()
                .is_some_and(|(known, owner)| known == identity && Arc::ptr_eq(&self.0, &owner.0))
        })
    }

    /// A private connection behind the same interface.
    pub(crate) fn separate(store: BrowserSessionSqliteStore) -> Self {
        Self(Arc::new(Mutex::new(store)))
    }

    /// Never wait for a browser, a client or this lock again inside `run`.
    pub(crate) fn with<T>(
        &self,
        run: impl FnOnce(&mut BrowserSessionSqliteStore) -> Result<T, String>,
    ) -> Result<T, String> {
        struct Release;
        impl Drop for Release {
            fn drop(&mut self) {
                HELD.set(false);
            }
        }
        if HELD.replace(true) {
            return Err("browser_session_store_reentered".into());
        }
        let _release = Release;
        let mut store = self
            .0
            .lock()
            .map_err(|_| "browser_session_store_lock_poisoned")?;
        run(&mut store)
    }
}

#[cfg(test)]
#[path = "browser_session_task_store_tests.rs"]
mod tests;
