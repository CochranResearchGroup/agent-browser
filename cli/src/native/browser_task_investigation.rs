//! Each check reads only the original dispatch evidence. It never contacts the
//! browser or resends an input. Completion, new evidence and the operator can
//! independently arrive while the original is being investigated.
use super::*;
use rusqlite::{params, Connection};

const EXHAUSTED: &str = "investigationExhausted";
pub(crate) const EVIDENCE_ISSUE: &str = "investigationEvidenceIssue";

pub(crate) fn exhausted(row: &BrowserTaskOperation) -> bool {
    row.state == BrowserTaskOperationState::Uncertain
        && row
            .evidence_references
            .get(EXHAUSTED)
            .is_some_and(|value| value == "true")
}

/// An unchanged readback remains just a read. A new qualified owner proof
/// reopens the original, even when capacity has already archived its payload.
pub(super) fn new_evidence(row: &mut BrowserTaskOperation) {
    row.evidence_references.remove(EXHAUSTED);
    row.evidence_references.remove(EVIDENCE_ISSUE);
}

pub(super) fn check(row: &mut BrowserTaskOperation, connection: &Connection) -> Result<(), String> {
    if row.state.is_terminal() {
        return super::validate_no_effect_outcome(row);
    }
    if row.evidence_references.contains_key(NO_EFFECT_PROOF) {
        if let Err(error) = key(true).and_then(|secret| verified_no_effect(row, &secret)) {
            // Keep the original protected even when the proof cannot currently
            // be read. Identical evidence is checked again only on request.
            let cause = error.split(':').next().unwrap_or("owner_proof_unavailable");
            if row
                .evidence_references
                .get(EVIDENCE_ISSUE)
                .is_some_and(|prior| prior == cause)
            {
                return Ok(());
            }
            row.evidence_references
                .insert(EVIDENCE_ISSUE.into(), cause.into());
            return super::super::browser_task_operation_retention::record(connection, row);
        }
        let completed = now_ms()?;
        row.state = BrowserTaskOperationState::OwnerRefusedNoEffect;
        row.completed_at_ms.get_or_insert(completed);
        new_evidence(row);
        let schema: i64 = connection
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|_| "browser_native_no_effect_publication_failed")?;
        if schema < 7 {
            connection
                .pragma_update(None, "user_version", 7)
                .map_err(|_| "browser_native_no_effect_publication_failed")?;
        }
    } else if row.state == BrowserTaskOperationState::Uncertain && !exhausted(row) {
        row.evidence_references
            .insert(EXHAUSTED.into(), "true".into());
    } else {
        // A manual evidence recheck never renews the original retention window.
        return Ok(());
    }
    super::super::browser_task_operation_retention::record(connection, row)
}

pub(super) fn with_original<T>(
    state: &mut BrowserSessionState,
    connection: &Connection,
    task: &str,
    request: &str,
    action: impl FnOnce(&mut BrowserTaskOperation, &Connection) -> Result<T, String>,
) -> Result<T, String> {
    if let Some(row) = state
        .task_operations
        .get_mut(task)
        .and_then(|rows| rows.get_mut(request))
    {
        super::super::browser_task_operation_retention::check(connection, task, request, true)?;
        return action(row, connection);
    }
    let archived = super::super::browser_session_store::task_operation_archive::archived(
        connection, task, request,
    )?;
    super::super::browser_task_operation_retention::check(
        connection,
        task,
        request,
        archived.is_some(),
    )?;
    let mut row = archived.ok_or("browser_task_operation_not_found")?;
    let previous = row.clone();
    let result = action(&mut row, connection)?;
    if row != previous {
        let json = serde_json::to_string(&row)
            .map_err(|_| "browser_task_operation_archive_record_invalid")?;
        let changed = connection
            .execute(
                "UPDATE task_operation_archive SET json=?3 WHERE task_id=?1 AND request_id=?2",
                params![task, request, json],
            )
            .map_err(|_| "browser_task_operation_archive_write_failed")?;
        if changed != 1 {
            return Err("browser_task_operation_archive_identity_conflict".into());
        }
    }
    Ok(result)
}

