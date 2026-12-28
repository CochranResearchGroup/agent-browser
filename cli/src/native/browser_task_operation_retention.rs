//! Durable receipt lifetimes. An admission generation fences old request IDs
//! after their results are gone. The result window belongs to the generation
//! in which the outcome became known, even for a much older pending request.
use agent_browser_service_model::{
    BrowserTaskOperation, BrowserTaskOperationState, ServiceTimeOrigin,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

mod active_import;
mod pending_index;

pub(crate) const RETRY_WINDOW_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const BATCH: i64 = 64;
const TICK_MS: i64 = 60_000;
const BOOTSTRAP: i64 = 1;

const EXPIRED: &str = "browser_task_operation_expired: the original request has expired and cannot run again. For a fresh instruction omit requestId or obtain a new one with task_operation new_request_id.";
const STORE_ERROR: &str = "browser_task_operation_retention_store_unavailable: inspect runtime storage before retrying the same request";

/// A tilde was invalid in every legacy request ID.
pub(super) fn generation(request: &str) -> Option<i64> {
    let (prefix, suffix) = request.strip_prefix("r1~")?.split_once('~')?;
    let number = prefix.parse::<i64>().ok()?;
    (number > 0
        && prefix == number.to_string()
        && super::browser_task_operations::valid_legacy_id(suffix))
    .then_some(number)
}

fn has_table(connection: &Connection, name: &str) -> Result<bool, String> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
            [name],
            |r| r.get(0),
        )
        .map_err(|_| STORE_ERROR.into())
}

fn initialize(connection: &Connection) -> Result<(), String> {
    if has_table(connection, "task_receipt_clock")? {
        return Ok(());
    }
    connection.execute_batch("
        CREATE TABLE task_receipt_clock(id INTEGER PRIMARY KEY CHECK(id=1), current INTEGER NOT NULL, retired INTEGER NOT NULL, latest_tick_ms INTEGER NOT NULL, observed_lower_ms INTEGER NOT NULL);
        INSERT INTO task_receipt_clock VALUES(1,1,0,0,0);
        CREATE TABLE task_receipt_epochs(generation INTEGER PRIMARY KEY, closed_upper_ms INTEGER);
        CREATE INDEX task_receipt_epoch_close ON task_receipt_epochs(closed_upper_ms);
        CREATE TABLE task_receipt_lifetimes(
            task_id TEXT NOT NULL, request_id TEXT NOT NULL, issued INTEGER, ended INTEGER, window_ms INTEGER NOT NULL,
            exhausted INTEGER NOT NULL, needs_investigation INTEGER NOT NULL, native_input INTEGER NOT NULL, observation_id TEXT,
            held INTEGER NOT NULL DEFAULT 0, expired INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(task_id,request_id));
        CREATE INDEX task_receipt_due ON task_receipt_lifetimes(held,expired,ended);
        CREATE INDEX task_receipt_result_windows ON task_receipt_lifetimes(window_ms,ended) WHERE held=0 AND expired=0 AND ended IS NOT NULL;
        CREATE INDEX task_receipt_exhausted ON task_receipt_lifetimes(issued) WHERE held=0 AND expired=0 AND exhausted=1;
        CREATE INDEX task_receipt_legacy_unknown ON task_receipt_lifetimes(task_id) WHERE held=0 AND expired=0 AND exhausted=1 AND issued IS NULL;
        CREATE INDEX task_receipt_short_markers ON task_receipt_lifetimes(issued) WHERE expired=1 AND issued IS NOT NULL;
        CREATE INDEX task_receipt_legacy_markers ON task_receipt_lifetimes(task_id) WHERE expired=1 AND issued IS NULL;
        CREATE INDEX task_receipt_unsettled ON task_receipt_lifetimes(task_id,request_id) WHERE needs_investigation=1;
        CREATE INDEX task_receipt_expired ON task_receipt_lifetimes(expired) WHERE expired=1;
        CREATE INDEX task_receipt_observations ON task_receipt_lifetimes(task_id,observation_id) WHERE observation_id IS NOT NULL;
        CREATE TABLE task_receipt_versioned_tasks(task_id TEXT PRIMARY KEY);
        CREATE TABLE task_receipt_import(id INTEGER PRIMARY KEY CHECK(id=1),active_done INTEGER NOT NULL,archive_done INTEGER NOT NULL,archive_task TEXT NOT NULL DEFAULT '',archive_id TEXT NOT NULL DEFAULT '');
        INSERT INTO task_receipt_import(id,active_done,archive_done) VALUES(1,0,0);
        CREATE TABLE task_receipt_counts(id INTEGER PRIMARY KEY CHECK(id=1),rows INTEGER NOT NULL,
          identifier_bytes INTEGER NOT NULL,legacy_markers INTEGER NOT NULL,held INTEGER NOT NULL,reclaimed INTEGER NOT NULL);
        INSERT INTO task_receipt_counts VALUES(1,0,0,0,0,0);
        CREATE TRIGGER task_receipt_add AFTER INSERT ON task_receipt_lifetimes BEGIN
          UPDATE task_receipt_counts SET rows=rows+1,
             identifier_bytes=identifier_bytes+length(CAST(NEW.task_id AS BLOB))+length(CAST(NEW.request_id AS BLOB)),
             legacy_markers=legacy_markers+(NEW.expired AND NEW.issued IS NULL), held=held+NEW.held WHERE id=1;
        END;
        CREATE TRIGGER task_receipt_remove AFTER DELETE ON task_receipt_lifetimes BEGIN
          UPDATE task_receipt_counts SET rows=rows-1,
             identifier_bytes=identifier_bytes-length(CAST(OLD.task_id AS BLOB))-length(CAST(OLD.request_id AS BLOB)),
             legacy_markers=legacy_markers-(OLD.expired AND OLD.issued IS NULL), held=held-OLD.held WHERE id=1;
        END;
        CREATE TRIGGER task_receipt_change AFTER UPDATE OF expired,held ON task_receipt_lifetimes BEGIN
          UPDATE task_receipt_counts SET legacy_markers=legacy_markers+(NEW.expired AND NEW.issued IS NULL)-(OLD.expired AND OLD.issued IS NULL),
             held=held+NEW.held-OLD.held WHERE id=1;
        END;
    ").map_err(|_| STORE_ERROR.to_owned())?;
    install_receipt_queue_triggers(connection)
}

fn install_receipt_queue_triggers(connection: &Connection) -> Result<(), String> {
    connection.execute_batch("
        CREATE TRIGGER IF NOT EXISTS task_receipt_indexed_insert AFTER INSERT ON task_receipt_lifetimes BEGIN
          DELETE FROM task_receipt_dirty WHERE task=NEW.task_id AND request=NEW.request_id;
        END;
        CREATE TRIGGER IF NOT EXISTS task_receipt_indexed AFTER UPDATE OF ended ON task_receipt_lifetimes BEGIN
          DELETE FROM task_receipt_dirty WHERE task=NEW.task_id AND request=NEW.request_id;
        END;
    ").map_err(|_| STORE_ERROR.into())
}

/// Reuse the existing clock and replay fences. Only their queue and the source
/// of change notifications differ after converting the old session document.
pub(super) fn attach_migrated_receipt_queue(connection: &Connection) -> Result<(), String> {
    if !has_table(connection, "task_receipt_clock")? {
        return Ok(());
    }
    install_receipt_queue_triggers(connection)?;
    if has_table(connection, "task_receipt_import_watch")? {
        // The active importer recreates these triggers on session_records
        // before using the dirty bit. An already-frozen snapshot is retained.
        connection
            .execute_batch(
                "
            DROP TRIGGER IF EXISTS task_receipt_watch_insert;
            DROP TRIGGER IF EXISTS task_receipt_watch_update;
            UPDATE task_receipt_import_watch SET dirty=1 WHERE id=1;
        ",
            )
            .map_err(|_| STORE_ERROR)?;
    }
    Ok(())
}

fn clock(connection: &Connection) -> Result<(i64, i64), String> {
    let read = connection
        .prepare_cached("SELECT current,retired FROM task_receipt_clock WHERE id=1")
        .and_then(|mut query| query.query_row([], |row| Ok((row.get(0)?, row.get(1)?))));
    // The table almost always exists, so look for it only after a failure.
    match read {
        Err(_) if !has_table(connection, "task_receipt_clock")? => Ok((BOOTSTRAP, 0)),
        read => read.map_err(|_| STORE_ERROR.into()),
    }
}

/// Mint a client-addressable ID without a reservation or provider operation.
pub(super) fn issue(connection: &Connection) -> Result<String, String> {
    Ok(format!(
        "r1~{}~{}",
        clock(connection)?.0,
        uuid::Uuid::new_v4()
    ))
}

pub(super) fn check(
    connection: &Connection,
    task: &str,
    request: &str,
    original_exists: bool,
) -> Result<(), String> {
    let issued = generation(request);
    let (current, retired) = clock(connection)?;
    if issued.is_some_and(|generation| generation > current) {
        return Err("browser_task_operation_request_generation_unknown: obtain a current request ID with task_operation new_request_id".into());
    }
    if !has_table(connection, "task_receipt_clock")? {
        return Ok(());
    }
    let expired: Option<bool> = connection
        .query_row(
            "SELECT l.expired OR l.held OR
            (l.exhausted AND ((l.issued IS NOT NULL AND l.issued<=c.retired) OR
                (l.issued IS NULL AND EXISTS(SELECT 1 FROM task_receipt_versioned_tasks v WHERE v.task_id=l.task_id)))) OR
            COALESCE(e.closed_upper_ms<=c.observed_lower_ms-l.window_ms,0)
         FROM task_receipt_lifetimes l JOIN task_receipt_clock c ON c.id=1
         LEFT JOIN task_receipt_epochs e ON e.generation=l.ended
         WHERE l.task_id=?1 AND l.request_id=?2",
            params![task, request],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| STORE_ERROR)?;
    if expired == Some(true) || (expired.is_none() && issued.is_some_and(|i| i <= retired)) {
        return Err(EXPIRED.into());
    }
    if issued.is_none() && expired.is_none() && only_versioned(connection, task)? {
        return Err(EXPIRED.into());
    }
    if expired.is_some() && !original_exists {
        return Err("browser_task_operation_original_missing: recover the recorded original before continuing this request".into());
    }
    Ok(())
}

fn only_versioned(connection: &Connection, task: &str) -> Result<bool, String> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM task_receipt_versioned_tasks WHERE task_id=?1)",
            [task],
            |r| r.get(0),
        )
        .map_err(|_| STORE_ERROR.into())
}

