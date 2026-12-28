//! Durable original-operation archive and live capacity policy in the runtime database.
//! All publications share the session writer transaction, so an archive failure
//! leaves both the original history and dispatch admission unchanged.
use super::{
    load_optional_document, save_document, BrowserSessionSqliteStore, SESSION_STATE_DOCUMENT,
};
use agent_browser_service_model::{BrowserSessionState, BrowserTaskOperation};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const POLICY_DOCUMENT: &str = "task_operation_capacity";
const POLICY_SCHEMA: &str = "agent-browser.task-operation-capacity.v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CapacityPolicy {
    pub(crate) initial_capacity: usize,
    pub(crate) extension_increment: usize,
    pub(crate) maximum_capacity: usize,
    /// Result lifetime for newly settled operations, including archived results.
    #[serde(
        default = "default_retry_window_ms",
        skip_serializing_if = "is_default_retry_window"
    )]
    pub(crate) retry_window_ms: u64,
    /// Per episode; live updates do not reset unresolved task input.
    #[serde(default = "default_login_steps")]
    pub(crate) maximum_login_steps: usize,
    /// Admission limit only; already completed artifact metadata is always retained.
    #[serde(default = "default_artifact_references")]
    pub(crate) maximum_artifact_references: usize,
    /// Live operational limits; released retention history is never discarded.
    #[serde(default = "default_retention_claims")]
    pub(crate) maximum_retention_claims: usize,
    #[serde(default = "default_popup_admissions")]
    pub(crate) maximum_popup_admissions: usize,
    /// Retained reconnect receipts are never evicted when this live limit changes.
    #[serde(default = "default_reconnect_requests")]
    pub(crate) maximum_reconnect_requests: usize,
    /// Global host admission uses system defaults, never a task override.
    #[serde(default = "default_runtime_lanes")]
    pub(crate) maximum_runtime_lanes: usize,
}
fn default_retry_window_ms() -> u64 {
    crate::native::browser_task_operation_retention::RETRY_WINDOW_MS
}
fn is_default_retry_window(window: &u64) -> bool {
    *window == default_retry_window_ms()
}
pub(crate) fn retry_window_ms(connection: &Connection, task: &str) -> Result<u64, String> {
    let config = configuration(connection)?;
    let policy = config.effective(task).0;
    policy.validate()?;
    Ok(policy.retry_window_ms)
}
fn default_reconnect_requests() -> usize {
    128
}
fn default_runtime_lanes() -> usize {
    64
}
fn default_retention_claims() -> usize {
    4096
}
fn default_popup_admissions() -> usize {
    64
}
fn default_artifact_references() -> usize {
    256
}
fn default_login_steps() -> usize {
    32
}
impl Default for CapacityPolicy {
    fn default() -> Self {
        // The active working set starts at its historical size. Sixteen bounded
        // increments allow unresolved work to grow without eagerly allocating it.
        Self {
            initial_capacity: 256,
            extension_increment: 256,
            maximum_capacity: 4096,
            retry_window_ms: default_retry_window_ms(),
            maximum_login_steps: default_login_steps(),
            maximum_artifact_references: default_artifact_references(),
            maximum_retention_claims: default_retention_claims(),
            maximum_popup_admissions: default_popup_admissions(),
            maximum_reconnect_requests: default_reconnect_requests(),
            maximum_runtime_lanes: default_runtime_lanes(),
        }
    }
}
impl CapacityPolicy {
    fn validate(&self) -> Result<(), String> {
        if self.initial_capacity == 0
            || self.extension_increment == 0
            || self.retry_window_ms == 0
            || self.retry_window_ms > i64::MAX as u64
            || self.maximum_capacity < self.initial_capacity
            || self.maximum_login_steps == 0
            || self.maximum_artifact_references == 0
            || self.maximum_retention_claims == 0
            || self.maximum_popup_admissions == 0
            || self.maximum_reconnect_requests == 0
            || self.maximum_runtime_lanes == 0
        {
            return Err("browser_task_operation_capacity_policy_invalid: use positive retryWindowMs within signed 64-bit range, initialCapacity and extensionIncrement with maximumCapacity at least initialCapacity; maximumLoginSteps, maximumArtifactReferences, maximumRetentionClaims maximumPopupAdmissions, maximumReconnectRequests and maximumRuntimeLanes must be positive".into());
        }
        Ok(())
    }
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct CapacityConfiguration {
    defaults: CapacityPolicy,
    task_overrides: BTreeMap<String, CapacityPolicy>,
    capacities: BTreeMap<String, usize>,
}
impl CapacityConfiguration {
    fn effective(&self, task: &str) -> (&CapacityPolicy, &'static str) {
        self.task_overrides
            .get(task)
            .map(|p| (p, "task_override"))
            .unwrap_or((&self.defaults, "system_default"))
    }
    fn capacity(&self, task: &str, policy: &CapacityPolicy) -> usize {
        self.capacities
            .get(task)
            .copied()
            .unwrap_or(policy.initial_capacity)
            .max(policy.initial_capacity)
            .min(policy.maximum_capacity)
    }
}
fn configuration(connection: &Connection) -> Result<CapacityConfiguration, String> {
    load_optional_document(connection, POLICY_DOCUMENT, POLICY_SCHEMA)
}
fn has_archive(connection: &Connection) -> Result<bool, String> {
    connection.query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name='task_operation_archive'", [], |_| Ok(())).optional().map(|v| v.is_some()).map_err(|_| "browser_task_operation_archive_read_failed: retry capacity inspection; original history is retained".into())
}
fn initialize(connection: &Connection) -> Result<(), String> {
    connection.execute_batch("CREATE TABLE IF NOT EXISTS task_operation_archive(task_id TEXT NOT NULL, request_id TEXT NOT NULL, json TEXT NOT NULL, PRIMARY KEY(task_id,request_id));").map_err(|_| "browser_task_operation_archive_unavailable: inspect runtime storage and retry the same request; no new effect was dispatched")?;
    let version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|_| "browser_task_operation_archive_unavailable")?;
    if version < 6 {
        connection
            .pragma_update(None, "user_version", 6)
            .map_err(|_| "browser_task_operation_archive_unavailable")?;
    }
    Ok(())
}
/// Return an immutable original without loading unrelated archived history.
pub(crate) fn archived(
    connection: &Connection,
    task: &str,
    request: &str,
) -> Result<Option<BrowserTaskOperation>, String> {
    if !has_archive(connection)? {
        return Ok(None);
    }
    let encoded: Option<String> = connection.query_row("SELECT json FROM task_operation_archive WHERE task_id=?1 AND request_id=?2", params![task,request], |r|r.get(0)).optional().map_err(|_| "browser_task_operation_archive_read_failed: inspect runtime storage; do not replay original requests")?;
    encoded.map(|s| serde_json::from_str::<BrowserTaskOperation>(&s).map_err(|_| "browser_task_operation_archive_record_invalid: retain the original action receipts for forward recovery; do not replay".to_string())).transpose()?.map(|row| {
        if row.task_id != task || row.request_id != request { Err("browser_task_operation_archive_identity_conflict".into()) } else { Ok(row) }
    }).transpose()
}
pub(super) fn history(
    connection: &Connection,
    task: &str,
) -> Result<BTreeMap<String, BrowserTaskOperation>, String> {
    let mut records = BTreeMap::new();
    if !has_archive(connection)? {
        return Ok(records);
    }
    let mut statement = connection
        .prepare("SELECT request_id,json FROM task_operation_archive WHERE task_id=?1")
        .map_err(|_| "browser_task_operation_archive_read_failed")?;
    let rows = statement
        .query_map([task], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|_| "browser_task_operation_archive_read_failed")?;
    for row in rows {
        let (request, encoded) = row.map_err(|_| "browser_task_operation_archive_read_failed")?;
        let record: BrowserTaskOperation = serde_json::from_str(&encoded)
            .map_err(|_| "browser_task_operation_archive_record_invalid")?;
        if record.task_id != task || record.request_id != request {
            return Err("browser_task_operation_archive_identity_conflict".into());
        }
        records.insert(request, record);
    }
    Ok(records)
}
pub(crate) fn has_history(connection: &Connection) -> Result<bool, String> {
    if !has_archive(connection)? {
        return Ok(false);
    }
    connection
        .query_row("SELECT 1 FROM task_operation_archive LIMIT 1", [], |_| {
            Ok(())
        })
        .optional()
        .map(|v| v.is_some())
        .map_err(|_| "browser_task_operation_archive_read_failed".into())
}
/// Called under the immediate session transaction before admitting a new effect.
pub(crate) fn make_room(
    connection: &Connection,
    state: &mut BrowserSessionState,
    task: &str,
) -> Result<(), String> {
    let mut config = configuration(connection)?;
    let (policy, _) = config.effective(task);
    policy.validate()?;
    let mut capacity = config.capacity(task, policy);
    let rows = state.task_operations.entry(task.into()).or_default();
    if rows.len() < capacity {
        return Ok(());
    }
    archive_completed(connection, task, rows)?;
    let (policy, _) = config.effective(task);
    while rows.len() >= capacity && capacity < policy.maximum_capacity {
        capacity = capacity
            .saturating_add(policy.extension_increment)
            .min(policy.maximum_capacity);
    }
    if rows.len() >= capacity {
        return Err(format!("browser_task_operation_capacity_reached: activeCount={};capacity={capacity};maximumCapacity={}; pending and uncertain originals retained; call browser_command action=task_operation params={{\"operation\":\"capacity\"}} for this task, reconcile unresolved originals or raise its maximumCapacity with the same capacity operation and policy; no new effect dispatched",rows.len(),policy.maximum_capacity));
    }
    config.capacities.insert(task.into(), capacity);
    save_document(connection, POLICY_DOCUMENT, POLICY_SCHEMA, &config)
}
/// Move finished originals out of the active rows, each with its lifetime.
fn archive_completed(
    connection: &Connection,
    task: &str,
    rows: &mut BTreeMap<String, BrowserTaskOperation>,
) -> Result<(), String> {
    let completed: Vec<String> = rows
        .iter()
        .filter(|(_, row)| {
            (row.state.is_terminal()
                || crate::native::browser_task_operations::investigation::exhausted(row))
                && row.completed_at_ms.is_some()
        })
        .map(|(id, _)| id.clone())
        .collect();
    if !completed.is_empty() {
        initialize(connection)?;
        for request in completed {
            let row = &rows[&request];
            let encoded = serde_json::to_string(row)
                .map_err(|_| "browser_task_operation_archive_record_invalid")?;
            connection.execute("INSERT INTO task_operation_archive(task_id,request_id,json) VALUES(?1,?2,?3) ON CONFLICT(task_id,request_id) DO NOTHING", params![task,request,encoded]).map_err(|_| "browser_task_operation_archive_write_failed: inspect runtime storage and retry the same request; no new effect was dispatched")?;
            if archived(connection, task, &request)?.as_ref() != Some(row) {
                return Err("browser_task_operation_archive_identity_conflict: inspect the original operation; no replay".into());
            }
            crate::native::browser_task_operation_retention::record(connection, row)?;
            rows.remove(&request);
        }
    }
    Ok(())
}
/// `make_room` against the stored rows. A task below its capacity needs only
/// the number of its actions; a full one also reads and archives them.
pub(crate) fn make_room_in_records(connection: &Connection, task: &str) -> Result<(), String> {
    let config = configuration(connection)?;
    let (policy, _) = config.effective(task);
    policy.validate()?;
    if active_count(connection, task)? < config.capacity(task, policy) {
        return Ok(());
    }
    rewrite_actions(connection, task, |state| make_room(connection, state, task))
}

