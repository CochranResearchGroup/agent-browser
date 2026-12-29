//! Index a bounded set of changed receipts before advancing the expiry clock.
//! The queue is transactional with the original and survives change log pruning.
use super::super::browser_session_store::{task_operation_archive, task_store};
use super::*;
use std::collections::BTreeSet;

/// False leaves the clock and migration boundary unchanged until the next pass.
pub(super) fn index(db: &Connection) -> Result<bool, String> {
    let importing: bool = db
        .query_row(
            "SELECT NOT(active_done AND archive_done) FROM task_receipt_import WHERE id=1",
            [],
            |row| row.get(0),
        )
        .map_err(|_| STORE_ERROR)?;
    if importing {
        return Ok(true);
    }
    let actions: Vec<(String, String)> = db
        .prepare("SELECT task,request FROM task_receipt_dirty ORDER BY task,request LIMIT ?1")
        .map_err(|_| STORE_ERROR)?
        .query_map([BATCH], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|_| STORE_ERROR)?
        .collect::<Result<_, _>>()
        .map_err(|_| STORE_ERROR)?;
    if actions.is_empty() {
        return Ok(true);
    }
    let current = clock(db)?.0;
    let mut tasks = BTreeSet::new();
    for (task, request) in &actions {
        // Recording the lifetime consumes the queued key. Deleting an
        // archived original removes its key in the same transaction.
        let row = task_store::active_action(db, task, request)?.ok_or(STORE_ERROR)?;
        record_at(db, &row, current)?;
        tasks.insert(task);
    }
    for task in tasks {
        let incomplete: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM task_receipt_dirty WHERE task=?1)",
                [task],
                |r| r.get(0),
            )
            .map_err(|_| STORE_ERROR)?;
        if !incomplete {
            task_operation_archive::archive_early(db, task)?;
        }
    }
    db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM task_receipt_dirty)",
        [],
        |r| r.get(0),
    )
    .map_err(|_| STORE_ERROR.into())
}
