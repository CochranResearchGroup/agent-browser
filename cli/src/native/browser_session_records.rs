//! One row per live session record, handoff link and task action.
//!
//! Each history entry has its own row. Its ordinal preserves the order of duplicates.
//! An action belongs to its task, and a policy entry to its policy map.
use agent_browser_service_model::BrowserTaskOperation;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub(crate) const ACTIONS: &str = "taskOperations";
pub(crate) const LINKS: &str = "remoteViewTabHandoffs";
const FIELDS: &str = "field";
/// Maps of maps: one row per inner entry, owned by the outer key.
const NESTED: [&str; 2] = [ACTIONS, "hostPolicies"];
/// Ordered collections stored outside the live ownership projection.
const HISTORY: [&str; 6] = [
    "historyCompactionEvents",
    "navigationDailySummaries",
    "navigationHistory",
    "sessionHistory",
    "tabHistory",
    "taskArtifactReferences",
];

/// `selection_live` and `selection_links` keep their established names and
/// columns, but are views. Nothing is stored twice.
const SCHEMA: &str = include_str!("browser_session_records.sql");

pub(crate) type Identity = (String, String, String);
type Rows = BTreeMap<Identity, String>;

pub(crate) fn install(connection: &Connection) -> Result<(), String> {
    connection
        .execute_batch(SCHEMA)
        .map_err(|error| format!("browser_session_records_install_failed:{error}"))
}

fn split(value: Value) -> Result<(Map<String, Value>, Rows), String> {
    let Value::Object(fields) = value else {
        return Err("browser_session_records_invalid".into());
    };
    let mut history = Map::new();
    let mut rows = BTreeMap::new();
    let mut add = |collection: &str, owner: &str, key: String, value: &Value| {
        rows.insert((collection.into(), owner.into(), key), value.to_string());
    };
    for (field, value) in fields {
        if HISTORY.contains(&field.as_str()) {
            history.insert(field, value);
        } else if NESTED.contains(&field.as_str()) {
            for (owner, entry) in value.as_object().ok_or("browser_session_records_invalid")? {
                let Value::Object(entries) = entry else {
                    add(&field, "", owner.clone(), entry);
                    continue;
                };
                // An owner can be known before its first entry. Keep that fact.
                if entries.is_empty() {
                    add(&field, owner, String::new(), &Value::Null);
                }
                for (key, entry) in entries {
                    add(&field, owner, key.clone(), entry);
                }
            }
        } else if let Value::Object(entries) = value {
            for (key, entry) in entries {
                add(&field, "", key, &entry);
            }
        } else {
            add(FIELDS, "", field, &value);
        }
    }
    Ok((history, rows))
}

/// Check direct snapshot edits by the same identities that save() uses.
/// A resident publishing a completed browser effect reconciles separately.
pub(super) fn reject_overlapping_edits(
    expected: &agent_browser_service_model::BrowserSessionState,
    proposed: &agent_browser_service_model::BrowserSessionState,
    current: &agent_browser_service_model::BrowserSessionState,
) -> Result<(), String> {
    if expected == current || expected == proposed {
        return Ok(());
    }
    let rows = |state: &agent_browser_service_model::BrowserSessionState| {
        split(serde_json::to_value(state).map_err(|_| "browser_session_records_invalid")?)
            .map(|(_, rows)| rows)
    };
    let base = rows(expected)?;
    let next = rows(proposed)?;
    let actual = rows(current)?;
    for key in base.keys().chain(next.keys()) {
        if base.get(key) != next.get(key)
            && base.get(key) != actual.get(key)
            && next.get(key) != actual.get(key)
        {
            return Err("browser_session_record_conflict".into());
        }
    }
    Ok(())
}

fn insert(state: &mut Map<String, Value>, id: Identity, json: &str) -> Result<(), String> {
    let (collection, owner, key) = id;
    let value: Value = serde_json::from_str(json)
        .map_err(|_| format!("browser_session_record_invalid:{collection}"))?;
    if collection == FIELDS {
        state.insert(key, value);
        return Ok(());
    }
    let mut entries = state
        .entry(collection.clone())
        .or_insert_with(|| Value::Object(Map::new()));
    if !owner.is_empty() {
        entries = entries
            .as_object_mut()
            .ok_or("browser_session_records_invalid")?
            .entry(owner)
            .or_insert_with(|| Value::Object(Map::new()));
        if key.is_empty() {
            return Ok(());
        }
    }
    entries
        .as_object_mut()
        .ok_or("browser_session_records_invalid")?
        .insert(key, value);
    Ok(())
}