/// Archive in the background once a task is half full, so an action seldom
/// finds its task at capacity and has to read all of them.
pub(crate) fn archive_early(connection: &Connection, task: &str) -> Result<(), String> {
    let config = configuration(connection)?;
    let (policy, _) = config.effective(task);
    if active_count(connection, task)? < config.capacity(task, policy).div_ceil(2) {
        return Ok(());
    }
    rewrite_actions(connection, task, |state| {
        let rows = state.task_operations.entry(task.into()).or_default();
        archive_completed(connection, task, rows)
    })
}

fn active_count(connection: &Connection, task: &str) -> Result<usize, String> {
    connection
        .prepare_cached("SELECT count(*) FROM session_records WHERE collection='taskOperations' AND owner=?1 AND key<>''")
        .and_then(|mut query| query.query_row([task], |row| row.get::<_, i64>(0)))
        .map(|count| count as usize)
        .map_err(|_| "browser_task_operation_read_failed".into())
}

/// Load one task's actions, change them, and delete the rows that were dropped.
fn rewrite_actions(
    connection: &Connection,
    task: &str,
    change: impl FnOnce(&mut BrowserSessionState) -> Result<(), String>,
) -> Result<(), String> {
    let actions = super::session_records::task_actions(connection, task)?;
    let requests: Vec<String> = actions.keys().cloned().collect();
    let mut state = BrowserSessionState::default();
    state.task_operations.insert(task.into(), actions);
    change(&mut state)?;
    let kept = &state.task_operations[task];
    for request in requests.iter().filter(|id| !kept.contains_key(*id)) {
        connection
            .execute(
                "DELETE FROM session_records WHERE collection='taskOperations' AND owner=?1 AND key=?2",
                params![task, request],
            )
            .map_err(|_| "browser_task_operation_read_failed")?;
    }
    Ok(())
}