/// One-way, optional caller migration. Verify that a modern original actually
/// settled on this task and that every legacy original has been indexed before
/// unknown legacy IDs can be refused. Existing live results keep their windows.
pub(super) fn finish_client_migration(
    connection: &mut Connection,
    task: &str,
    proof: &str,
) -> Result<Value, String> {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORE_ERROR)?;
    initialize(&tx)?;
    if !pending_index::index(&tx)? {
        tx.commit().map_err(|_| STORE_ERROR)?;
        return Err(
            "browser_task_operation_legacy_import_pending: wait for background receipt indexing"
                .into(),
        );
    }
    if !only_versioned(&tx, task)? {
        let indexed: bool = tx
            .query_row(
                "SELECT active_done AND archive_done FROM task_receipt_import WHERE id=1",
                [],
                |r| r.get(0),
            )
            .map_err(|_| STORE_ERROR)?;
        if !indexed {
            return Err("browser_task_operation_legacy_import_pending: existing replay protection is active. New versioned requests already work. Recheck migration after the next background cleanup.".into());
        }
        let settled:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM task_receipt_lifetimes WHERE task_id=?1 AND request_id=?2 AND issued IS NOT NULL AND ended IS NOT NULL AND exhausted=0 AND expired=0 AND held=0)",params![task,proof],|r|r.get(0)).map_err(|_|STORE_ERROR)?;
        if !settled {
            return Err("browser_task_operation_migration_proof_required: supply the requestId of a settled versioned operation from this task after its callers have switched to versioned IDs.".into());
        }
        check(&tx, task, proof, true)?;
        tx.execute(
            "INSERT INTO task_receipt_versioned_tasks(task_id) VALUES(?1)",
            [task],
        )
        .map_err(|_| STORE_ERROR)?;
        protect_against_downgrade(&tx)?;
    }
    tx.commit().map_err(|_| STORE_ERROR)?;
    Ok(json!({"taskId":task,"newLegacyRequestsAccepted":false,"retainedResultsReadable":true}))
}

pub(super) fn protect_against_downgrade(connection: &Connection) -> Result<(), String> {
    let schema: i64 = connection
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|_| STORE_ERROR)?;
    if schema < 9 {
        connection
            .pragma_update(None, "user_version", 9)
            .map_err(|_| STORE_ERROR)?;
    }
    Ok(())
}

/// Match only ids whose payload was already deleted. Live long-window results
/// retain a lifetime row, including when their original generation is retired.
pub(super) fn publication_fence(connection: &Connection) -> Result<bool, String> {
    if !has_table(connection, "task_receipt_clock")? {
        return Ok(false);
    }
    connection.query_row("SELECT retired>0 OR EXISTS(SELECT 1 FROM task_receipt_lifetimes WHERE expired=1) OR EXISTS(SELECT 1 FROM task_receipt_versioned_tasks) FROM task_receipt_clock WHERE id=1",[],|r|r.get(0)).map_err(|_|STORE_ERROR.into())
}

pub(super) const FORGOTTEN_ORIGINAL: &str = "(
  EXISTS(SELECT 1 FROM task_receipt_lifetimes l WHERE l.task_id=task.key AND l.request_id=op.key AND l.expired=1)
  OR (NOT EXISTS(SELECT 1 FROM task_receipt_lifetimes l WHERE l.task_id=task.key AND l.request_id=op.key)
      AND ((op.key LIKE 'r1~%' AND CAST(substr(op.key,4,instr(substr(op.key,4),'~')-1) AS INTEGER)
          <=(SELECT retired FROM task_receipt_clock WHERE id=1))
        OR EXISTS(SELECT 1 FROM task_receipt_versioned_tasks v WHERE v.task_id=task.key AND op.key NOT LIKE 'r1~%'))))";

