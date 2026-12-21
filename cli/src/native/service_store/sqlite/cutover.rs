//! Select transactional Service State and fence legacy publication.

use super::super::{ServiceState, ServiceStateStore};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub(in crate::native::service_store) struct SqliteServiceStateStore(PathBuf);

#[cfg(not(target_os = "linux"))]
mod unsupported {
    use super::*;

    pub(in crate::native::service_store) fn selected(
        path: &Path,
    ) -> Result<Option<SqliteServiceStateStore>, String> {
        if path.is_dir() {
            return Err("sqlite_cutover_atomic_exchange_unavailable".into());
        }
        Ok(None)
    }

    impl ServiceStateStore for SqliteServiceStateStore {
        fn load(&self) -> Result<ServiceState, String> {
            Err("sqlite_cutover_atomic_exchange_unavailable".into())
        }

        fn save(&self, _state: &ServiceState) -> Result<(), String> {
            Err("sqlite_cutover_atomic_exchange_unavailable".into())
        }

        fn state_path(&self) -> Option<&Path> {
            Some(&self.0)
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub(in crate::native::service_store) use unsupported::selected;

#[cfg(target_os = "linux")]
pub(super) use linux::{inspect_primary, stage_active_recovery};
#[cfg(target_os = "linux")]
pub(in crate::native::service_store) use linux::{selected, upgrade, PreparedSqliteSave};

/// Select the installation store, resuming a cutover if necessary.
#[cfg(target_os = "linux")]
pub(in crate::native::service_store) fn open_installation(
    path: &Path,
) -> Result<SqliteServiceStateStore, String> {
    match selected(path) {
        Ok(Some(store)) => Ok(store),
        Ok(None) => upgrade(path),
        Err(error) if error == "sqlite_cutover_resume_required" => upgrade(path),
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Path, PathBuf, ServiceState, ServiceStateStore, SqliteServiceStateStore};
    use crate::native::service_store::sqlite::{
        backup::{self, ConfigurationCommit, Generation},
        handoffs::verify_handoffs_in_transaction,
        import::{registration_projection, MigrationSource},
        operations::verify_operations,
        RegistrationStore,
    };
    use crate::native::{
        presentation_inventory::overlay_provider_inventory_from_environment,
        service_state_migration::validate_service_state_invariants,
        service_store::{
            acquire_service_state_file_lock_until, owner_evidence, parse_service_state_json,
            prepare_service_state_transaction, recover_service_state_transaction,
            remote_view_handoff_registry_path, remote_view_presentation_registry_path,
            restore_owner_evidence, runtime_lifecycle_registry_path, runtime_owner_registry_path,
            service_state_transaction_path, strip_owner_lifecycle, sync_service_directory,
            ServiceStateFileLockMode, ServiceStateTransaction, SERVICE_STATE_JSON_STACK_BYTES,
        },
    };
    use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
    use serde_json::{Map, Value};
    use sha2::{Digest, Sha256};
    use std::{
        collections::BTreeMap,
        ffi::CString,
        fs::{self, DirBuilder, OpenOptions},
        io::{self, Write},
        os::unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, OpenOptionsExt},
        },
        time::{Duration, Instant},
    };

    const LOCK_TIMEOUT: Duration = Duration::from_millis(500);
    const DATABASE: &str = "service.sqlite3";
    const ARCHIVE: &str = "legacy";
    const FENCE_MARKER: &str = "service-state-sqlite-fence-v1";
    const ACTIVE_MARKER: &str = "service-state-sqlite-active-v1";
    const PREPARED_MARKER: &str = "service-state-sqlite-prepared-v1";

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(super) enum Boundary {
        JournalPreserved,
        JournalReplayed,
        LegacyFenced,
        SourcePreserved,
        CandidateCommitted,
        PrimaryExchanged,
        Selected,
    }

    pub(in crate::native::service_store) fn upgrade(
        path: &Path,
    ) -> Result<SqliteServiceStateStore, String> {
        upgrade_with(path, |_| Ok(()))
    }

    pub(in crate::native::service_store) fn selected(
        path: &Path,
    ) -> Result<Option<SqliteServiceStateStore>, String> {
        match kind(path)? {
            Some(kind) if kind.is_dir() => {
                active_digest(path)?;
                Ok(Some(SqliteServiceStateStore(path.to_owned())))
            }
            Some(kind) if !kind.is_file() => Err("sqlite_cutover_primary_invalid".into()),
            _ if journal_fenced(path)? => Err("sqlite_cutover_resume_required".into()),
            _ => Ok(None),
        }
    }

    pub(super) fn upgrade_with(
        path: &Path,
        mut checkpoint: impl FnMut(Boundary) -> Result<(), String>,
    ) -> Result<SqliteServiceStateStore, String> {
        let _guard = acquire_service_state_file_lock_until(
            path,
            ServiceStateFileLockMode::Exclusive,
            Instant::now() + LOCK_TIMEOUT,
            "sqlite_cutover",
        )?;
        let staging = suffixed(path, ".sqlite-cutover");
        match kind(path)? {
            Some(kind) if kind.is_dir() => {
                if read_optional_file(&path.join(ACTIVE_MARKER))?.is_none() {
                    finalize(path, &staging)?;
                    checkpoint(Boundary::Selected)?;
                }
                sync_service_directory(&path.join(ACTIVE_MARKER))?;
                return selected(path)?.ok_or_else(|| "sqlite_cutover_selection_missing".into());
            }
            Some(kind) if kind.is_file() => {}
            None if !journal_fenced(path)? => {}
            _ => return Err("sqlite_cutover_legacy_primary_required".into()),
        }
        let fenced = journal_fenced(path)?;
        private_dir(&staging)?;
        let archive = archive_primary(path, &staging)?;
        private_dir(
            archive
                .parent()
                .ok_or("sqlite_cutover_archive_path_invalid")?,
        )?;
        if !fenced {
            replay_legacy_journal(path, &archive, &mut checkpoint)?;
            if kind(path)?.is_none() {
                let empty = prepare_service_state_transaction(&ServiceState::default())?;
                publish_exact(path, empty.state_payload.as_bytes())?;
            }
            if archived_source_changed(path, &archive)? {
                let historical =
                    suffixed(&staging, &format!(".superseded-{}", uuid::Uuid::new_v4()));
                rename_linux(&staging, &historical, libc::RENAME_NOREPLACE)?;
                sync_service_directory(&staging)?;
                private_dir(&staging)?;
                private_dir(
                    archive
                        .parent()
                        .ok_or("sqlite_cutover_archive_path_invalid")?,
                )?;
            }
        }
        for (legacy, recorded) in members(path).iter().zip(members(&archive)) {
            match read_optional_file(legacy)? {
                Some(bytes) => publish_exact(&recorded, &bytes)?,
                None if kind(&recorded)?.is_some() => {
                    return Err("sqlite_cutover_source_member_disappeared".into())
                }
                None => {}
            }
        }
        checkpoint(Boundary::SourcePreserved)?;
        let archived = MigrationSource::capture(&archive)?;
        verify_source(path, path, &archive)?;
        stage_candidate(&staging, &archived)?;
        publish_exact(&staging.join(PREPARED_MARKER), &archived.digest)?;
        checkpoint(Boundary::CandidateCommitted)?;
        verify_source(path, path, &archive)?;
        if !fenced {
            fence_legacy_journal(path, &staging)?;
        }
        checkpoint(Boundary::LegacyFenced)?;
        verify_source(path, path, &archive)?;
        rename_linux(&staging, path, libc::RENAME_EXCHANGE)?;
        sync_service_directory(path)?;
        checkpoint(Boundary::PrimaryExchanged)?;
        finalize(path, &staging)?;
        checkpoint(Boundary::Selected)?;
        selected(path)?.ok_or_else(|| "sqlite_cutover_selection_missing".into())
    }

