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

pub(in crate::native) fn presentation_installed(connection: &Connection) -> rusqlite::Result<bool> {
    connection.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='presentation_rows')", [], |row| row.get(0))
}

pub(super) fn ensure(connection: &Connection) -> Result<(), String> {
    let current = |db: &Connection| {
        db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='trigger' AND name='selection_links_on_update_v2')",
        [], |r| r.get::<_,bool>(0),
    ).map_err(|error|format!("selection_index_inspect_failed:{error}"))
    };
    if current(connection)? && presentation_installed(connection).map_err(|e| e.to_string())? {
        return Ok(());
    }
    let tx = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)
        .map_err(|error| format!("selection_index_begin_failed:{error}"))?;
    if !presentation_installed(&tx).map_err(|e| e.to_string())? {
        tx.execute_batch(include_str!("browser_presentation_index.sql"))
            .map_err(|error| format!("presentation_index_install_failed:{error}"))?;
    }
    if current(&tx)? {
        return tx
            .commit()
            .map_err(|error| format!("selection_index_commit_failed:{error}"));
    }
    let seed = !installed(&tx)?;
    let live = format!("INSERT INTO selection_live(kind,schema_version,json)
        VALUES(NEW.kind,NEW.schema_version,json_remove(NEW.json,{HISTORY_PATHS}))
        ON CONFLICT(kind) DO UPDATE SET schema_version=excluded.schema_version,json=excluded.json
        WHERE selection_live.schema_version IS NOT excluded.schema_version OR selection_live.json IS NOT excluded.json;");
    let links = "DELETE FROM selection_links WHERE id NOT IN
        (SELECT key FROM json_each(NEW.json,'$.remoteViewTabHandoffs'));
        INSERT INTO selection_links(id,tab_id,record)
        SELECT key,json_extract(value,'$.tabId'),value FROM json_each(NEW.json,'$.remoteViewTabHandoffs') WHERE true
        ON CONFLICT(id) DO UPDATE SET tab_id=excluded.tab_id,record=excluded.record
        WHERE selection_links.record IS NOT excluded.record;";
    tx.execute_batch(&format!("CREATE TABLE IF NOT EXISTS selection_live(
            kind TEXT PRIMARY KEY, schema_version TEXT NOT NULL, json TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS selection_links(
            id TEXT PRIMARY KEY, tab_id TEXT NOT NULL, record TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS selection_links_tab ON selection_links(tab_id);
        DROP TRIGGER IF EXISTS selection_on_INSERT;
        DROP TRIGGER IF EXISTS selection_on_UPDATE;
        CREATE TRIGGER selection_on_INSERT AFTER INSERT ON state_documents WHEN NEW.kind='browser_session_state'
            BEGIN {live} {links} END;
        CREATE TRIGGER selection_on_UPDATE AFTER UPDATE ON state_documents WHEN NEW.kind='browser_session_state'
            BEGIN {live} END;
        CREATE TRIGGER selection_links_on_update_v2 AFTER UPDATE ON state_documents WHEN NEW.kind='browser_session_state'
            AND (NEW.kind IS NOT OLD.kind OR json_extract(NEW.json,'$.remoteViewTabHandoffs') IS NOT json_extract(OLD.json,'$.remoteViewTabHandoffs'))
            BEGIN {links} END;
        CREATE TRIGGER IF NOT EXISTS selection_on_delete AFTER DELETE ON state_documents WHEN OLD.kind='browser_session_state'
            BEGIN DELETE FROM selection_live; DELETE FROM selection_links; END;"))
        .map_err(|error|format!("selection_index_trigger_failed:{error}"))?;
    if seed {
        tx.execute_batch(&format!("INSERT INTO selection_live SELECT kind,schema_version,json_remove(json,{HISTORY_PATHS})
            FROM state_documents WHERE kind='browser_session_state';
            INSERT INTO selection_links SELECT link.key,json_extract(link.value,'$.tabId'),link.value
            FROM state_documents s,json_each(s.json,'$.remoteViewTabHandoffs') link WHERE s.kind='browser_session_state';"))
            .map_err(|error|format!("selection_index_seed_failed:{error}"))?;
    }
    tx.commit()
        .map_err(|error| format!("selection_index_commit_failed:{error}"))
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

    #[test]
    fn unrelated_legacy_write_does_not_republish_existing_links() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE state_documents(kind TEXT PRIMARY KEY,schema_version TEXT,json TEXT)",
        )
        .unwrap();
        ensure(&db).unwrap();
        let links: serde_json::Map<_, _> = (0..2048)
            .map(|i| {
                (
                    format!("link-{i}"),
                    serde_json::json!({"tabId":format!("tab-{i}")}),
                )
            })
            .collect();
        let state = serde_json::json!({"remoteViewTabHandoffs":links,"taskOperations":{}});
        db.execute(
            "INSERT INTO state_documents VALUES ('browser_session_state','v1',?1)",
            [state.to_string()],
        )
        .unwrap();
        let before = db.total_changes();
        db.execute("UPDATE state_documents SET json=json_set(json,'$.taskOperations.click','acknowledged')",[]).unwrap();
        assert_eq!(
            db.total_changes() - before,
            1,
            "only the canonical receipt changed"
        );
        let before = db.total_changes();
        db.execute("UPDATE state_documents SET json=json_set(json,'$.remoteViewTabHandoffs.link-14.tabId','replacement')",[]).unwrap();
        assert_eq!(
            db.total_changes() - before,
            2,
            "only the canonical document and one link changed"
        );
    }

    #[test]
    fn upgrade_preserves_links_and_replace_and_delete_follow_the_canonical_document() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(r#"CREATE TABLE state_documents(kind TEXT PRIMARY KEY,schema_version TEXT,json TEXT);
            CREATE TABLE selection_live(kind TEXT PRIMARY KEY,schema_version TEXT,json TEXT);
            CREATE TABLE selection_links(id TEXT PRIMARY KEY,tab_id TEXT,record TEXT);
            INSERT INTO state_documents VALUES('browser_session_state','v1','{"remoteViewTabHandoffs":{"a":{"tabId":"first"}}}');
            INSERT INTO selection_links VALUES('a','first','{"tabId":"first"}');
            INSERT INTO selection_live VALUES('browser_session_state','v1','{}');
            CREATE TRIGGER selection_on_UPDATE AFTER UPDATE ON state_documents BEGIN DELETE FROM selection_links; END;"#).unwrap();
        let before = db.total_changes();
        ensure(&db).unwrap();
        db.execute_batch("UPDATE state_documents SET json=json_set(json,'$.taskOperations',1)")
            .unwrap();
        assert_eq!(db.total_changes() - before, 1);
        let tab = || {
            db.query_row("SELECT tab_id FROM selection_links", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
        };
        assert_eq!(tab(), "first");
        db.execute_batch(r#"INSERT OR REPLACE INTO state_documents VALUES('browser_session_state','v2','{"remoteViewTabHandoffs":{"b":{"tabId":"second"}}}')"#).unwrap();
        assert_eq!(tab(), "second");
        db.execute_batch("DELETE FROM state_documents").unwrap();
        assert_eq!(db.query_row("SELECT (SELECT count(*) FROM selection_live)+(SELECT count(*) FROM selection_links)", [], |r|r.get::<_,i64>(0)).unwrap(),0);
    }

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
