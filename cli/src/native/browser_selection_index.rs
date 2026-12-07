//! Transactional read projection for existing-desktop selection. Only the
//! canonical session document is authoritative. Legacy writers maintain these
//! derived rows through SQLite triggers in the same transaction as their write.
use rusqlite::{Connection, Transaction, TransactionBehavior};

const LIVE: &str = "json_remove(NEW.json,'$.remoteViewTabHandoffs','$.taskOperations',
    '$.navigationHistory','$.sessionHistory','$.tabHistory','$.taskArtifactReferences',
    '$.navigationDailySummaries','$.historyCompactionEvents')";

pub(super) fn ensure(connection: &Connection) -> Result<(), String> {
    let installed: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='selection_live')",
        [], |row| row.get(0),
    ).map_err(|error|format!("selection_index_inspect_failed:{error}"))?;
    if installed {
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
        VALUES(NEW.kind,NEW.schema_version,{LIVE})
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