fn stored(connection: &Connection) -> Result<Rows, String> {
    let failed = |error| format!("browser_session_records_read_failed:{error}");
    connection
        .prepare("SELECT collection,owner,key,json FROM session_records")
        .map_err(failed)?
        .query_map([], |row| {
            Ok(((row.get(0)?, row.get(1)?, row.get(2)?), row.get(3)?))
        })
        .map_err(failed)?
        .collect::<Result<_, _>>()
        .map_err(failed)
}

/// The schema version and the full state, joined from one moment. A caller that
/// also needs other records opens the transaction itself.
pub(crate) fn load(connection: &Connection) -> Result<Option<(String, Value)>, String> {
    let failed =
        |error| format!("browser_runtime_document_read_failed:browser_session_state:{error}");
    let transaction = connection
        .is_autocommit()
        .then(|| connection.unchecked_transaction())
        .transpose()
        .map_err(failed)?;
    let document: Option<(String, String)> = connection
        .query_row(
            "SELECT schema_version,shape FROM session_metadata WHERE kind='browser_session_state'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(failed)?;
    let state = document
        .map(|(schema, history)| Ok::<_, String>((schema, assemble(connection, &history)?)))
        .transpose()?;
    if let Some(transaction) = transaction {
        transaction.commit().map_err(failed)?;
    }
    Ok(state)
}

fn assemble(connection: &Connection, history: &str) -> Result<Value, String> {
    let mut state: Map<String, Value> =
        serde_json::from_str(history).map_err(|_| "terminal_history_document_invalid")?;
    for ((collection, owner, _), json) in history_rows(connection)? {
        let target = state
            .get_mut(&collection)
            .ok_or("session_history_shape_missing")?;
        let target = if collection == "taskArtifactReferences" {
            target
                .get_mut(owner)
                .ok_or("session_artifact_owner_missing")?
        } else {
            target
        };
        target
            .as_array_mut()
            .ok_or("session_history_array_missing")?
            .push(serde_json::from_str(&json).map_err(|_| "session_history_row_invalid")?);
    }
    for (id, json) in stored(connection)? {
        insert(&mut state, id, &json)?;
    }
    Ok(Value::Object(state))
}

pub(super) fn is_history(field: &str) -> bool {
    HISTORY.contains(&field)
}

fn read_failed(error: rusqlite::Error) -> String {
    format!("browser_session_records_read_failed:{error}")
}

/// One record's stored JSON.
pub(super) fn get(
    connection: &Connection,
    collection: &str,
    owner: &str,
    key: &str,
) -> Result<Option<String>, String> {
    connection
        .prepare_cached(
            "SELECT json FROM session_records WHERE collection=?1 AND owner=?2 AND key=?3",
        )
        .and_then(|mut query| {
            query
                .query_row([collection, owner, key], |row| row.get(0))
                .optional()
        })
        .map_err(read_failed)
}

/// Keep conflicting provider targets visible to the automation switch.
/// Unbound tabs and links from other desktops do not participate.
pub(super) fn desktop_bindings(
    connection: &Connection,
    desktop: &str,
    browser: &str,
) -> Result<Vec<(String, String)>, String> {
    connection
        .prepare_cached(
            "SELECT link.key,link.json FROM session_records link
         CROSS JOIN session_records tab
         WHERE link.collection='remoteViewTabHandoffs'
           AND json_extract(link.json,'$.targetExpired') IS NOT 1
           AND json_extract(link.json,'$.nativeObservation.providerTarget.desktopId')=?1
           AND tab.collection='tabs' AND tab.owner=''
           AND tab.key=json_extract(link.json,'$.tabId')
           AND json_extract(tab.json,'$.browserId')=?2",
        )
        .map_err(read_failed)?
        .query_map([desktop, browser], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(read_failed)?
        .collect::<Result<_, _>>()
        .map_err(read_failed)
}

/// One whole collection as it appears in the state.
pub(super) fn collection(connection: &Connection, name: &str) -> Result<Option<Value>, String> {
    let rows: Vec<(String, String, String)> = connection
        .prepare_cached("SELECT owner,key,json FROM session_records WHERE collection=?1")
        .map_err(read_failed)?
        .query_map([name], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(read_failed)?
        .collect::<Result<_, _>>()
        .map_err(read_failed)?;
    let mut state = Map::new();
    for (owner, key, json) in rows {
        insert(&mut state, (name.into(), owner, key), &json)?;
    }
    Ok(state.remove(name))
}

/// The number of the latest change.
pub(crate) fn cursor(connection: &Connection) -> Result<i64, String> {
    connection
        .prepare_cached("SELECT coalesce(max(seq),0) FROM session_changes")
        .and_then(|mut query| query.query_row([], |row| row.get(0)))
        .map_err(read_failed)
}

/// Records changed after `after`, each once. `None` when the log was pruned
/// past it. The caller holds one read transaction.
pub(crate) fn changed(
    connection: &Connection,
    after: i64,
) -> Result<Option<(i64, std::collections::BTreeSet<Identity>)>, String> {
    let latest = cursor(connection)?;
    // A record that is gone by now also has a later entry with its names.
    let rows: Vec<Option<Identity>> = connection
        .prepare_cached(
            "SELECT coalesce(c.collection,r.collection),coalesce(c.owner,r.owner),coalesce(c.key,r.key)
             FROM session_changes c LEFT JOIN session_records r ON r.id=c.record WHERE c.seq>?1",
        )
        .map_err(read_failed)?
        .query_map([after], |row| {
            let Some(collection) = row.get(0)? else {
                return Ok(None);
            };
            Ok(Some((collection, row.get(1)?, row.get(2)?)))
        })
        .map_err(read_failed)?
        .collect::<Result<_, _>>()
        .map_err(read_failed)?;
    // Numbers have no gaps, so a missing one means it was pruned.
    if latest < after || rows.len() as i64 != latest - after {
        return Ok(None);
    }
    Ok(Some((latest, rows.into_iter().flatten().collect())))
}

/// Handoff links pin the history they refer to.
pub(crate) fn links(connection: &Connection) -> Result<Value, String> {
    let json: String = connection
        .query_row(
            "SELECT json_group_object(id,json(record)) FROM selection_links",
            [],
            |row| row.get(0),
        )
        .map_err(|error| format!("browser_session_records_read_failed:{error}"))?;
    serde_json::from_str(&json).map_err(|_| "browser_session_record_invalid".into())
}

type HistoryRows = BTreeMap<(String, String, i64), String>;

fn history_rows(db: &Connection) -> Result<HistoryRows, String> {
    db.prepare("SELECT collection,owner,ordinal,json FROM session_history_rows")
        .map_err(read_failed)?
        .query_map([], |row| {
            Ok(((row.get(0)?, row.get(1)?, row.get(2)?), row.get(3)?))
        })
        .map_err(read_failed)?
        .collect::<Result<_, _>>()
        .map_err(read_failed)
}

fn save_history(
    db: &Connection,
    schema: &str,
    mut shape: Map<String, Value>,
) -> Result<(), String> {
    let mut prior = history_rows(db)?;
    let mut upsert = db
        .prepare_cached(
            "INSERT INTO session_history_rows(collection,owner,ordinal,json) VALUES(?1,?2,?3,?4)
           ON CONFLICT(collection,owner,ordinal) DO UPDATE SET json=excluded.json",
        )
        .map_err(read_failed)?;
    for (collection, value) in &mut shape {
        let mut save_list = |owner: &str, items: &mut Value| -> Result<(), String> {
            // Retention leaves gaps. Preserve the sequence of surviving keys
            // so appending a record after cleanup writes just that record.
            let start = (collection.clone(), owner.to_owned(), i64::MIN);
            let end = (collection.clone(), owner.to_owned(), i64::MAX);
            let ordinals: Vec<_> = prior.range(start..=end).map(|(key, _)| key.2).collect();
            let mut last = -1_i64;
            for (index, row) in items
                .as_array_mut()
                .ok_or("session_history_array_invalid")?
                .drain(..)
                .enumerate()
            {
                last = match ordinals.get(index) {
                    Some(&ordinal) => ordinal,
                    None => last
                        .checked_add(1)
                        .ok_or("session_history_ordinal_exhausted")?,
                };
                let key = (collection.clone(), owner.to_owned(), last);
                let json = row.to_string();
                if prior.remove(&key).as_ref() != Some(&json) {
                    upsert
                        .execute(params![collection, owner, key.2, json])
                        .map_err(read_failed)?;
                }
            }
            Ok(())
        };
        if collection == "taskArtifactReferences" {
            for (owner, items) in value
                .as_object_mut()
                .ok_or("session_artifact_map_invalid")?
            {
                save_list(owner, items)?;
            }
        } else {
            save_list("", value)?;
        }
    }
    let mut delete = db
        .prepare_cached(
            "DELETE FROM session_history_rows WHERE collection=?1 AND owner=?2 AND ordinal=?3",
        )
        .map_err(read_failed)?;
    for (name, owner, index) in prior.keys() {
        delete
            .execute(params![name, owner, index])
            .map_err(read_failed)?;
    }
    db.execute("INSERT INTO session_metadata(kind,schema_version,shape) VALUES('browser_session_state',?1,?2)
          ON CONFLICT(kind) DO UPDATE SET schema_version=excluded.schema_version,shape=excluded.shape
          WHERE schema_version IS NOT excluded.schema_version OR shape IS NOT excluded.shape",
          params![schema,Value::Object(shape).to_string()]).map_err(read_failed)?;
    Ok(())
}

/// Write only the rows that differ. The caller holds the writer transaction
/// and has already compared or merged against the current state.
pub(crate) fn save(connection: &Connection, schema: &str, value: Value) -> Result<(), String> {
    let failed = |error| format!("browser_runtime_document_save_failed:{error}");
    let (history, rows) = split(value)?;
    let mut previous = stored(connection)?;
    for (id, json) in &rows {
        if previous.remove(id).as_ref() != Some(json) {
            put(connection, &id.0, &id.1, &id.2, json)?;
        }
    }
    for (collection, owner, key) in previous.keys() {
        connection
            .execute(
                "DELETE FROM session_records WHERE collection=?1 AND owner=?2 AND key=?3",
                params![collection, owner, key],
            )
            .map_err(failed)?;
    }
    save_history(connection, schema, history)
}

pub(crate) fn put_record(
    connection: &Connection,
    collection: &str,
    key: &str,
    record: &impl serde::Serialize,
) -> Result<(), String> {
    let value = serde_json::to_value(record).map_err(|error| error.to_string())?;
    put(connection, collection, "", key, &value.to_string())
}

/// One task's active actions, read by key.
pub(crate) fn task_actions(
    connection: &Connection,
    task: &str,
) -> Result<BTreeMap<String, BrowserTaskOperation>, String> {
    let failed = |_| "browser_task_operation_read_failed".to_string();
    connection
        .prepare("SELECT key,json FROM session_records WHERE collection='taskOperations' AND owner=?1 AND key<>''")
        .map_err(failed)?
        .query_map([task], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))
        .map_err(failed)?
        .map(|row| {
            let (request, json) = row.map_err(failed)?;
            let action = serde_json::from_str(&json)
                .map_err(|_| "browser_task_operation_document_invalid")?;
            Ok((request, action))
        })
        .collect()
}

/// Store one record. `json` must be compact with sorted keys, as `Value` writes it.
pub(crate) fn put(
    connection: &Connection,
    collection: &str,
    owner: &str,
    key: &str,
    json: &str,
) -> Result<(), String> {
    connection
        .prepare_cached(
            "INSERT INTO session_records(collection,owner,key,json) VALUES(?1,?2,?3,?4)
             ON CONFLICT(collection,owner,key) DO UPDATE SET json=excluded.json",
        )
        .and_then(|mut statement| statement.execute(params![collection, owner, key, json]))
        .map(|_| ())
        .map_err(|error| format!("browser_session_record_write_failed:{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE state_documents(kind TEXT PRIMARY KEY,schema_version TEXT NOT NULL,json TEXT NOT NULL)").unwrap();
        install(&db).unwrap();
        db
    }

    fn state() -> Value {
        json!({"schemaVersion":"v1","nextSessionSequence":3,"lastRemoteViewDesktopId":null,
            "sharedBrowserIds":["b"],"hostPolicies":{"revision":1,"audit":[],"appDefaults":{},
                "taskOverrides":{"s":{"mode":"a"},"other":{"mode":"b"}}},
            "sessions":{"s":{"id":"s"}},"browsers":{"b":{"pid":1}},
            "tabs":{"t":{"browserId":"b","targetId":"target","at":1},"u":{"browserId":"b","targetId":"other"}},
            "remoteViewTabHandoffs":{"link":{"tabId":"t"},"peer":{"tabId":"u"}},
            "taskOperations":{"s":{"one":{"state":"pending"}},"empty":{}},
            "tabHistory":[{"id":"old"}],"taskArtifactReferences":{"s":[]}})
    }

    fn load(db: &Connection) -> Value {
        super::load(db).unwrap().unwrap().1
    }

    #[test]
    fn saving_after_retention_preserves_surviving_history_rows() {
        let db = database();
        save(&db, "v1", json!({"tabHistory":[1,2,3,4]})).unwrap();
        db.execute(
            "DELETE FROM session_history_rows WHERE ordinal IN (0,2)",
            [],
        )
        .unwrap();
        let mut value = load(&db);
        assert_eq!(value, json!({"tabHistory":[2,4]}));
        let before = db.total_changes();
        save(&db, "v1", value.clone()).unwrap();
        assert_eq!(
            db.total_changes(),
            before,
            "unchanged survivors were rewritten"
        );
        value["tabHistory"].as_array_mut().unwrap().push(json!(5));
        save(&db, "v1", value.clone()).unwrap();
        assert_eq!(load(&db), value);
    }

    #[test]
    fn history_rows_preserve_order_duplicates_and_empty_collections_without_a_document() {
        let db = database();
        let value = json!({"tabHistory":[{"id":"z"},{"id":"a"},{"id":"z"}],"sessionHistory":[],"taskArtifactReferences":{"task":[{"id":"one"},{"id":"two"}],"empty":[]}});
        save(&db, "v1", value.clone()).unwrap();
        assert_eq!(load(&db), value);
        let count = |table: &str| {
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        };
        assert_eq!(count("state_documents"), 0);
        assert_eq!(count("session_history_rows"), 5);
        let prior = db.total_changes();
        save(&db, "v1", value).unwrap();
        assert_eq!(db.total_changes(), prior);
    }

    #[test]
    fn records_survive_a_round_trip_and_a_save_writes_only_what_changed() {
        let db = database();
        let mut value = state();
        save(&db, "v1", value.clone()).unwrap();
        assert_eq!(load(&db), value);

        let before = cursor(&db).unwrap();
        save(&db, "v1", value.clone()).unwrap();
        assert_eq!(cursor(&db).unwrap(), before, "an unchanged save wrote rows");

        value["tabs"]["t"]["at"] = json!(2);
        value["taskOperations"]["s"]["two"] = json!({"state":"pending"});
        value["hostPolicies"]["taskOverrides"]["s"]["mode"] = json!("c");
        value["browsers"].as_object_mut().unwrap().clear();
        save(&db, "v1", value.clone()).unwrap();
        assert_eq!(
            cursor(&db).unwrap() - before,
            4,
            "one row per changed record"
        );
        value.as_object_mut().unwrap().remove("browsers");
        assert_eq!(load(&db), value);
    }

    #[test]
    fn a_full_load_never_mixes_two_commits() {
        let path =
            std::env::temp_dir().join(format!("ab-session-records-{}", uuid::Uuid::new_v4()));
        let writer = Connection::open(&path).unwrap();
        writer.pragma_update(None, "journal_mode", "WAL").unwrap();
        writer.execute_batch("CREATE TABLE state_documents(kind TEXT PRIMARY KEY,schema_version TEXT NOT NULL,json TEXT NOT NULL)").unwrap();
        install(&writer).unwrap();
        let publish = |number: u64| {
            let tx = writer.unchecked_transaction().unwrap();
            let value = json!({"nextSessionSequence":number,"tabHistory":[number]});
            save(&tx, "v1", value).unwrap();
            tx.commit().unwrap();
        };
        publish(0);
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let db = Connection::open(&path).unwrap();
                db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let value = load(&db);
                    assert_eq!(value["tabHistory"][0], value["nextSessionSequence"]);
                }
            });
            for number in 1..500 {
                publish(number);
            }
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            reader.join().unwrap();
        });
        drop(writer);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn live_and_link_views_exclude_actions_and_history() {
        let db = database();
        save(&db, "v1", state()).unwrap();
        let live: String = db
            .query_row(
                "SELECT json FROM selection_live WHERE kind='browser_session_state' AND schema_version='v1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut expected = state();
        for field in HISTORY.iter().chain(&[ACTIONS, LINKS]) {
            expected.as_object_mut().unwrap().remove(*field);
        }
        assert_eq!(serde_json::from_str::<Value>(&live).unwrap(), expected);
        let plan: String = db
            .query_row(
                "EXPLAIN QUERY PLAN SELECT id FROM selection_links WHERE tab_id='t'",
                [],
                |r| r.get(3),
            )
            .unwrap();
        assert!(plan.contains("session_record_links"), "{plan}");
        assert_eq!(links(&db).unwrap()["link"]["tabId"], "t");
    }
}