    fn archive_primary(path: &Path, destination: &Path) -> Result<PathBuf, String> {
        Ok(destination.join(ARCHIVE).join(
            path.file_name()
                .ok_or("sqlite_cutover_primary_name_invalid")?,
        ))
    }

    fn archived_source_changed(path: &Path, archive: &Path) -> Result<bool, String> {
        let was_prepared = read_optional_file(
            &archive
                .parent()
                .and_then(Path::parent)
                .ok_or("sqlite_cutover_archive_path_invalid")?
                .join(PREPARED_MARKER),
        )?
        .is_some();
        for (legacy, copy) in members(path).iter().zip(members(archive)) {
            let recorded = read_optional_file(&copy)?;
            if (recorded.is_some() || was_prepared) && read_optional_file(legacy)? != recorded {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn replay_legacy_journal(
        path: &Path,
        archive: &Path,
        checkpoint: &mut impl FnMut(Boundary) -> Result<(), String>,
    ) -> Result<(), String> {
        let journal_path = service_state_transaction_path(path);
        if let Some(journal) = read_optional_file(&journal_path)? {
            let retained = archive.with_file_name(format!(
                "retained-journal-{:x}.json",
                Sha256::digest(&journal)
            ));
            publish_exact(&retained, &journal)?;
            checkpoint(Boundary::JournalPreserved)?;
            recover_service_state_transaction(path)?;
            checkpoint(Boundary::JournalReplayed)?;
        }
        Ok(())
    }

    fn fence_legacy_journal(path: &Path, staging: &Path) -> Result<(), String> {
        let journal_path = service_state_transaction_path(path);
        // The legacy writer must publish the journal before any state member.
        // NOREPLACE prevents swallowing an unexpected legacy publication.
        let fence = staging.join("journal-fence");
        private_dir(&fence)?;
        publish_exact(&fence.join(FENCE_MARKER), FENCE_MARKER.as_bytes())?;
        rename_linux(&fence, &journal_path, libc::RENAME_NOREPLACE)?;
        sync_service_directory(&journal_path)?;
        sync_service_directory(&fence)
    }

    fn stage_candidate(staging: &Path, archived: &MigrationSource) -> Result<(), String> {
        let mut candidate = RegistrationStore::open(&staging.join(DATABASE))?;
        candidate.stage_registrations(archived)?;
        candidate.stage_operations(archived)?;
        candidate.stage_handoffs(archived)?;
        let staged_handoffs = candidate.snapshot()?.remote_view_handoffs;
        let tx = candidate
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        verify_handoffs_in_transaction(&tx, archived)?;
        verify_operations(&tx, archived.state())?;
        validate_service_state_invariants(archived.state())?;

        let mut active = archived.state().clone();
        active
            .remote_view_handoffs
            .retain(|_, handoff| handoff.state == "deleted");
        active.remote_view_handoffs.extend(staged_handoffs);
        active.remove_builtin_entity_defaults_for_persistence();
        let rows = collect_records(&active)?;
        initialize_records(&tx)?;
        let expected_digest = rows_digest(&rows);
        match read_revision(&tx)? {
            Some(metadata)
                if metadata == (active.state_revision, archived.digest, expected_digest) => {}
            Some(_) => return Err("sqlite_cutover_staged_source_changed".into()),
            None => {
                write_rows(&tx, &BTreeMap::new(), &rows)?;
                write_revision(
                    &tx,
                    active.state_revision,
                    &archived.digest,
                    &expected_digest,
                )?;
            }
        }
        sync_disposable_records(&tx)?;
        let generation = Generation::prepare(
            Path::new(tx.path().ok_or("sqlite_backup_store_path_invalid")?),
            archived.state(),
            archived.digest,
        )?;
        write_configuration_commit(&tx, &generation, &generation.content_checksum()?)?;
        let rebuilt = decode_records(read_verified_rows(&tx, &expected_digest)?)?;
        validate_service_state_invariants(&rebuilt)?;
        if collect_records(&rebuilt)? != rows {
            return Err("sqlite_cutover_record_roundtrip_mismatch".into());
        }
        // The immutable legacy copy and configuration backup retain source
        // evidence. The staged projections are never an alternate store.
        tx.execute_batch(
            "DROP TABLE registrations;
             DROP TABLE registration_configuration;
             DROP TABLE registration_import;
             DROP TABLE operation_records;
             DROP TABLE operation_events;
             DROP TABLE operation_import;
             DROP TABLE handoff_evidence;
             DROP TABLE handoff_import;",
        )
        .map_err(sqlite_error)?;
        tx.commit().map_err(sqlite_error)
    }

    fn finalize(path: &Path, old_primary: &Path) -> Result<(), String> {
        if !journal_fenced(path)? {
            return Err("sqlite_cutover_legacy_fence_missing".into());
        }
        let prepared = read_optional_file(&path.join(PREPARED_MARKER))?
            .ok_or("sqlite_cutover_prepared_marker_missing")?;
        let archive = archive_primary(path, path)?;
        verify_source(path, old_primary, &archive)?;
        let captured = MigrationSource::capture(&archive)?;
        if captured.digest.as_slice() != prepared {
            return Err("sqlite_cutover_retained_source_digest_mismatch".into());
        }
        let db = open_existing(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let tx = db.unchecked_transaction().map_err(sqlite_error)?;
        let (revision, bound_source, digest) =
            read_revision(&tx)?.ok_or("sqlite_cutover_revision_missing")?;
        if bound_source != captured.digest || revision != captured.state().state_revision {
            return Err("sqlite_cutover_source_revision_mismatch".into());
        }
        let state = decode_records(read_verified_rows(&tx, &digest)?)?;
        validate_service_state_invariants(&state)?;
        if state.state_revision != revision {
            return Err("sqlite_cutover_revision_mismatch".into());
        }
        tx.commit().map_err(sqlite_error)?;
        // A previous process can have stopped just after the exchange.
        sync_service_directory(path)?;
        publish_exact(&path.join(ACTIVE_MARKER), &prepared)
    }

    fn active_digest(path: &Path) -> Result<[u8; 32], String> {
        let active = read_optional_file(&path.join(ACTIVE_MARKER))?
            .ok_or("sqlite_cutover_resume_required")?;
        let prepared = read_optional_file(&path.join(PREPARED_MARKER))?
            .ok_or("sqlite_cutover_prepared_marker_missing")?;
        if active != prepared || !journal_fenced(path)? {
            return Err("sqlite_cutover_activation_marker_invalid".into());
        }
        active
            .try_into()
            .map_err(|_| "sqlite_cutover_activation_digest_invalid".into())
    }

    fn members(path: &Path) -> [PathBuf; 5] {
        [
            path.to_owned(),
            remote_view_handoff_registry_path(path),
            remote_view_presentation_registry_path(path),
            runtime_owner_registry_path(path),
            runtime_lifecycle_registry_path(path),
        ]
    }

    fn verify_source(path: &Path, original_primary: &Path, archive: &Path) -> Result<(), String> {
        let mut legacy = members(path);
        legacy[0] = original_primary.to_owned();
        for (original, copy) in legacy.iter().zip(members(archive)) {
            if read_optional_file(original)? != read_optional_file(&copy)? {
                return Err(format!(
                    "sqlite_cutover_source_changed:{}",
                    original.display()
                ));
            }
        }
        Ok(())
    }

    fn suffixed(path: &Path, suffix: &str) -> PathBuf {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        name.into()
    }

    fn kind(path: &Path) -> Result<Option<fs::FileType>, String> {
        match fs::symlink_metadata(path) {
            Ok(metadata) => Ok(Some(metadata.file_type())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("inspecting {}: {error}", path.display())),
        }
    }

    fn read_optional_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
        match kind(path)? {
            Some(kind) if kind.is_file() => fs::read(path)
                .map(Some)
                .map_err(|error| format!("reading {}: {error}", path.display())),
            Some(_) => Err(format!(
                "sqlite_cutover_regular_file_required:{}",
                path.display()
            )),
            None => Ok(None),
        }
    }

    fn private_dir(path: &Path) -> Result<(), String> {
        match DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => sync_service_directory(path),
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists
                    && kind(path)?.is_some_and(|kind| kind.is_dir()) =>
            {
                Ok(())
            }
            Err(error) => Err(format!("creating {}: {error}", path.display())),
        }
    }

    fn journal_fenced(path: &Path) -> Result<bool, String> {
        let journal = service_state_transaction_path(path);
        match kind(&journal)? {
            Some(kind) if kind.is_dir() => {
                let marker = read_optional_file(&journal.join(FENCE_MARKER))?;
                if marker.as_deref() != Some(FENCE_MARKER.as_bytes()) {
                    return Err("sqlite_cutover_legacy_fence_invalid".into());
                }
                Ok(true)
            }
            Some(kind) if !kind.is_file() => Err("sqlite_cutover_legacy_journal_invalid".into()),
            _ => Ok(false),
        }
    }

    fn publish_exact(path: &Path, bytes: &[u8]) -> Result<(), String> {
        if let Some(existing) = read_optional_file(path)? {
            if existing != bytes {
                return Err(format!(
                    "sqlite_cutover_preserved_file_changed:{}",
                    path.display()
                ));
            }
            return sync_service_directory(path);
        }
        let temporary = suffixed(path, &format!(".{}.tmp", uuid::Uuid::new_v4()));
        let mut output = OpenOptions::new()
            .mode(0o600)
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        let staged = output.write_all(bytes).and_then(|()| output.sync_all());
        drop(output);
        let result = staged.and_then(|()| fs::hard_link(&temporary, path));
        let _ = fs::remove_file(&temporary);
        result.map_err(|error| format!("publishing {}: {error}", path.display()))?;
        sync_service_directory(path)
    }

    fn rename_linux(from: &Path, to: &Path, flags: libc::c_uint) -> Result<(), String> {
        let from_raw =
            CString::new(from.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
        let to_raw = CString::new(to.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
        // Both strings outlive the syscall. Unsupported filesystems return an
        // error without exposing a partly exchanged primary.
        let result = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                from_raw.as_ptr(),
                libc::AT_FDCWD,
                to_raw.as_ptr(),
                flags,
            )
        };
        if result != 0 {
            return Err(format!(
                "sqlite_cutover_atomic_rename_failed:{}:{}:{}",
                from.display(),
                to.display(),
                io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn sqlite_error(error: rusqlite::Error) -> String {
        format!("sqlite_service_state:{error}")
    }

    fn open_existing(path: &Path, flags: OpenFlags) -> Result<Connection, String> {
        let path = path.join(DATABASE);
        if !kind(&path)?.is_some_and(|kind| kind.is_file()) {
            return Err("sqlite_cutover_selected_database_missing".into());
        }
        let connection = Connection::open_with_flags(path, flags).map_err(sqlite_error)?;
        connection
            .busy_timeout(LOCK_TIMEOUT)
            .map_err(sqlite_error)?;
        Ok(connection)
    }

    // These modeled maps have independently keyed records. Extension fields
    // stay opaque and ordered Service history retains its original order.
    const MAP_FIELDS: &[&str] = &[
        "abandonedBrowserRetirements",
        "authenticationRuns",
        "bootHosts",
        "browserProcessIdentities",
        "browserRetirementReceipts",
        "browsers",
        "challengeTasks",
        "challenges",
        "crashRegenerationTransactions",
        "displayAllocations",
        "jobExecutionWorkers",
        "jobs",
        "monitors",
        "profileLeaseReconcileReceipts",
        "profileLifecycleAuthorizations",
        "profileLifecycleEffectReceipts",
        "profileRecoveryReceipts",
        "profileResetReceipts",
        "profileSeedingHandoffs",
        "profiles",
        "protectedBrowserOwnerObservations",
        "providers",
        "remoteViewAcquisitionLeases",
        "remoteViewHandoffs",
        "remoteViewRoutes",
        "routePool",
        "sessions",
        "sitePolicies",
        "tabs",
        "viewerLeases",
    ];
    const ORDERED_FIELDS: &[&str] = &["events", "incidents"];

    type RecordKey = (String, String, String);
    type Records = BTreeMap<RecordKey, String>;
    type Revision = (u64, [u8; 32], [u8; 32]);

    #[derive(Debug)]
    pub(in crate::native::service_store) struct PreparedSqliteSave {
        revision: u64,
        source: [u8; 32],
        rows: Records,
        rows_digest: [u8; 32],
        generation: Generation,
        generation_bytes: Vec<u8>,
        configuration_checksum: String,
    }

    fn run_codec<T: Send>(codec: impl FnOnce() -> Result<T, String> + Send) -> Result<T, String> {
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .name("service-state-sqlite-codec".into())
                .stack_size(SERVICE_STATE_JSON_STACK_BYTES)
                .spawn_scoped(scope, codec)
                .map_err(|error| error.to_string())?
                .join()
                .map_err(|_| "sqlite_service_state_codec_panicked".to_string())?
        })
    }

    fn collect_records(state: &ServiceState) -> Result<Records, String> {
        run_codec(|| collect_records_inner(state))
    }

    fn collect_records_inner(state: &ServiceState) -> Result<Records, String> {
        let agent_browser_service_model::RuntimeOwnerPersistenceParts {
            lifecycle_records, ..
        } = owner_evidence(state);
        let mut clone = state.clone();
        strip_owner_lifecycle(&mut clone);
        let fields = serde_json::to_value(clone).map_err(|error| error.to_string())?;
        let Value::Object(fields) = fields else {
            return Err("sqlite_service_state_object_required".into());
        };
        let mut result = BTreeMap::new();
        for (family, body) in fields {
            if MAP_FIELDS.contains(&family.as_str()) {
                let Value::Object(records) = body else {
                    return Err(format!("sqlite_service_map_required:{family}"));
                };
                for (id, record) in records {
                    result.insert(("map".into(), family.clone(), id), record.to_string());
                }
            } else if ORDERED_FIELDS.contains(&family.as_str()) {
                let Value::Array(records) = body else {
                    return Err(format!("sqlite_service_array_required:{family}"));
                };
                for (position, record) in records.into_iter().enumerate() {
                    result.insert(
                        ("array".into(), family.clone(), format!("{position:020}")),
                        record.to_string(),
                    );
                }
            } else {
                result.insert(("field".into(), family, String::new()), body.to_string());
            }
        }
        for (id, record) in lifecycle_records {
            let body = serde_json::to_string(&record).map_err(|error| error.to_string())?;
            result.insert(("lifecycle".into(), String::new(), id), body);
        }
        Ok(result)
    }

    fn decode_records(records: Records) -> Result<ServiceState, String> {
        run_codec(move || decode_records_inner(records))
    }

    fn decode_records_inner(records: Records) -> Result<ServiceState, String> {
        let mut envelope = Map::new();
        let mut lifecycle = BTreeMap::new();
        for ((kind, family, id), body) in records {
            let value: Value = serde_json::from_str(&body).map_err(|error| error.to_string())?;
            match kind.as_str() {
                "map" if MAP_FIELDS.contains(&family.as_str()) => {
                    let object = envelope
                        .entry(family)
                        .or_insert_with(|| Value::Object(Map::new()));
                    object
                        .as_object_mut()
                        .ok_or("sqlite_service_map_invalid")?
                        .insert(id, value);
                }
                "array" if ORDERED_FIELDS.contains(&family.as_str()) => {
                    let array = envelope
                        .entry(family)
                        .or_insert_with(|| Value::Array(Vec::new()));
                    let entries = array.as_array_mut().ok_or("sqlite_service_array_invalid")?;
                    if id != format!("{:020}", entries.len()) {
                        return Err("sqlite_service_array_order_invalid".into());
                    }
                    entries.push(value);
                }
                "field"
                    if id.is_empty()
                        && !MAP_FIELDS.contains(&family.as_str())
                        && !ORDERED_FIELDS.contains(&family.as_str()) =>
                {
                    envelope.insert(family, value);
                }
                "lifecycle" if family.is_empty() => {
                    let record: agent_browser_lease_authority::RuntimeLifecycleRecord =
                        serde_json::from_value(value).map_err(|error| error.to_string())?;
                    if record.logical_browser_id != id {
                        return Err("sqlite_service_lifecycle_identity_mismatch".into());
                    }
                    lifecycle.insert(id, record);
                }
                _ => return Err("sqlite_service_record_key_invalid".into()),
            }
        }
        let mut state =
            parse_service_state_json(Value::Object(envelope).to_string(), Path::new(DATABASE))?;
        restore_owner_evidence(
            &mut state,
            Default::default(),
            crate::native::service_store::DurableRuntimeLifecycleRegistry {
                schema_version:
                    crate::native::service_store::RUNTIME_LIFECYCLE_REGISTRY_SCHEMA_VERSION.into(),
                registry_revision: 0,
                records: lifecycle,
            },
        );
        state.mark_persisted_entity_sources();
        Ok(state)
    }

    fn initialize_records(connection: &Connection) -> Result<(), String> {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS service_records(
                kind TEXT NOT NULL, family TEXT NOT NULL, id TEXT NOT NULL,
                body TEXT NOT NULL CHECK(json_valid(body)),
                PRIMARY KEY (kind,family,id)
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS service_revision(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                revision TEXT NOT NULL,
                source_digest BLOB NOT NULL CHECK(length(source_digest)=32),
                records_digest BLOB NOT NULL CHECK(length(records_digest)=32)
             );",
            )
            .map_err(sqlite_error)
    }

    fn write_configuration_commit(
        connection: &Connection,
        generation: &Generation,
        content_checksum: &str,
    ) -> Result<(), String> {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS service_configuration_commit(
                    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                    revision TEXT NOT NULL,
                    checksum TEXT NOT NULL CHECK(length(checksum)=64),
                    content_checksum TEXT NOT NULL CHECK(length(content_checksum)=64)
                );",
            )
            .map_err(sqlite_error)?;
        connection
            .execute(
                "INSERT INTO service_configuration_commit(singleton,revision,checksum,content_checksum)
                 VALUES (1,?1,?2,?3) ON CONFLICT(singleton) DO UPDATE SET
                 revision=excluded.revision,checksum=excluded.checksum,
                 content_checksum=excluded.content_checksum",
                params![generation.revision().to_string(), generation.checksum, content_checksum],
            )
            .map_err(sqlite_error)?;
        Ok(())
    }

    fn read_configuration_commit(
        connection: &Connection,
        service_revision: u64,
    ) -> Result<Option<ConfigurationCommit>, String> {
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema
                 WHERE type='table' AND name='service_configuration_commit')",
                [],
                |row| row.get(0),
            )
            .map_err(sqlite_error)?;
        if !exists {
            return Ok(None);
        }
        let (revision, checksum, content_checksum): (String, String, String) = connection
            .query_row(
                "SELECT revision,checksum,content_checksum FROM service_configuration_commit WHERE singleton=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(sqlite_error)?;
        let revision = revision
            .parse()
            .map_err(|_| "sqlite_configuration_commit_revision_invalid")?;
        if revision > service_revision
            || [&checksum, &content_checksum].into_iter().any(|checksum| {
                checksum.len() != 64 || !checksum.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        {
            return Err("sqlite_configuration_commit_invalid".into());
        }
        Ok(Some(ConfigurationCommit {
            revision,
            checksum,
            content_checksum,
        }))
    }

    fn read_revision(connection: &Connection) -> Result<Option<Revision>, String> {
        let metadata = connection.query_row(
            "SELECT revision,source_digest,records_digest FROM service_revision WHERE singleton=1",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?, row.get::<_, Vec<u8>>(2)?)),
        ).optional().map_err(sqlite_error)?;
        metadata
            .map(|(revision, source, digest)| {
                Ok((
                    revision
                        .parse()
                        .map_err(|_| "sqlite_service_revision_invalid")?,
                    source
                        .try_into()
                        .map_err(|_| "sqlite_service_source_digest_invalid")?,
                    digest
                        .try_into()
                        .map_err(|_| "sqlite_service_records_digest_invalid")?,
                ))
            })
            .transpose()
    }

    fn read_verified_rows(connection: &Connection, digest: &[u8; 32]) -> Result<Records, String> {
        let rows = read_rows(
            connection,
            "SELECT kind,family,id,body FROM service_records",
        )?;
        if &rows_digest(&rows) != digest {
            return Err("sqlite_service_records_digest_mismatch".into());
        }
        Ok(rows)
    }

    fn read_rows(connection: &Connection, query: &str) -> Result<Records, String> {
        let mut statement = connection.prepare(query).map_err(sqlite_error)?;
        let rows = statement
            .query_map([], |row| {
                Ok(((row.get(0)?, row.get(1)?, row.get(2)?), row.get(3)?))
            })
            .map_err(sqlite_error)?;
        rows.collect::<rusqlite::Result<Records>>()
            .map_err(sqlite_error)
    }

    enum RowRepair {
        None,
        Disposable,
        Configuration {
            observed: Records,
            commit: ConfigurationCommit,
        },
    }

    fn is_reconstructible_configuration((kind, family, _): &RecordKey) -> bool {
        match kind.as_str() {
            "map" => matches!(
                family.as_str(),
                "profiles" | "sitePolicies" | "providers" | "monitors"
            ),
            "field" => matches!(
                family.as_str(),
                "schemaVersion"
                    | "profileLeaseSchemaVersion"
                    | "profilePolicyMigration"
                    | "browserCapabilityRegistry"
                    | "defaultBrowserBuild"
            ),
            _ => false,
        }
    }

    fn reconstruct_configuration(
        connection: &Connection,
        primary: &Path,
        source: &[u8; 32],
        revision: u64,
        digest: &[u8; 32],
    ) -> Result<(Records, RowRepair), String> {
        let saved = backup::read_generation(primary)
            .map_err(|_| "sqlite_configuration_copy_unavailable")?;
        if &saved.source_digest() != source || saved.revision() > revision {
            return Err("sqlite_configuration_copy_lineage_mismatch".into());
        }
        if read_configuration_commit(connection, revision)?
            .is_some_and(|commit| !commit.matches(&saved))
        {
            return Err("sqlite_backup_generation_stale".into());
        }
        let original = read_rows(
            connection,
            "SELECT kind,family,id,body FROM service_records",
        )?;
        let mut configuration = saved.registration()?;
        configuration.remove_builtin_entity_defaults_for_persistence();
        let replacement = collect_records(&configuration)?;
        let mut reconstructed = original.clone();
        reconstructed.retain(|key, _| !is_reconstructible_configuration(key));
        reconstructed.extend(
            replacement
                .into_iter()
                .filter(|(key, _)| is_reconstructible_configuration(key)),
        );
        if &rows_digest(&reconstructed) != digest {
            return Err("sqlite_service_records_digest_mismatch".into());
        }
        Ok((
            reconstructed,
            RowRepair::Configuration {
                observed: original,
                commit: ConfigurationCommit {
                    revision: saved.revision(),
                    content_checksum: saved.content_checksum()?,
                    checksum: saved.checksum,
                },
            },
        ))
    }

    fn read_active_rows(
        connection: &Connection,
        primary: &Path,
        source: &[u8; 32],
        revision: u64,
        digest: &[u8; 32],
    ) -> Result<(Records, RowRepair), String> {
        match read_verified_rows(connection, digest) {
            Ok(rows) => Ok((rows, RowRepair::None)),
            Err(original) => {
                let disposable = || {
                    let mut reconstructed = read_rows(
                    connection,
                    "SELECT kind,family,id,body FROM service_records
                     WHERE NOT ((kind='map' AND family='tabs') OR (kind='array' AND family='events'))",
                )
                .map_err(|_| original.clone())?;
                    let copies = read_rows(
                        connection,
                        "SELECT kind,family,id,body FROM service_disposable_records",
                    )
                    .map_err(|_| original.clone())?;
                    reconstructed.extend(copies);
                    if &rows_digest(&reconstructed) != digest {
                        return Err(original.clone());
                    }
                    Ok((reconstructed, RowRepair::Disposable))
                };
                disposable().or_else(|_| {
                    reconstruct_configuration(connection, primary, source, revision, digest)
                        .map_err(|_| original)
                })
            }
        }
    }

    // The tab and event copies participate in the same transaction as the
    // primary records. The committed aggregate digest verifies the complete
    // reconstruction, including the authority records that came from primary.
    fn sync_disposable_records(connection: &Connection) -> Result<(), String> {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS service_disposable_records(
                    kind TEXT NOT NULL, family TEXT NOT NULL, id TEXT NOT NULL,
                    body TEXT NOT NULL CHECK(json_valid(body)),
                    CHECK ((kind='map' AND family='tabs') OR (kind='array' AND family='events')),
                    PRIMARY KEY (kind,family,id)
                 ) WITHOUT ROWID;
                 DELETE FROM service_disposable_records AS copy
                 WHERE NOT EXISTS (
                    SELECT 1 FROM service_records AS primary_row
                    WHERE (copy.kind,copy.family,copy.id)=(primary_row.kind,primary_row.family,primary_row.id)
                 );
                 INSERT INTO service_disposable_records(kind,family,id,body)
                 SELECT kind,family,id,body FROM service_records
                 WHERE (kind='map' AND family='tabs') OR (kind='array' AND family='events')
                 ON CONFLICT(kind,family,id) DO UPDATE SET body=excluded.body
                 WHERE service_disposable_records.body IS NOT excluded.body;",
            )
            .map_err(sqlite_error)
    }

    fn preserve_and_repair_disposable_records(
        connection: &Connection,
        revision: u64,
    ) -> Result<(), String> {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS service_disposable_damage(
                    revision TEXT NOT NULL, kind TEXT NOT NULL, family TEXT NOT NULL, id TEXT NOT NULL,
                    observed_body BLOB, expected_body BLOB
                 );",
            )
            .map_err(sqlite_error)?;
        connection
            .execute(
                "INSERT INTO service_disposable_damage(revision,kind,family,id,observed_body,expected_body)
                 SELECT ?1,primary_row.kind,primary_row.family,primary_row.id,primary_row.body,copy.body
                 FROM service_records AS primary_row
                 LEFT JOIN service_disposable_records AS copy USING(kind,family,id)
                 WHERE ((primary_row.kind='map' AND primary_row.family='tabs')
                     OR (primary_row.kind='array' AND primary_row.family='events'))
                   AND primary_row.body IS NOT copy.body
                 UNION ALL
                 SELECT ?1,copy.kind,copy.family,copy.id,NULL,copy.body
                 FROM service_disposable_records AS copy
                 LEFT JOIN service_records AS primary_row USING(kind,family,id)
                 WHERE primary_row.body IS NULL",
                [revision.to_string()],
            )
            .map_err(sqlite_error)?;
        connection
            .execute_batch(
                "DELETE FROM service_records AS primary_row
                 WHERE ((kind='map' AND family='tabs') OR (kind='array' AND family='events'))
                   AND NOT EXISTS (
                     SELECT 1 FROM service_disposable_records AS copy
                     WHERE (copy.kind,copy.family,copy.id)=(primary_row.kind,primary_row.family,primary_row.id)
                       AND copy.body IS primary_row.body
                   );
                 INSERT OR IGNORE INTO service_records(kind,family,id,body)
                 SELECT kind,family,id,body FROM service_disposable_records;",
            )
            .map_err(sqlite_error)
    }