/// Prevent an older resident host snapshot from reintroducing archived originals.
pub(super) fn strip_archived(connection: &Connection, value: &mut Value) -> Result<(), String> {
    let archived = has_archive(connection)?;
    let retired = crate::native::browser_task_operation_retention::publication_fence(connection)?;
    if !archived && !retired {
        return Ok(());
    }
    // Pass only the identities, so SQLite does not parse the whole document.
    let identities: serde_json::Map<String, Value> = value
        .get("taskOperations")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(task, rows)| {
            let ids = rows.as_object()?.keys().map(|id| (id.clone(), Value::Null));
            Some((task.clone(), Value::Object(ids.collect())))
        })
        .collect();
    let identities = Value::Object(identities).to_string();
    let mut predicates = Vec::new();
    if archived {
        predicates.push("EXISTS(SELECT 1 FROM task_operation_archive a WHERE a.task_id=task.key AND a.request_id=op.key)");
    }
    if retired {
        predicates.push(crate::native::browser_task_operation_retention::FORGOTTEN_ORIGINAL);
    }
    let sql = format!(
        "SELECT task.key,op.key FROM json_each(?1) task,json_each(task.value) op WHERE {}",
        predicates.join(" OR ")
    );
    let mut statement = connection
        .prepare(&sql)
        .map_err(|_| "browser_task_operation_archive_read_failed")?;
    let stale = statement
        .query_map([&identities], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|_| "browser_task_operation_archive_read_failed")?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "browser_task_operation_archive_read_failed")?;
    if let Some(tasks) = value
        .get_mut("taskOperations")
        .and_then(Value::as_object_mut)
    {
        for (task, id) in stale {
            if let Some(records) = tasks.get_mut(&task).and_then(Value::as_object_mut) {
                records.remove(&id);
                if records.is_empty() {
                    tasks.remove(&task);
                }
            }
        }
    }
    Ok(())
}
impl BrowserSessionSqliteStore {
    pub(crate) fn runtime_lane_capacity_policy(&self) -> Result<(usize, &'static str), String> {
        let config = configuration(&self.connection)?;
        config.defaults.validate()?;
        Ok((config.defaults.maximum_runtime_lanes, "system_default"))
    }
    pub(crate) fn reconnect_request_limit(&self, task: &str) -> Result<usize, String> {
        let config = configuration(&self.connection)?;
        let (policy, _) = config.effective(task);
        policy.validate()?;
        Ok(policy.maximum_reconnect_requests)
    }

