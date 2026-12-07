//! Transactional read projection for existing-desktop selection. Only the
//! canonical session document is authoritative. Legacy writers maintain these
//! derived rows through SQLite triggers in the same transaction as their write.
use rusqlite::{Connection, Transaction, TransactionBehavior};

const HISTORY_PATHS: &str = "'$.remoteViewTabHandoffs','$.taskOperations',
    '$.navigationHistory','$.sessionHistory','$.tabHistory','$.taskArtifactReferences',
    '$.navigationDailySummaries','$.historyCompactionEvents'";

fn installed(connection: &Connection) -> Result<bool, String> {
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='selection_live')",
        [], |row|row.get(0),
    ).map_err(|error|format!("selection_index_inspect_failed:{error}"))
}

/// Read-only inspection can precede the upgraded writer's first start. Expose
/// the same names on this connection without changing the existing database.
pub(super) fn support_legacy_read_only(connection: &Connection) -> Result<(), String> {
    if installed(connection)? {
        return Ok(());
    }
    connection.execute_batch(&format!("CREATE TEMP VIEW selection_live AS
        SELECT kind,schema_version,json_remove(json,{HISTORY_PATHS}) AS json FROM main.state_documents WHERE kind='browser_session_state';
        CREATE TEMP VIEW selection_links AS SELECT link.key AS id, json_extract(link.value,'$.tabId') AS tab_id, link.value AS record
        FROM main.state_documents AS s, json_each(s.json,'$.remoteViewTabHandoffs') AS link WHERE s.kind='browser_session_state';"))
        .map_err(|error|format!("selection_index_read_only_failed:{error}"))
}

pub(super) fn ensure(connection: &Connection) -> Result<(), String> {
    if installed(connection)? {
        return Ok(());
    }
    let tx = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)
        .map_err(|error| format!("selection_index_begin_failed:{error}"))?;
    let schema = "CREATE TABLE IF NOT EXISTS selection_live(
            kind TEXT PRIMARY KEY, schema_version TEXT NOT NULL, json TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS selection_links(
            id TEXT PRIMARY KEY, tab_id TEXT NOT NULL, record TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS selection_links_tab ON selection_links(tab_id);";
    tx.execute_batch(schema)
        .map_err(|error| format!("selection_index_create_failed:{error}"))?;
    let update = format!("INSERT INTO selection_live(kind,schema_version,json)
        VALUES(NEW.kind,NEW.schema_version,json_remove(NEW.json,{HISTORY_PATHS}))
        ON CONFLICT(kind) DO UPDATE SET schema_version=excluded.schema_version,json=excluded.json;
        DELETE FROM selection_links;
        INSERT INTO selection_links(id,tab_id,record)
        SELECT key,json_extract(value,'$.tabId'),value FROM json_each(NEW.json,'$.remoteViewTabHandoffs');");
    for operation in ["INSERT", "UPDATE"] {
        tx.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS selection_on_{operation}
            AFTER {operation} ON state_documents WHEN NEW.kind='browser_session_state'
            BEGIN {update} END;"
        ))
        .map_err(|error| format!("selection_index_trigger_failed:{error}"))?;
    }
    tx.execute_batch("CREATE TRIGGER IF NOT EXISTS selection_on_delete AFTER DELETE ON state_documents
        WHEN OLD.kind='browser_session_state' BEGIN DELETE FROM selection_live; DELETE FROM selection_links; END;
        UPDATE state_documents SET json=json WHERE kind='browser_session_state'
        AND NOT EXISTS (SELECT 1 FROM selection_live);")
        .map_err(|error|format!("selection_index_seed_failed:{error}"))?;
    tx.commit()
        .map_err(|error| format!("selection_index_commit_failed:{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_links_are_indexed_and_follow_legacy_writes_and_rollbacks() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(r#"CREATE TABLE state_documents(kind TEXT PRIMARY KEY,schema_version TEXT,json TEXT);
            INSERT INTO state_documents VALUES('browser_session_state','v1',
            '{"remoteViewTabHandoffs":{"existing":{"tabId":"a"}},"taskOperations":{"closed":{}},"tabs":{"a":{}}}');"#).unwrap();
        ensure(&db).unwrap();
        ensure(&db).unwrap();
        let live: String = db
            .query_row("SELECT json FROM selection_live", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&live).unwrap(),
            serde_json::json!({"tabs":{"a":{}}})
        );
        let lookup = |connection: &Connection| {
            connection
                .query_row(
                    "SELECT tab_id FROM selection_links WHERE id='existing'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .unwrap()
        };
        assert_eq!(lookup(&db), "a");
        let tx = db.transaction().unwrap();
        tx.execute("UPDATE state_documents SET json=json_set(json,'$.remoteViewTabHandoffs.existing.tabId','b')",[]).unwrap();
        assert_eq!(lookup(&tx), "b");
        tx.rollback().unwrap();
        assert_eq!(lookup(&db), "a");
        db.execute(
            "UPDATE state_documents SET json=json_remove(json,'$.remoteViewTabHandoffs.existing')",
            [],
        )
        .unwrap();
        let count: i64 = db
            .query_row("SELECT count(*) FROM selection_links", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}
