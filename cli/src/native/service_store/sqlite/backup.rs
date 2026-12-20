//! Verified recovery generations for the staged registration store.
use super::{
    import::{registration_projection, verify_import, MigrationSource},
    RegistrationStore, ServiceState,
};
use crate::native::service_store::sync_service_directory;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const GENERATION_SCHEMA: &str = "agent-browser.service-configuration-recovery.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::native::service_store) enum BackupHealth {
    Verified,
    Stale,
    Absent,
    Corrupt,
    Unavailable,
}

/// The interval uses source revisions. An open upper bound means that no
/// independently current revision can bound what happened after this copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::native::service_store) struct RecoverySummary {
    pub health: BackupHealth,
    pub generation: Option<String>,
    pub after_revision: Option<u64>,
    pub through_revision: Option<u64>,
    pub profile_count: usize,
}

/// Historical discovery values. The type carries no access or runtime state.
#[allow(dead_code)]
pub(in crate::native::service_store) struct RecoveredProfile {
    pub id: String,
    pub name: String,
}

/// Only the summary projects into diagnostic transports.
#[allow(dead_code)]
pub(in crate::native::service_store) struct RecoveryReport {
    pub summary: RecoverySummary,
    pub profiles: Vec<RecoveredProfile>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Generation {
    pub(super) checksum: String,
    configuration: SavedConfiguration,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedConfiguration {
    schema: String,
    store_binding: String,
    source_digest: [u8; 32],
    source_revision: u64,
    registration: serde_json::Value,
}

impl SavedConfiguration {
    fn from_verified(
        path: &Path,
        source_digest: [u8; 32],
        projection: &ServiceState,
    ) -> Result<Self, String> {
        Ok(Self {
            schema: GENERATION_SCHEMA.to_owned(),
            store_binding: store_binding(path)?,
            source_digest,
            source_revision: projection.state_revision,
            registration: serde_json::to_value(projection).map_err(|error| error.to_string())?,
        })
    }

    fn decode_registration(&self) -> Result<ServiceState, String> {
        let mut state: ServiceState = serde_json::from_value(self.registration.clone())
            .map_err(|_| "sqlite_backup_configuration_invalid")?;
        state.mark_persisted_entity_sources();
        if state.state_revision != self.source_revision
            || state != registration_projection(&state)
            || state.profiles.iter().any(|(id, profile)| id != &profile.id)
        {
            return Err("sqlite_backup_configuration_invalid".into());
        }
        Ok(state)
    }

    fn checksum(&self) -> Result<String, String> {
        let bytes = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }
}

#[cfg(target_os = "linux")]
impl Generation {
    pub(super) fn prepare(
        primary: &Path,
        state: &ServiceState,
        source_digest: [u8; 32],
    ) -> Result<Self, String> {
        let projection = registration_projection(state);
        let configuration = SavedConfiguration::from_verified(primary, source_digest, &projection)?;
        if configuration.decode_registration()? != projection {
            return Err("sqlite_backup_projection_mismatch".into());
        }
        let checksum = configuration.checksum()?;
        Ok(Self {
            checksum,
            configuration,
        })
    }

    pub(super) fn revision(&self) -> u64 {
        self.configuration.source_revision
    }

    pub(super) fn source_digest(&self) -> [u8; 32] {
        self.configuration.source_digest
    }

    pub(super) fn registration(&self) -> Result<ServiceState, String> {
        self.configuration.decode_registration()
    }

    pub(super) fn content_checksum(&self) -> Result<String, String> {
        let mut registration = self.configuration.registration.clone();
        registration
            .as_object_mut()
            .ok_or("sqlite_backup_configuration_invalid")?
            .remove("stateRevision");
        let bytes = serde_json::to_vec(&registration).map_err(|error| error.to_string())?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    pub(super) fn encode(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec(self).map_err(|error| error.to_string())
    }
}

fn store_binding(path: &Path) -> Result<String, String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = fs::canonicalize(parent).map_err(|error| error.to_string())?;
    let basename = path.file_name().ok_or("sqlite_backup_store_path_invalid")?;
    // A Linux exchange changes exactly this staging suffix. Keep the
    // binding to the logical destination even across remounts and reboot.
    let parent = if basename == "service.sqlite3"
        && parent
            .extension()
            .is_some_and(|suffix| suffix == "sqlite-cutover")
    {
        parent.with_extension("")
    } else {
        parent
    };
    Ok(format!(
        "{:x}",
        Sha256::digest(parent.join(basename).as_os_str().as_encoded_bytes())
    ))
}

fn generation_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".recovery.json");
    name.into()
}