    pub(crate) fn session_admission_limits(
        &self,
        task: &str,
    ) -> Result<(usize, usize, &'static str), String> {
        let config = configuration(&self.connection)?;
        let (policy, source) = config.effective(task);
        policy.validate()?;
        Ok((
            policy.maximum_retention_claims,
            policy.maximum_popup_admissions,
            source,
        ))
    }
    pub(crate) fn artifact_reference_limit(&self, task: &str) -> Result<usize, String> {
        let config = configuration(&self.connection)?;
        let (policy, _) = config.effective(task);
        policy.validate()?;
        Ok(policy.maximum_artifact_references)
    }
    pub(crate) fn login_step_limit(&self, task: &str) -> Result<usize, String> {
        let config = configuration(&self.connection)?;
        let (policy, _) = config.effective(task);
        policy.validate()?;
        Ok(policy.maximum_login_steps)
    }
    #[cfg(test)]
    pub(crate) fn archived_task_operation(
        &self,
        task: &str,
        request: &str,
    ) -> Result<Option<BrowserTaskOperation>, String> {
        archived(&self.connection, task, request)
    }
    pub(crate) fn archived_task_operation_history(
        &self,
        task: &str,
    ) -> Result<BTreeMap<String, BrowserTaskOperation>, String> {
        history(&self.connection, task)
    }
    /// Any task's active or archived original, not only the addressed task's.
    pub(crate) fn has_task_operations(&self) -> Result<bool, String> {
        if has_history(&self.connection)? {
            return Ok(true);
        }
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM session_records WHERE collection='taskOperations' AND key<>'')",
                [],
                |row| row.get(0),
            )
            .map_err(|_| "browser_task_operation_read_failed".into())
    }
    /// Inert inspection and live policy update; no daemon, browser or request replay.
    pub(crate) fn task_operation_capacity(
        &mut self,
        task: &str,
        scope: &str,
        policy: Option<CapacityPolicy>,
    ) -> Result<Value, String> {
        if !matches!(scope, "task" | "defaults") {
            return Err(
                "browser_task_operation_capacity_scope_invalid: choose task or defaults".into(),
            );
        }
        if let Some(policy) = &policy {
            policy.validate()?;
        }
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "browser_task_operation_capacity_store_busy: retry capacity inspection")?;
        let state: BrowserSessionState = super::load_document(
            &transaction,
            SESSION_STATE_DOCUMENT,
            agent_browser_service_model::BROWSER_SESSION_STATE_SCHEMA_V1,
        )?;
        if !state.sessions.contains_key(task) {
            return Err("browser_task_not_found: inspect retained task inventory".into());
        }
        let mut config = configuration(&transaction)?;
        if let Some(policy) = policy {
            // The older policy reader rejects unknown fields. Default windows
            // retain its original encoding; an explicit new window fences it.
            if !is_default_retry_window(&policy.retry_window_ms) {
                crate::native::browser_task_operation_retention::protect_against_downgrade(
                    &transaction,
                )?;
            }
            if scope == "defaults" {
                config.defaults = policy;
            } else {
                config.task_overrides.insert(task.into(), policy);
            }
            save_document(&transaction, POLICY_DOCUMENT, POLICY_SCHEMA, &config)?;
        }
        let (policy, source) = config.effective(task);
        let capacity = config.capacity(task, policy);
        let active = state.task_operations.get(task).map_or(0, BTreeMap::len);
        let archived = if has_archive(&transaction)? {
            let count = transaction
                .query_row(
                    "SELECT COUNT(*) FROM task_operation_archive WHERE task_id=?1",
                    [task],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(|_| "browser_task_operation_archive_read_failed")?;
            u64::try_from(count).map_err(|_| "browser_task_operation_archive_count_invalid")?
        } else {
            0
        };
        let unresolved = state
            .task_operations
            .get(task)
            .into_iter()
            .flat_map(|r| r.values())
            .filter(|r| !r.state.is_terminal())
            .count();
        let artifact_count = state.task_artifact_references.get(task).map_or(0, Vec::len);
        let retention_active = state
            .retention_claims
            .values()
            .filter(|claim| !claim.released)
            .count();
        let retention_released = state
            .retention_claims
            .values()
            .filter(|claim| claim.released)
            .count();
        let retry_receipts = crate::native::browser_task_operation_retention::stats(&transaction)?;
        let mut effective_policy = json!(policy);
        effective_policy["retryWindowMs"] = json!(policy.retry_window_ms);
        let result = json!({"retryReceipts":retry_receipts,"retentionClaimActiveCount":retention_active,"retentionClaimReleasedHistoryCount":retention_released,"retentionClaimCountScope":"all_retained_sessions","retentionClaimLimit":policy.maximum_retention_claims,"popupAdmissionLimit":policy.maximum_popup_admissions,"reconnectRequestLimit":policy.maximum_reconnect_requests,"runtimeLaneLimit":config.defaults.maximum_runtime_lanes,"runtimeLanePolicySource":"system_default","artifactReferenceCount":artifact_count,"artifactReferenceLimit":policy.maximum_artifact_references,"schemaVersion":POLICY_SCHEMA,"taskId":task,"policy":effective_policy,"policySource":source,"capacity":capacity,"activeCount":active,"archivedCount":archived,"unresolvedCount":unresolved,"automaticArchival":true,"automaticExtension":true,"requiresRestart":false,"nextAction":{"tool":"browser_command","arguments":{"taskId":task,"action":"task_operation","params":{"operation":"capacity"}}}});
        transaction.commit().map_err(|_| {
            "browser_task_operation_capacity_commit_failed: inspect effective policy before retry"
        })?;
        Ok(result)
    }
}