    fn preserve_and_repair_configuration_records(
        connection: &Connection,
        revision: u64,
        observed: &Records,
        expected: &Records,
    ) -> Result<(), String> {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS service_configuration_damage(
                    revision TEXT NOT NULL, kind TEXT NOT NULL, family TEXT NOT NULL, id TEXT NOT NULL,
                    observed_body BLOB, expected_body BLOB
                );",
            )
            .map_err(sqlite_error)?;
        let mut archive = connection
            .prepare(
                "INSERT INTO service_configuration_damage
                 (revision,kind,family,id,observed_body,expected_body) VALUES (?1,?2,?3,?4,?5,?6)",
            )
            .map_err(sqlite_error)?;
        let revision = revision.to_string();
        for (key @ (kind, family, id), body) in observed {
            let correct = expected.get(key);
            if correct != Some(body) {
                archive
                    .execute(params![revision, kind, family, id, body, correct])
                    .map_err(sqlite_error)?;
            }
        }
        for (key @ (kind, family, id), body) in expected {
            if !observed.contains_key(key) {
                archive
                    .execute(params![
                        revision,
                        kind,
                        family,
                        id,
                        Option::<String>::None,
                        body
                    ])
                    .map_err(sqlite_error)?;
            }
        }
        write_rows(connection, observed, expected)
    }

