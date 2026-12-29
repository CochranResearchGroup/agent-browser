//! One browser's cooperative control in the runtime store. The outer file
//! lock also coordinates lost-task retirement. The SQLite writer decides
//! permission and records dispatch in the same transaction.
use super::*;
use crate::native::browser_session_store::runtime_migration::{
    fingerprint, unambiguous_json, RecordFingerprint,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
pub(super) enum Scope<'a> {
    Full,
    Gate,
    Flight(&'a str),
}

fn database_error(_: rusqlite::Error) -> String {
    "browser_control_store_unavailable".into()
}

fn key(path: &Path) -> Result<&str, String> {
    path.file_stem()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "browser_control_path_invalid".into())
}

/// Release only this owner's dispatched request. Legacy or uncertain flights
/// stay visible, even if another task supplies a matching request ID.
pub(in crate::native) fn finish_page(
    db: &Connection,
    browser: &str,
    request: &str,
) -> Result<(), String> {
    let path = super::path(browser)?;
    let owner = (std::process::id(), super::dispatch_owner()?);
    db.execute(
        "DELETE FROM browser_flights WHERE browser=?1 AND request=?2 AND state='dispatched' AND owner=?3",
        params![key(&path)?,request,encode(&owner)?],
    ).map_err(database_error)?;
    Ok(())
}

fn decode<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|_| "browser_control_state_invalid".into())
}
fn encode(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|_| "browser_control_encode_failed".into())
}

fn load(db: &Connection, browser: &str, scope: Scope<'_>) -> Result<Option<Control>, String> {
    let Some(header): Option<String> = db
        .query_row(
            "SELECT header FROM browser_control WHERE browser=?1",
            [browser],
            |r| r.get(0),
        )
        .optional()
        .map_err(database_error)?
    else {
        return Ok(None);
    };
    let mut control: Control = decode(&header)?;
    if matches!(scope, Scope::Full) {
        let audit: String = db
            .query_row(
                "SELECT audit FROM browser_control_audit WHERE browser=?1",
                [browser],
                |r| r.get(0),
            )
            .map_err(database_error)?;
        control.audit = decode(&audit)?;
    }
    let (query, request) = match scope {
        Scope::Gate => return Ok(Some(control)),
        Scope::Flight(request) => (
            "SELECT request,state,owner FROM browser_flights WHERE browser=?1 AND request=?2",
            Some(request),
        ),
        Scope::Full => (
            "SELECT request,state,owner FROM browser_flights WHERE browser=?1 AND ?2 IS NULL",
            None,
        ),
    };
    let mut stmt = db.prepare_cached(query).map_err(database_error)?;
    let mut rows = stmt
        .query(params![browser, request])
        .map_err(database_error)?;
    while let Some(row) = rows.next().map_err(database_error)? {
        let id: String = row.get(0).map_err(database_error)?;
        if let Some(state) = row.get::<_, Option<String>>(1).map_err(database_error)? {
            control.flights.insert(id.clone(), state);
        }
        if let Some(owner) = row.get::<_, Option<String>>(2).map_err(database_error)? {
            control.owners.insert(id, decode(&owner)?);
        }
    }
    Ok(Some(control))
}

fn header(control: &Control) -> Result<String, String> {
    encode(&Control {
        epoch: control.epoch,
        human: control.human,
        pause_reads: control.pause_reads,
        awaiting_observation: control.awaiting_observation,
        actor: control.actor.clone(),
        reason: control.reason.clone(),
        ..Default::default()
    })
}

fn save(
    db: &Connection,
    browser: &str,
    before: Option<&Control>,
    next: &Control,
) -> Result<(), String> {
    let encoded = header(next)?;
    if before.map(header).transpose()?.as_ref() != Some(&encoded) {
        db.execute(
            "INSERT INTO browser_control(browser,header) VALUES(?1,?2)
                    ON CONFLICT(browser) DO UPDATE SET header=excluded.header",
            params![browser, encoded],
        )
        .map_err(database_error)?;
    }
    if before.is_none_or(|old| old.audit != next.audit) {
        db.execute(
            "INSERT INTO browser_control_audit(browser,audit) VALUES(?1,?2)
                    ON CONFLICT(browser) DO UPDATE SET audit=excluded.audit",
            params![browser, encode(&next.audit)?],
        )
        .map_err(database_error)?;
    }
    let keys = before
        .into_iter()
        .chain([next])
        .flat_map(|c| c.flights.keys().chain(c.owners.keys()))
        .collect::<BTreeSet<_>>();
    for id in keys {
        let state = next.flights.get(id);
        let owner = next.owners.get(id);
        if before.is_some_and(|old| old.flights.get(id) == state && old.owners.get(id) == owner) {
            continue;
        }
        if state.is_none() && owner.is_none() {
            db.execute(
                "DELETE FROM browser_flights WHERE browser=?1 AND request=?2",
                params![browser, id],
            )
            .map_err(database_error)?;
        } else {
            db.execute(
                "INSERT INTO browser_flights(browser,request,state,owner) VALUES(?1,?2,?3,?4)
             ON CONFLICT(browser,request) DO UPDATE SET state=excluded.state,owner=excluded.owner",
                params![browser, id, state, owner.map(encode).transpose()?],
            )
            .map_err(database_error)?;
        }
    }
    Ok(())
}

