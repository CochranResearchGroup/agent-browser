//! Freeze legacy active originals once, then seek directly to the next batch.
//! The compatibility snapshot exists only until the bounded import finishes.
use super::*;
use std::io::{BufRead, BufReader, Seek, SeekFrom};

pub(super) fn prepare(db: &mut Connection) -> Result<bool, String> {
    if !has_table(db, "task_receipt_clock")? {
        let tx = db.transaction().map_err(|_| STORE_ERROR)?;
        initialize(&tx)?;
        tx.commit().map_err(|_| STORE_ERROR)?;
    }
    let done: bool = db
        .query_row(
            "SELECT active_done FROM task_receipt_import WHERE id=1",
            [],
            |r| r.get(0),
        )
        .map_err(|_| STORE_ERROR)?;
    if done {
        return Ok(true);
    }
    if !has_table(db, "task_receipt_active_snapshot")? {
        let tx = db.transaction().map_err(|_| STORE_ERROR)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS task_receipt_active_snapshot(id INTEGER PRIMARY KEY, originals BLOB NOT NULL, consumed INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS task_receipt_import_watch(id INTEGER PRIMARY KEY,dirty INTEGER NOT NULL);
            INSERT OR IGNORE INTO task_receipt_import_watch VALUES(1,1);
            CREATE TRIGGER IF NOT EXISTS task_receipt_watch_update AFTER UPDATE ON state_documents WHEN NEW.kind='browser_session_state'
              BEGIN UPDATE task_receipt_import_watch SET dirty=1 WHERE dirty=0; END;
            CREATE TRIGGER IF NOT EXISTS task_receipt_watch_insert AFTER INSERT ON state_documents WHEN NEW.kind='browser_session_state'
              BEGIN UPDATE task_receipt_import_watch SET dirty=1 WHERE dirty=0; END;").map_err(|_| STORE_ERROR)?;
        tx.commit().map_err(|_| STORE_ERROR)?;
    }

    // Do all JSON traversal in a deferred read snapshot, *before* acquiring
    // the main writer. A competing publication prevents stale promotion.
    let tx = db.transaction().map_err(|_| STORE_ERROR)?;
    let ready: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM task_receipt_active_snapshot) OR active_done FROM task_receipt_import WHERE id=1",[],|r|r.get(0)).map_err(|_| STORE_ERROR)?;
    if ready {
        return Ok(true);
    }
    let dirty: bool = tx
        .query_row(
            "SELECT dirty FROM task_receipt_import_watch WHERE id=1",
            [],
            |r| r.get(0),
        )
        .map_err(|_| STORE_ERROR)?;
    let snapshot: Option<String> = if dirty {
        tx.query_row(
            "SELECT group_concat(json_array(t.key,o.key,json(o.value)),char(10))
            FROM state_documents d,json_each(d.json,'$.taskOperations') t,json_each(t.value) o
            WHERE d.kind='browser_session_state' AND NOT EXISTS(
              SELECT 1 FROM task_receipt_lifetimes l WHERE l.task_id=t.key AND l.request_id=o.key)",
            [],
            |r| r.get(0),
        )
        .map_err(|_| STORE_ERROR)?
    } else {
        None
    };
    let tracked: bool = tx
        .query_row(
            "SELECT rows>0 FROM task_receipt_counts WHERE id=1",
            [],
            |r| r.get(0),
        )
        .map_err(|_| STORE_ERROR)?;
    if snapshot.is_none()
        && !tracked
        && !super::super::browser_session_store::task_operation_archive::has_history(&tx)?
    {
        // An older writer can still arrive. Its next publication re-arms the
        // check; an empty owner need not scan the document every minute.
        if dirty {
            tx.execute(
                "UPDATE task_receipt_import_watch SET dirty=0 WHERE id=1",
                [],
            )
            .map_err(|_| STORE_ERROR)?;
        }
        tx.commit().map_err(|_| STORE_ERROR)?;
        return Ok(false);
    }
    if let Some(snapshot) = snapshot {
        tx.execute(
            "INSERT INTO task_receipt_active_snapshot VALUES(1,?1,0)",
            [snapshot.as_bytes()],
        )
        .map_err(|error| match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
                super::super::browser_diagnostic_retention::YIELDED_TO_WRITER
            }
            _ => STORE_ERROR,
        })?;
    } else {
        tx.execute(
            "UPDATE task_receipt_import SET active_done=1 WHERE id=1",
            [],
        )
        .map_err(|_| STORE_ERROR)?;
    }
    tx.execute_batch("DROP TRIGGER task_receipt_watch_update; DROP TRIGGER task_receipt_watch_insert; DROP TABLE task_receipt_import_watch;").map_err(|_| STORE_ERROR)?;
    protect_against_downgrade(&tx)?;
    tx.commit().map_err(|_| STORE_ERROR)?;
    Ok(true)
}

