//! Conversion of an existing Browser Runtime store under host startup admission.
//! Replacing a committed store with its pre-conversion backup could discard
//! the replay fence for a completed action. Recovery must repair forward.

use super::*;
use serde_json::{Map, Value};
use std::fs::File;
use std::io::{ErrorKind, Read};

const MIGRATION_RECEIPT: &str = "record_schema_migration_v10";
const CONTROL_PREFIX: &str = "host-control-";

#[derive(Debug, Eq, PartialEq, Serialize)]
pub(in crate::native) struct RecordFingerprint {
    count: usize,
    sha256: String,
}

#[derive(Debug, Serialize)]
struct MigrationReceipt {
    source_version: i64,
    backup: String,
    backup_files: BTreeMap<String, RecordFingerprint>,
    session_records: BTreeMap<String, RecordFingerprint>,
    custody_records: BTreeMap<String, RecordFingerprint>,
}

/// Called by the admitted host before it publishes any endpoint metadata.
pub(in crate::native) fn prepare_host_startup(socket_directory: &Path) -> Result<bool, String> {
    migrate(
        &BrowserSessionSqliteStore::default_sqlite_path()?,
        || require_previous_host_stopped(socket_directory),
        |_| Ok(()),
    )
}

fn require_previous_host_stopped(socket_directory: &Path) -> Result<(), String> {
    use crate::process_identity::{observe_process, ProcessObservation};
    let check = |pid| {
        match observe_process(pid) {
        ProcessObservation::Missing => Ok(()),
        ProcessObservation::Observed(_) => Err(format!(
            "browser_runtime_migration_previous_host_live:{pid}; stop the previous runtime host before retrying"
        )),
        ProcessObservation::Failed { .. } => Err(
            "browser_runtime_migration_previous_host_unqualified; verify the previous host has stopped"
                .to_string(),
        ),
    }
    };
    // Check the receiving endpoint before its ownership files are overwritten.
    let pid_path = socket_directory.join(format!(
        "{}.pid",
        crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY
    ));
    match fs::read_to_string(pid_path) {
        Ok(raw) => check(
            raw.trim()
                .parse::<u32>()
                .ok()
                .filter(|pid| *pid != 0)
                .ok_or("browser_runtime_migration_previous_host_pid_invalid")?,
        )?,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err("browser_runtime_migration_previous_host_pid_unavailable".into()),
    }

    // An upgrade may start the new executable in a separate socket directory.
    // A reachable selected, fallback, or candidate host still owns its work.
    use crate::runtime_host_ingress::RuntimeHostIngressRepository;
    let ingress = RuntimeHostIngressRepository::default_path();
    if ingress
        .try_exists()
        .map_err(|_| "browser_runtime_migration_ingress_unavailable")?
    {
        let registry = RuntimeHostIngressRepository::new(ingress)
            .load()
            .map_err(|_| "browser_runtime_migration_ingress_unqualified")?;
        if registry.boot_epoch_status() != crate::process_identity::BootEpochStatus::Prior {
            for backend in [
                Some(registry.selected_backend()),
                registry.fallback_backend(),
                registry.candidate_backend(),
            ]
            .into_iter()
            .flatten()
            {
                if backend.pid != 0 {
                    check(backend.pid)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn migrate_existing(path: &Path) -> Result<(), String> {
    migrate(path, || Ok(()), |_| Ok(())).map(|_| ())
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum MigrationStage {
    BackupVerified,
    RecordsWritten,
    BeforeCommit,
}

pub(super) fn migrate(
    path: &Path,
    check_host: impl FnOnce() -> Result<(), String>,
    mut stage: impl FnMut(MigrationStage) -> Result<(), String>,
) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() != 0 => {}
        Ok(_) => return Err("browser_runtime_migration_database_not_regular_or_empty".into()),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "browser_runtime_migration_database_unavailable:{error}"
            ))
        }
    }
    let directory = path
        .parent()
        .ok_or("browser_runtime_database_parent_missing")?
        .canonicalize()
        .map_err(|_| "browser_runtime_migration_directory_unavailable")?;
    let database_path = directory.join(
        path.file_name()
            .ok_or("browser_runtime_database_path_unavailable")?,
    );
    let read_only = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let identity = task_store::file_identity(&database_path)?;
    let source = Connection::open_with_flags(&database_path, read_only).map_err(migration_error)?;
    let observed_version = database_version(&source)?;
    if !(1..BROWSER_RUNTIME_DATABASE_RECORD_SCHEMA).contains(&observed_version) {
        return requires_record_protocol(&source);
    }
    check_host()?;
    let mut writer = Connection::open_with_flags(
        &database_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(migration_error)?;
    // A concurrent writer must finish before a same-snapshot backup can begin.
    writer
        .busy_timeout(Duration::ZERO)
        .map_err(migration_error)?;
    writer
        .execute_batch("PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")
        .map_err(migration_error)?;
    let tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| format!("browser_runtime_migration_writer_unavailable:{error}"))?;
    let version = database_version(&tx)?;
    if version == BROWSER_RUNTIME_DATABASE_RECORD_SCHEMA {
        return requires_record_protocol(&tx);
    }
    if version != observed_version || identity != task_store::file_identity(&database_path)? {
        return Err("browser_runtime_migration_source_changed".into());
    }

    sqlite_integrity_state(&tx)?;
    let controls = ControlSnapshot::capture(&directory)?;
    let (backup, backup_files) = seal_backup(&source, &directory, version, &controls.files)?;
    stage(MigrationStage::BackupVerified)?;
    let state = legacy_session(&tx)?;
    let expected = session_fingerprints(&state);
    drop_legacy_selection_index(&tx)?;
    session_records::install(&tx)?;
    crate::native::browser_task_operation_retention::attach_migrated_receipt_queue(&tx)?;
    session_records::save(&tx, BROWSER_SESSION_STATE_SCHEMA_V1, state)?;
    let (schema, actual) =
        session_records::load(&tx)?.ok_or("browser_runtime_migration_session_metadata_missing")?;
    if schema != BROWSER_SESSION_STATE_SCHEMA_V1 {
        return Err("browser_runtime_migration_session_schema_mismatch".into());
    }
    let actual = session_fingerprints(&actual);
    if expected != actual {
        return Err("browser_runtime_migration_session_records_mismatch".into());
    }
    let mut custody_records = migrate_custody(&tx)?;
    for (name, bytes) in &controls.files {
        if let Some(key) = name.strip_suffix(".json") {
            for (kind, digest) in
                crate::native::browser_host_control::import_migration_control(&tx, key, bytes)?
            {
                custody_records.insert(format!("{key}.{kind}"), digest);
            }
        }
    }
    super::selection_index::ensure_in_transaction(&tx)?;
    stage(MigrationStage::RecordsWritten)?;

    let receipt = MigrationReceipt {
        source_version: version,
        backup,
        backup_files,
        session_records: expected,
        custody_records,
    };
    tx.execute(
        "DELETE FROM state_documents WHERE kind=?1",
        [SESSION_STATE_DOCUMENT],
    )
    .map_err(migration_error)?;
    tx.execute(
        "INSERT INTO runtime_metadata(key, value) VALUES (?1,?2)",
        params![
            MIGRATION_RECEIPT,
            serde_json::to_string(&receipt)
                .map_err(|_| "browser_runtime_migration_receipt_invalid")?
        ],
    )
    .map_err(migration_error)?;
    tx.pragma_update(None, "user_version", BROWSER_RUNTIME_DATABASE_RECORD_SCHEMA)
        .map_err(migration_error)?;
    validate_runtime_schema(&tx)?;
    sqlite_integrity_state(&tx)?;
    stage(MigrationStage::BeforeCommit)?;
    controls.verify(&directory)?;
    if identity != task_store::file_identity(&database_path)? {
        return Err("browser_runtime_migration_source_changed".into());
    }
    tx.commit().map_err(migration_error)?;
    Ok(true)
}

fn requires_record_protocol(db: &Connection) -> Result<bool, String> {
    validate_runtime_schema(db)?;
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM runtime_metadata WHERE key=?1)",
        [MIGRATION_RECEIPT],
        |row| row.get(0),
    )
    .map_err(migration_error)
}