/// The owner keeps a job for each dispatch. A finished job, or one whose worker
/// provably exited, will never settle a pending original. A missing job proves
/// that only after the transport's own reply allowance has passed.
pub(crate) fn owner_ended(row: &BrowserTaskOperation) -> Result<bool, String> {
    use crate::native::service_store::{LockedServiceStateRepository, ServiceStateRepository};
    if row.state != BrowserTaskOperationState::Pending {
        return Ok(false);
    }
    let mut services = LockedServiceStateRepository::default_json()?.load_snapshot()?;
    let current = services.jobs.get(&row.request_id).is_some_and(|job| {
        job.action == row.action
            && job
                .submitted_at
                .as_deref()
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                // Request IDs are scoped to a task, while job IDs are not.
                .is_some_and(|at| at.timestamp_millis() >= row.created_at_ms as i64)
    });
    if !current {
        return Ok(now_ms()?.saturating_sub(row.created_at_ms)
            > crate::connection::REPLY_TIMEOUT.as_millis() as u64);
    }
    let now = chrono::Utc::now().to_rfc3339();
    crate::native::service_jobs::reconcile_stale_running_service_jobs(&mut services, &now);
    Ok(services
        .jobs
        .get(&row.request_id)
        .is_some_and(|job| job.terminal_outcome.is_some()))
}

pub(crate) fn requested(task: &str, request: &str) -> Result<(), String> {
    let (_, original) = BrowserSessionSqliteStore::open_read_only(
        &BrowserSessionSqliteStore::default_sqlite_path()?,
    )?
    .task_operation_snapshot(task, request)?;
    if let Some(original) = original {
        if !original.evidence_references.contains_key(NO_EFFECT_PROOF) && owner_ended(&original)? {
            finish(&original, None)?;
        }
    }
    BrowserSessionSqliteStore::default_sqlite()?.mutate_session_state_with_connection(
        |state, conn| with_original(state, conn, task, request, check),
    )
}

impl BrowserSessionSqliteStore {
    /// The shared background maintenance owner calls this after receipt import.
    /// Empty work causes a bounded index read and never opens the aggregate.
    pub(crate) fn investigate_task_operations(&mut self, maximum: usize) -> Result<Value, String> {
        use super::super::browser_session_store::{load_optional_document, save_document};
        const CURSOR: &str = "task_investigation_cursor";
        const CURSOR_SCHEMA: &str = "agent-browser.task-investigation-cursor.v1";
        const QUERY: &str = "SELECT task_id,request_id FROM task_receipt_lifetimes
            WHERE needs_investigation=1 AND (task_id,request_id)>(?1,?2)
            ORDER BY task_id,request_id LIMIT ?3";
        let outstanding: Vec<(String, String)> = {
            let conn = self.remote_view_mutation_connection();
            let installed: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='task_receipt_lifetimes')", [], |r| r.get(0),
            ).map_err(|_| "browser_task_investigation_index_unavailable")?;
            if !installed {
                return Ok(json!({"checked":0,"exhausted":0,"settled":0,"deferred":0}));
            }
            let cursor: (String, String) = load_optional_document(conn, CURSOR, CURSOR_SCHEMA)?;
            let mut query = conn
                .prepare(QUERY)
                .map_err(|_| "browser_task_investigation_index_unavailable")?;
            let mut read = |task: &str, request: &str| {
                query
                    .query_map(params![task, request, maximum.clamp(1, 32) as i64], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })?
                    .collect::<Result<Vec<_>, rusqlite::Error>>()
            };
            let mut rows = read(&cursor.0, &cursor.1)
                .map_err(|_| "browser_task_investigation_index_unavailable")?;
            if rows.is_empty() && !cursor.0.is_empty() {
                rows = read("", "").map_err(|_| "browser_task_investigation_index_unavailable")?;
            }
            rows
        };
        let Some(cursor) = outstanding.last().cloned() else {
            return Ok(json!({"checked":0,"exhausted":0,"settled":0,"deferred":0}));
        };
        self.mutate_session_state_with_connection(|state, conn| {
            let mut checked = 0;
            let mut unknown = 0;
            let mut settled = 0;
            let mut deferred = 0;
            for (task, request) in outstanding {
                // An unavailable signing key does not hide other actionable records.
                let outcome = with_original(state, conn, &task, &request, |row, c| {
                    if row.state.is_terminal() || exhausted(row) {
                        return Ok(());
                    }
                    // Check the evidence before touching the current row. On a transient
                    // evidence-source error the original keeps its previous state.
                    let mut next = row.clone();
                    check(&mut next, c)?;
                    *row = next;
                    checked += 1;
                    if exhausted(row) {
                        unknown += 1;
                    }
                    if row.state.is_terminal() {
                        settled += 1;
                    }
                    if row.evidence_references.contains_key(EVIDENCE_ISSUE) {
                        deferred += 1;
                    }
                    Ok(())
                });
                if let Err(error) = outcome {
                    if error.starts_with("browser_task_operation_expired")
                        || error == "browser_task_operation_not_found"
                    {
                        deferred += 1;
                    } else {
                        return Err(error);
                    }
                }
            }
            save_document(conn, CURSOR, CURSOR_SCHEMA, &cursor)?;
            Ok(json!({"checked":checked,"exhausted":unknown,"settled":settled,"deferred":deferred}))
        })
    }
}