#[cfg(test)]
mod artifact_capacity_tests {
    use super::*;

    #[test]
    fn retry_window_default_policy_remains_readable_until_a_custom_window_is_saved() {
        let root =
            std::env::temp_dir().join(format!("task-window-policy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let (mut store, _) =
            BrowserSessionSqliteStore::open_or_migrate(&root, &root.join("legacy.json")).unwrap();
        let mut state = BrowserSessionState::default();
        state.sessions.insert("task".into(),serde_json::from_value(json!({"id":"task","name":"test","profileId":"p","browserId":"b","createdAtMs":1,"lastActivityAtMs":1,"expiresAtMs":0})).unwrap());
        store.save_session_state(&state).unwrap();
        let default = CapacityPolicy::default();
        let report = store
            .task_operation_capacity("task", "task", Some(default.clone()))
            .unwrap();
        assert_eq!(report["policy"]["retryWindowMs"], default.retry_window_ms);
        let encoded: String = store
            .connection
            .query_row(
                "SELECT json FROM state_documents WHERE kind=?1",
                [POLICY_DOCUMENT],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!encoded.contains("retryWindowMs"));
        store
            .task_operation_capacity(
                "task",
                "task",
                Some(CapacityPolicy {
                    retry_window_ms: 1234,
                    ..default
                }),
            )
            .unwrap();
        drop(store);
        crate::test_utils::remove_owned_fixture_dir(&root).unwrap();
    }

    #[test]
    fn retained_task_artifact_limit_updates_live_without_dropping_references() {
        let root = std::env::temp_dir().join(format!("artifact-capacity-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let (mut store, _) =
            BrowserSessionSqliteStore::open_or_migrate(&root, &root.join("legacy.json")).unwrap();
        let mut state = BrowserSessionState::default();
        state.sessions.insert("task".into(), serde_json::from_value(json!({"id":"task","name":"lane","profileId":"profile","browserId":"browser","createdAtMs":1,"lastActivityAtMs":1,"expiresAtMs":0})).unwrap());
        state.task_artifact_references.insert(
            "task".into(),
            vec![agent_browser_service_model::BrowserTaskArtifactReference {
                artifact_id: "retained-original".into(),
                kind: "screenshot".into(),
                handle: "reports".into(),
                observed_at_ms: 1,
            }],
        );
        store.save_session_state(&state).unwrap();
        assert_eq!(store.artifact_reference_limit("task").unwrap(), 256);
        let policy: CapacityPolicy = serde_json::from_value(json!({"initialCapacity":256,"extensionIncrement":256,"maximumCapacity":4096,"maximumArtifactReferences":512,"maximumRetentionClaims":8192,"maximumPopupAdmissions":128})).unwrap();
        let result = store
            .task_operation_capacity("task", "task", Some(policy))
            .unwrap();
        assert_eq!(result["artifactReferenceLimit"], 512);
        assert_eq!(result["retentionClaimLimit"], 8192);
        assert_eq!(result["popupAdmissionLimit"], 128);
        assert_eq!(
            store.session_admission_limits("task").unwrap(),
            (8192, 128, "task_override")
        );
        drop(store);
        let store = BrowserSessionSqliteStore::open(&root).unwrap();
        assert_eq!(store.artifact_reference_limit("task").unwrap(), 512);
        assert_eq!(
            store.session_admission_limits("task").unwrap(),
            (8192, 128, "task_override")
        );
        assert_eq!(store.load_session_state().unwrap(), state);
        drop(store);
        crate::test_utils::remove_owned_fixture_dir(&root).unwrap();
    }
}