pub(super) fn import(db: &Connection, limit: i64) -> Result<i64, String> {
    // Older installations keep the last consumed offset beside the frozen
    // originals. Read it once when resuming, then keep progress on a small page.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS task_receipt_active_cursor(
        id INTEGER PRIMARY KEY CHECK(id=1), consumed INTEGER NOT NULL);",
    )
    .map_err(|_| STORE_ERROR)?;
    let offset: i64 = db
        .query_row(
            "SELECT COALESCE((SELECT consumed FROM task_receipt_active_cursor WHERE id=1),
                             (SELECT consumed FROM task_receipt_active_snapshot WHERE id=1))",
            [],
            |r| r.get(0),
        )
        .map_err(|_| STORE_ERROR)?;
    let (rows, consumed, finished) = {
        let blob = db
            .blob_open(
                rusqlite::MAIN_DB,
                "task_receipt_active_snapshot",
                "originals",
                1,
                true,
            )
            .map_err(|_| STORE_ERROR)?;
        let length = blob.len();
        let mut reader = BufReader::new(blob);
        reader
            .seek(SeekFrom::Start(offset as u64))
            .map_err(|_| STORE_ERROR)?;
        let mut rows = Vec::new();
        let mut consumed = offset as usize;
        let mut line = String::new();
        while rows.len() < limit as usize && consumed < length {
            line.clear();
            consumed += reader.read_line(&mut line).map_err(|_| STORE_ERROR)?;
            let (task, id, row): (String, String, BrowserTaskOperation) =
                serde_json::from_str(&line)
                    .map_err(|_| "browser_task_operation_archive_record_invalid")?;
            if row.task_id != task || row.request_id != id {
                return Err("browser_task_operation_archive_identity_conflict".into());
            }
            rows.push(row);
        }
        (rows, consumed, consumed == length)
    };
    for row in &rows {
        // A new owner may already have settled or archived this original
        // since the snapshot was frozen. Its current lifetime wins.
        let recorded: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM task_receipt_lifetimes WHERE task_id=?1 AND request_id=?2)",
            params![row.task_id,row.request_id],|r|r.get(0)).map_err(|_| STORE_ERROR)?;
        if !recorded {
            record_at(db, row, BOOTSTRAP)?;
        }
    }
    if finished {
        db.execute("DELETE FROM task_receipt_active_cursor WHERE id=1", [])
            .map_err(|_| STORE_ERROR)?;
        db.execute("DELETE FROM task_receipt_active_snapshot WHERE id=1", [])
            .map_err(|_| STORE_ERROR)?;
        db.execute(
            "UPDATE task_receipt_import SET active_done=1 WHERE id=1",
            [],
        )
        .map_err(|_| STORE_ERROR)?;
    } else {
        db.execute(
            "INSERT INTO task_receipt_active_cursor(id,consumed) VALUES(1,?1)
             ON CONFLICT(id) DO UPDATE SET consumed=excluded.consumed",
            [consumed as i64],
        )
        .map_err(|_| STORE_ERROR)?;
    }
    Ok(rows.len() as i64)
}