fn migration_error(error: rusqlite::Error) -> String {
    format!("browser_runtime_migration_sqlite:{error}")
}

fn database_version(db: &Connection) -> Result<i64, String> {
    db.pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(migration_error)
}

fn legacy_session(db: &Connection) -> Result<Value, String> {
    let (schema, json): (String, String) = db
        .query_row(
            "SELECT schema_version,json FROM state_documents WHERE kind=?1",
            [SESSION_STATE_DOCUMENT],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(migration_error)?
        .ok_or("browser_runtime_migration_session_missing")?;
    if schema != BROWSER_SESSION_STATE_SCHEMA_V1 {
        return Err("browser_runtime_migration_session_schema_unsupported".into());
    }
    let state = unambiguous_json(db, &json)?;
    serde_json::from_value::<BrowserSessionState>(state.clone())
        .map_err(|_| "browser_runtime_migration_session_invalid")?;
    if state
        .get("schemaVersion")
        .and_then(Value::as_str)
        .is_some_and(|version| version != BROWSER_SESSION_STATE_SCHEMA_V1)
    {
        return Err("browser_runtime_migration_session_schema_unsupported".into());
    }
    Ok(state)
}

pub(in crate::native) fn unambiguous_json(db: &Connection, json: &str) -> Result<Value, String> {
    let value =
        serde_json::from_str(json).map_err(|_| "browser_runtime_migration_document_invalid")?;
    let ambiguous: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM json_tree(?1) WHERE key IS NOT NULL
            GROUP BY parent,key HAVING count(*)>1)",
            [json],
            |row| row.get(0),
        )
        .map_err(migration_error)?;
    if ambiguous {
        return Err("browser_runtime_migration_duplicate_record_key".into());
    }
    Ok(value)
}