    fn rows_digest(records: &Records) -> [u8; 32] {
        let mut digest = Sha256::new();
        digest.update(b"agent-browser.service-sqlite-records.v1");
        for ((kind, family, id), body) in records {
            for field in [kind, family, id, body] {
                digest.update((field.len() as u64).to_le_bytes());
                digest.update(field.as_bytes());
            }
        }
        digest.finalize().into()
    }

    fn write_rows(
        connection: &Connection,
        current: &Records,
        proposed: &Records,
    ) -> Result<(), String> {
        let mut remove = connection
            .prepare("DELETE FROM service_records WHERE kind=?1 AND family=?2 AND id=?3")
            .map_err(sqlite_error)?;
        for (kind, family, id) in current.keys().filter(|key| !proposed.contains_key(*key)) {
            remove
                .execute(params![kind, family, id])
                .map_err(sqlite_error)?;
        }
        let mut upsert = connection
            .prepare(
                "INSERT INTO service_records(kind,family,id,body) VALUES (?1,?2,?3,?4)
             ON CONFLICT(kind,family,id) DO UPDATE SET body=excluded.body",
            )
            .map_err(sqlite_error)?;
        for (key @ (kind, family, id), body) in proposed {
            if current.get(key) != Some(body) {
                upsert
                    .execute(params![kind, family, id, body])
                    .map_err(sqlite_error)?;
            }
        }
        Ok(())
    }