pub(in crate::native) fn import_migration_control(
    db: &Connection,
    key: &str,
    bytes: &[u8],
) -> Result<BTreeMap<&'static str, RecordFingerprint>, String> {
    let raw =
        std::str::from_utf8(bytes).map_err(|_| "browser_runtime_migration_control_invalid")?;
    let json = unambiguous_json(db, raw)?;
    let before: Control =
        serde_json::from_value(json).map_err(|_| "browser_runtime_migration_control_invalid")?;
    save(db, key, None, &before)?;
    let after = load(db, key, Scope::Full)?.ok_or("browser_runtime_migration_control_missing")?;
    if encode(&before)? != encode(&after)? {
        return Err("browser_runtime_migration_control_mismatch".into());
    }
    Ok(BTreeMap::from([
        ("header", fingerprint(1, header(&after)?.as_bytes())),
        (
            "flights",
            fingerprint(after.flights.len(), encode(&after.flights)?.as_bytes()),
        ),
        (
            "owners",
            fingerprint(after.owners.len(), encode(&after.owners)?.as_bytes()),
        ),
        (
            "audit",
            fingerprint(after.audit.len(), encode(&after.audit)?.as_bytes()),
        ),
    ]))
}

pub(super) fn read_at(path: &Path, scope: Scope<'_>) -> Result<Option<Control>, String> {
    with_database(path, |db| {
        let tx = db.transaction().map_err(database_error)?;
        let control = load(&tx, key(path)?, scope)?;
        tx.commit().map_err(database_error)?;
        Ok(control)
    })
    .map(Option::flatten)
}

pub(super) fn update_at<T>(
    path: &Path,
    scope: Scope<'_>,
    update: &mut Option<impl FnOnce(&mut Control) -> Result<T, String>>,
) -> Result<Option<T>, String> {
    with_database(path, |db| {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let browser = key(path)?;
        let previous = load(&tx, browser, scope)?;
        let mut next = match &previous {
            Some(control) => control.clone(),
            None => legacy_read(path)?,
        };
        let result = update.take().ok_or("browser_control_update_missing")?(&mut next)?;
        if matches!(scope, Scope::Full) {
            human_handoff::retire_legacy_viewers(&mut next);
        }
        save(&tx, browser, previous.as_ref(), &next)?;
        tx.commit().map_err(database_error)?;
        Ok(result)
    })
}

use crate::native::browser_session_store::task_store::{file_identity, FileIdentity};
thread_local! {
    static CONTROL_DB: std::cell::RefCell<Option<(FileIdentity, Connection)>> = const { std::cell::RefCell::new(None) };
}

// Keep a separate connection because callers can already hold the session
// store. Never create a database for a standalone control file.
fn with_database<T>(
    path: &Path,
    run: impl FnOnce(&mut Connection) -> Result<T, String>,
) -> Result<Option<T>, String> {
    let database = path.with_file_name("runtime.sqlite3");
    if !database
        .try_exists()
        .map_err(|_| "browser_control_store_unavailable")?
    {
        return Ok(None);
    }
    let identity = file_identity(&database)?;
    let mut run = Some(run);
    if let Some(value) =
        crate::native::browser_session_store::task_store::SharedSessionStore::try_cached_control(
            &identity, &mut run,
        )?
    {
        return Ok(Some(value));
    }
    let run = run.ok_or("browser_control_update_missing")?;
    CONTROL_DB.with(|cache| {
        let mut cache = cache
            .try_borrow_mut()
            .map_err(|_| "browser_control_store_busy")?;
        if cache.as_ref().is_none_or(|(key, _)| key != &identity) {
            // Resolve the configured directory once. SQLite NOFOLLOW also
            // rejects parent aliases, but the database itself must be a file.
            let parent = database
                .parent()
                .ok_or("browser_control_directory_missing")?
                .canonicalize()
                .map_err(|_| "browser_control_store_unavailable")?;
            let db = Connection::open_with_flags(
                parent.join("runtime.sqlite3"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                    | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .map_err(database_error)?;
            db.busy_timeout(std::time::Duration::from_secs(5))
                .map_err(database_error)?;
            use crate::native::browser_session_store::{
                validate_runtime_schema_with_max, BROWSER_RUNTIME_DATABASE_MAX_SCHEMA,
            };
            validate_runtime_schema_with_max(&db, BROWSER_RUNTIME_DATABASE_MAX_SCHEMA)?;
            *cache = Some((identity, db));
        }
        let (_, db) = cache.as_mut().ok_or("browser_control_store_unavailable")?;
        run(db).map(Some)
    })
}