fn session_fingerprints(state: &Value) -> BTreeMap<String, RecordFingerprint> {
    state
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(field, value)| {
            let count = match (field.as_str(), value) {
                (_, Value::Array(items)) => items.len(),
                ("taskOperations" | "hostPolicies", Value::Object(entries)) => entries
                    .values()
                    .map(|entry| entry.as_object().map_or(1, Map::len))
                    .sum(),
                ("taskArtifactReferences", Value::Object(entries)) => entries
                    .values()
                    .map(|entry| entry.as_array().map_or(1, Vec::len))
                    .sum(),
                (_, Value::Object(entries)) => entries.len(),
                _ => 1,
            };
            // Empty live maps may be reconstructed from the model defaults.
            // History shapes and known empty nested owners remain explicit.
            if count == 0
                && field != "taskArtifactReferences"
                && value.as_object().is_some_and(Map::is_empty)
            {
                return None;
            }
            Some((
                field.clone(),
                fingerprint(count, value.to_string().as_bytes()),
            ))
        })
        .collect()
}

pub(in crate::native) fn fingerprint(count: usize, bytes: &[u8]) -> RecordFingerprint {
    RecordFingerprint {
        count,
        sha256: hex::encode(Sha256::digest(bytes)),
    }
}

fn drop_legacy_selection_index(db: &Connection) -> Result<(), String> {
    db.execute_batch(
        "DROP TRIGGER IF EXISTS selection_on_INSERT;
         DROP TRIGGER IF EXISTS selection_on_UPDATE;
         DROP TRIGGER IF EXISTS selection_links_on_update_v2;
         DROP TRIGGER IF EXISTS selection_on_delete;
         DROP TABLE IF EXISTS selection_live;
         DROP TABLE IF EXISTS selection_links;",
    )
    .map_err(migration_error)
}

