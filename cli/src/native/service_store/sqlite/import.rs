//! Verified import of the registration and configuration families from legacy Service State.

use super::RegistrationStore;
use crate::native::service_state_migration::discard_confirmed_dead_unreferenced_process_identities;
use crate::native::service_store::{
    acquire_service_state_file_lock_until, parse_service_state_json,
    remote_view_handoff_registry_path, remote_view_presentation_registry_path,
    runtime_lifecycle_registry_path, runtime_owner_registry_path, service_state_transaction_path,
    ServiceState, ServiceStateFileGuard, ServiceStateFileLockMode,
};
use agent_browser_service_model::{
    BrowserBuild, BrowserCapabilityRegistry, ProfilePolicyMigrationReport,
    PROFILE_ACCESS_POLICY_SCHEMA_V1,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::de::{DeserializeOwned, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A parsed source and an exact byte identity spanning the primary document
/// and every legacy Service State publication sidecar.
pub(in crate::native::service_store) struct MigrationSource {
    pub(super) path: PathBuf,
    pub(super) digest: [u8; 32],
    state: ServiceState,
}

impl MigrationSource {
    pub(in crate::native::service_store) fn capture(path: &Path) -> Result<Self, String> {
        let path = path.to_owned();
        let _guard = Self::lock(&path)?;
        let (digest, raw) = read_source(&path)?;
        let raw = String::from_utf8(raw).map_err(|error| error.to_string())?;
        serde_json::from_str::<UniqueJson>(&raw)
            .map_err(|error| format!("sqlite_migration_source_json_invalid:{error}"))?;
        let mut state = parse_service_state_json(raw, &path)?;
        super::handoffs::reconcile_source_handoffs(&path, &mut state)?;
        // Sidecars may still reference a process absent from the primary browser map.
        // Reconcile the parsed copy only, keeping source bytes and digest unchanged.
        discard_confirmed_dead_unreferenced_process_identities(&mut state);
        validate_registration_mappings(&state)?;
        state.mark_persisted_entity_sources();
        Ok(Self {
            path,
            digest,
            state,
        })
    }

    pub(in crate::native::service_store) fn state(&self) -> &ServiceState {
        &self.state
    }

    pub(super) fn lock(path: &Path) -> Result<ServiceStateFileGuard, String> {
        acquire_service_state_file_lock_until(
            path,
            ServiceStateFileLockMode::Shared,
            Instant::now() + Duration::from_millis(500),
            "sqlite_migration_source",
        )
    }

    pub(super) fn verify_current(&self) -> Result<(), String> {
        if read_source(&self.path)?.0 != self.digest {
            return Err("sqlite_migration_source_changed".into());
        }
        Ok(())
    }
}

fn read_source(path: &Path) -> Result<([u8; 32], Vec<u8>), String> {
    match fs::symlink_metadata(service_state_transaction_path(path)) {
        Ok(_) => return Err("sqlite_migration_source_transaction_pending".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let primary = fs::read(path).map_err(|error| error.to_string())?;
    let mut digest = Sha256::new();
    digest.update(b"agent-browser.service-migration-source.v1");
    hash_member(&mut digest, &primary);
    for member in [
        remote_view_handoff_registry_path(path),
        remote_view_presentation_registry_path(path),
        runtime_owner_registry_path(path),
        runtime_lifecycle_registry_path(path),
    ] {
        match fs::read(&member) {
            Ok(bytes) => {
                serde_json::from_slice::<UniqueJson>(&bytes)
                    .map_err(|error| format!("sqlite_migration_sidecar_json_invalid:{error}"))?;
                hash_member(&mut digest, &bytes);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => digest.update([0]),
            Err(error) => return Err(format!("reading {}: {error}", member.display())),
        }
    }
    Ok((digest.finalize().into(), primary))
}

fn hash_member(digest: &mut Sha256, bytes: &[u8]) {
    digest.update([1]);
    digest.update((bytes.len() as u64).to_le_bytes());
    digest.update(bytes);
}

pub(super) fn registration_projection(state: &ServiceState) -> ServiceState {
    let mut projected = ServiceState {
        profiles: state.profiles.clone(),
        site_policies: state.site_policies.clone(),
        providers: state.providers.clone(),
        monitors: state.monitors.clone(),
        ..Default::default()
    };
    RegistrationMetadata::from_source(state).apply(&mut projected);
    projected.mark_persisted_entity_sources();
    projected
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistrationMetadata {
    schema_version: String,
    profile_lease_schema_version: String,
    state_revision: u64,
    profile_policy_migration: Option<ProfilePolicyMigrationReport>,
    browser_capability_registry: BrowserCapabilityRegistry,
    default_browser_build: Option<BrowserBuild>,
    unknown_fields: BTreeMap<String, Value>,
}

impl RegistrationMetadata {
    fn from_source(state: &ServiceState) -> Self {
        Self {
            schema_version: state.schema_version.clone(),
            profile_lease_schema_version: state.profile_lease_schema_version.clone(),
            state_revision: state.state_revision,
            profile_policy_migration: state.profile_policy_migration.clone(),
            browser_capability_registry: state.browser_capability_registry.clone(),
            default_browser_build: state.default_browser_build,
            unknown_fields: state.unknown_fields.clone(),
        }
    }

    fn apply(self, state: &mut ServiceState) {
        state.schema_version = self.schema_version;
        state.profile_lease_schema_version = self.profile_lease_schema_version;
        state.state_revision = self.state_revision;
        state.profile_policy_migration = self.profile_policy_migration;
        state.browser_capability_registry = self.browser_capability_registry;
        state.default_browser_build = self.default_browser_build;
        state.unknown_fields = self.unknown_fields;
    }
}

pub(super) fn initialize(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS registration_configuration(
            family TEXT NOT NULL CHECK(family IN ('site_policy','provider','monitor')),
            id TEXT NOT NULL CHECK(length(id)>0),
            body TEXT NOT NULL CHECK(json_valid(body) AND json_extract(body,'$.id') IS id),
            PRIMARY KEY (family,id)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS registration_import(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            source_digest BLOB NOT NULL CHECK(length(source_digest)=32),
            body TEXT NOT NULL CHECK(json_valid(body))
         );",
    )
}

impl RegistrationStore {
    /// Stage a bound legacy source in a single transaction. A retry verifies
    /// the committed rows and rejects a different source or changed candidate.
    pub(in crate::native::service_store) fn stage_registrations(
        &mut self,
        source: &MigrationSource,
    ) -> Result<(), String> {
        let _guard = MigrationSource::lock(&source.path)?;
        source.verify_current()?;
        let expected = registration_projection(source.state());
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| error.to_string())?;
        if read_import(&tx)?.is_none() {
            write_import(&tx, &source.digest, &expected)?;
        }
        verify_import(&tx, &source.digest, &expected)?;
        source.verify_current()?;
        tx.commit().map_err(|error| error.to_string())?;
        super::backup::create_generation(&self.0, source)
    }

    /// Stage a configuration projection already joined to a surviving active
    /// commit. This candidate retains no Service operation or runtime authority.
    #[cfg(target_os = "linux")]
    pub(super) fn stage_verified_projection(
        &mut self,
        source_digest: &[u8; 32],
        projection: &ServiceState,
    ) -> Result<(), String> {
        validate_registration_mappings(projection)?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| error.to_string())?;
        if read_import(&tx)?.is_none() {
            write_import(&tx, source_digest, projection)?;
        }
        verify_import(&tx, source_digest, projection)?;
        tx.commit().map_err(|error| error.to_string())
    }

    /// Recheck the staged registration slice and legacy byte identity.
    /// The complete migration still needs to verify the remaining families
    /// under the activation fence.
    pub(in crate::native::service_store) fn verify_registrations(
        &self,
        source: &MigrationSource,
    ) -> Result<(), String> {
        let _guard = MigrationSource::lock(&source.path)?;
        source.verify_current()?;
        let tx = self
            .0
            .unchecked_transaction()
            .map_err(|error| error.to_string())?;
        verify_import(
            &tx,
            &source.digest,
            &registration_projection(source.state()),
        )?;
        source.verify_current()?;
        tx.commit().map_err(|error| error.to_string())
    }
}

fn write_import(
    connection: &Connection,
    source_digest: &[u8; 32],
    state: &ServiceState,
) -> Result<(), String> {
    let mut write = connection
        .prepare(
            "INSERT INTO registrations(id,body) VALUES (?1,?2)
             ON CONFLICT(id) DO NOTHING",
        )
        .map_err(|error| error.to_string())?;
    for (id, profile) in &state.profiles {
        let body = serde_json::to_string(profile).map_err(|error| error.to_string())?;
        write
            .execute(params![id, body])
            .map_err(|error| error.to_string())?;
    }

    write_configuration(connection, "site_policy", &state.site_policies)?;
    write_configuration(connection, "provider", &state.providers)?;
    write_configuration(connection, "monitor", &state.monitors)?;
    let metadata = serde_json::to_string(&RegistrationMetadata::from_source(state))
        .map_err(|error| error.to_string())?;
    connection
        .execute(
            "INSERT INTO registration_import(singleton,source_digest,body) VALUES (1,?1,?2)",
            params![source_digest.as_slice(), metadata],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn write_configuration<T: Serialize>(
    connection: &Connection,
    family: &str,
    records: &BTreeMap<String, T>,
) -> Result<(), String> {
    let mut write = connection
        .prepare("INSERT INTO registration_configuration(family,id,body) VALUES (?1,?2,?3)")
        .map_err(|error| error.to_string())?;
    for (id, record) in records {
        let body = serde_json::to_string(record).map_err(|error| error.to_string())?;
        write
            .execute(params![family, id, body])
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn read_import(connection: &Connection) -> Result<Option<(Vec<u8>, RegistrationMetadata)>, String> {
    let record: Option<(Vec<u8>, String)> = connection
        .query_row(
            "SELECT source_digest,body FROM registration_import WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    record
        .map(|(digest, body)| {
            serde_json::from_str(&body)
                .map(|metadata| (digest, metadata))
                .map_err(|error| error.to_string())
        })
        .transpose()
}

pub(super) fn verify_import(
    connection: &Connection,
    digest: &[u8; 32],
    expected: &ServiceState,
) -> Result<(), String> {
    let (stored_digest, metadata) =
        read_import(connection)?.ok_or("sqlite_migration_unstaged_registrations")?;
    if stored_digest != digest.as_slice() {
        return Err("sqlite_migration_staged_source_changed".into());
    }
    let mut actual = RegistrationStore::read_profiles(connection)?;
    load_configuration(connection, metadata, &mut actual)?;
    if actual != *expected {
        return Err("sqlite_migration_registration_roundtrip_mismatch".into());
    }
    Ok(())
}

pub(super) fn read_configuration(
    connection: &Connection,
    state: &mut ServiceState,
) -> Result<(), String> {
    if let Some((_, metadata)) = read_import(connection)? {
        load_configuration(connection, metadata, state)?;
    }
    Ok(())
}

fn load_configuration(
    connection: &Connection,
    metadata: RegistrationMetadata,
    state: &mut ServiceState,
) -> Result<(), String> {
    metadata.apply(state);
    state.site_policies = read_configuration_family(connection, "site_policy")?;
    state.providers = read_configuration_family(connection, "provider")?;
    state.monitors = read_configuration_family(connection, "monitor")?;
    validate_registration_mappings(state)?;
    state.mark_persisted_entity_sources();
    Ok(())
}

fn read_configuration_family<T: DeserializeOwned>(
    connection: &Connection,
    family: &str,
) -> Result<BTreeMap<String, T>, String> {
    let mut statement = connection
        .prepare("SELECT id,body FROM registration_configuration WHERE family=?1")
        .map_err(|error| error.to_string())?;
    let mut rows = statement
        .query([family])
        .map_err(|error| error.to_string())?;
    let mut records = BTreeMap::new();
    while let Some(row) = rows.next().map_err(|error| error.to_string())? {
        let id = row.get(0).map_err(|error| error.to_string())?;
        let body: String = row.get(1).map_err(|error| error.to_string())?;
        let record = serde_json::from_str(&body).map_err(|error| error.to_string())?;
        records.insert(id, record);
    }
    Ok(records)
}

fn validate_registration_mappings(state: &ServiceState) -> Result<(), String> {
    for (key, profile) in &state.profiles {
        validate_id("profile", key, &profile.id)?;
        if let Some(policy) = &profile.access_policy {
            validate_id("policy", key, &policy.profile_id)?;
            if policy.schema_version != PROFILE_ACCESS_POLICY_SCHEMA_V1 {
                return Err(format!("sqlite_migration_unsupported_profile_policy:{key}"));
            }
        }
    }
    for (key, policy) in &state.site_policies {
        validate_id("site_policy", key, &policy.id)?;
    }
    for (key, provider) in &state.providers {
        validate_id("provider", key, &provider.id)?;
    }
    for (key, monitor) in &state.monitors {
        validate_id("monitor", key, &monitor.id)?;
    }
    Ok(())
}

fn validate_id(family: &str, key: &str, id: &str) -> Result<(), String> {
    if key.trim().is_empty() || key != id {
        return Err(format!("sqlite_migration_ambiguous_mapping:{family}:{key}"));
    }
    Ok(())
}

// The legacy reader passes through a JSON Value, where repeated keys silently
// overwrite earlier entries. Check uniqueness before accepting that projection.
struct UniqueJson;

impl<'de> Deserialize<'de> for UniqueJson {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        decoder.deserialize_any(Self)
    }
}

impl<'de> Visitor<'de> for UniqueJson {
    type Value = Self;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("JSON with unique object keys")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self, M::Error> {
        let mut keys = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                return Err(serde::de::Error::custom("duplicate JSON key"));
            }
            map.next_value::<Self>()?;
        }
        Ok(self)
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Self, S::Error> {
        while seq.next_element::<Self>()?.is_some() {}
        Ok(self)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_unit<E>(self) -> Result<Self, E> {
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::service_access::{
        service_access_plan_for_state_with_principal, ServiceAccessPlanRequest,
    };
    use crate::native::service_principal::{
        AuthenticatedServicePrincipal, ServicePrincipalProvenance,
    };
    use serde_json::json;

    struct Fixture {
        dir: PathBuf,
        source: PathBuf,
        staged: PathBuf,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("sqlite-import-{label}-{}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            Self {
                source: dir.join("state.json"),
                staged: dir.join("service.sqlite"),
                dir,
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.dir).unwrap();
        }
    }

    fn source_json() -> serde_json::Value {
        json!({
            "stateRevision": 21,
            "profiles": {
                "one": {
                    "id": "one",
                    "name": "Work account",
                    "userDataDir": "/disposable/profile",
                    "targetServiceIds": ["example"],
                    "accountIds": ["work"],
                    "sharedServiceIds": ["ExampleConsumer"],
                    "sitePolicyIds": ["example"],
                    "credentialProviderIds": ["manual"],
                    "persistent": true,
                    "registration": {
                        "serviceName": "ExampleConsumer",
                        "accountIds": ["work"]
                    },
                    "accessPolicy": {
                        "schemaVersion": "agent-browser.profile-access-policy.v1",
                        "profileId": "one",
                        "revision": 6,
                        "mode": "restricted",
                        "defaultPermissions": [],
                        "grants": [{
                            "subjectId": "client:allowed",
                            "minimumAssurance": "authenticated-ingress",
                            "permissions": ["profile_use", "tab_create"]
                        }]
                    }
                },
                "legacy": {"id": "legacy", "name": "Legacy registration"}
            },
            "sitePolicies": {"example": {"id": "example", "name": "Example"}},
            "providers": {"manual": {"id": "manual", "displayName": "Manual"}},
            "monitors": {"example": {"id": "example", "name": "Example monitor"}},
            "defaultBrowserBuild": "stock_chrome",
            "browserCapabilityRegistry": {"browserHosts": [{"id": "local-host"}]},
            "retainedExtension": {"opaque": ["future", 19]}
        })
    }

    #[test]
    fn sqlite_import_preserves_discovery_associations_and_access_after_reopen() {
        let fixture = Fixture::new("parity");
        let bytes = serde_json::to_vec_pretty(&source_json()).unwrap();
        fs::write(&fixture.source, &bytes).unwrap();
        let source = MigrationSource::capture(&fixture.source).unwrap();
        let mut store = RegistrationStore::open(&fixture.staged).unwrap();
        store.stage_registrations(&source).unwrap();
        drop(store);

        let mut store = RegistrationStore::open(&fixture.staged).unwrap();
        store.stage_registrations(&source).unwrap();
        store.verify_registrations(&source).unwrap();
        let staged = store.snapshot().unwrap();
        assert_eq!(staged, registration_projection(source.state()));
        assert_eq!(staged.profiles.len(), 2);
        assert_eq!(
            staged.profiles["one"].user_data_dir.as_deref(),
            Some("/disposable/profile")
        );
        assert_eq!(
            staged.unknown_fields["retainedExtension"],
            json!({"opaque": ["future", 19]})
        );
        let discover = |state: &ServiceState| {
            crate::native::stream::service_profile_lookup_response_for_state(
                Some("service-name=ExampleConsumer&target-service-id=example&account-id=work"),
                state,
            )
            .unwrap()["rankedProfiles"][0]["profileId"]
                .clone()
        };
        assert_eq!(discover(source.state()), "one");
        assert_eq!(discover(&staged), "one");
        let decide = |state: &ServiceState, subject: &str, authenticated: bool| {
            let principal = AuthenticatedServicePrincipal {
                principal_id: subject.to_owned(),
                profile_id: "one".into(),
                capability_id: "profile-capability-v1:one".into(),
                capability_revision: 1,
                provenance: ServicePrincipalProvenance::RegisteredCapability,
            };
            let plan = service_access_plan_for_state_with_principal(
                state,
                ServiceAccessPlanRequest {
                    service_name: Some("ExampleConsumer".into()),
                    runtime_profile: Some("one".into()),
                    target_service_ids: vec!["example".into()],
                    account_ids: vec!["work".into()],
                    client_subject_id: Some(subject.to_owned()),
                    identity_assurance: Some("registered-capability".into()),
                    ..Default::default()
                },
                authenticated.then_some(&principal),
            );
            plan["decision"]["profileAccess"]["decision"].clone()
        };
        for (subject, authenticated, allowed) in [
            ("client:allowed", true, true),
            ("client:allowed", false, false),
            ("client:foreign", true, false),
        ] {
            let original = decide(source.state(), subject, authenticated);
            assert_eq!(original["allowed"], allowed, "{original}");
            assert_eq!(decide(&staged, subject, authenticated), original);
        }
        assert_eq!(fs::read(&fixture.source).unwrap(), bytes);
    }
    #[test]
    fn sqlite_import_recovers_from_interrupted_commit_without_changing_legacy() {
        let fixture = Fixture::new("rollback");
        let bytes = serde_json::to_vec(&source_json()).unwrap();
        fs::write(&fixture.source, &bytes).unwrap();
        let source = MigrationSource::capture(&fixture.source).unwrap();
        let mut store = RegistrationStore::open(&fixture.staged).unwrap();
        store
            .0
            .execute_batch(
                "CREATE TRIGGER interrupt_import BEFORE INSERT ON registration_import
             BEGIN SELECT RAISE(ABORT,'interrupted import'); END;",
            )
            .unwrap();
        assert!(store
            .stage_registrations(&source)
            .unwrap_err()
            .contains("interrupted import"));
        drop(store);

        let mut store = RegistrationStore::open(&fixture.staged).unwrap();
        assert_eq!(store.snapshot().unwrap(), ServiceState::default());
        assert_eq!(
            store.verify_registrations(&source).unwrap_err(),
            "sqlite_migration_unstaged_registrations"
        );
        store
            .0
            .execute_batch("DROP TRIGGER interrupt_import")
            .unwrap();
        store.stage_registrations(&source).unwrap();
        store.stage_registrations(&source).unwrap();
        assert_eq!(
            store.snapshot().unwrap(),
            registration_projection(source.state())
        );
        assert_eq!(fs::read(&fixture.source).unwrap(), bytes);
    }

    #[test]
    fn sqlite_import_rejects_changed_source_members_and_pending_journal() {
        let fixture = Fixture::new("source");
        let bytes = serde_json::to_vec(&source_json()).unwrap();
        fs::write(&fixture.source, &bytes).unwrap();
        let source = MigrationSource::capture(&fixture.source).unwrap();
        let mut store = RegistrationStore::open(&fixture.staged).unwrap();

        let journal = service_state_transaction_path(&fixture.source);
        fs::write(&journal, b"pending journal fixture").unwrap();
        assert_eq!(
            store.stage_registrations(&source).unwrap_err(),
            "sqlite_migration_source_transaction_pending"
        );
        assert_eq!(fs::read(&journal).unwrap(), b"pending journal fixture");
        fs::remove_file(&journal).unwrap();

        store.stage_registrations(&source).unwrap();
        let sidecar = remote_view_handoff_registry_path(&fixture.source);
        fs::write(&sidecar, br#"{"handoffs":{}}"#).unwrap();
        assert_eq!(
            store.verify_registrations(&source).unwrap_err(),
            "sqlite_migration_source_changed"
        );
        let recaptured = MigrationSource::capture(&fixture.source).unwrap();
        assert_eq!(
            store.stage_registrations(&recaptured).unwrap_err(),
            "sqlite_migration_staged_source_changed"
        );
        fs::write(&sidecar, br#"{"handoffs":{},"handoffs":{}}"#).unwrap();
        assert!(matches!(MigrationSource::capture(&fixture.source),
            Err(error) if error.starts_with("sqlite_migration_sidecar_json_invalid:")));
        fs::remove_file(&sidecar).unwrap();

        let mut changed = bytes;
        changed.push(b'\n');
        fs::write(&fixture.source, &changed).unwrap();
        assert_eq!(
            store.stage_registrations(&source).unwrap_err(),
            "sqlite_migration_source_changed"
        );
        assert_eq!(fs::read(&fixture.source).unwrap(), changed);
        assert_eq!(
            store.snapshot().unwrap(),
            registration_projection(source.state())
        );
    }

    #[test]
    fn sqlite_import_rejects_ambiguous_registration_and_policy_keys() {
        let fixture = Fixture::new("ambiguous");
        for (raw, expected) in [
            (
                r#"{"profiles":{"one":{"id":"one"},"one":{"id":"one","accountIds":["other"]}}}"#,
                "duplicate JSON key",
            ),
            (
                r#"{"profiles":{"one":{"id":"other"}}}"#,
                "sqlite_migration_ambiguous_mapping:profile:one",
            ),
            (
                r#"{"profiles":{"one":{"id":"one","accessPolicy":{"profileId":"other"}}}}"#,
                "sqlite_migration_ambiguous_mapping:policy:one",
            ),
        ] {
            fs::write(&fixture.source, raw).unwrap();
            let error = MigrationSource::capture(&fixture.source).err().unwrap();
            assert!(error.contains(expected), "{error}");
            assert_eq!(fs::read_to_string(&fixture.source).unwrap(), raw);
        }
        assert!(!fixture.staged.exists());
    }

    #[test]
    fn sqlite_import_rejects_conflicting_staged_registration() {
        let fixture = Fixture::new("conflict");
        fs::write(&fixture.source, serde_json::to_vec(&source_json()).unwrap()).unwrap();
        let source = MigrationSource::capture(&fixture.source).unwrap();
        let mut store = RegistrationStore::open(&fixture.staged).unwrap();
        let mut profile = source.state().profiles["one"].clone();
        profile.account_ids = vec!["other".to_string()];
        store.put(&[profile.clone()]).unwrap();

        assert_eq!(
            store.stage_registrations(&source).unwrap_err(),
            "sqlite_migration_registration_roundtrip_mismatch"
        );
        let persisted = RegistrationStore::open(&fixture.staged)
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(
            persisted.profiles,
            BTreeMap::from([(profile.id.clone(), profile)])
        );
        assert!(persisted.site_policies.is_empty());
    }
}