/// Called inside the transaction that records a pending ordinary page action.
/// Its lifetime follows with its outcome or from `pending_index`.
pub(crate) fn record_admission(connection: &Connection) -> Result<(), String> {
    initialize(connection)
}

/// Record the lifetime inside the settlement transaction so a subsequent policy
/// change cannot shorten or extend a known outcome's retry window. The action
/// write queues the task for background archiving. Reindexing preserves the
/// settlement epoch and window already recorded here.
pub(crate) fn record_outcome(
    connection: &Connection,
    row: &BrowserTaskOperation,
) -> Result<(), String> {
    if row.state == BrowserTaskOperationState::OwnerAcknowledged {
        let window = super::browser_session_store::task_operation_archive::retry_window_ms(
            connection,
            &row.task_id,
        )?;
        // Freeze the settlement evidence on the already queued key. Building
        // the expiry indexes can wait for the bounded background pass.
        connection.execute("INSERT INTO task_receipt_dirty(task,request,ended,window_ms) VALUES(?1,?2,?3,?4)
            ON CONFLICT(task,request) DO UPDATE SET ended=excluded.ended,window_ms=excluded.window_ms
            WHERE task_receipt_dirty.ended IS NULL",params![row.task_id,row.request_id,clock(connection)?.0,window as i64]).map_err(|_|STORE_ERROR)?;
        return Ok(());
    }
    record(connection, row)
}

/// Called inside the transaction that creates or settles the original. A
/// background authority observation bounds completion. No time client or
/// inventory lookup runs on the dispatch path.
pub(crate) fn record(connection: &Connection, row: &BrowserTaskOperation) -> Result<(), String> {
    initialize(connection)?;
    record_at(connection, row, clock(connection)?.0)
}

fn record_at(
    connection: &Connection,
    row: &BrowserTaskOperation,
    current: i64,
) -> Result<(), String> {
    let exhausted = row.state == BrowserTaskOperationState::Uncertain
        && row
            .evidence_references
            .get("investigationExhausted")
            .is_some_and(|s| s == "true");
    let needs_investigation = !exhausted
        && !row
            .evidence_references
            .contains_key(super::browser_task_operations::investigation::EVIDENCE_ISSUE)
        && (row.state == BrowserTaskOperationState::Uncertain
            || (row.state == BrowserTaskOperationState::Pending
                && row
                    .evidence_references
                    .contains_key(super::browser_task_operations::NO_EFFECT_PROOF)));
    let issued = generation(&row.request_id);
    // Only a known outcome starts the result window. An exhausted unknown
    // stays recoverable until its request namespace independently blocks replay.
    let frozen: Option<(i64, i64)> = if row.state == BrowserTaskOperationState::OwnerAcknowledged {
        connection.query_row("SELECT ended,window_ms FROM task_receipt_dirty WHERE task=?1 AND request=?2 AND ended IS NOT NULL",params![row.task_id,row.request_id],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|_|STORE_ERROR)?
    } else {
        None
    };
    let (ended, window) = match frozen {
        Some((ended, window)) => (Some(ended), window),
        None => (
            row.state.is_terminal().then_some(current),
            super::browser_session_store::task_operation_archive::retry_window_ms(
                connection,
                &row.task_id,
            )? as i64,
        ),
    };
    let input = row.action == "native_input"
        && row.state != BrowserTaskOperationState::OwnerRefusedNoEffect;
    let observation = row
        .evidence_references
        .get("nativeObservationRequestId")
        .or_else(|| {
            row.evidence_references
                .get("nativeLoginObservationRequestId")
        });
    connection.execute(
        "INSERT INTO task_receipt_lifetimes(task_id,request_id,issued,ended,window_ms,exhausted,native_input,observation_id,needs_investigation)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
         ON CONFLICT(task_id,request_id) DO UPDATE SET
         ended=CASE WHEN excluded.ended IS NULL THEN NULL ELSE COALESCE(task_receipt_lifetimes.ended,excluded.ended) END,
         window_ms=CASE WHEN task_receipt_lifetimes.ended IS NOT NULL AND excluded.ended IS NOT NULL
                        THEN task_receipt_lifetimes.window_ms ELSE excluded.window_ms END,
         needs_investigation=excluded.needs_investigation,exhausted=excluded.exhausted,native_input=excluded.native_input,observation_id=excluded.observation_id",
        params![row.task_id,row.request_id,issued,ended,window,exhausted,input,observation,needs_investigation]).map_err(|_|STORE_ERROR)?;
    Ok(())
}

/// Counts and logical identifier bytes only; original payloads live in the
/// session document or original archive and are reported separately.
pub(crate) fn stats(connection: &Connection) -> Result<Value, String> {
    let (rows, bytes, legacy, held, reclaimed) = if has_table(connection, "task_receipt_counts")? {
        connection.query_row("SELECT rows,identifier_bytes,legacy_markers,held,reclaimed FROM task_receipt_counts WHERE id=1",[],
            |r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?))).map_err(|_|STORE_ERROR)?
    } else {
        (0, 0, 0, 0, 0)
    };
    Ok(
        json!({"trackedRequests":rows,"logicalIdentifierBytes":bytes,"legacyReplayMarkers":legacy,"protectedNativeEvidenceCount":held,"reclaimedOriginals":reclaimed}),
    )
}