struct ControlSnapshot {
    _locks: Vec<File>,
    files: BTreeMap<String, Vec<u8>>,
}

impl ControlSnapshot {
    fn capture(directory: &Path) -> Result<Self, String> {
        let names = control_names(directory)?;
        let mut locks = Vec::new();
        for name in names.keys() {
            let mut options = OpenOptions::new();
            options.read(true).write(true).create(true).truncate(false);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            let file = options
                .open(directory.join(format!("{name}.lock")))
                .map_err(|_| "browser_runtime_migration_control_lock_unavailable")?;
            if !file
                .metadata()
                .map_err(|_| "browser_runtime_migration_control_lock_unavailable")?
                .is_file()
            {
                return Err("browser_runtime_migration_control_lock_invalid".into());
            }
            file.try_lock()
                .map_err(|_| "browser_runtime_migration_control_writer_busy")?;
            locks.push(file);
        }
        let files = read_controls(directory, &names)?;
        Ok(Self {
            _locks: locks,
            files,
        })
    }

    fn verify(&self, directory: &Path) -> Result<(), String> {
        if read_controls(directory, &control_names(directory)?)? != self.files {
            return Err("browser_runtime_migration_control_source_changed".into());
        }
        Ok(())
    }
}

fn control_names(directory: &Path) -> Result<BTreeMap<String, Vec<String>>, String> {
    let mut names = BTreeMap::<String, Vec<String>>::new();
    let failed = |_| "browser_runtime_migration_control_inventory_unavailable";
    for entry in fs::read_dir(directory).map_err(failed)? {
        let name = entry.map_err(failed)?.file_name();
        let Some((stem, extension)) = name.to_str().and_then(|name| name.split_once('.')) else {
            continue;
        };
        let Some(digest) = stem.strip_prefix(CONTROL_PREFIX) else {
            continue;
        };
        if digest.len() != 64
            || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
            || !matches!(extension, "json" | "return-key" | "lock")
        {
            continue;
        }
        let files = names.entry(stem.into()).or_default();
        if extension != "lock" {
            files.push(format!("{stem}.{extension}"));
        }
    }
    Ok(names)
}

fn read_controls(
    directory: &Path,
    names: &BTreeMap<String, Vec<String>>,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let failed = |_| "browser_runtime_migration_control_file_unavailable";
    names
        .values()
        .flatten()
        .map(|name| {
            let path = directory.join(name);
            regular_file_bytes(&path)?;
            let mut options = OpenOptions::new();
            options.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            let mut file = options.open(path).map_err(failed)?;
            if !file.metadata().map_err(failed)?.is_file() {
                return Err("browser_runtime_migration_control_file_invalid".into());
            }
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).map_err(failed)?;
            Ok((name.clone(), bytes))
        })
        .collect()
}