pub(super) fn read_generation(primary: &Path) -> Result<Generation, BackupHealth> {
    let path = generation_path(primary);
    let metadata = fs::symlink_metadata(&path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => BackupHealth::Absent,
        _ => BackupHealth::Unavailable,
    })?;
    if !metadata.file_type().is_file() {
        return Err(BackupHealth::Corrupt);
    }
    let bytes = fs::read(&path).map_err(|_| BackupHealth::Unavailable)?;
    let generation: Generation =
        serde_json::from_slice(&bytes).map_err(|_| BackupHealth::Corrupt)?;
    let copy = &generation.configuration;
    if copy.schema != GENERATION_SCHEMA
        || copy.store_binding != store_binding(primary).map_err(|_| BackupHealth::Unavailable)?
        || generation.checksum != copy.checksum().map_err(|_| BackupHealth::Corrupt)?
        || copy.decode_registration().is_err()
    {
        return Err(BackupHealth::Corrupt);
    }
    Ok(generation)
}

/// Publish a compact copy only after independently rechecking the committed
/// registration rows. The caller holds the source read lock through publication.
pub(super) fn create_generation(
    connection: &Connection,
    source: &MigrationSource,
) -> Result<(), String> {
    let primary = Path::new(
        connection
            .path()
            .filter(|path| !path.is_empty())
            .ok_or("sqlite_backup_store_path_invalid")?,
    );
    let projection = registration_projection(source.state());
    let tx = connection
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    verify_import(&tx, &source.digest, &projection)?;
    source.verify_current()?;
    let configuration = SavedConfiguration::from_verified(primary, source.digest, &projection)?;
    let checksum = configuration.checksum()?;
    match read_generation(primary) {
        Ok(existing) if existing.checksum == checksum => {}
        Ok(_) => return Err("sqlite_backup_generation_conflict".into()),
        Err(BackupHealth::Absent) => {
            let generation = Generation {
                checksum: checksum.clone(),
                configuration,
            };
            let bytes = serde_json::to_vec(&generation).map_err(|error| error.to_string())?;
            publish_generation(primary, &bytes, false)?;
        }
        Err(_) => return Err("sqlite_backup_generation_unusable".into()),
    };
    let reopened =
        read_generation(primary).map_err(|_| "sqlite_backup_generation_readback_failed")?;
    if reopened.checksum != checksum {
        return Err("sqlite_backup_generation_readback_mismatch".into());
    }
    sync_service_directory(primary)?;
    tx.commit().map_err(|error| error.to_string())
}

/// Called under the active writer fence, only after a successful configuration
/// commit. The import digest establishes lineage, never current authorization.
#[cfg(target_os = "linux")]
pub(super) fn refresh_active_generation(
    primary: &Path,
    generation: &Generation,
    bytes: &[u8],
) -> Result<(), String> {
    // Direct SQLite writers can return from commit in the opposite order.
    // Serialize the revision check with the replacement, independently of DB locks.
    let _guard = super::super::acquire_service_state_file_lock_until(
        &generation_path(primary),
        super::super::ServiceStateFileLockMode::Exclusive,
        std::time::Instant::now() + std::time::Duration::from_millis(500),
        "sqlite_backup_refresh",
    )?;
    let replace = match read_generation(primary) {
        Ok(existing) if existing.checksum == generation.checksum => {
            return sync_service_directory(primary)
        }
        Ok(existing)
            if existing.source_digest() == generation.source_digest()
                && existing.revision() < generation.revision() =>
        {
            true
        }
        Err(BackupHealth::Absent) => false,
        _ => return Err("sqlite_backup_generation_conflict".into()),
    };
    publish_generation(primary, bytes, replace)?;
    sync_service_directory(primary)?;
    let reopened =
        read_generation(primary).map_err(|_| "sqlite_backup_generation_readback_failed")?;
    if reopened.checksum != generation.checksum {
        return Err("sqlite_backup_generation_readback_mismatch".into());
    }
    Ok(())
}