fn advance(connection: &Connection, now: &ServiceTimeOrigin) -> Result<(), String> {
    let (current, _) = clock(connection)?;
    let last: i64 = connection
        .query_row(
            "SELECT latest_tick_ms FROM task_receipt_clock WHERE id=1",
            [],
            |r| r.get(0),
        )
        .map_err(|_| STORE_ERROR)?;
    let earliest = now.earliest_utc_ms as i64;
    let latest = now.latest_utc_ms as i64;
    if last == 0 || earliest >= last.saturating_add(TICK_MS) {
        // The observation may predate writer-lock acquisition. It safely
        // bounds epochs that were closed by an already committed previous pass.
        connection
            .execute(
                "UPDATE task_receipt_epochs SET closed_upper_ms=?1 WHERE closed_upper_ms IS NULL",
                [latest],
            )
            .map_err(|_| STORE_ERROR)?;
        connection
            .execute(
                "INSERT INTO task_receipt_epochs(generation) VALUES(?1)",
                [current],
            )
            .map_err(|_| STORE_ERROR)?;
        connection
            .execute(
                "UPDATE task_receipt_clock SET current=current+1, latest_tick_ms=?1 WHERE id=1",
                [latest],
            )
            .map_err(|_| STORE_ERROR)?;
    }
    connection.execute(
        "UPDATE task_receipt_clock SET observed_lower_ms=MAX(observed_lower_ms,?1),
         retired=MAX(retired,COALESCE((SELECT MAX(generation) FROM task_receipt_epochs WHERE closed_upper_ms<=?2),0))
         WHERE id=1",params![earliest,earliest-RETRY_WINDOW_MS as i64]).map_err(|_|STORE_ERROR)?;
    Ok(())
}

/// Undated guest-clock originals get one grace origin at upgrade. Both the
/// imported rows and the cursor flags commit in the same bounded transaction.
fn import_history(connection: &Connection) -> Result<(), String> {
    let (active_done, archive_done): (bool, bool) = connection
        .query_row(
            "SELECT active_done,archive_done FROM task_receipt_import WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| STORE_ERROR)?;
    let mut budget = BATCH;
    if !active_done {
        budget -= active_import::import(connection, budget)?;
    }
    if !archive_done && budget > 0 {
        if has_table(connection, "task_operation_archive")? {
            budget -= import_archived_batch(connection, budget)?;
        }
        if budget > 0 {
            connection
                .execute(
                    "UPDATE task_receipt_import SET archive_done=1 WHERE id=1",
                    [],
                )
                .map_err(|_| STORE_ERROR)?;
        }
    }
    Ok(())
}

/// Resume by original archive key even if other callers already indexed some
/// entries. Each pass examines at most its remaining budget of payloads.
fn import_archived_batch(connection: &Connection, budget: i64) -> Result<i64, String> {
    let (task, id): (String, String) = connection
        .query_row(
            "SELECT archive_task,archive_id FROM task_receipt_import WHERE id=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| STORE_ERROR)?;
    let mut statement = connection
        .prepare(
            "SELECT a.task_id,a.request_id,CASE WHEN l.request_id IS NULL THEN a.json END
         FROM task_operation_archive a LEFT JOIN task_receipt_lifetimes l
           ON l.task_id=a.task_id AND l.request_id=a.request_id
         WHERE (a.task_id,a.request_id)>(?1,?2)
         ORDER BY a.task_id,a.request_id LIMIT ?3",
        )
        .map_err(|_| STORE_ERROR)?;
    let rows = statement
        .query_map(params![task, id, budget], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(|_| STORE_ERROR)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| STORE_ERROR)?;
    for (task, id, encoded) in &rows {
        if let Some(encoded) = encoded {
            let row: BrowserTaskOperation = serde_json::from_str(encoded)
                .map_err(|_| "browser_task_operation_archive_record_invalid")?;
            if &row.task_id != task || &row.request_id != id {
                return Err("browser_task_operation_archive_identity_conflict".into());
            }
            record_at(connection, &row, BOOTSTRAP)?;
        }
    }
    if let Some((task, id, _)) = rows.last() {
        connection
            .execute(
                "UPDATE task_receipt_import SET archive_task=?1,archive_id=?2 WHERE id=1",
                params![task, id],
            )
            .map_err(|_| STORE_ERROR)?;
    }
    Ok(rows.len() as i64)
}

pub(crate) fn cleanup_expired_receipts(
    connection: &mut Connection,
    now: &ServiceTimeOrigin,
) -> Result<(), String> {
    now.validate()?;
    if !active_import::prepare(connection)? {
        return Ok(());
    }
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORE_ERROR)?;
    initialize(&tx)?;
    let importing: bool = tx
        .query_row(
            "SELECT NOT(active_done AND archive_done) FROM task_receipt_import WHERE id=1",
            [],
            |row| row.get(0),
        )
        .map_err(|_| STORE_ERROR)?;
    if importing {
        import_history(&tx)?;
        protect_against_downgrade(&tx)?;
    }
    // Before the clock moves, so no original can expire without a lifetime.
    if !pending_index::index(&tx)? {
        return tx.commit().map_err(|_| STORE_ERROR.into());
    }
    let work: bool = tx
        .query_row(
            "SELECT rows>legacy_markers OR EXISTS(
            SELECT 1 FROM task_receipt_versioned_tasks v CROSS JOIN task_receipt_lifetimes l INDEXED BY task_receipt_legacy_markers
            WHERE l.task_id=v.task_id AND l.expired=1 AND l.issued IS NULL)
         FROM task_receipt_counts WHERE id=1",
            [],
            |row| row.get(0),
        )
        .map_err(|_| STORE_ERROR)?;
    if work {
        advance(&tx, now)?;
        reclaim(&tx)?;
        // Never discard an epoch still used by a live retry promise or a
        // partially imported legacy generation.
        tx.execute(
            "DELETE FROM task_receipt_epochs WHERE generation IN (
               SELECT e.generation FROM task_receipt_epochs e
               WHERE e.generation<=(SELECT retired FROM task_receipt_clock)
               AND (e.generation<>1 OR EXISTS(SELECT 1 FROM task_receipt_import WHERE active_done AND archive_done))
               AND NOT EXISTS(SELECT 1 FROM task_receipt_lifetimes l WHERE l.ended=e.generation AND l.held=0 AND l.expired=0)
               LIMIT ?1)",
            [BATCH],
        ).map_err(|_| STORE_ERROR)?;
    }
    tx.commit().map_err(|_| STORE_ERROR.into())
}