    fn write_revision(
        connection: &Connection,
        revision: u64,
        source: &[u8; 32],
        digest: &[u8; 32],
    ) -> Result<(), String> {
        connection
            .execute(
                "INSERT INTO service_revision(singleton,revision,source_digest,records_digest)
             VALUES (1,?1,?2,?3) ON CONFLICT(singleton) DO UPDATE
             SET revision=excluded.revision,records_digest=excluded.records_digest",
                params![revision.to_string(), source.as_slice(), digest.as_slice()],
            )
            .map_err(sqlite_error)?;
        Ok(())
    }

    fn bound_revision(connection: &Connection, expected: &[u8; 32]) -> Result<Revision, String> {
        let revision = read_revision(connection)?.ok_or("sqlite_service_revision_missing")?;
        if &revision.1 != expected {
            return Err("sqlite_service_source_digest_mismatch".into());
        }
        Ok(revision)
    }

    pub(in crate::native::service_store::sqlite) struct ActiveRecoveryEvidence {
        pub(in crate::native::service_store::sqlite) readable: bool,
        pub(in crate::native::service_store::sqlite) configuration_reconstructible: bool,
        pub(in crate::native::service_store::sqlite) revision: u64,
        pub(in crate::native::service_store::sqlite) configuration: Option<ConfigurationCommit>,
    }