fn seal_backup(
    source: &Connection,
    directory: &Path,
    version: i64,
    controls: &BTreeMap<String, Vec<u8>>,
) -> Result<(String, BTreeMap<String, RecordFingerprint>), String> {
    let backup_root = directory.join(BROWSER_RUNTIME_BACKUP_DIRECTORY);
    match fs::create_dir(&backup_root) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(backup_io(error)),
    }
    if !fs::symlink_metadata(&backup_root)
        .map_err(backup_io)?
        .is_dir()
    {
        return Err("browser_runtime_migration_backup_directory_invalid".into());
    }
    prepare_private_parent(&backup_root.join("placeholder"))?;
    let name = format!("schema-{version}-{}", uuid::Uuid::new_v4());
    let staged = backup_root.join(format!(".{name}.staged"));
    let published = backup_root.join(&name);
    fs::create_dir(&staged).map_err(backup_io)?;
    let result = (|| {
        let database = staged.join(BROWSER_RUNTIME_DATABASE_FILENAME);
        let mut destination = Connection::open(&database).map_err(migration_error)?;
        {
            let backup = backup::Backup::new(source, &mut destination).map_err(migration_error)?;
            // The separate pre-migration source is protected by the writer's
            // IMMEDIATE transaction. BUSY or LOCKED is a failure.
            if !matches!(
                backup.step(-1).map_err(migration_error)?,
                backup::StepResult::Done
            ) {
                return Err("browser_runtime_migration_backup_snapshot_busy".into());
            }
        }
        let mode: String = destination
            .pragma_update_and_check(None, "journal_mode", "DELETE", |row| row.get(0))
            .map_err(migration_error)?;
        if mode != "delete" {
            return Err("browser_runtime_migration_backup_not_standalone".into());
        }
        drop(destination);
        let verify = Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(migration_error)?;
        let integrity: String = verify
            .pragma_query_value(None, "integrity_check", |row| row.get(0))
            .map_err(migration_error)?;
        if integrity != "ok" {
            return Err("browser_runtime_migration_backup_integrity_failed".into());
        }
        if database_version(&verify)? != version {
            return Err("browser_runtime_migration_backup_schema_mismatch".into());
        }
        drop(verify);

        let mut files = BTreeMap::new();
        files.insert(
            BROWSER_RUNTIME_DATABASE_FILENAME.into(),
            RecordFingerprint {
                count: 1,
                sha256: sha256_file(&database)?,
            },
        );
        set_private_file(&database)?;
        OpenOptions::new()
            .write(true)
            .open(database)
            .and_then(|file| file.sync_all())
            .map_err(backup_io)?;
        for (file, bytes) in controls {
            let destination = staged.join(file);
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&destination)
                .map_err(backup_io)?;
            set_private_file(&destination)?;
            output
                .write_all(bytes)
                .and_then(|_| output.sync_all())
                .map_err(backup_io)?;
            if fs::read(destination).map_err(backup_io)? != *bytes {
                return Err("browser_runtime_migration_backup_control_mismatch".into());
            }
            files.insert(file.clone(), fingerprint(1, bytes));
        }
        write_private_json_atomic(
            &staged.join(BROWSER_RUNTIME_BACKUP_MANIFEST),
            &serde_json::json!({
                "sourceVersion": version,
                "files": &files,
                "recovery": "forward_only_after_migration_commit"
            }),
        )?;
        sync_directory(&staged)?;
        atomic_replace(&staged, &published)?;
        sync_directory(&backup_root)?;
        sync_directory(directory)?;
        Ok((name, files))
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staged);
    }
    result
}

fn backup_io(error: std::io::Error) -> String {
    format!("browser_runtime_migration_backup_io:{error}")
}

fn sync_directory(path: &Path) -> Result<(), String> {
    // On Windows atomic_replace uses MoveFileExW with WRITE_THROUGH.
    #[cfg(windows)]
    {
        let _ = path;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        File::open(path)
            .and_then(|file| file.sync_all())
            .map_err(backup_io)
    }
}