fn publish_generation(primary: &Path, bytes: &[u8], replace: bool) -> Result<(), String> {
    let destination = generation_path(primary);
    let temporary = destination.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .map_err(|error| error.to_string())?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| {
        if replace {
            return fs::rename(&temporary, &destination);
        }
        match fs::hard_link(&temporary, &destination) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            result => result,
        }
    });
    let _ = fs::remove_file(temporary);
    result.map_err(|error| format!("sqlite_backup_publish_failed:{error}"))
}

/// Obtain a sanitized report even when opening the primary is impossible.
/// The backup alone establishes historical configuration evidence.
#[allow(dead_code)]
pub(in crate::native::service_store) fn recover_configuration(
    primary: &Path,
    current: Option<&MigrationSource>,
) -> Result<RecoveryReport, String> {
    let _guard = current
        .map(|source| MigrationSource::lock(&source.path))
        .transpose()?;
    if let Some(source) = current {
        source.verify_current()?;
    }
    let through_revision = current.map(|source| source.state().state_revision);
    match read_generation(primary) {
        Ok(saved) => {
            let state = saved.configuration.decode_registration()?;
            let health = match current {
                Some(source)
                    if source.digest != saved.configuration.source_digest
                        || registration_projection(source.state()) != state =>
                {
                    BackupHealth::Stale
                }
                _ => BackupHealth::Verified,
            };
            let profile_count = state.profiles.len();
            let profiles = if health == BackupHealth::Verified {
                state
                    .profiles
                    .into_values()
                    .map(|profile| RecoveredProfile {
                        id: profile.id,
                        name: profile.name,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            Ok(RecoveryReport {
                summary: RecoverySummary {
                    health,
                    generation: Some(saved.checksum),
                    after_revision: Some(state.state_revision),
                    through_revision: through_revision
                        .filter(|revision| *revision >= state.state_revision),
                    profile_count,
                },
                profiles,
            })
        }
        Err(health) => Ok(RecoveryReport {
            summary: RecoverySummary {
                health,
                generation: None,
                after_revision: None,
                through_revision,
                profile_count: 0,
            },
            profiles: Vec::new(),
        }),
    }
}

/// A surviving active commit binds configuration independently of its backup file.
#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ConfigurationCommit {
    pub(super) revision: u64,
    pub(super) checksum: String,
    pub(super) content_checksum: String,
}

#[cfg(target_os = "linux")]
impl ConfigurationCommit {
    pub(super) fn matches(&self, generation: &Generation) -> bool {
        self.revision == generation.revision() && self.checksum == generation.checksum
    }
}

#[cfg(target_os = "linux")]
pub(super) fn qualify_report(
    report: &mut RecoveryReport,
    revision: u64,
    commit: Option<&ConfigurationCommit>,
) {
    report.summary.through_revision = Some(revision).filter(|revision| {
        report
            .summary
            .after_revision
            .is_none_or(|after| *revision >= after)
    });
    if let (Some(commit), Some(generation)) = (commit, &report.summary.generation) {
        if commit.checksum != *generation || Some(commit.revision) != report.summary.after_revision
        {
            report.summary.health = BackupHealth::Stale;
            report.profiles.clear();
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn restore_committed_configuration(
    primary: &Path,
    source_digest: &[u8; 32],
    commit: &ConfigurationCommit,
) -> Result<PathBuf, String> {
    let saved = read_generation(primary).map_err(|health| format!("sqlite_backup_{health:?}"))?;
    if *source_digest != saved.source_digest() || !commit.matches(&saved) {
        return Err("sqlite_backup_generation_stale".into());
    }
    stage_candidate(primary, &saved.checksum, |candidate| {
        let projection = saved.registration()?;
        RegistrationStore::open(candidate)?.stage_verified_projection(source_digest, &projection)
    })
}

/// Restore the independently corroborated configuration into a fresh SQLite
/// candidate. The primary and its sidecars stay in place as evidence. Returning
/// a candidate says nothing about protection, ownership or later effects.
#[allow(dead_code)]
pub(in crate::native::service_store) fn restore_staged_configuration(
    primary: &Path,
    source: &MigrationSource,
) -> Result<PathBuf, String> {
    let saved = read_generation(primary).map_err(|health| format!("sqlite_backup_{health:?}"))?;
    if source.digest != saved.configuration.source_digest
        || saved.configuration.decode_registration()? != registration_projection(source.state())
    {
        return Err("sqlite_backup_generation_stale".into());
    }
    stage_candidate(primary, &saved.checksum, |candidate| {
        let mut store = RegistrationStore::open(candidate)?;
        // Stage takes a fresh source lock and rechecks the source identity.
        store.stage_registrations(source)?;
        store.verify_registrations(source)
    })
}

fn stage_candidate(
    primary: &Path,
    checksum: &str,
    stage: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let mut directory = generation_path(primary).into_os_string();
    directory.push(format!(".restore-{checksum}"));
    let directory = PathBuf::from(directory);
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(&directory) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if !fs::symlink_metadata(&directory)
                .map_err(|error| error.to_string())?
                .file_type()
                .is_dir()
            {
                return Err("sqlite_backup_restore_directory_invalid".into());
            }
        }
        Err(error) => return Err(error.to_string()),
        Ok(()) => {}
    }
    let candidate = directory.join("service.sqlite");
    match fs::symlink_metadata(&candidate) {
        Ok(metadata) if !metadata.file_type().is_file() => {
            return Err("sqlite_backup_restore_candidate_invalid".into());
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.to_string()),
        _ => {}
    }
    stage(&candidate)?;
    sync_service_directory(&directory)?;
    Ok(candidate)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::service_store::sqlite::RegistrationStore;
    use std::{fs, path::PathBuf};
    use uuid::Uuid;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("sqlite-backup-{}", Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sqlite_backup_survives_atomic_directory_selection() {
        let fixture = Fixture::new();
        let legacy = fixture.0.join("source.json");
        fs::write(&legacy, br#"{"stateRevision":21}"#).unwrap();
        let source = MigrationSource::capture(&legacy).unwrap();
        let staging = fixture.0.join("state.json.sqlite-cutover");
        fs::create_dir(&staging).unwrap();
        let active = fixture.0.join("state.json");
        RegistrationStore::open(&staging.join("service.sqlite3"))
            .unwrap()
            .stage_registrations(&source)
            .unwrap();
        fs::rename(&staging, &active).unwrap();
        let report = recover_configuration(&active.join("service.sqlite3"), None).unwrap();
        assert_eq!(report.summary.health, BackupHealth::Verified);
        let db = active.join("service.sqlite3");
        let mut newer = source.state().clone();
        newer.state_revision += 1;
        let refresh = |state| {
            let generation = Generation::prepare(&db, state, source.digest).unwrap();
            refresh_active_generation(&db, &generation, &generation.encode().unwrap())
        };
        refresh(&newer).unwrap();
        refresh(&newer).unwrap();
        assert!(refresh(source.state()).is_err());
        assert_eq!(
            recover_configuration(&db, Some(&source))
                .unwrap()
                .summary
                .health,
            BackupHealth::Stale
        );
        assert_eq!(
            recover_configuration(&db, None)
                .unwrap()
                .summary
                .after_revision,
            Some(22)
        );
        let unrelated = fixture.0.join("other.json");
        fs::rename(&active, &unrelated).unwrap();
        assert_eq!(
            recover_configuration(&unrelated.join("service.sqlite3"), None)
                .unwrap()
                .summary
                .health,
            BackupHealth::Corrupt
        );
    }

    #[test]
    fn sqlite_backup_recovers_profile_discovery_after_primary_truncation() {
        let fixture = Fixture::new();
        let legacy = fixture.0.join("state.json");
        let staged = fixture.0.join("service.sqlite");
        fs::write(
            &legacy,
            br#"{"stateRevision":21,"profiles":{"one":{"id":"one","name":"Fixture profile"}}}"#,
        )
        .unwrap();
        let source = MigrationSource::capture(&legacy).unwrap();
        let mut store = RegistrationStore::open(&staged).unwrap();
        store.stage_registrations(&source).unwrap();
        drop(store);
        let damaged = b"SQLite format 3\0";
        fs::write(&staged, damaged).unwrap();
        let report = recover_configuration(&staged, None).unwrap();
        assert_eq!(report.summary.health, BackupHealth::Verified);
        assert_eq!(report.summary.after_revision, Some(21));
        assert_eq!(report.summary.through_revision, None);
        assert_eq!(report.profiles.len(), 1);
        assert_eq!(report.profiles[0].id, "one");
        assert_eq!(report.profiles[0].name, "Fixture profile");

        let restored = restore_staged_configuration(&staged, &source).unwrap();
        assert_ne!(restored, staged);
        assert_eq!(
            RegistrationStore::open(&restored)
                .unwrap()
                .snapshot()
                .unwrap()
                .profiles["one"]
                .name,
            "Fixture profile"
        );
        assert_eq!(
            restore_staged_configuration(&staged, &source).unwrap(),
            restored
        );
        assert_eq!(fs::read(staged).unwrap(), damaged);
    }
    #[test]
    fn sqlite_backup_reports_absent_corrupt_and_stale_generations() {
        let fixture = Fixture::new();
        let legacy = fixture.0.join("state.json");
        let staged = fixture.0.join("service.sqlite");
        assert_eq!(
            recover_configuration(&staged, None).unwrap().summary.health,
            BackupHealth::Absent
        );
        fs::write(
            &legacy,
            br#"{"stateRevision":21,"profiles":{"one":{"id":"one","name":"Fixture profile"}}}"#,
        )
        .unwrap();
        let original = MigrationSource::capture(&legacy).unwrap();
        let mut store = RegistrationStore::open(&staged).unwrap();
        store.stage_registrations(&original).unwrap();
        let first = recover_configuration(&staged, None).unwrap().summary;
        store.stage_registrations(&original).unwrap();
        assert_eq!(recover_configuration(&staged, None).unwrap().summary, first);
        drop(store);

        fs::write(&legacy, br#"{"stateRevision":22,"profiles":{}}"#).unwrap();
        let current = MigrationSource::capture(&legacy).unwrap();
        let stale = recover_configuration(&staged, Some(&current)).unwrap();
        assert_eq!(stale.summary.health, BackupHealth::Stale);
        assert_eq!(stale.summary.after_revision, Some(21));
        assert_eq!(stale.summary.through_revision, Some(22));
        assert!(stale.profiles.is_empty());
        assert_eq!(
            restore_staged_configuration(&staged, &current).unwrap_err(),
            "sqlite_backup_generation_stale"
        );

        let corrupted_copy = b"truncated recovery JSON";
        let generation = generation_path(&staged);
        fs::write(&generation, corrupted_copy).unwrap();
        let corrupt = recover_configuration(&staged, Some(&current)).unwrap();
        assert_eq!(corrupt.summary.health, BackupHealth::Corrupt);
        assert_eq!(corrupt.summary.generation, None);
        assert!(corrupt.profiles.is_empty());
        assert!(restore_staged_configuration(&staged, &current).is_err());
        assert_eq!(fs::read(generation).unwrap(), corrupted_copy);
    }

    #[test]
    fn sqlite_backup_preserves_corrupt_page_and_sidecar_during_restoration() {
        use std::io::{Seek, SeekFrom};
        let fixture = Fixture::new();
        let legacy = fixture.0.join("state.json");
        let staged = fixture.0.join("service.sqlite");
        fs::write(
            &legacy,
            br#"{"stateRevision":21,"profiles":{"one":{"id":"one","name":"Fixture profile"}}}"#,
        )
        .unwrap();
        let source = MigrationSource::capture(&legacy).unwrap();
        let mut store = RegistrationStore::open(&staged).unwrap();
        store.stage_registrations(&source).unwrap();
        drop(store);
        let mut file = OpenOptions::new().write(true).open(&staged).unwrap();
        // Overwrite the SQLite schema b-tree page header after the file header.
        file.seek(SeekFrom::Start(100)).unwrap();
        file.write_all(b"bad page").unwrap();
        drop(file);
        let damaged = fs::read(&staged).unwrap();
        assert!(RegistrationStore::open(&staged).is_err());
        let journal = fixture.0.join("service.sqlite-journal");
        fs::write(&journal, b"retained journal evidence").unwrap();

        let candidate = restore_staged_configuration(&staged, &source).unwrap();
        let recovered = RegistrationStore::open(&candidate).unwrap();
        assert_eq!(recovered.snapshot().unwrap().profiles.len(), 1);
        assert_eq!(fs::read(staged).unwrap(), damaged);
        assert_eq!(fs::read(journal).unwrap(), b"retained journal evidence");
    }
}