    pub(in crate::native::service_store::sqlite) fn inspect_primary(
        path: &Path,
    ) -> Result<ActiveRecoveryEvidence, String> {
        let source = active_digest(path)?;
        let db = open_existing(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::ZERO).map_err(sqlite_error)?;
        let tx = db.unchecked_transaction().map_err(sqlite_error)?;
        let (revision, _, digest) = bound_revision(&tx, &source)?;
        let configuration = read_configuration_commit(&tx, revision).ok().flatten();
        let (readable, reconstructed_commit) =
            read_active_rows(&tx, &path.join(DATABASE), &source, revision, &digest)
                .and_then(|(rows, repair)| {
                    let state = decode_records(rows)?;
                    if state.state_revision != revision {
                        return Err("sqlite_cutover_revision_mismatch".into());
                    }
                    match repair {
                        RowRepair::None => Ok((true, None)),
                        RowRepair::Disposable => Ok((false, None)),
                        RowRepair::Configuration { commit, .. } => Ok((false, Some(commit))),
                    }
                })
                .unwrap_or_default();
        tx.commit().map_err(sqlite_error)?;
        Ok(ActiveRecoveryEvidence {
            readable,
            configuration_reconstructible: reconstructed_commit.is_some(),
            revision,
            configuration: configuration.or(reconstructed_commit),
        })
    }