fn legacy_document(db: &Connection, kind: &str, expected: &str) -> Result<Option<Value>, String> {
    let row: Option<(String, String)> = db
        .query_row(
            "SELECT schema_version,json FROM state_documents WHERE kind=?1",
            [kind],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(migration_error)?;
    row.map(|(schema, body)| {
        if schema != expected {
            return Err(format!(
                "browser_runtime_migration_document_schema_unsupported:{kind}"
            ));
        }
        unambiguous_json(db, &body)
    })
    .transpose()
}

fn migrate_custody(db: &Connection) -> Result<BTreeMap<String, RecordFingerprint>, String> {
    const RETIREMENT: &str = "browser_idle_retirement_custody";
    const PUBLICATIONS: &str = "browser_activity_publications";
    let mut fingerprints = BTreeMap::new();
    if let Some(ledger) = legacy_document(
        db,
        RETIREMENT,
        "agent-browser.browser-idle-retirement-custody.v1",
    )? {
        crate::native::browser_idle_retirement_store::validate_migration_ledger(db, &ledger)?;
        let records = ledger["records"]
            .as_object()
            .ok_or("browser_runtime_migration_retirement_invalid")?;
        let activities = match ledger.get("activities") {
            Some(value) => value
                .as_object()
                .ok_or("browser_runtime_migration_activity_invalid")?
                .clone(),
            None => Map::new(),
        };
        db.execute(
            "INSERT INTO activity_reservations(id,record) SELECT key,value FROM json_each(?1)",
            [Value::Object(activities.clone()).to_string()],
        )
        .map_err(migration_error)?;
        // The document remains authoritative for retirement records. Its
        // update trigger also seeds the new open-retirement index.
        db.execute(
            "UPDATE state_documents SET json=json_remove(json,'$.activities') WHERE kind=?1",
            [RETIREMENT],
        )
        .map_err(migration_error)?;
        let migrated = legacy_document(
            db,
            RETIREMENT,
            "agent-browser.browser-idle-retirement-custody.v1",
        )?
        .ok_or("browser_runtime_migration_retirement_missing")?;
        if migrated.get("records") != Some(&Value::Object(records.clone())) {
            return Err("browser_runtime_migration_retirement_mismatch".into());
        }

        let actual = read_custody_projection(
            db,
            "SELECT json_group_object(id,json(record)) FROM activity_reservations",
        )?;
        if actual != Value::Object(activities.clone()) {
            return Err("browser_runtime_migration_activity_mismatch".into());
        }
        fingerprints.insert(
            "activityReservations".into(),
            fingerprint(activities.len(), actual.to_string().as_bytes()),
        );

        let expected_open = records
            .iter()
            .filter(|(_, record)| {
                record.get("deferred") != Some(&Value::Bool(true))
                    && record.get("completed").is_none_or(Value::is_null)
            })
            .map(|(id, record)| (id.clone(), record.clone()))
            .collect::<Map<_, _>>();
        let actual = read_custody_projection(
            db,
            "SELECT json_group_object(id,json(record)) FROM open_retirements",
        )?;
        if actual != Value::Object(expected_open) {
            return Err("browser_runtime_migration_open_retirement_mismatch".into());
        }
        fingerprints.insert(
            "idleRetirements".into(),
            fingerprint(
                records.len(),
                Value::Object(records.clone()).to_string().as_bytes(),
            ),
        );
    }

    let publications = legacy_document(
        db,
        PUBLICATIONS,
        "agent-browser.browser-activity-publications.v1",
    )?
    .unwrap_or_else(|| Value::Array(Vec::new()));
    let count = publications
        .as_array()
        .ok_or("browser_runtime_migration_activity_publications_invalid")?
        .len();
    crate::native::browser_idle_retirement_store::ensure_activity_receipts(db)
        .map_err(|_| "browser_runtime_migration_activity_publications_unavailable")?;
    let actual = read_custody_projection(db, "SELECT json_group_array(json(receipt)) FROM (SELECT receipt FROM browser_activity_receipts ORDER BY sequence)")?;
    if actual != publications {
        return Err("browser_runtime_migration_activity_publications_mismatch".into());
    }
    fingerprints.insert(
        "activityPublications".into(),
        fingerprint(count, actual.to_string().as_bytes()),
    );
    Ok(fingerprints)
}

fn read_custody_projection(db: &Connection, sql: &str) -> Result<Value, String> {
    let json: String = db
        .query_row(sql, [], |row| row.get(0))
        .map_err(migration_error)?;
    serde_json::from_str(&json)
        .map_err(|_| "browser_runtime_migration_custody_projection_invalid".into())
}
