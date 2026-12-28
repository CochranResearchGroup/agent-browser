//! Transactional read projection of launch custody for presentation lookups.
use rusqlite::{Connection, Transaction, TransactionBehavior};

pub(in crate::native) fn presentation_installed(connection: &Connection) -> rusqlite::Result<bool> {
    connection.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='presentation_rows')", [], |row| row.get(0))
}

pub(super) fn ensure(connection: &Connection) -> Result<(), String> {
    let installed = |db: &Connection| {
        presentation_installed(db)
            .map_err(|error| format!("presentation_index_inspect_failed:{error}"))
    };
    if installed(connection)? {
        return Ok(());
    }
    let tx = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)
        .map_err(|error| format!("presentation_index_begin_failed:{error}"))?;
    ensure_in_transaction(&tx)?;
    tx.commit()
        .map_err(|error| format!("presentation_index_commit_failed:{error}"))
}

pub(super) fn ensure_in_transaction(connection: &Connection) -> Result<(), String> {
    if !presentation_installed(connection)
        .map_err(|error| format!("presentation_index_inspect_failed:{error}"))?
    {
        connection
            .execute_batch(include_str!("browser_presentation_index.sql"))
            .map_err(|error| format!("presentation_index_install_failed:{error}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_lookup_work_is_bounded_as_unrelated_history_grows() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE state_documents(kind TEXT PRIMARY KEY,schema_version TEXT,json TEXT)",
        )
        .unwrap();
        ensure(&db).unwrap();
        let populate = |first: i64, last: i64| {
            db.execute("WITH RECURSIVE ids(n) AS (VALUES(?1) UNION ALL SELECT n+1 FROM ids WHERE n<?2)
                INSERT INTO presentation_rows SELECT 'launch', n, json_object('observedBrowserId', n, 'observedPid', n) FROM ids",
                [first, last]).unwrap();
            db.execute("WITH RECURSIVE ids(n) AS (VALUES(?1) UNION ALL SELECT n+1 FROM ids WHERE n<?2)
                INSERT INTO presentation_rows SELECT 'release', n, json_object('assignment',json_object('desktopId','desktop','assignmentId',n,'generation',1)) FROM ids",
                [first, last]).unwrap();
            db.execute(
                "INSERT INTO presentation_rows SELECT 'outcome', id, '{}' FROM presentation_rows
                WHERE role='release' AND CAST(id AS INTEGER) BETWEEN ?1 AND ?2",
                [first, last],
            )
            .unwrap();
        };
        let read = || {
            let mut query = db
                .prepare(include_str!("published_presentation_lookup.sql"))
                .unwrap();
            let result: String = query.query_row([1, 1], |row| row.get(0)).unwrap();
            let selected: serde_json::Value = serde_json::from_str(&result).unwrap();
            assert_eq!(selected["records"]["1"]["observedPid"], 1);
            assert_eq!(selected["release_fences"], serde_json::json!({}));
            query.get_status(rusqlite::StatementStatus::VmStep)
        };
        populate(1, 100);
        db.execute("UPDATE presentation_rows SET record=json_set(record,'$.intent',json_object('assignment',
            json_object('desktopId','desktop','assignmentId','live','generation',2))) WHERE role='launch' AND id='1'", []).unwrap();
        let small = read();
        populate(101, 10000);
        assert!(
            read() <= small + 10,
            "unrelated launches must not add a scan"
        );
    }

    #[test]
    fn legacy_custody_writes_update_presentation_rows_in_the_same_transaction() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE state_documents(kind TEXT PRIMARY KEY,schema_version TEXT,json TEXT)",
        )
        .unwrap();
        let doc = "browser_launch_custody";
        let schema = "agent-browser.browser-launch-custody.v1";
        let record =
            serde_json::json!({"observedBrowserId":"live","observedPid":42,"published":true});
        let mut ledger = serde_json::json!({"records":{"old":{},"current":record},"release_fences":{},"release_outcomes":{}});
        db.execute(
            "INSERT INTO state_documents VALUES(?1,?2,?3)",
            rusqlite::params![doc, schema, ledger.to_string()],
        )
        .unwrap();
        ensure(&db).unwrap();
        let count = || {
            db.query_row("SELECT count(*) FROM presentation_rows", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
        };
        assert_eq!(count(), 1);
        ledger["release_fences"]["release"] =
            serde_json::json!({"assignment":{"assignmentId":"a","desktopId":"d"}});
        ledger["release_outcomes"]["release"] = serde_json::json!({"state":"released"});
        db.execute_batch("BEGIN").unwrap();
        db.execute(
            "UPDATE state_documents SET json=?1 WHERE kind=?2",
            rusqlite::params![ledger.to_string(), doc],
        )
        .unwrap();
        assert_eq!(count(), 3);
        db.execute_batch("ROLLBACK").unwrap();
        assert_eq!(count(), 1);
        ledger["records"] = serde_json::json!({});
        db.execute(
            "INSERT OR REPLACE INTO state_documents VALUES(?1,?2,?3)",
            rusqlite::params![doc, schema, ledger.to_string()],
        )
        .unwrap();
        assert_eq!(count(), 2);
        db.execute("DELETE FROM state_documents WHERE kind=?1", [doc])
            .unwrap();
        assert_eq!(count(), 0);
    }
}