    pub(in crate::native::service_store::sqlite) fn stage_active_recovery(
        path: &Path,
    ) -> Result<PathBuf, String> {
        let source = active_digest(path)?;
        let db = open_existing(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let tx = db.unchecked_transaction().map_err(sqlite_error)?;
        let (revision, _, digest) = bound_revision(&tx, &source)?;
        let primary = path.join(DATABASE);
        let commit = match read_configuration_commit(&tx, revision)? {
            Some(commit) => commit,
            None => match reconstruct_configuration(&tx, &primary, &source, revision, &digest)? {
                (_, RowRepair::Configuration { commit, .. }) => commit,
                _ => return Err("sqlite_configuration_commit_unavailable".into()),
            },
        };
        let staged = backup::restore_committed_configuration(&primary, &source, &commit)?;
        tx.commit().map_err(sqlite_error)?;
        Ok(staged)
    }

    impl SqliteServiceStateStore {
        fn read_snapshot(&self, flags: OpenFlags) -> Result<ServiceState, String> {
            let source = active_digest(&self.0)?;
            let db = open_existing(&self.0, flags)?;
            let tx = db.unchecked_transaction().map_err(sqlite_error)?;
            let (revision, _, digest) = bound_revision(&tx, &source)?;
            let (rows, _) =
                read_active_rows(&tx, &self.0.join(DATABASE), &source, revision, &digest)?;
            let mut state = decode_records(rows)?;
            if state.state_revision != revision {
                return Err("sqlite_cutover_revision_mismatch".into());
            }
            tx.commit().map_err(sqlite_error)?;
            if let Err(error) = overlay_provider_inventory_from_environment(&mut state) {
                if std::env::var_os("AGENT_BROWSER_PRODUCTION_PRESENTATION_INVENTORY_PATH")
                    .is_none()
                {
                    return Err(error);
                }
                state
                    .presentation_capacity
                    .get_or_insert_with(Default::default)
                    .record_inventory_failure(error);
            }
            state.refresh_derived_views();
            Ok(state)
        }
    }

    impl ServiceStateStore for SqliteServiceStateStore {
        fn load(&self) -> Result<ServiceState, String> {
            if self.recovery_required() {
                // SQLite may need to roll back its own hot journal. Put the
                // managed path through a writable connection for that recovery.
                return self.read_snapshot(OpenFlags::SQLITE_OPEN_READ_WRITE);
            }
            self.load_without_recovery()
        }

        fn load_without_recovery(&self) -> Result<ServiceState, String> {
            self.read_snapshot(OpenFlags::SQLITE_OPEN_READ_ONLY)
        }

        fn recovery_required(&self) -> bool {
            suffixed(&self.0.join(DATABASE), "-journal").exists()
        }

        fn load_revision_without_recovery(&self) -> Result<u64, String> {
            let source = active_digest(&self.0)?;
            let db = open_existing(&self.0, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            bound_revision(&db, &source).map(|(revision, _, _)| revision)
        }

        fn save(&self, state: &ServiceState) -> Result<(), String> {
            let prepared = self
                .prepare_save(state)?
                .ok_or("sqlite_service_prepared_save_missing")?;
            self.save_prepared(&prepared)
        }

        fn state_path(&self) -> Option<&Path> {
            Some(&self.0)
        }

        fn prepare_save(
            &self,
            state: &ServiceState,
        ) -> Result<Option<ServiceStateTransaction>, String> {
            let mut transaction = prepare_service_state_transaction(state)?;
            let source = active_digest(&self.0)?;
            let mut proposed =
                parse_service_state_json(transaction.state_payload.clone(), &self.0)?;
            let owners = transaction
                .owner_registry_payload
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(|error| error.to_string())?;
            let lifecycle = transaction
                .lifecycle_registry_payload
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(|error| error.to_string())?;
            restore_owner_evidence(
                &mut proposed,
                owners.unwrap_or_default(),
                lifecycle.unwrap_or_default(),
            );
            proposed.mark_persisted_entity_sources();
            let rows = collect_records(&proposed)?;
            let generation = Generation::prepare(&self.0.join(DATABASE), &proposed, source)?;
            let configuration_checksum = generation.content_checksum()?;
            let generation_bytes = generation.encode()?;
            transaction.sqlite = Some(std::sync::Arc::new(PreparedSqliteSave {
                revision: proposed.state_revision,
                source,
                rows_digest: rows_digest(&rows),
                rows,
                generation,
                generation_bytes,
                configuration_checksum,
            }));
            Ok(Some(transaction))
        }

        fn supports_prepared_save(&self) -> bool {
            true
        }

        fn save_prepared(&self, transaction: &ServiceStateTransaction) -> Result<(), String> {
            let prepared = transaction
                .sqlite
                .as_ref()
                .ok_or("sqlite_service_prepared_save_missing")?;
            let source = active_digest(&self.0)?;
            if source != prepared.source {
                return Err("sqlite_service_prepared_source_changed".into());
            }
            let mut db = open_existing(&self.0, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            db.execute_batch("PRAGMA synchronous=FULL")
                .map_err(sqlite_error)?;
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sqlite_error)?;
            let (current_revision, _, current_digest) = bound_revision(&tx, &source)?;
            let primary = self.0.join(DATABASE);
            let (current, repair) =
                read_active_rows(&tx, &primary, &source, current_revision, &current_digest)?;
            match repair {
                RowRepair::None => {}
                RowRepair::Disposable => {
                    preserve_and_repair_disposable_records(&tx, current_revision)?
                }
                RowRepair::Configuration { observed, .. } => {
                    preserve_and_repair_configuration_records(
                        &tx,
                        current_revision,
                        &observed,
                        &current,
                    )?
                }
            }
            if prepared.revision == current_revision && current == prepared.rows {
                return tx.commit().map_err(sqlite_error);
            }
            if current_revision.checked_add(1) != Some(prepared.revision) {
                return Err(format!(
                    "sqlite_service_stale_revision: current={current_revision}; proposed={}",
                    prepared.revision
                ));
            }
            let configuration_changed = match read_configuration_commit(&tx, current_revision)? {
                Some(commit) => commit.content_checksum != prepared.configuration_checksum,
                None => {
                    let mut previous = registration_projection(&decode_records(current.clone())?);
                    previous.state_revision = prepared.revision;
                    previous != prepared.generation.registration()?
                }
            };
            write_rows(&tx, &current, &prepared.rows)?;
            sync_disposable_records(&tx)?;
            write_revision(&tx, prepared.revision, &source, &prepared.rows_digest)?;
            if configuration_changed {
                write_configuration_commit(
                    &tx,
                    &prepared.generation,
                    &prepared.configuration_checksum,
                )?;
            }
            tx.commit().map_err(sqlite_error)?;
            if configuration_changed {
                backup::refresh_active_generation(&primary, &prepared.generation, &prepared.generation_bytes)
                    .map_err(|error| format!(
                        "sqlite_service_state outcome=committed; configuration recovery refresh failed: {error}"
                    ))?;
            }
            Ok(())
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{selected, upgrade};
    use crate::native::{
        service_model::ServiceEvent,
        service_store::{
            selected_service_state, JsonServiceStateStore, LockedServiceStateRepository,
            ServiceState, ServiceStateRepository, ServiceStateStore,
        },
    };
    use rusqlite::Connection;
    use std::fs;

    #[test]
    fn sqlite_cutover_reconciles_prior_boot_orphan_before_validation() {
        let fixture = Fixture::new();
        let path = fixture.primary();
        let raw = serde_json::json!({
            "browserProcessIdentities": {
                "session:prior": {
                    "processIdentity": {
                        "pid": std::process::id(),
                        "startToken": "linux:11111111-1111-4111-8111-111111111111:1"
                    },
                    "runtimeProfile": "prior"
                }
            }
        })
        .to_string();
        fs::write(&path, &raw).unwrap();
        for _ in 0..2 {
            let store = super::open_installation(&path).unwrap();
            assert!(store.load().unwrap().browser_process_identities.is_empty());
        }
        assert_eq!(
            fs::read_to_string(path.join("legacy/service-state.json")).unwrap(),
            raw
        );
    }

    #[test]
    fn sqlite_cutover_preserves_orphaned_display_after_prior_boot() {
        let fixture = Fixture::new();
        let path = fixture.primary();
        let raw = serde_json::json!({
            "browserProcessIdentities": {
                "session:prior": {
                    "processIdentity": {
                        "pid": std::process::id(),
                        "startToken": "linux:11111111-1111-4111-8111-111111111111:1"
                    },
                    "runtimeProfile": "prior"
                }
            },
            "displayAllocations": {
                "display:prior": {
                    "id": "display:prior",
                    "ownerBrowserId": "session:prior",
                    "state": "orphaned",
                    "readiness": {"state": "orphaned", "reason": "owner_browser_not_ready"}
                }
            }
        })
        .to_string();
        fs::write(&path, &raw).unwrap();
        for _ in 0..2 {
            let state = super::open_installation(&path).unwrap().load().unwrap();
            assert!(state.browser_process_identities.is_empty());
            assert!(state.browsers.contains_key("session:prior"));
            assert_eq!(state.display_allocations["display:prior"].state, "orphaned");
        }
        assert_eq!(
            fs::read_to_string(path.join("legacy/service-state.json")).unwrap(),
            raw
        );
    }

    #[test]
    fn sqlite_cutover_reopens_one_authority_and_fences_legacy_writers() {
        let root = std::env::temp_dir().join(format!("sqlite-cutover-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let path = root.join("service-state.json");
        let old = JsonServiceStateStore::new(&path);
        let mut acknowledged = ServiceState::default();
        acknowledged.state_revision = 11;
        old.save(&acknowledged).unwrap();
        assert!(selected(&path).unwrap().is_none());

        let sqlite = upgrade(&path).unwrap();
        assert_eq!(sqlite.load().unwrap().state_revision, 11);
        acknowledged.state_revision = 12;
        sqlite.save(&acknowledged).unwrap();
        assert!(old.save(&ServiceState::default()).is_err());
        assert!(JsonServiceStateStore::new(&path).load().is_err());

        for _ in 0..2 {
            let store = super::open_installation(&path).unwrap();
            assert_eq!(store.load().unwrap().state_revision, 12);
            assert_eq!(
                selected(&path)
                    .unwrap()
                    .unwrap()
                    .load()
                    .unwrap()
                    .state_revision,
                12
            );
        }
        assert!(fs::symlink_metadata(path).unwrap().is_dir());
        fs::remove_dir_all(root).unwrap();
    }

    const CHILD_PATH: &str = "AGENT_BROWSER_SQLITE_CUTOVER_FIXTURE";
    const CHILD_BOUNDARY: &str = "AGENT_BROWSER_SQLITE_CUTOVER_BOUNDARY";
    const INTERRUPTED: i32 = 79;

    #[test]
    fn sqlite_cutover_crash_child() {
        let Some(path) = std::env::var_os(CHILD_PATH).map(std::path::PathBuf::from) else {
            return;
        };
        let requested = std::env::var(CHILD_BOUNDARY).unwrap();
        super::linux::upgrade_with(&path, |boundary| {
            if format!("{boundary:?}") == requested {
                std::process::exit(INTERRUPTED);
            }
            Ok(())
        })
        .unwrap();
        panic!("cutover did not reach {requested}");
    }

    #[test]
    fn sqlite_cutover_recovers_after_each_durable_transition() {
        use super::linux::Boundary;
        use crate::native::service_store::{
            prepare_service_state_transaction, serialize_journal, service_state_transaction_path,
        };

        for boundary in [
            Boundary::JournalPreserved,
            Boundary::JournalReplayed,
            Boundary::SourcePreserved,
            Boundary::CandidateCommitted,
            Boundary::LegacyFenced,
            Boundary::PrimaryExchanged,
            Boundary::Selected,
        ] {
            let fixture = Fixture::new();
            let path = fixture.primary();
            let legacy = JsonServiceStateStore::new(&path);
            let mut state = ServiceState {
                state_revision: 14,
                ..Default::default()
            };
            legacy.save(&state).unwrap();
            state.state_revision = 15;
            state
                .unknown_fields
                .insert("migrationFixture".into(), serde_json::json!({"kept":true}));
            let prepared = prepare_service_state_transaction(&state).unwrap();
            let journal = serialize_journal(&prepared).unwrap();
            fs::write(service_state_transaction_path(&path), journal.as_bytes()).unwrap();

            let qualified = concat!(module_path!(), "::sqlite_cutover_crash_child");
            let child_name = qualified
                .strip_prefix("agent_browser::")
                .unwrap_or(qualified);
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", child_name, "--nocapture"])
                .env(CHILD_PATH, &path)
                .env(CHILD_BOUNDARY, format!("{boundary:?}"))
                .status()
                .unwrap();
            assert_eq!(result.code(), Some(INTERRUPTED), "{boundary:?}");

            match boundary {
                Boundary::LegacyFenced | Boundary::PrimaryExchanged => {
                    assert!(selected(&path)
                        .unwrap_err()
                        .contains("sqlite_cutover_resume_required"));
                    assert!(legacy.save(&ServiceState::default()).is_err());
                }
                Boundary::Selected => assert!(selected(&path).unwrap().is_some()),
                _ => assert!(selected(&path).unwrap().is_none(), "{boundary:?}"),
            }
            let repository = LockedServiceStateRepository::for_installation(path.clone()).unwrap();
            let acknowledged = repository.load_snapshot().unwrap();
            assert_eq!(acknowledged.state_revision, 15, "{boundary:?}");
            assert_eq!(
                acknowledged.unknown_fields["migrationFixture"],
                serde_json::json!({"kept":true})
            );
            let archive = path.join("legacy");
            let retained = archive.join("service-state.json");
            let bytes = fs::read(&retained).unwrap();
            let journal_copy = fs::read_dir(&archive)
                .unwrap()
                .filter_map(Result::ok)
                .find(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("retained-journal-")
                })
                .unwrap();
            assert_eq!(fs::read(journal_copy.path()).unwrap(), journal.as_bytes());
            repository
                .mutate(|state| {
                    state.boot_hosts.insert("epoch-1".into(), "digest-1".into());
                    Ok(())
                })
                .unwrap();

            for _ in 0..2 {
                let state = upgrade(&path).unwrap().load().unwrap();
                assert_eq!(state.state_revision, 16);
                assert_eq!(state.boot_hosts["epoch-1"], "digest-1");
                assert_eq!(fs::read(&retained).unwrap(), bytes);
                assert!(legacy.save(&ServiceState::default()).is_err());
            }
        }
    }

    #[test]
    fn sqlite_cutover_rejects_linked_record_damage_without_fencing_json() {
        use crate::native::service_model::BrowserProcess;

        let fixture = Fixture::new();
        let path = fixture.primary();
        let json = JsonServiceStateStore::new(&path);
        let mut state = ServiceState::default();
        state.browsers.insert(
            "browser-one".into(),
            BrowserProcess {
                id: "browser-one".into(),
                profile_id: Some("missing-profile".into()),
                ..Default::default()
            },
        );
        json.save(&state).unwrap();
        assert!(upgrade(&path)
            .unwrap_err()
            .contains("service_state_browser_profile_missing"));
        assert!(selected(&path).unwrap().is_none());
        state.browsers.clear();
        json.save(&state).unwrap();
        assert!(upgrade(&path).is_ok());
    }

    #[test]
    fn sqlite_cutover_cannot_select_while_legacy_commit_fence_is_held() {
        use crate::native::service_store::{
            acquire_service_state_file_lock_until, ServiceStateFileLockMode,
        };
        use std::time::{Duration, Instant};

        let fixture = Fixture::new();
        let path = fixture.primary();
        JsonServiceStateStore::new(&path)
            .save(&ServiceState::default())
            .unwrap();
        let before = fs::read(&path).unwrap();
        let held = acquire_service_state_file_lock_until(
            &path,
            ServiceStateFileLockMode::Exclusive,
            Instant::now() + Duration::from_millis(500),
            "sqlite_cutover_test",
        )
        .unwrap();
        assert!(LockedServiceStateRepository::for_installation(path.clone())
            .unwrap_err()
            .contains("service_state_lock_timeout"));
        assert!(selected(&path).unwrap().is_none());
        assert_eq!(before, fs::read(&path).unwrap());
        drop(held);
        assert!(upgrade(&path).is_ok());
    }

    #[test]
    fn sqlite_installation_bootstraps_empty_state_and_keeps_legacy_fenced() {
        let fixture = Fixture::new();
        let path = fixture.primary();
        let legacy = JsonServiceStateStore::new(&path);
        assert!(selected_service_state(&path).unwrap().is_none());

        let repository = LockedServiceStateRepository::for_installation(path.clone()).unwrap();
        let state = repository.load_snapshot().unwrap();
        assert_eq!(state.state_revision, 0);
        assert!(state.browsers.is_empty());
        assert!(state.sessions.is_empty());
        assert!(state.tabs.is_empty());
        let retained = path.join("legacy/service-state.json");
        let original = fs::read(&retained).unwrap();
        repository
            .mutate(|state| {
                state.boot_hosts.insert("fixture".into(), "boot".into());
                Ok(())
            })
            .unwrap();

        let state = selected_service_state(&path).unwrap().unwrap();
        assert_eq!(state.state_revision, 1);
        assert!(legacy.save(&state).is_err());
        assert_eq!(fs::read(&retained).unwrap(), original);
    }

    #[test]
    fn sqlite_installation_recovers_exact_events_and_rejects_authority_damage() {
        let fixture = Fixture::new();
        let path = fixture.primary();
        let repository = LockedServiceStateRepository::for_installation(path.clone()).unwrap();
        let event = ServiceEvent {
            id: "recorded".into(),
            timestamp: "2000-01-01T00:00:00Z".into(),
            message: "committed event".into(),
            ..Default::default()
        };
        repository
            .mutate(|state| {
                state.events.push(event.clone());
                Ok(())
            })
            .unwrap();

        let connection = Connection::open(path.join("service.sqlite3")).unwrap();
        connection
            .execute(
                "UPDATE service_records SET body='null' WHERE family='events'",
                [],
            )
            .unwrap();
        let read_event_body = || {
            connection
                .query_row(
                    "SELECT body FROM service_records WHERE family='events'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .unwrap()
        };
        assert_eq!(repository.load_snapshot().unwrap().events, [event.clone()]);
        assert_eq!(
            read_event_body(),
            "null",
            "a read must retain damaged evidence"
        );

        repository
            .mutate(|state| {
                state.boot_hosts.insert("fixture".into(), "boot".into());
                Ok(())
            })
            .unwrap();
        assert_ne!(read_event_body(), "null");
        let retained: (String, String) = connection
            .query_row(
                "SELECT observed_body,expected_body FROM service_disposable_damage WHERE family='events'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(retained.0, "null");
        assert_eq!(retained.1, read_event_body());

        connection
            .execute(
                "UPDATE service_records SET body='null' WHERE family='bootHosts'",
                [],
            )
            .unwrap();
        assert!(repository
            .load_snapshot()
            .unwrap_err()
            .contains("sqlite_service_records_digest_mismatch"));
        assert!(repository
            .mutate::<()>(|_| panic!("damaged authority admitted"))
            .is_err());
    }

    #[test]
    fn sqlite_installation_fences_only_after_backup_verification() {
        let fixture = Fixture::new();
        let path = fixture.primary();
        let legacy = JsonServiceStateStore::new(&path);
        legacy.save(&ServiceState::default()).unwrap();
        let staging = path.with_file_name("service-state.json.sqlite-cutover");
        fs::create_dir(&staging).unwrap();
        let backup = staging.join("service.sqlite3.recovery.json");
        fs::write(&backup, b"damaged backup").unwrap();

        assert!(LockedServiceStateRepository::for_installation(path.clone())
            .unwrap_err()
            .contains("sqlite_backup_generation_unusable"));
        assert!(selected_service_state(&path).unwrap().is_none());
        assert!(legacy.load().is_ok());
        fs::remove_file(backup).unwrap();

        let repository = LockedServiceStateRepository::for_installation(path.clone()).unwrap();
        fs::write(
            path.join("service.sqlite3.recovery.json"),
            b"damaged backup",
        )
        .unwrap();
        let error = repository
            .mutate(|state| {
                state.unknown_fields.insert("fixture".into(), true.into());
                Ok(())
            })
            .unwrap_err();
        assert!(error.contains("outcome=committed"));
        let state = LockedServiceStateRepository::for_installation(path)
            .unwrap()
            .load_snapshot()
            .unwrap();
        assert_eq!(state.state_revision, 1);
        assert_eq!(state.unknown_fields["fixture"], true);
        assert!(legacy.save(&state).is_err());
    }

    struct Fixture(std::path::PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("sqlite-cutover-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn primary(&self) -> std::path::PathBuf {
            self.0.join("service-state.json")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