fn reclaim(connection: &Connection) -> Result<(), String> {
    // Each disjoint branch can stop at the shared row limit. Seek directly
    // to the next distinct frozen window so a week of recent receipts cannot
    // force a full-history scan while the writer is held.
    let mut query = connection.prepare(
        "WITH RECURSIVE windows(ms) AS (
            SELECT MIN(window_ms) FROM task_receipt_lifetimes INDEXED BY task_receipt_result_windows WHERE held=0 AND expired=0 AND ended IS NOT NULL
            UNION ALL
            SELECT (SELECT MIN(window_ms) FROM task_receipt_lifetimes INDEXED BY task_receipt_result_windows
                    WHERE held=0 AND expired=0 AND ended IS NOT NULL AND window_ms>w.ms)
            FROM windows w WHERE w.ms IS NOT NULL
         ), due(row_id) AS (
            SELECT l.rowid FROM task_receipt_lifetimes l INDEXED BY task_receipt_short_markers
              WHERE l.expired=1 AND l.issued IS NOT NULL AND l.issued<=(SELECT retired FROM task_receipt_clock)
            UNION ALL
            SELECT l.rowid FROM task_receipt_versioned_tasks v CROSS JOIN task_receipt_lifetimes l INDEXED BY task_receipt_legacy_markers
              WHERE l.task_id=v.task_id AND l.expired=1 AND l.issued IS NULL
            UNION ALL
            SELECT l.rowid FROM task_receipt_lifetimes l INDEXED BY task_receipt_exhausted
              WHERE l.expired=0 AND l.held=0 AND l.exhausted=1 AND l.issued<=(SELECT retired FROM task_receipt_clock)
            UNION ALL
            SELECT l.rowid FROM task_receipt_versioned_tasks v CROSS JOIN task_receipt_lifetimes l INDEXED BY task_receipt_legacy_unknown
              WHERE l.task_id=v.task_id AND l.issued IS NULL AND l.held=0 AND l.expired=0 AND l.exhausted=1
            UNION ALL
            SELECT l.rowid FROM windows w CROSS JOIN task_receipt_lifetimes l
              WHERE w.ms IS NOT NULL AND l.window_ms=w.ms AND l.expired=0 AND l.held=0 AND l.ended IS NOT NULL
              AND l.ended<=(SELECT generation FROM task_receipt_epochs
                    WHERE closed_upper_ms<=(SELECT observed_lower_ms FROM task_receipt_clock)-w.ms
                    ORDER BY closed_upper_ms DESC,generation DESC LIMIT 1)
            UNION ALL
            SELECT l.rowid FROM task_receipt_lifetimes l WHERE l.held=1 AND l.task_id NOT IN (
                SELECT key FROM session_records WHERE collection='sessions')
            LIMIT ?1
         ) SELECT l.task_id,l.request_id,l.issued,l.native_input,l.expired
           FROM due CROSS JOIN task_receipt_lifetimes l WHERE l.rowid=due.row_id",
    ).map_err(|_| STORE_ERROR)?;
    let due = query
        .query_map([BATCH], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, bool>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })
        .map_err(|_| STORE_ERROR)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| STORE_ERROR)?;
    drop(query);
    if due.is_empty() {
        return Ok(());
    }
    let archived = has_table(connection, "task_operation_archive")?;
    let (_, floor) = clock(connection)?;
    let mut reclaimed = 0_i64;
    for (task, id, issued, native_input, expired) in due {
        if !expired {
            let protects_native=native_input || connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM task_receipt_lifetimes WHERE task_id=?1 AND observation_id=?2 AND native_input=1)",
                params![task,id],|r|r.get::<_,bool>(0)).map_err(|_|STORE_ERROR)?;
            if protects_native {
                let live:bool=connection.query_row("SELECT EXISTS(SELECT 1 FROM session_records WHERE collection='sessions' AND owner='' AND key=?1)",[&task],|r|r.get(0)).map_err(|_|STORE_ERROR)?;
                if live {
                    connection.execute("UPDATE task_receipt_lifetimes SET held=1 WHERE task_id=?1 AND request_id=?2",params![task,id]).map_err(|_|STORE_ERROR)?;
                    continue;
                }
            }
            if archived {
                connection
                    .execute(
                        "DELETE FROM task_operation_archive WHERE task_id=?1 AND request_id=?2",
                        params![task, id],
                    )
                    .map_err(|_| STORE_ERROR)?;
            }
            connection
                .execute(
                    "DELETE FROM session_records WHERE collection='taskOperations' AND owner=?1 AND key=?2",
                    params![task, id],
                )
                .map_err(|_| STORE_ERROR)?;
            reclaimed += 1;
        }
        if issued.is_some_and(|g| g <= floor)
            || (issued.is_none() && only_versioned(connection, &task)?)
        {
            connection
                .execute(
                    "DELETE FROM task_receipt_lifetimes WHERE task_id=?1 AND request_id=?2",
                    params![task, id],
                )
                .map_err(|_| STORE_ERROR)?;
        } else {
            // An unversioned legacy original still needs its identity. A modern
            // key whose custom result window is short only needs this marker
            // until its first-admission generation retires.
            connection.execute("UPDATE task_receipt_lifetimes SET expired=1,held=0,ended=NULL,native_input=0,observation_id=NULL WHERE task_id=?1 AND request_id=?2",params![task,id]).map_err(|_|STORE_ERROR)?;
        }
    }
    if reclaimed > 0 {
        connection
            .execute(
                "UPDATE task_receipt_counts SET reclaimed=reclaimed+?1 WHERE id=1",
                [reclaimed],
            )
            .map_err(|_| STORE_ERROR)?;
    }
    protect_against_downgrade(connection)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::browser_session_store::session_records;

    fn publish(c: &Connection, state: Value) {
        session_records::save(c, "fixture", state).unwrap();
    }

    fn original(id: &str, state: BrowserTaskOperationState) -> BrowserTaskOperation {
        serde_json::from_value(json!({
            "taskId":"task","requestId":id,"profileId":"p","browserId":"b","tabId":"tab","targetId":"target",
            "processPid":12,"controlEpoch":1,"action":"click","fingerprint":"fixture","state":state,
            "createdAtMs":1,"completedAtMs":2,"evidenceReferences":{}
        })).unwrap()
    }

    fn database() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE state_documents(kind TEXT PRIMARY KEY,schema_version TEXT NOT NULL,json TEXT NOT NULL);
            PRAGMA user_version=8;").unwrap();
        session_records::install(&c).unwrap();
        publish(&c, json!({}));
        c
    }

    fn put(c: &Connection, row: &BrowserTaskOperation) {
        session_records::put(
            c,
            session_records::ACTIONS,
            &row.task_id,
            &row.request_id,
            &serde_json::to_string(row).unwrap(),
        )
        .unwrap();
        record(c, row).unwrap();
    }

    fn schema(c: &Connection) -> i64 {
        c.query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    }

    fn sweep(c: &mut Connection, ms: u64) -> Result<(), String> {
        cleanup_expired_receipts(
            c,
            &ServiceTimeOrigin::new("fixture".into(), ms, ms).unwrap(),
        )
    }

    fn store_only(c: &Connection, row: &BrowserTaskOperation) {
        let json = serde_json::to_value(row).unwrap().to_string();
        session_records::put(
            c,
            session_records::ACTIONS,
            &row.task_id,
            &row.request_id,
            &json,
        )
        .unwrap();
    }

    fn lifetimes(c: &Connection) -> i64 {
        c.query_row("SELECT count(*) FROM task_receipt_lifetimes", [], |r| {
            r.get(0)
        })
        .unwrap()
    }

    /// A store whose older originals are already imported.
    fn current_store() -> Connection {
        let mut c = database();
        put(
            &c,
            &original("r1~1~first", BrowserTaskOperationState::OwnerAcknowledged),
        );
        for pass in 1..4 {
            sweep(&mut c, pass * 120_000).unwrap();
        }
        assert_eq!(lifetimes(&c), 1);
        c
    }

    #[test]
    fn ordinary_owner_outcome_keeps_its_retry_window_when_policy_changes_before_sweep() {
        let mut c = current_store();
        let id = issue(&c).unwrap();
        let short_window = 60_000_i64;
        let config = json!({"taskOverrides":{"task":{
            "initialCapacity":8,"extensionIncrement":8,"maximumCapacity":16,
            "retryWindowMs":short_window
        }}});
        c.execute(
            "INSERT INTO state_documents VALUES('task_operation_capacity', 'agent-browser.task-operation-capacity.v1', ?1)",
            [config.to_string()],
        )
        .unwrap();

        let pending = original(&id, BrowserTaskOperationState::Pending);
        let settled = original(&id, BrowserTaskOperationState::OwnerAcknowledged);
        let transaction = c.transaction().unwrap();
        record_admission(&transaction).unwrap();
        store_only(&transaction, &pending);
        transaction.commit().unwrap();

        let transaction = c.transaction().unwrap();
        record_outcome(&transaction, &settled).unwrap();
        store_only(&transaction, &settled);
        transaction.commit().unwrap();

        c.execute(
            "DELETE FROM state_documents WHERE kind='task_operation_capacity'",
            [],
        )
        .unwrap();
        sweep(&mut c, 600_000).unwrap();

        let stored_window: i64 = c
            .query_row(
                "SELECT window_ms FROM task_receipt_lifetimes WHERE task_id='task' AND request_id=?1",
                [&id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored_window, short_window);
    }

    #[test]
    fn background_pass_gives_a_settled_action_its_full_lifetime() {
        let mut c = current_store();
        let id = issue(&c).unwrap();
        store_only(
            &c,
            &original(&id, BrowserTaskOperationState::OwnerAcknowledged),
        );
        assert_eq!(lifetimes(&c), 1, "the action itself writes no lifetime");
        assert_eq!(check(&c, "task", &id, true), Ok(()));
        sweep(&mut c, 600_000).unwrap();
        assert_eq!(lifetimes(&c), 2);
        sweep(&mut c, 600_000 + RETRY_WINDOW_MS / 2).unwrap();
        assert_eq!(check(&c, "task", &id, true), Ok(()));
        for pass in 1..4 {
            sweep(&mut c, 600_000 + RETRY_WINDOW_MS * 2 + pass * 120_000).unwrap();
        }
        assert_eq!(check(&c, "task", &id, false), Err(EXPIRED.into()));
    }

    #[test]
    fn background_pass_finds_actions_when_the_change_log_was_pruned() {
        let mut c = current_store();
        let id = issue(&c).unwrap();
        store_only(&c, &original(&id, BrowserTaskOperationState::Pending));
        c.execute("DELETE FROM session_changes WHERE record IS NOT NULL", [])
            .unwrap();
        c.execute(
            "INSERT INTO session_changes(seq,collection,owner,key) VALUES(9000,'document','','x')",
            [],
        )
        .unwrap();
        sweep(&mut c, 600_000).unwrap();
        assert_eq!(lifetimes(&c), 2);
    }

    #[test]
    fn settlement_lost_from_the_change_log_still_expires_after_the_retry_window() {
        let mut c = current_store();
        let id = issue(&c).unwrap();
        store_only(&c, &original(&id, BrowserTaskOperationState::Pending));
        sweep(&mut c, 600_000).unwrap();
        store_only(
            &c,
            &original(&id, BrowserTaskOperationState::OwnerAcknowledged),
        );
        c.execute(
            "INSERT INTO session_changes(seq,collection,owner,key) VALUES(9000,'document','','x')",
            [],
        )
        .unwrap();
        sweep(&mut c, 720_000).unwrap();
        // A later observation closes the settlement epoch before the retry window starts.
        sweep(&mut c, 840_000).unwrap();
        assert_eq!(check(&c, "task", &id, true), Ok(()));
        for pass in 1..4 {
            sweep(&mut c, 720_000 + RETRY_WINDOW_MS * 2 + pass * 120_000).unwrap();
        }
        assert!(!session_records::task_actions(&c, "task")
            .unwrap()
            .contains_key(&id));
        assert_eq!(check(&c, "task", &id, false), Err(EXPIRED.into()));
    }

    #[test]
    fn background_pass_archives_a_half_full_task_and_keeps_pending_actions() {
        let mut c = current_store();
        let pending = issue(&c).unwrap();
        store_only(&c, &original(&pending, BrowserTaskOperationState::Pending));
        let done: Vec<String> = (0..130).map(|_| issue(&c).unwrap()).collect();
        for id in &done {
            store_only(
                &c,
                &original(id, BrowserTaskOperationState::OwnerAcknowledged),
            );
        }
        let before = lifetimes(&c);
        sweep(&mut c, 360_000).unwrap();
        assert_eq!(
            lifetimes(&c) - before,
            BATCH,
            "a sweep bounds the lifetime backlog"
        );
        sweep(&mut c, 480_000).unwrap();
        sweep(&mut c, 600_000).unwrap();
        let active = session_records::task_actions(&c, "task").unwrap();
        assert_eq!(active.keys().collect::<Vec<_>>(), [&pending]);
        for id in &done {
            use crate::native::browser_session_store::task_operation_archive::archived;
            assert!(archived(&c, "task", id).unwrap().is_some());
            assert_eq!(check(&c, "task", id, true), Ok(()));
        }
    }

    /// Advance only the disposable private Chromium acceptance database. The
    /// shipping service has no caller-supplied clock or maintenance endpoint.
    #[test]
    #[ignore = "driven by cli/tests/receipt_retry_public.py in its private network/mount namespace"]
    fn private_chromium_receipt_fixture_advance_retry_window() {
        let root = std::path::PathBuf::from(std::env::var_os("AB_RECEIPT_FIXTURE_ROOT").unwrap())
            .canonicalize()
            .unwrap();
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        assert!(root
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("ab403-public-"));
        assert_eq!(
            std::fs::read_to_string(root.join("receipt-fixture-private-namespace")).unwrap(),
            std::fs::read_link("/proc/self/ns/net")
                .unwrap()
                .to_string_lossy()
        );
        let path = root
            .join(".agent-browser/service/runtime.sqlite3")
            .canonicalize()
            .unwrap();
        assert!(path.starts_with(&root));
        let mut connection =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        let latest: i64 = connection
            .query_row(
                "SELECT latest_tick_ms FROM task_receipt_clock WHERE id=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let start = (latest as u64 + 60_000).max(1_700_000_000_000);
        sweep(&mut connection, start).unwrap();
        sweep(&mut connection, start + 60_000).unwrap();
        sweep(&mut connection, start + 60_000 + RETRY_WINDOW_MS).unwrap();
        assert!(
            stats(&connection).unwrap()["reclaimedOriginals"]
                .as_i64()
                .unwrap()
                > 0
        );
    }

    #[test]
    fn retry_window_settlement_of_an_old_request_starts_a_new_result_window() {
        let mut c = database();
        let id = issue(&c).unwrap();
        let mut row = original(&id, BrowserTaskOperationState::Pending);
        put(&c, &row);
        let start = 1_700_000_000_000;
        sweep(&mut c, start).unwrap();
        sweep(&mut c, start + 60_000).unwrap();
        let late = start + 60_000 + RETRY_WINDOW_MS;
        sweep(&mut c, late).unwrap();
        // An old issuance generation can still have an unsettled original.
        check(&c, "task", &id, true).unwrap();
        row.state = BrowserTaskOperationState::OwnerAcknowledged;
        put(&c, &row);
        sweep(&mut c, late + 60_000).unwrap();
        sweep(&mut c, late + 120_000).unwrap();
        sweep(&mut c, late + 120_000 + RETRY_WINDOW_MS - 1).unwrap();
        check(&c, "task", &id, true).unwrap();
        sweep(&mut c, late + 120_000 + RETRY_WINDOW_MS).unwrap();
        assert!(check(&c, "task", &id, false)
            .unwrap_err()
            .starts_with("browser_task_operation_expired"));
    }

    #[test]
    fn retry_window_exhausted_unknown_is_removed_only_with_irreversible_replay_protection() {
        let mut c = database();
        let unknown = issue(&c).unwrap();
        let unsettled = issue(&c).unwrap();
        let mut exhausted = original(&unknown, BrowserTaskOperationState::Uncertain);
        exhausted
            .evidence_references
            .insert("investigationExhausted".into(), "true".into());
        put(&c, &exhausted);
        put(
            &c,
            &original(&unsettled, BrowserTaskOperationState::Uncertain),
        );
        let start = 1_700_000_000_000;
        sweep(&mut c, start).unwrap();
        sweep(&mut c, start + 60_000).unwrap();
        check(&c, "task", &unknown, true).unwrap();
        sweep(&mut c, start + 60_000 + RETRY_WINDOW_MS).unwrap();
        assert!(check(&c, "task", &unknown, false)
            .unwrap_err()
            .starts_with("browser_task_operation_expired"));
        check(&c, "task", &unsettled, true).unwrap();
        let permanent_markers: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM task_receipt_lifetimes WHERE request_id=?1",
                [&unknown],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(permanent_markers, 0);
    }

    #[test]
    fn retry_window_unknown_legacy_keeps_its_action_until_verified_namespace_migration() {
        let mut c = database();
        let mut legacy = original("legacy-unknown", BrowserTaskOperationState::Uncertain);
        legacy
            .evidence_references
            .insert("investigationExhausted".into(), "true".into());
        put(&c, &legacy);
        let start = 1_700_000_000_000;
        sweep(&mut c, start).unwrap();
        sweep(&mut c, start + 60_000).unwrap();
        sweep(&mut c, start + 60_000 + RETRY_WINDOW_MS).unwrap();
        check(&c, "task", "legacy-unknown", true).unwrap();
        let proof = issue(&c).unwrap();
        put(
            &c,
            &original(&proof, BrowserTaskOperationState::OwnerAcknowledged),
        );
        finish_client_migration(&mut c, "task", &proof).unwrap();
        sweep(&mut c, start + 120_000 + RETRY_WINDOW_MS).unwrap();
        assert!(check(&c, "task", "legacy-unknown", false)
            .unwrap_err()
            .starts_with("browser_task_operation_expired"));
        assert_eq!(stats(&c).unwrap()["trackedRequests"], 1);
    }

    #[test]
    fn retry_window_task_policy_is_frozen_when_the_outcome_becomes_known() {
        let mut c = database();
        let short = issue(&c).unwrap();
        let standard = issue(&c).unwrap();
        c.execute("INSERT INTO state_documents VALUES('task_operation_capacity','agent-browser.task-operation-capacity.v1',?1)",
            [json!({"taskOverrides":{"task":{"initialCapacity":2,"extensionIncrement":2,"maximumCapacity":8,"retryWindowMs":60000}}}).to_string()]).unwrap();
        put(
            &c,
            &original(&short, BrowserTaskOperationState::OwnerAcknowledged),
        );
        c.execute(
            "DELETE FROM state_documents WHERE kind='task_operation_capacity'",
            [],
        )
        .unwrap();
        put(
            &c,
            &original(&standard, BrowserTaskOperationState::OwnerAcknowledged),
        );
        let start = 1_700_000_000_000;
        sweep(&mut c, start).unwrap();
        sweep(&mut c, start + 60_000).unwrap();
        // A later publication of unchanged terminal evidence cannot renew its window.
        record(
            &c,
            &original(&short, BrowserTaskOperationState::OwnerAcknowledged),
        )
        .unwrap();
        sweep(&mut c, start + 119_999).unwrap();
        check(&c, "task", &short, true).unwrap();
        sweep(&mut c, start + 120_000).unwrap();
        assert!(check(&c, "task", &short, false)
            .unwrap_err()
            .starts_with("browser_task_operation_expired"));
        check(&c, "task", &standard, true).unwrap();
        assert_eq!(stats(&c).unwrap()["trackedRequests"], 2);
        sweep(&mut c, start + 60_000 + RETRY_WINDOW_MS).unwrap();
        assert_eq!(stats(&c).unwrap()["trackedRequests"], 0);
    }

    #[test]
    fn retry_window_empty_upgrade_discovers_a_later_legacy_write_and_fences_its_writer() {
        let mut c = database();
        let start = 1_700_000_000_000;
        sweep(&mut c, start).unwrap();
        assert_eq!(schema(&c), 8);
        // This publication has no receipt index entry.
        let legacy = original("legacy-click", BrowserTaskOperationState::OwnerAcknowledged);
        publish(
            &c,
            json!({"taskOperations":{"task":{"legacy-click":legacy}}}),
        );
        sweep(&mut c, start + 60_000).unwrap();
        assert_eq!(schema(&c), 9);
        assert_eq!(stats(&c).unwrap()["trackedRequests"], 1);
        check(&c, "task", "legacy-click", true).unwrap();
        sweep(&mut c, start + 120_000).unwrap();
        sweep(&mut c, start + 120_000 + RETRY_WINDOW_MS).unwrap();
        assert!(check(&c, "task", "legacy-click", false)
            .unwrap_err()
            .starts_with("browser_task_operation_expired"));
    }

    #[test]
    fn retry_window_failed_cleanup_keeps_original_and_retirement_atomic() {
        let mut c = database();
        let id = issue(&c).unwrap();
        put(
            &c,
            &original(&id, BrowserTaskOperationState::OwnerAcknowledged),
        );
        let start = 1_700_000_000_000;
        sweep(&mut c, start).unwrap();
        sweep(&mut c, start + 60_000).unwrap();
        let expires = start + 60_000 + RETRY_WINDOW_MS;
        c.execute_batch("CREATE TRIGGER fail_gc BEFORE DELETE ON session_records BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
        assert!(sweep(&mut c, expires).is_err());
        check(&c, "task", &id, true).unwrap();
        assert_eq!(
            c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            9
        );
        c.execute_batch("DROP TRIGGER fail_gc").unwrap();
        sweep(&mut c, expires).unwrap();
        assert!(check(&c, "task", &id, false)
            .unwrap_err()
            .starts_with("browser_task_operation_expired"));
    }

    #[test]
    fn successive_active_receipt_batches_do_not_rescan_the_canonical_document() {
        let mut c = database();
        let rows = (0..300)
            .map(|i| {
                let id = format!("old-{i}");
                (
                    id.clone(),
                    serde_json::to_value(original(
                        &id,
                        BrowserTaskOperationState::OwnerAcknowledged,
                    ))
                    .unwrap(),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        publish(&c, json!({"taskOperations":{"task":rows}}));
        let now = 1_700_000_000_000;
        sweep(&mut c, now).unwrap();
        assert_eq!(stats(&c).unwrap()["trackedRequests"], 64);
        // Fail only on evaluation of an action's stored payload.
        c.execute_batch(
            "CREATE TEMP VIEW session_records AS
                SELECT collection,owner,key,
                       CASE WHEN collection='taskOperations' THEN json('invalid canonical read')
                            ELSE json END AS json
                  FROM main.session_records;",
        )
        .unwrap();
        assert!(c
            .query_row(
                "SELECT json FROM session_records WHERE collection='taskOperations'",
                [],
                |r| r.get::<_, String>(0)
            )
            .is_err());
        for n in 2..=4 {
            sweep(&mut c, now).unwrap();
            assert_eq!(stats(&c).unwrap()["trackedRequests"], 64 * n);
        }
    }

    #[test]
    fn active_upgrade_snapshot_yields_to_a_late_publication_and_resumes_after_restart() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };
        let path =
            std::env::temp_dir().join(format!("active-import-{}.sqlite3", uuid::Uuid::new_v4()));
        let mut db = Connection::open(&path).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL;PRAGMA user_version=8;
            CREATE TABLE state_documents(kind TEXT PRIMARY KEY,schema_version TEXT,json TEXT NOT NULL);").unwrap();
        session_records::install(&db).unwrap();
        publish(&db, json!({}));
        let start = 1_700_000_000_000;
        sweep(&mut db, start).unwrap();
        let rows = (0..140)
            .map(|i| {
                let id = format!("old-{i:03}");
                (
                    id.clone(),
                    serde_json::to_value(original(&id, BrowserTaskOperationState::Pending))
                        .unwrap(),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        publish(&db, json!({"taskOperations":{"task":rows}}));
        let writer = Connection::open(&path).unwrap();
        writer.busy_timeout(std::time::Duration::ZERO).unwrap();
        // With only receipt import pending, a held foreground writer must
        // select the existing short retry without reporting a broken store.
        db.busy_timeout(std::time::Duration::ZERO).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert_eq!(
            sweep(&mut db, start).unwrap_err(),
            super::super::browser_diagnostic_retention::YIELDED_TO_WRITER
        );
        writer.execute_batch("ROLLBACK").unwrap();
        let injected = Arc::new(AtomicBool::new(false));
        let once = injected.clone();
        db.authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(
                ctx.action,
                AuthAction::Read {
                    table_name: "session_records",
                    column_name: "json"
                }
            ) && !once.swap(true, Ordering::SeqCst)
            {
                let late = original("late", BrowserTaskOperationState::OwnerAcknowledged);
                session_records::put(
                    &writer,
                    session_records::ACTIONS,
                    "task",
                    "late",
                    &serde_json::to_string(&late).unwrap(),
                )
                .unwrap();
            }
            Authorization::Allow
        }))
        .unwrap();
        assert_eq!(
            sweep(&mut db, start).unwrap_err(),
            super::super::browser_diagnostic_retention::YIELDED_TO_WRITER,
            "stale legacy snapshot must yield to foreground publication"
        );
        assert!(injected.load(Ordering::SeqCst));
        drop(db);
        let mut db = Connection::open(&path).unwrap();
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            8
        );
        sweep(&mut db, start).unwrap();
        assert_eq!(stats(&db).unwrap()["trackedRequests"], 64);
        drop(db);
        let mut db = Connection::open(&path).unwrap();
        // Advancing a bounded batch must not rewrite the frozen originals.
        db.execute_batch(
            "CREATE TRIGGER frozen_originals BEFORE UPDATE ON task_receipt_active_snapshot
            BEGIN SELECT RAISE(ABORT,'snapshot rewritten'); END;",
        )
        .unwrap();
        let settled = original("old-139", BrowserTaskOperationState::OwnerAcknowledged);
        put(&db, &settled);
        for _ in 0..3 {
            sweep(&mut db, start + TICK_MS as u64).unwrap();
        }
        assert_eq!(stats(&db).unwrap()["trackedRequests"], 141);
        for id in ["late", "old-139"] {
            let ended:bool=db.query_row("SELECT ended IS NOT NULL FROM task_receipt_lifetimes WHERE task_id='task' AND request_id=?1",[id],|r|r.get(0)).unwrap();
            assert!(ended, "{id} retained its newer terminal result");
        }
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM task_receipt_active_snapshot",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        drop(db);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn retry_window_archive_import_resumes_after_its_last_examined_identity() {
        let mut c = database();
        c.execute_batch("CREATE TABLE task_operation_archive(task_id TEXT,request_id TEXT,json TEXT,PRIMARY KEY(task_id,request_id));").unwrap();
        for n in 0..BATCH + 2 {
            let id = format!("legacy-{n:04}");
            let row = original(&id, BrowserTaskOperationState::OwnerAcknowledged);
            c.execute(
                "INSERT INTO task_operation_archive VALUES('task',?1,?2)",
                params![id, serde_json::to_string(&row).unwrap()],
            )
            .unwrap();
        }
        let start = 1_700_000_000_000;
        sweep(&mut c, start).unwrap();
        assert_eq!(stats(&c).unwrap()["trackedRequests"], BATCH);
        assert_eq!(
            c.query_row("SELECT archive_id FROM task_receipt_import", [], |r| r
                .get::<_, String>(
                0
            ))
            .unwrap(),
            format!("legacy-{:04}", BATCH - 1)
        );
        sweep(&mut c, start + 60_000).unwrap();
        assert_eq!(stats(&c).unwrap()["trackedRequests"], BATCH + 2);
        assert!(c
            .query_row("SELECT archive_done FROM task_receipt_import", [], |r| r
                .get::<_, bool>(
                0
            ))
            .unwrap());
    }

    #[test]
    fn retry_window_batch_limit_preserves_replay_protection_during_reclamation() {
        let mut c = database();
        let ids: Vec<_> = (0..BATCH + 3).map(|_| issue(&c).unwrap()).collect();
        for id in &ids {
            put(
                &c,
                &original(id, BrowserTaskOperationState::OwnerAcknowledged),
            );
        }
        let start = 1_700_000_000_000;
        sweep(&mut c, start).unwrap();
        sweep(&mut c, start + 60_000).unwrap();
        let expires = start + 60_000 + RETRY_WINDOW_MS;
        sweep(&mut c, expires).unwrap();
        assert_eq!(stats(&c).unwrap()["reclaimedOriginals"], BATCH);
        assert_eq!(stats(&c).unwrap()["trackedRequests"], 3);
        for id in &ids {
            assert!(check(&c, "task", id, true)
                .unwrap_err()
                .starts_with("browser_task_operation_expired"));
        }
        sweep(&mut c, expires).unwrap();
        assert_eq!(stats(&c).unwrap()["reclaimedOriginals"], BATCH + 3);
        assert_eq!(stats(&c).unwrap()["trackedRequests"], 0);
    }

    #[test]
    fn retry_window_keeps_native_attempt_accounting_while_its_task_is_live() {
        let mut c = database();
        publish(&c, json!({"sessions":{"task":{"id":"task"}}}));
        let capture = issue(&c).unwrap();
        let input = issue(&c).unwrap();
        let mut observed = original(&capture, BrowserTaskOperationState::OwnerAcknowledged);
        observed.action = "native_capture".into();
        let mut attempt = original(&input, BrowserTaskOperationState::OwnerAcknowledged);
        attempt.action = "native_input".into();
        attempt
            .evidence_references
            .insert("nativeObservationRequestId".into(), capture.clone());
        put(&c, &observed);
        put(&c, &attempt);
        let start = 1_700_000_000_000;
        sweep(&mut c, start).unwrap();
        sweep(&mut c, start + 60_000).unwrap();
        let expires = start + 60_000 + RETRY_WINDOW_MS;
        sweep(&mut c, expires).unwrap();
        assert_eq!(stats(&c).unwrap()["protectedNativeEvidenceCount"], 2);
        assert!(check(&c, "task", &input, true)
            .unwrap_err()
            .starts_with("browser_task_operation_expired"));
        c.execute(
            "DELETE FROM session_records WHERE collection='sessions' AND key='task'",
            [],
        )
        .unwrap();
        sweep(&mut c, expires + 60_000).unwrap();
        assert_eq!(stats(&c).unwrap()["trackedRequests"], 0);
    }
}
