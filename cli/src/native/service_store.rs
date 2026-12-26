//! Persistent service-state storage.
//!
//! Linux installations select transactional records through the legacy cutover.
//! The explicit JSON store remains available for migration and compatibility fixtures.
#[cfg_attr(not(test), allow(dead_code))]
mod sqlite;

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use agent_browser_service_model::{
    RuntimeOwnerPersistenceParts, RuntimeOwnerPersistenceRestore, RuntimeOwnerPersistenceSnapshot,
};

use crate::process_identity::{observe_process, ProcessObservation};
use crate::runtime_owner_transfer::RuntimeLifecycleRecord;
#[cfg(test)]
use crate::runtime_owner_transfer::RuntimeOwnerRegistry;

use super::service_model::{RemoteViewHandoff, ServiceState};

const SERVICE_DIR: &str = "service";
const SERVICE_STATE_FILENAME: &str = "state.json";
const REMOTE_VIEW_HANDOFFS_FILENAME: &str = "remote-view-handoffs.json";
const REMOTE_VIEW_HANDOFFS_SCHEMA_VERSION: &str = "agent-browser.remote-view-handoffs.v1";
const REMOTE_VIEW_PRESENTATIONS_FILENAME: &str = "remote-view-presentations.json";
const REMOTE_VIEW_PRESENTATIONS_SCHEMA_VERSION: &str = "agent-browser.remote-view-presentations.v1";
const RUNTIME_OWNER_REGISTRY_FILENAME: &str = "runtime-owner-registry.json";
const RUNTIME_OWNER_REGISTRY_SCHEMA_VERSION: &str = "agent-browser.runtime-owner-registry.v1";
const RUNTIME_LIFECYCLE_REGISTRY_FILENAME: &str = "runtime-lifecycle-registry.json";
const RUNTIME_LIFECYCLE_REGISTRY_SCHEMA_VERSION: &str =
    "agent-browser.runtime-lifecycle-registry.v1";
static SERVICE_STATE_MUTATION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static SERVICE_STATE_ACTIVE_MUTATION: OnceLock<Mutex<Option<&'static str>>> = OnceLock::new();
static SERVICE_STATE_LOCK_TELEMETRY: OnceLock<Mutex<ServiceStateLockTelemetryState>> =
    OnceLock::new();
static SERVICE_STATE_LOCK_TOKEN: AtomicU64 = AtomicU64::new(1);
static SERVICE_STATE_COMMAND_LOCK_TIMEOUT_OVERRIDES: OnceLock<Mutex<BTreeMap<u64, u64>>> =
    OnceLock::new();
static SERVICE_STATE_COMMAND_LOCK_TIMEOUT_TOKEN: AtomicU64 = AtomicU64::new(1);
const DEFAULT_SERVICE_STATE_LOCK_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_SERVICE_STATE_COMMAND_LOCK_TIMEOUT_MS: u64 = 300_000;
const SERVICE_STATE_LOCK_RECENT_CAPACITY: usize = 32;
const SERVICE_STATE_LOCK_HOLDER_SCHEMA_VERSION: &str = "agent-browser.service-state-lock-holder.v1";
pub(crate) const SERVICE_STATE_JSON_STACK_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServiceStateLockActivity {
    pub(crate) lock_kind: &'static str,
    pub(crate) operation: &'static str,
    pub(crate) mode: &'static str,
    pub(crate) phase: &'static str,
    pub(crate) wait_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) hold_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServiceStateLockCounters {
    pub(crate) process_acquisitions: u64,
    pub(crate) file_acquisitions: u64,
    pub(crate) process_timeouts: u64,
    pub(crate) file_timeouts: u64,
    pub(crate) process_poison_recoveries: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServiceStateLockDiagnostics {
    pub(crate) schema_version: &'static str,
    pub(crate) recent_capacity: usize,
    pub(crate) active: Vec<ServiceStateLockActivity>,
    pub(crate) recent: Vec<ServiceStateLockActivity>,
    pub(crate) counters: ServiceStateLockCounters,
}

#[derive(Debug)]
struct ActiveServiceStateLock {
    token: u64,
    lock_kind: &'static str,
    operation: &'static str,
    mode: &'static str,
    acquired_at: Instant,
    wait_ms: u64,
}

#[derive(Debug, Default)]
struct ServiceStateLockTelemetryState {
    active: Vec<ActiveServiceStateLock>,
    recent: VecDeque<ServiceStateLockActivity>,
    counters: ServiceStateLockCounters,
}

/// Privacy-bounded cross-process evidence for the current exclusive file-lock
/// holder. This sidecar is intentionally independent from Service State so a
/// blocked contender can read it without acquiring the contested lock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DurableServiceStateLockHolder {
    schema_version: String,
    holder_token: String,
    pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start_token: Option<String>,
    executable_generation: String,
    operation: String,
    mode: String,
    phase: String,
    acquired_at_unix_ms: u128,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    acquired_at_monotonic_ms: Option<u64>,
    wait_ms: u64,
    hold_elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    state_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    state_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    job_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile_count: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RemoteViewHandoffRegistry {
    schema_version: String,
    handoffs: BTreeMap<String, RemoteViewHandoff>,
}

/// Upgrade-safe authority state stored outside the legacy-compatible primary
/// service snapshot. Older binaries can rewrite `state.json`, but they cannot
/// erase the current effect-capable owner generation from this sidecar.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct DurableRuntimeOwnerRegistry {
    schema_version: String,
    registry: RuntimeOwnerPersistenceSnapshot,
}

impl Default for DurableRuntimeOwnerRegistry {
    fn default() -> Self {
        Self {
            schema_version: String::new(),
            registry: ServiceState::default()
                .runtime_owner_persistence_parts()
                .owner_registry,
        }
    }
}

/// New lifecycle evidence is isolated from the legacy owner-registry shape so
/// an older runtime can keep serving during a hot upgrade. New readers merge
/// this sidecar under the same repository lock.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct DurableRuntimeLifecycleRegistry {
    schema_version: String,
    registry_revision: u64,
    records: BTreeMap<String, RuntimeLifecycleRecord>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PersistedServiceStateRevision {
    state_revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStateTransaction {
    // Avoid escaping the entire state a second time under the exclusive lock.
    #[serde(skip)]
    prepared_journal: Option<Arc<String>>,
    #[cfg(target_os = "linux")]
    #[serde(skip)]
    sqlite: Option<Arc<sqlite::cutover::PreparedSqliteSave>>,
    state_payload: String,
    handoff_payload: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner_registry_payload: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lifecycle_registry_payload: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServiceStateSaveBoundary {
    HandoffWrite,
    OwnerRegistryWrite,
    LifecycleRegistryWrite,
    StateWrite,
    HandoffRename,
    OwnerRegistryRename,
    LifecycleRegistryRename,
    StateRename,
}

pub trait ServiceStateStore {
    fn load(&self) -> Result<ServiceState, String>;
    fn save(&self, state: &ServiceState) -> Result<(), String>;

    /// Load while the repository already holds a lock that guarantees no
    /// transaction is in progress. Stores without transactional recovery may
    /// use their normal load implementation.
    fn load_without_recovery(&self) -> Result<ServiceState, String> {
        self.load()
    }

    /// Read only the persisted freshness fence while transaction recovery is
    /// known to be unnecessary. The default preserves compatibility for stores
    /// without a cheaper durable revision projection.
    fn load_revision_without_recovery(&self) -> Result<u64, String> {
        self.load_without_recovery()
            .map(|state| state.state_revision())
    }

    fn recovery_required(&self) -> bool {
        false
    }

    fn state_path(&self) -> Option<&Path> {
        None
    }

    /// Prepare a pure durable transaction without acquiring mutation
    /// authority. Stores that return `Some` must commit the exact payload in
    /// `save_prepared` without re-running serialization or derivation.
    fn prepare_save(
        &self,
        _state: &ServiceState,
    ) -> Result<Option<ServiceStateTransaction>, String> {
        Ok(None)
    }

    fn supports_prepared_save(&self) -> bool {
        false
    }

    fn save_prepared(&self, _transaction: &ServiceStateTransaction) -> Result<(), String> {
        Err("service_state_prepared_save_unsupported".to_string())
    }
}

pub trait ServiceStateRepository {
    fn load_snapshot(&self) -> Result<ServiceState, String>;

    /// Apply a pure in-memory state transformation. Durable repositories may
    /// replay the closure once against a newer revision while holding exclusive
    /// persistence authority when a concurrent writer commits during initial
    /// preparation. Callers must do external I/O before or after this closure,
    /// never inside it.
    fn mutate<R>(
        &self,
        mutator: impl FnMut(&mut ServiceState) -> Result<R, String>,
    ) -> Result<R, String>;
}

#[derive(Debug, Clone)]
pub struct JsonServiceStateStore {
    path: PathBuf,
    save_fault: Option<Arc<Mutex<Option<ServiceStateSaveBoundary>>>>,
    sqlite: Option<sqlite::cutover::SqliteServiceStateStore>,
}

#[derive(Debug, Clone)]
pub struct LockedServiceStateRepository<S> {
    store: S,
    lock_timeout: Duration,
}

impl JsonServiceStateStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            save_fault: None,
            sqlite: None,
        }
    }

    pub fn default_path() -> Result<PathBuf, String> {
        default_service_state_path()
    }

    #[cfg(test)]
    fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(test)]
    fn with_save_fault(path: impl Into<PathBuf>, boundary: ServiceStateSaveBoundary) -> Self {
        Self {
            path: path.into(),
            save_fault: Some(Arc::new(Mutex::new(Some(boundary)))),
            sqlite: None,
        }
    }

    fn fail_at(&self, boundary: ServiceStateSaveBoundary) -> Result<(), String> {
        let Some(fault) = self.save_fault.as_ref() else {
            return Ok(());
        };
        let mut fault = fault
            .lock()
            .map_err(|_| "Service state save fault lock was poisoned".to_string())?;
        if fault.as_ref() == Some(&boundary) {
            *fault = None;
            return Err(format!("injected_service_state_save_failure:{boundary:?}"));
        }
        Ok(())
    }
}

impl<S> LockedServiceStateRepository<S> {
    pub fn new(store: S) -> Self {
        Self {
            store,
            lock_timeout: DEFAULT_SERVICE_STATE_LOCK_TIMEOUT,
        }
    }
}

impl<S> LockedServiceStateRepository<S>
where
    S: Clone,
{
    pub(crate) fn with_lock_timeout(&self, lock_timeout: Duration) -> Self {
        Self {
            store: self.store.clone(),
            lock_timeout,
        }
    }
}

impl LockedServiceStateRepository<JsonServiceStateStore> {
    /// Managed native focus gets browser and tab identity from the session
    /// owner. Its only Service State dependency is current profile policy.
    /// Full reads handle legacy policy migration, pending transaction recovery,
    /// and controller routes whose authority also depends on viewer leases.
    pub(crate) fn load_operator_focus_context(
        &self,
        command: &serde_json::Value,
    ) -> Result<ServiceState, String> {
        if self.store.sqlite.is_some()
            || command["operatorFocus"] != true
            || !command["browserId"]
                .as_str()
                .is_some_and(|id| id.starts_with("browser:"))
            || command.get("routeId").is_some()
        {
            return self.load_snapshot();
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct ProfileContext {
            #[serde(default)]
            schema_version: String,
            #[serde(default)]
            profile_lease_schema_version: String,
            #[serde(default)]
            profiles: BTreeMap<String, super::service_model::BrowserProfile>,
        }
        let path = &self.store.path;
        let guard = acquire_service_state_file_lock_until(
            path,
            ServiceStateFileLockMode::Shared,
            Instant::now() + self.lock_timeout,
            "operator_focus",
        )?;
        if self.store.recovery_required() {
            drop(guard);
            return self.load_snapshot();
        }
        let context = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<ProfileContext>(&bytes).ok())
            .filter(|context| {
                context.schema_version == agent_browser_service_model::SERVICE_STATE_SCHEMA_VERSION
                    && context.profile_lease_schema_version
                        == agent_browser_service_model::PROFILE_LEASE_SCHEMA_VERSION
                    && context
                        .profiles
                        .values()
                        .all(|profile| profile.access_policy.is_some())
            });
        drop(guard);
        if let Some(context) = context {
            return Ok(ServiceState {
                profiles: context.profiles,
                ..Default::default()
            });
        }
        self.load_snapshot()
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn for_installation(path: PathBuf) -> Result<Self, String> {
        let sqlite = sqlite::cutover::open_installation(&path)?;
        let mut store = JsonServiceStateStore::new(path);
        store.sqlite = Some(sqlite);
        Ok(Self::new(store))
    }

    pub fn default_json() -> Result<Self, String> {
        let path = default_service_state_path()?;
        #[cfg(target_os = "linux")]
        let mut repository =
            if !cfg!(test) || path.is_dir() || service_state_transaction_path(&path).is_dir() {
                Self::for_installation(path)?
            } else {
                Self::new(JsonServiceStateStore::new(path))
            };
        #[cfg(not(target_os = "linux"))]
        let mut repository = Self::new(JsonServiceStateStore::new(path));
        let override_ms = SERVICE_STATE_COMMAND_LOCK_TIMEOUT_OVERRIDES
            .get_or_init(|| Mutex::new(BTreeMap::new()))
            .lock()
            .map_err(|_| "Service State lock-timeout override registry was poisoned".to_string())?
            .values()
            .copied()
            .max();
        if let Some(override_ms) = override_ms {
            repository.lock_timeout = Duration::from_millis(override_ms);
        }
        Ok(repository)
    }
}

/// Scope an operator-selected Service State contention budget to one daemon
/// command. The override changes only how long the command waits for the
/// serialized mutation lane. It never overwrites a stale snapshot or weakens
/// lifecycle, profile, route, or effect authority.
pub(crate) fn service_state_lock_timeout_override(
    timeout_ms: Option<u64>,
) -> Option<ServiceStateLockTimeoutOverride> {
    let timeout_ms = timeout_ms?.clamp(1, MAX_SERVICE_STATE_COMMAND_LOCK_TIMEOUT_MS);
    let token = SERVICE_STATE_COMMAND_LOCK_TIMEOUT_TOKEN.fetch_add(1, Ordering::SeqCst);
    SERVICE_STATE_COMMAND_LOCK_TIMEOUT_OVERRIDES
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .expect("Service State lock-timeout override registry should not be poisoned")
        .insert(token, timeout_ms);
    Some(ServiceStateLockTimeoutOverride { token })
}

pub(crate) struct ServiceStateLockTimeoutOverride {
    token: u64,
}

impl Drop for ServiceStateLockTimeoutOverride {
    fn drop(&mut self) {
        if let Ok(mut overrides) = SERVICE_STATE_COMMAND_LOCK_TIMEOUT_OVERRIDES
            .get_or_init(|| Mutex::new(BTreeMap::new()))
            .lock()
        {
            overrides.remove(&self.token);
        }
    }
}

// Both legacy load and staged import must use the model's same owner precedence.
fn restore_owner_evidence(
    state: &mut ServiceState,
    owners: DurableRuntimeOwnerRegistry,
    lifecycle: DurableRuntimeLifecycleRegistry,
) {
    state.restore_runtime_owner_persistence(RuntimeOwnerPersistenceRestore {
        owner_registry: (!owners.schema_version.is_empty()).then_some(owners.registry),
        lifecycle_records: (!lifecycle.schema_version.is_empty()).then_some(lifecycle.records),
    });
}

fn strip_owner_lifecycle(state: &mut ServiceState) {
    state.strip_runtime_lifecycle_for_persistence();
}

fn owner_evidence(state: &ServiceState) -> RuntimeOwnerPersistenceParts {
    state.runtime_owner_persistence_parts()
}

impl ServiceStateStore for JsonServiceStateStore {
    fn load(&self) -> Result<ServiceState, String> {
        if let Some(store) = &self.sqlite {
            return store.load();
        }
        recover_service_state_transaction(&self.path)
            .map_err(|error| format!("recovering prior transaction: {error}"))?;
        self.load_without_recovery()
    }

    fn load_without_recovery(&self) -> Result<ServiceState, String> {
        if let Some(store) = &self.sqlite {
            return store.load_without_recovery();
        }
        #[cfg(test)]
        wait_for_production_scale_full_load_delay()?;
        let mut state_file_missing = false;
        let mut state = match fs::read_to_string(&self.path) {
            Ok(raw) => parse_service_state_json(raw, &self.path)?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                state_file_missing = true;
                ServiceState::default()
            }
            Err(err) => {
                return Err(format!(
                    "Failed to read service state {}: {}",
                    self.path.display(),
                    err
                ))
            }
        };

        let handoff_registry = load_remote_view_handoff_registry(&self.path)?;
        let presentation_registry = load_remote_view_presentation_registry(&self.path)?;
        let owner_registry = load_runtime_owner_registry(&self.path)?;
        let lifecycle_registry = load_runtime_lifecycle_registry(&self.path)?;
        if state_file_missing
            && handoff_registry.handoffs.is_empty()
            && presentation_registry.handoffs.is_empty()
            && owner_registry.schema_version.is_empty()
            && lifecycle_registry.schema_version.is_empty()
        {
            return Ok(ServiceState::default());
        }
        state.remote_view_handoffs.extend(handoff_registry.handoffs);
        state.remote_view_handoffs = merge_remote_view_handoff_registries(
            presentation_registry,
            RemoteViewHandoffRegistry {
                schema_version: REMOTE_VIEW_HANDOFFS_SCHEMA_VERSION.to_string(),
                handoffs: state.remote_view_handoffs,
            },
        )
        .handoffs;
        restore_owner_evidence(&mut state, owner_registry, lifecycle_registry);
        state.mark_persisted_entity_sources();
        if let Err(error) =
            super::presentation_inventory::overlay_provider_inventory_from_environment(&mut state)
        {
            if std::env::var_os("AGENT_BROWSER_PRODUCTION_PRESENTATION_INVENTORY_PATH").is_none() {
                return Err(error);
            }
            // Provider outages must remain diagnosable through Service State.
            // Retain custody, but fence presentation admission until revalidation.
            state
                .presentation_capacity
                .get_or_insert_with(Default::default)
                .record_inventory_failure(error);
        }
        state.refresh_derived_views();
        Ok(state)
    }

    fn load_revision_without_recovery(&self) -> Result<u64, String> {
        if let Some(store) = &self.sqlite {
            return store.load_revision_without_recovery();
        }
        let raw = match fs::read(&self.path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => {
                return Err(format!(
                    "Failed to read service state {}: {}",
                    self.path.display(),
                    error
                ))
            }
        };
        let display_path = self.path.display().to_string();
        std::thread::Builder::new()
            .name("service-state-revision-json".to_string())
            .stack_size(SERVICE_STATE_JSON_STACK_BYTES)
            .spawn(move || {
                serde_json::from_slice::<PersistedServiceStateRevision>(&raw)
                    .map(|state| state.state_revision)
            })
            .map_err(|error| {
                format!(
                    "Failed to start service state revision JSON parser for {}: {}",
                    display_path, error
                )
            })?
            .join()
            .map_err(|_| format!("Service state revision JSON parser panicked for {display_path}"))?
            .map_err(|error| format!("Invalid service state JSON {display_path}: {error}"))
    }

    fn recovery_required(&self) -> bool {
        if let Some(store) = &self.sqlite {
            return store.recovery_required();
        }
        service_state_transaction_path(&self.path).exists()
    }

    fn save(&self, state: &ServiceState) -> Result<(), String> {
        if let Some(store) = &self.sqlite {
            return store.save(state);
        }
        let transaction = prepare_service_state_transaction(state)?;
        commit_service_state_transaction(self, &transaction)
    }

    fn state_path(&self) -> Option<&Path> {
        Some(&self.path)
    }

    fn prepare_save(
        &self,
        state: &ServiceState,
    ) -> Result<Option<ServiceStateTransaction>, String> {
        #[cfg(test)]
        wait_for_production_scale_prepare_barrier()?;
        if let Some(store) = &self.sqlite {
            return store.prepare_save(state);
        }
        let mut transaction = prepare_service_state_transaction(state)?;
        transaction.prepared_journal = Some(serialize_journal(&transaction)?);
        Ok(Some(transaction))
    }

    fn supports_prepared_save(&self) -> bool {
        true
    }

    fn save_prepared(&self, transaction: &ServiceStateTransaction) -> Result<(), String> {
        if let Some(store) = &self.sqlite {
            return store.save_prepared(transaction);
        }
        commit_service_state_transaction(self, transaction)
    }
}

#[cfg(test)]
fn wait_for_production_scale_prepare_barrier() -> Result<(), String> {
    let Some(ready_path) = std::env::var_os("AGENT_BROWSER_TEST_PRODUCTION_SCALE_READY_PATH")
    else {
        return Ok(());
    };
    let release_path = PathBuf::from(
        std::env::var_os("AGENT_BROWSER_TEST_PRODUCTION_SCALE_RELEASE_PATH")
            .ok_or_else(|| "production_scale_prepare_release_path_missing".to_string())?,
    );
    fs::write(PathBuf::from(ready_path), b"ready")
        .map_err(|error| format!("production_scale_prepare_ready_write_failed:{error}"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !release_path.exists() {
        if Instant::now() >= deadline {
            return Err("production_scale_helper_release_timeout".to_string());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

#[cfg(test)]
fn wait_for_foreground_precommit_barrier(attempt: usize) -> Result<(), String> {
    let Some(root) = std::env::var_os("AGENT_BROWSER_TEST_FOREGROUND_PRECOMMIT_BARRIER_ROOT")
    else {
        return Ok(());
    };
    let root = PathBuf::from(root);
    let ready_path = root.with_extension(format!("attempt-{attempt}-ready"));
    let release_path = root.with_extension(format!("attempt-{attempt}-release"));
    fs::write(&ready_path, b"ready")
        .map_err(|error| format!("foreground_precommit_ready_write_failed:{error}"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !release_path.exists() {
        if Instant::now() >= deadline {
            return Err(format!(
                "foreground_precommit_release_timeout:attempt={attempt}"
            ));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

#[cfg(test)]
fn foreground_legacy_optimistic_retry_enabled() -> bool {
    std::env::var("AGENT_BROWSER_TEST_FOREGROUND_LEGACY_OPTIMISTIC_RETRY")
        .is_ok_and(|value| value == "1")
}

#[cfg(test)]
fn wait_for_production_scale_load_current_barrier() -> Result<(), String> {
    let Some(ready_path) =
        std::env::var_os("AGENT_BROWSER_TEST_PRODUCTION_SCALE_LOAD_CURRENT_READY_PATH")
    else {
        return Ok(());
    };
    let release_path = PathBuf::from(
        std::env::var_os("AGENT_BROWSER_TEST_PRODUCTION_SCALE_LOAD_CURRENT_RELEASE_PATH")
            .ok_or_else(|| "production_scale_load_current_release_path_missing".to_string())?,
    );
    fs::write(PathBuf::from(ready_path), b"ready")
        .map_err(|error| format!("production_scale_load_current_ready_write_failed:{error}"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !release_path.exists() {
        if Instant::now() >= deadline {
            return Err("production_scale_load_current_release_timeout".to_string());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

#[cfg(test)]
fn wait_for_production_scale_full_load_delay() -> Result<(), String> {
    let Some(delay_ms) = std::env::var_os("AGENT_BROWSER_TEST_PRODUCTION_SCALE_FULL_LOAD_DELAY_MS")
    else {
        return Ok(());
    };
    let ready_path = PathBuf::from(
        std::env::var_os("AGENT_BROWSER_TEST_PRODUCTION_SCALE_LOAD_CURRENT_READY_PATH")
            .ok_or_else(|| "production_scale_load_current_ready_path_missing".to_string())?,
    );
    if !ready_path.exists() {
        return Ok(());
    }
    let delay_ms = delay_ms
        .to_string_lossy()
        .parse::<u64>()
        .map_err(|error| format!("production_scale_full_load_delay_invalid:{error}"))?;
    std::thread::sleep(Duration::from_millis(delay_ms));
    Ok(())
}

/// Parse one Service State document with the same bounded-stack reader used by
/// the durable store. This function performs no recovery or persistence.
pub(crate) fn parse_service_state_json(raw: String, path: &Path) -> Result<ServiceState, String> {
    let display_path = path.display().to_string();
    // Large service histories can exhaust a Tokio worker's comparatively small stack
    // inside serde_json. Keep that recursive work on an explicitly bounded stack.
    std::thread::Builder::new()
        .name("service-state-json".to_string())
        .stack_size(SERVICE_STATE_JSON_STACK_BYTES)
        .spawn(move || super::service_state_migration::read_service_state(&raw))
        .map_err(|err| {
            format!(
                "Failed to start service state JSON parser for {}: {}",
                display_path, err
            )
        })?
        .join()
        .map_err(|_| format!("Service state JSON parser panicked for {display_path}"))?
        .map_err(|err| format!("Invalid service state JSON {display_path}: {err}"))
}

fn prepare_service_state_transaction(
    state: &ServiceState,
) -> Result<ServiceStateTransaction, String> {
    // Clone, derived-view refresh, and serialization can recurse through the same
    // large state tree, so the complete preparation boundary uses the JSON stack.
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("service-state-json".to_string())
            .stack_size(SERVICE_STATE_JSON_STACK_BYTES)
            .spawn_scoped(scope, move || {
                let mut state = state.clone();
                super::service_state_migration::prepare_service_state_for_persistence(&mut state)?;
                state.refresh_derived_views();
                state.remove_builtin_entity_defaults_for_persistence();
                let runtime_owner_persistence = owner_evidence(&state);
                let lifecycle_registry_payload =
                    runtime_lifecycle_registry_payload(&runtime_owner_persistence)?;
                strip_owner_lifecycle(&mut state);
                let state_payload = String::from_utf8(
                    agent_browser_service_model::encode_prepared_service_state_pretty(&state)
                        .map_err(|err| format!("Failed to serialize service state: {err}"))?,
                )
                .map_err(|err| format!("Failed to encode service state as UTF-8: {err}"))?;
                Ok(ServiceStateTransaction {
                    prepared_journal: None,
                    #[cfg(target_os = "linux")]
                    sqlite: None,
                    state_payload,
                    handoff_payload: remote_view_handoff_registry_payload(
                        &state.remote_view_handoffs,
                    )?,
                    owner_registry_payload: Some(runtime_owner_registry_payload(
                        &runtime_owner_persistence.owner_registry,
                    )?),
                    lifecycle_registry_payload: Some(lifecycle_registry_payload),
                })
            })
            .map_err(|err| format!("Failed to start service state JSON serializer: {err}"))?
            .join()
            .map_err(|_| "Service state JSON serializer panicked".to_string())?
    })
}

/// Decode an already parsed Service State value on the same bounded stack used
/// for disk JSON. Runtime-host commands can carry large state snapshots, and
/// serde recursion must not consume a Tokio worker's smaller stack.
pub(crate) fn decode_service_state_value(
    value: &serde_json::Value,
) -> Result<ServiceState, String> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("service-state-json".to_string())
            .stack_size(SERVICE_STATE_JSON_STACK_BYTES)
            .spawn_scoped(scope, move || {
                serde_json::from_value::<ServiceState>(value.clone())
                    .map_err(|err| format!("Invalid serviceState: {err}"))
            })
            .map_err(|err| format!("Failed to start serviceState decoder: {err}"))?
            .join()
            .map_err(|_| "ServiceState decoder panicked".to_string())?
    })
}

impl<S> ServiceStateRepository for LockedServiceStateRepository<S>
where
    S: ServiceStateStore,
{
    fn load_snapshot(&self) -> Result<ServiceState, String> {
        self.load_snapshot_with_lock_timeout(self.lock_timeout)
    }

    fn mutate<R>(
        &self,
        mutator: impl FnMut(&mut ServiceState) -> Result<R, String>,
    ) -> Result<R, String> {
        self.mutate_with_lock_timeout(self.lock_timeout, mutator)
    }
}

impl<S> LockedServiceStateRepository<S>
where
    S: ServiceStateStore,
{
    /// Hold the current snapshot against repository commits through a bounded
    /// external effect. The effect runs once, outside optimistic CAS mutators.
    /// Diagnostic snapshots remain available; commits stay fenced. A separate
    /// exclusive fence preserves serialization between retirement effects.
    pub(crate) fn hold_snapshot_for_effect(&self) -> Result<ServiceStateEffectSnapshot, String> {
        let path = self
            .store
            .state_path()
            .ok_or("service_state_effect_guard_requires_durable_path")?;
        let deadline = Instant::now() + self.lock_timeout.max(Duration::from_millis(1));
        use super::browser_session_reaper::timing::measure;
        let mut effect_fence = measure("retirementFenceWait", || {
            acquire_service_state_file_lock_until(
                &service_state_retirement_fence_path(path),
                ServiceStateFileLockMode::Exclusive,
                deadline,
                "retirement_effect",
            )
        })?;
        loop {
            if Instant::now() >= deadline {
                return Err("service_state_lock_timeout: retirement snapshot recovery; recovery_command=agent-browser service jobs --json; recovery_action=inspect_before_retry".into());
            }
            let guard = measure("retirementStateLockWait", || {
                acquire_service_state_file_lock_until(
                    path,
                    ServiceStateFileLockMode::Shared,
                    deadline,
                    "retirement_effect_snapshot",
                )
            })?;
            if !self.store.recovery_required() {
                let state = measure("retirementStateLoad", || self.store.load_without_recovery())?;
                effect_fence.set_state_summary(&state, None);
                effect_fence.set_phase("retirement_effect");
                return Ok(ServiceStateEffectSnapshot {
                    state,
                    _guard: guard,
                    _effect_fence: effect_fence,
                });
            }
            // Recovery can write several registries. Never perform it under
            // shared admission, and reload after reacquiring the shared fence.
            drop(guard);
            let _file_guard = acquire_service_state_file_lock_until(
                path,
                ServiceStateFileLockMode::Exclusive,
                deadline,
                "transaction_recovery",
            )?;
            let lock = SERVICE_STATE_MUTATION_LOCK.get_or_init(|| Mutex::new(()));
            let _guard =
                acquire_service_state_process_lock(lock, deadline, "transaction_recovery")?;
            self.store.load()?;
        }
    }

    pub(crate) fn load_snapshot_with_lock_timeout(
        &self,
        timeout: Duration,
    ) -> Result<ServiceState, String> {
        let deadline = Instant::now() + timeout.max(Duration::from_millis(1));
        let Some(path) = self.store.state_path() else {
            let lock = SERVICE_STATE_MUTATION_LOCK.get_or_init(|| Mutex::new(()));
            let _guard = acquire_service_state_process_lock(lock, deadline, "snapshot")?;
            return self.store.load();
        };

        let file_guard = acquire_service_state_file_lock_until(
            path,
            ServiceStateFileLockMode::Shared,
            deadline,
            "snapshot",
        )?;
        if !self.store.recovery_required() {
            return self.store.load_without_recovery();
        }

        drop(file_guard);
        let _file_guard = acquire_service_state_file_lock_until(
            path,
            ServiceStateFileLockMode::Exclusive,
            deadline,
            "transaction_recovery",
        )?;
        let lock = SERVICE_STATE_MUTATION_LOCK.get_or_init(|| Mutex::new(()));
        let _guard = acquire_service_state_process_lock(lock, deadline, "transaction_recovery")?;
        self.store.load()
    }

    pub(crate) fn mutate_with_lock_timeout<R>(
        &self,
        timeout: Duration,
        mutator: impl FnMut(&mut ServiceState) -> Result<R, String>,
    ) -> Result<R, String> {
        self.mutate_if_with_lock_timeout(timeout, |_| true, mutator)
            .map(|result| result.expect("unconditional mutation is always admitted"))
    }

    /// Evaluate a mutation predicate against the same baseline used to prepare
    /// the update. A false predicate performs no save and does not advance the
    /// authority revision. One stale candidate is replayed from a fresh load
    /// under exclusive persistence authority; transaction recovery retains its
    /// ordinary load semantics.
    pub(crate) fn mutate_if<R>(
        &self,
        predicate: impl FnMut(&ServiceState) -> bool,
        mutator: impl FnMut(&mut ServiceState) -> Result<R, String>,
    ) -> Result<Option<R>, String> {
        self.mutate_if_with_lock_timeout(self.lock_timeout, predicate, mutator)
    }

    fn mutate_if_with_lock_timeout<R>(
        &self,
        timeout: Duration,
        mut predicate: impl FnMut(&ServiceState) -> bool,
        mut mutator: impl FnMut(&mut ServiceState) -> Result<R, String>,
    ) -> Result<Option<R>, String> {
        let deadline = Instant::now() + timeout.max(Duration::from_millis(1));
        let lock = SERVICE_STATE_MUTATION_LOCK.get_or_init(|| Mutex::new(()));
        if self.store.supports_prepared_save() {
            let path = self
                .store
                .state_path()
                .ok_or_else(|| "service_state_prepared_save_path_missing".to_string())?;
            for attempt in 0..2 {
                if attempt == 1 {
                    #[cfg(test)]
                    if foreground_legacy_optimistic_retry_enabled() {
                        // Preserve the former second optimistic attempt only as
                        // a red-capability oracle for the foreground race fixture.
                    } else {
                        return self.mutate_serialized_after_stale_candidate(
                            timeout,
                            &mut predicate,
                            &mut mutator,
                        );
                    }
                    #[cfg(not(test))]
                    return self.mutate_serialized_after_stale_candidate(
                        timeout,
                        &mut predicate,
                        &mut mutator,
                    );
                }
                let baseline = self.load_snapshot_with_lock_timeout(timeout)?;
                if !predicate(&baseline) {
                    return Ok(None);
                }
                let baseline_revision = baseline.state_revision();
                let mut candidate = baseline
                    .checked_successor()
                    .map_err(|error| error.to_string())?;
                let result = mutator(&mut candidate)?;
                if candidate.payload_eq_ignoring_revision(&baseline) {
                    let commit_deadline = Instant::now() + timeout.max(Duration::from_millis(1));
                    let mut file_guard = acquire_service_state_file_lock_until(
                        path,
                        ServiceStateFileLockMode::Exclusive,
                        commit_deadline,
                        "prepared_noop_check",
                    )?;
                    let _process_guard = acquire_service_state_process_lock(
                        lock,
                        commit_deadline,
                        "prepared_noop_check",
                    )?;
                    file_guard.set_state_summary(&baseline, None);
                    file_guard.set_phase("load_current");
                    let current_revision = if self.store.recovery_required() {
                        self.store.load()?.state_revision()
                    } else {
                        self.store.load_revision_without_recovery()?
                    };
                    if current_revision != baseline_revision {
                        record_service_state_lock_terminal(
                            "file",
                            "prepared_noop_check",
                            "exclusive",
                            "stale_candidate_replay",
                            Duration::ZERO,
                        );
                        #[cfg(test)]
                        if attempt == 1 && foreground_legacy_optimistic_retry_enabled() {
                            return Err(format!(
                                "service_state_stale_revision: expected={baseline_revision}; actual={current_revision}"
                            ));
                        }
                        continue;
                    }
                    return Ok(Some(result));
                }
                let transaction = self
                    .store
                    .prepare_save(&candidate)?
                    .ok_or_else(|| "service_state_prepared_save_missing".to_string())?;

                #[cfg(test)]
                wait_for_foreground_precommit_barrier(attempt)?;

                let commit_deadline = Instant::now() + timeout.max(Duration::from_millis(1));
                let mut file_guard = acquire_service_state_file_lock_until(
                    path,
                    ServiceStateFileLockMode::Exclusive,
                    commit_deadline,
                    "prepared_commit",
                )?;
                let process_guard =
                    acquire_service_state_process_lock(lock, commit_deadline, "prepared_commit")?;
                file_guard.set_state_summary(&candidate, Some(transaction.state_payload.len()));
                file_guard.set_phase("load_current");
                #[cfg(test)]
                wait_for_production_scale_load_current_barrier()?;
                let current_revision = if self.store.recovery_required() {
                    self.store.load()?.state_revision()
                } else {
                    self.store.load_revision_without_recovery()?
                };
                if current_revision != baseline_revision {
                    record_service_state_lock_terminal(
                        "file",
                        "prepared_commit",
                        "exclusive",
                        "stale_candidate_replay",
                        Duration::ZERO,
                    );
                    #[cfg(test)]
                    if attempt == 1 && foreground_legacy_optimistic_retry_enabled() {
                        return Err(format!(
                            "service_state_stale_revision: expected={baseline_revision}; actual={current_revision}"
                        ));
                    }
                    continue;
                }
                drop(process_guard);
                file_guard.set_phase("commit_prepared");
                self.store.save_prepared(&transaction)?;
                return Ok(Some(result));
            }
            unreachable!("prepared mutation loop returns after at most one stale retry");
        }

        if let Some(path) = self.store.state_path() {
            let mut file_guard = acquire_service_state_file_lock_until(
                path,
                ServiceStateFileLockMode::Exclusive,
                deadline,
                "mutate",
            )?;
            let process_guard = acquire_service_state_process_lock(lock, deadline, "mutate")?;
            file_guard.set_phase("load");
            let mut state = self.store.load()?;
            file_guard.set_state_summary(&state, None);
            if !predicate(&state) {
                return Ok(None);
            }
            file_guard.set_phase("mutate");
            let result = mutator(&mut state)?;
            drop(process_guard);
            file_guard.set_phase("serialize_commit");
            self.store.save(&state)?;
            return Ok(Some(result));
        }

        let _process_guard = acquire_service_state_process_lock(lock, deadline, "mutate")?;
        let mut state = self.store.load()?;
        if !predicate(&state) {
            return Ok(None);
        }
        let result = mutator(&mut state)?;
        self.store.save(&state)?;
        Ok(Some(result))
    }

    fn mutate_serialized_after_stale_candidate<R>(
        &self,
        timeout: Duration,
        predicate: &mut impl FnMut(&ServiceState) -> bool,
        mutator: &mut impl FnMut(&mut ServiceState) -> Result<R, String>,
    ) -> Result<Option<R>, String> {
        let path = self
            .store
            .state_path()
            .ok_or_else(|| "service_state_prepared_save_path_missing".to_string())?;
        let deadline = Instant::now() + timeout.max(Duration::from_millis(1));
        let mut file_guard = acquire_service_state_file_lock_until(
            path,
            ServiceStateFileLockMode::Exclusive,
            deadline,
            "prepared_contended_commit",
        )?;
        let lock = SERVICE_STATE_MUTATION_LOCK.get_or_init(|| Mutex::new(()));
        let process_guard =
            acquire_service_state_process_lock(lock, deadline, "prepared_contended_commit")?;
        file_guard.set_phase("load_current");
        let baseline = if self.store.recovery_required() {
            self.store.load()?
        } else {
            self.store.load_without_recovery()?
        };
        file_guard.set_state_summary(&baseline, None);
        if !predicate(&baseline) {
            return Ok(None);
        }

        let mut candidate = baseline
            .checked_successor()
            .map_err(|error| error.to_string())?;
        file_guard.set_phase("mutate");
        let result = mutator(&mut candidate)?;
        if candidate.payload_eq_ignoring_revision(&baseline) {
            return Ok(Some(result));
        }

        drop(process_guard);
        file_guard.set_phase("prepare_contended");
        let transaction = self
            .store
            .prepare_save(&candidate)?
            .ok_or_else(|| "service_state_prepared_save_missing".to_string())?;
        file_guard.set_state_summary(&candidate, Some(transaction.state_payload.len()));
        file_guard.set_phase("commit_prepared");
        self.store.save_prepared(&transaction)?;
        Ok(Some(result))
    }
}

fn acquire_service_state_process_lock(
    lock: &'static Mutex<()>,
    deadline: Instant,
    operation: &'static str,
) -> Result<ServiceStateProcessGuard, String> {
    let started = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(guard) => {
                return Ok(service_state_process_guard(
                    guard,
                    operation,
                    started.elapsed(),
                ));
            }
            Err(TryLockError::Poisoned(poisoned)) => {
                record_service_state_lock_terminal(
                    "process",
                    operation,
                    "exclusive",
                    "poison_recovered",
                    started.elapsed(),
                );
                with_service_state_lock_telemetry(|telemetry| {
                    telemetry.counters.process_poison_recoveries += 1;
                });
                lock.clear_poison();
                return Ok(service_state_process_guard(
                    poisoned.into_inner(),
                    operation,
                    started.elapsed(),
                ));
            }
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => {
                let holder = SERVICE_STATE_ACTIVE_MUTATION
                    .get_or_init(|| Mutex::new(None))
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .unwrap_or("unknown");
                record_service_state_lock_timeout(
                    "process",
                    operation,
                    "exclusive",
                    started.elapsed(),
                );
                return Err(format!(
                    "service_state_lock_timeout: process mutation lock; waited_ms={}; holder_operation={holder}",
                    started.elapsed().as_millis()
                ));
            }
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(2)),
        }
    }
}

fn service_state_process_guard(
    guard: MutexGuard<'static, ()>,
    operation: &'static str,
    wait: Duration,
) -> ServiceStateProcessGuard {
    *SERVICE_STATE_ACTIVE_MUTATION
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(operation);
    let token = record_service_state_lock_acquired("process", operation, "exclusive", wait);
    ServiceStateProcessGuard { guard, token }
}

struct ServiceStateProcessGuard {
    #[allow(dead_code)]
    guard: MutexGuard<'static, ()>,
    token: u64,
}

impl Drop for ServiceStateProcessGuard {
    fn drop(&mut self) {
        record_service_state_lock_released(self.token);
        *SERVICE_STATE_ACTIVE_MUTATION
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }
}

fn elapsed_millis(duration: Duration) -> u64 {
    duration.as_millis().min(u128::from(u64::MAX)) as u64
}

fn with_service_state_lock_telemetry<R>(
    update: impl FnOnce(&mut ServiceStateLockTelemetryState) -> R,
) -> R {
    let mut telemetry = SERVICE_STATE_LOCK_TELEMETRY
        .get_or_init(|| Mutex::new(ServiceStateLockTelemetryState::default()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    update(&mut telemetry)
}

fn push_recent_service_state_lock_activity(
    telemetry: &mut ServiceStateLockTelemetryState,
    activity: ServiceStateLockActivity,
) {
    if telemetry.recent.len() == SERVICE_STATE_LOCK_RECENT_CAPACITY {
        telemetry.recent.pop_front();
    }
    telemetry.recent.push_back(activity);
}

fn record_service_state_lock_acquired(
    lock_kind: &'static str,
    operation: &'static str,
    mode: &'static str,
    wait: Duration,
) -> u64 {
    let token = SERVICE_STATE_LOCK_TOKEN.fetch_add(1, Ordering::Relaxed);
    with_service_state_lock_telemetry(|telemetry| {
        if lock_kind == "process" {
            telemetry.counters.process_acquisitions += 1;
        } else {
            telemetry.counters.file_acquisitions += 1;
        }
        telemetry.active.push(ActiveServiceStateLock {
            token,
            lock_kind,
            operation,
            mode,
            acquired_at: Instant::now(),
            wait_ms: elapsed_millis(wait),
        });
    });
    token
}

fn record_service_state_lock_released(token: u64) {
    with_service_state_lock_telemetry(|telemetry| {
        let Some(index) = telemetry
            .active
            .iter()
            .position(|active| active.token == token)
        else {
            return;
        };
        let active = telemetry.active.remove(index);
        let hold_ms = elapsed_millis(active.acquired_at.elapsed());
        push_recent_service_state_lock_activity(
            telemetry,
            ServiceStateLockActivity {
                lock_kind: active.lock_kind,
                operation: active.operation,
                mode: active.mode,
                phase: "released",
                wait_ms: active.wait_ms,
                hold_ms: Some(hold_ms),
            },
        );
    });
}

fn record_service_state_lock_timeout(
    lock_kind: &'static str,
    operation: &'static str,
    mode: &'static str,
    wait: Duration,
) {
    with_service_state_lock_telemetry(|telemetry| {
        if lock_kind == "process" {
            telemetry.counters.process_timeouts += 1;
        } else {
            telemetry.counters.file_timeouts += 1;
        }
        push_recent_service_state_lock_activity(
            telemetry,
            ServiceStateLockActivity {
                lock_kind,
                operation,
                mode,
                phase: "timeout",
                wait_ms: elapsed_millis(wait),
                hold_ms: None,
            },
        );
    });
}

fn record_service_state_lock_terminal(
    lock_kind: &'static str,
    operation: &'static str,
    mode: &'static str,
    phase: &'static str,
    wait: Duration,
) {
    with_service_state_lock_telemetry(|telemetry| {
        push_recent_service_state_lock_activity(
            telemetry,
            ServiceStateLockActivity {
                lock_kind,
                operation,
                mode,
                phase,
                wait_ms: elapsed_millis(wait),
                hold_ms: None,
            },
        );
    });
}

/// Returns bounded process-local lock diagnostics without reading or writing
/// the durable Service State repository.
pub(crate) fn service_state_lock_diagnostics() -> ServiceStateLockDiagnostics {
    let now = Instant::now();
    with_service_state_lock_telemetry(|telemetry| ServiceStateLockDiagnostics {
        schema_version: "agent-browser.service-state-lock-diagnostics.v1",
        recent_capacity: SERVICE_STATE_LOCK_RECENT_CAPACITY,
        active: telemetry
            .active
            .iter()
            .map(|active| ServiceStateLockActivity {
                lock_kind: active.lock_kind,
                operation: active.operation,
                mode: active.mode,
                phase: "holding",
                wait_ms: active.wait_ms,
                hold_ms: Some(elapsed_millis(now.duration_since(active.acquired_at))),
            })
            .collect(),
        recent: telemetry.recent.iter().cloned().collect(),
        counters: telemetry.counters.clone(),
    })
}

/// Inspect recovery without opening the active store. Restore only stages a candidate.
pub(crate) fn offline_recovery(restore: bool) -> Result<serde_json::Value, String> {
    let legacy = default_service_state_path()?;
    sqlite::remedy::run(&legacy.join("service.sqlite3"), &legacy, restore)
}

pub fn default_service_state_path() -> Result<PathBuf, String> {
    let Some(home) = dirs::home_dir() else {
        return Err("Could not determine home directory for service state".to_string());
    };
    #[cfg(test)]
    let home = if std::env::var("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME")
        .ok()
        .as_deref()
        != Some("1")
    {
        static TEST_HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        TEST_HOME
            .get_or_init(|| {
                let root = std::env::temp_dir().join(format!(
                    "agent-browser-test-service-home-{}",
                    std::process::id()
                ));
                let _ = fs::create_dir_all(&root);
                root
            })
            .clone()
    } else {
        home
    };
    Ok(home
        .join(".agent-browser")
        .join(SERVICE_DIR)
        .join(SERVICE_STATE_FILENAME))
}

/// Read a selected SQLite snapshot without driving migration, taking a write
/// lock, or replaying a hot journal. An incomplete cutover returns its error.
pub(crate) fn selected_service_state(path: &Path) -> Result<Option<ServiceState>, String> {
    sqlite::cutover::selected(path)?
        .map(|store| store.load_without_recovery())
        .transpose()
}

/// Load a stable point-in-time snapshot of the default Service State repository.
///
/// Readers take a shared cross-process file lock and do not take the process
/// mutation mutex. A snapshot therefore resolves to one complete durable
/// revision without queuing behind mutation-only preparation. This does not
/// make the snapshot live after it is returned; callers that later write must
/// still use revision-aware mutation helpers.
pub fn load_default_service_state_snapshot() -> Result<ServiceState, String> {
    LockedServiceStateRepository::default_json()?.load_snapshot()
}

/// Serialize read-modify-write operations against the default Service State repository.
pub fn mutate_default_service_state<R>(
    mutator: impl FnMut(&mut ServiceState) -> Result<R, String>,
) -> Result<R, String> {
    LockedServiceStateRepository::default_json()?.mutate(mutator)
}

fn temp_state_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(SERVICE_STATE_FILENAME);
    path.with_file_name(format!("{}.tmp.{}", file_name, std::process::id()))
}

fn remote_view_handoff_registry_path(state_path: &Path) -> PathBuf {
    state_path.with_file_name(REMOTE_VIEW_HANDOFFS_FILENAME)
}

fn remote_view_presentation_registry_path(state_path: &Path) -> PathBuf {
    state_path.with_file_name(REMOTE_VIEW_PRESENTATIONS_FILENAME)
}

fn runtime_owner_registry_path(state_path: &Path) -> PathBuf {
    state_path.with_file_name(RUNTIME_OWNER_REGISTRY_FILENAME)
}

fn runtime_lifecycle_registry_path(state_path: &Path) -> PathBuf {
    state_path.with_file_name(RUNTIME_LIFECYCLE_REGISTRY_FILENAME)
}

fn load_remote_view_handoff_registry(
    state_path: &Path,
) -> Result<RemoteViewHandoffRegistry, String> {
    let path = remote_view_handoff_registry_path(state_path);
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RemoteViewHandoffRegistry::default())
        }
        Err(err) => {
            return Err(format!(
                "Failed to read remote-view handoff registry {}: {}",
                path.display(),
                err
            ))
        }
    };
    serde_json::from_str(&raw).map_err(|err| {
        format!(
            "Invalid remote-view handoff registry JSON {}: {}",
            path.display(),
            err
        )
    })
}

fn load_remote_view_presentation_registry(
    state_path: &Path,
) -> Result<RemoteViewHandoffRegistry, String> {
    let path = remote_view_presentation_registry_path(state_path);
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RemoteViewHandoffRegistry::default())
        }
        Err(err) => {
            return Err(format!(
                "Failed to read remote-view presentation registry {}: {}",
                path.display(),
                err
            ))
        }
    };
    serde_json::from_str(&raw).map_err(|err| {
        format!(
            "Invalid remote-view presentation registry JSON {}: {}",
            path.display(),
            err
        )
    })
}

fn remote_view_handoff_registry_payload(
    handoffs: &BTreeMap<String, RemoteViewHandoff>,
) -> Result<String, String> {
    let registry = RemoteViewHandoffRegistry {
        schema_version: REMOTE_VIEW_HANDOFFS_SCHEMA_VERSION.to_string(),
        handoffs: handoffs.clone(),
    };
    Ok(format!(
        "{}\n",
        serde_json::to_string_pretty(&registry)
            .map_err(|err| format!("Failed to serialize remote-view handoff registry: {err}"))?
    ))
}

/// Preserve the highest durable presentation generation when a writer prepared
/// its state snapshot before another process completed handoff resolution.
fn merge_remote_view_handoff_registries(
    current: RemoteViewHandoffRegistry,
    mut incoming: RemoteViewHandoffRegistry,
) -> RemoteViewHandoffRegistry {
    for (handoff_id, current_handoff) in current.handoffs {
        let current_generation = current_handoff
            .presentation_receipt
            .as_ref()
            .map_or(0, |receipt| receipt.generation);
        let incoming_generation = incoming
            .handoffs
            .get(&handoff_id)
            .and_then(|handoff| handoff.presentation_receipt.as_ref())
            .map_or(0, |receipt| receipt.generation);
        if !incoming.handoffs.contains_key(&handoff_id) || current_generation > incoming_generation
        {
            incoming.handoffs.insert(handoff_id, current_handoff);
        }
    }
    if incoming.schema_version.is_empty() {
        incoming.schema_version = REMOTE_VIEW_HANDOFFS_SCHEMA_VERSION.to_string();
    }
    incoming
}

fn merge_current_remote_view_handoff_registry(
    state_path: &Path,
    transaction: &mut ServiceStateTransaction,
) -> Result<(), String> {
    let current = load_remote_view_handoff_registry(state_path)?;
    let incoming: RemoteViewHandoffRegistry = serde_json::from_str(&transaction.handoff_payload)
        .map_err(|error| format!("Invalid prepared remote-view handoff registry JSON: {error}"))?;
    let merged = merge_remote_view_handoff_registries(current, incoming);
    let merged_payload = format!(
        "{}\n",
        serde_json::to_string_pretty(&merged).map_err(|error| {
            format!("Failed to serialize merged remote-view handoff registry: {error}")
        })?
    );
    if merged_payload != transaction.handoff_payload {
        transaction.prepared_journal = None;
        transaction.handoff_payload = merged_payload;
    }
    Ok(())
}

/// Persist ready presentation generations in a sidecar unknown to older
/// binaries. The registry is monotonic by generation, so a legacy writer can
/// rewrite the compatibility handoff file without erasing newer ready proof.
fn persist_durable_remote_view_presentations(
    state_path: &Path,
    transaction: &ServiceStateTransaction,
) -> Result<(), String> {
    let current = load_remote_view_presentation_registry(state_path)?;
    let incoming: RemoteViewHandoffRegistry = serde_json::from_str(&transaction.handoff_payload)
        .map_err(|error| format!("Invalid prepared remote-view handoff registry JSON: {error}"))?;
    let receipted = RemoteViewHandoffRegistry {
        schema_version: REMOTE_VIEW_PRESENTATIONS_SCHEMA_VERSION.to_string(),
        handoffs: incoming
            .handoffs
            .into_iter()
            .filter(|(_, handoff)| handoff.presentation_receipt.is_some())
            .collect(),
    };
    let mut merged = merge_remote_view_handoff_registries(current, receipted);
    if merged.handoffs.is_empty() {
        return Ok(());
    }
    merged.schema_version = REMOTE_VIEW_PRESENTATIONS_SCHEMA_VERSION.to_string();
    let payload = format!(
        "{}\n",
        serde_json::to_string_pretty(&merged).map_err(|error| {
            format!("Failed to serialize remote-view presentation registry: {error}")
        })?
    );
    let path = remote_view_presentation_registry_path(state_path);
    let temporary = write_temporary(&path, &payload, "remote-view presentation registry")?;
    replace_from_temporary(&temporary, &path, "remote-view presentation registry")
}

fn load_runtime_owner_registry(state_path: &Path) -> Result<DurableRuntimeOwnerRegistry, String> {
    let path = runtime_owner_registry_path(state_path);
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DurableRuntimeOwnerRegistry::default())
        }
        Err(err) => {
            return Err(format!(
                "Failed to read runtime-owner registry {}: {}",
                path.display(),
                err
            ))
        }
    };
    serde_json::from_str(&raw).map_err(|err| {
        format!(
            "Invalid runtime-owner registry JSON {}: {}",
            path.display(),
            err
        )
    })
}

fn runtime_owner_registry_payload(
    registry: &RuntimeOwnerPersistenceSnapshot,
) -> Result<String, String> {
    let registry = DurableRuntimeOwnerRegistry {
        schema_version: RUNTIME_OWNER_REGISTRY_SCHEMA_VERSION.to_string(),
        registry: registry.clone(),
    };
    Ok(format!(
        "{}\n",
        serde_json::to_string_pretty(&registry)
            .map_err(|err| format!("Failed to serialize runtime-owner registry: {err}"))?
    ))
}

fn load_runtime_lifecycle_registry(
    state_path: &Path,
) -> Result<DurableRuntimeLifecycleRegistry, String> {
    let path = runtime_lifecycle_registry_path(state_path);
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DurableRuntimeLifecycleRegistry::default())
        }
        Err(err) => {
            return Err(format!(
                "Failed to read runtime-lifecycle registry {}: {}",
                path.display(),
                err
            ))
        }
    };
    serde_json::from_str(&raw).map_err(|err| {
        format!(
            "Invalid runtime-lifecycle registry JSON {}: {}",
            path.display(),
            err
        )
    })
}

fn runtime_lifecycle_registry_payload(
    persistence: &RuntimeOwnerPersistenceParts,
) -> Result<String, String> {
    let registry = DurableRuntimeLifecycleRegistry {
        schema_version: RUNTIME_LIFECYCLE_REGISTRY_SCHEMA_VERSION.to_string(),
        registry_revision: persistence.lifecycle_registry_revision,
        records: persistence.lifecycle_records.clone(),
    };
    Ok(format!(
        "{}\n",
        serde_json::to_string_pretty(&registry)
            .map_err(|err| format!("Failed to serialize runtime-lifecycle registry: {err}"))?
    ))
}

fn service_state_transaction_path(state_path: &Path) -> PathBuf {
    let file_name = state_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(SERVICE_STATE_FILENAME);
    state_path.with_file_name(format!("{file_name}.transaction.json"))
}

fn write_temporary(path: &Path, payload: &str, label: &str) -> Result<PathBuf, String> {
    stage_bytes(path, payload.as_bytes(), label)
}

fn stage_bytes(path: &Path, payload: &[u8], label: &str) -> Result<PathBuf, String> {
    let temp_path = temp_state_path(path);
    let mut file = File::create(&temp_path)
        .map_err(|error| format!("Failed to stage {label} {}: {error}", temp_path.display()))?;
    if let Err(error) = file.write_all(payload).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temp_path);
        return Err(format!(
            "Failed to persist temporary {label} {}: {error}",
            temp_path.display()
        ));
    }
    Ok(temp_path)
}

#[cfg(test)]
thread_local! {
    // Inject a single directory I/O error without disturbing concurrent stores.
    static FAIL_DIRECTORY_SYNC: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// All members of the transaction share one directory. On Unix, syncing the
// contents of a file does not persist its rename or unlink.
fn sync_service_directory(path: &Path) -> Result<(), String> {
    #[cfg(test)]
    if FAIL_DIRECTORY_SYNC.with(|remaining| {
        let count = remaining.get();
        remaining.set(count.saturating_sub(1));
        count == 1
    }) {
        return Err("Failed to sync service directory: injected I/O error".into());
    }
    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(|error| {
                format!(
                    "Failed to sync service directory {}: {error}",
                    parent.display()
                )
            })?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn prior_registry(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "Failed to read rollback source {}: {error}",
            path.display()
        )),
    }
}

fn replace_from_temporary(temp_path: &Path, path: &Path, label: &str) -> Result<(), String> {
    fs::rename(temp_path, path)
        .map_err(|error| format!("Failed to replace {label} {}: {error}", path.display()))
}

fn restore_file(path: &Path, prior: Option<&[u8]>) -> Result<(), String> {
    match prior {
        Some(payload) => {
            let temp = stage_bytes(path, payload, "registry rollback")?;
            replace_from_temporary(&temp, path, "registry rollback")
        }
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("Failed to remove {}: {error}", path.display())),
        },
    }
}

/// Sync all published members before unlinking the journal. Once this
/// succeeds, a cleanup failure cannot undo the published generation.
fn finish_publication(
    state_path: &Path,
    transaction: &ServiceStateTransaction,
) -> Result<(), String> {
    // Publish the monotonic presentation registry only after the last rollback
    // boundary. The journal holds the handoff payload needed to retry this step.
    persist_durable_remote_view_presentations(state_path, transaction)
        .map_err(|error| uncertain_transaction(state_path, error))?;
    sync_service_directory(state_path).map_err(|error| uncertain_transaction(state_path, error))?;
    clear_service_state_transaction(&service_state_transaction_path(state_path)).map_err(|cleanup| {
        format!("service_state_transaction outcome=committed; journal cleanup failed: {cleanup}. The state change was published; do not retry the operation. {}", recovery_guidance(state_path))
    })
}

/// Call only after syncing the published or restored directory entries.
fn clear_service_state_transaction(transaction_path: &Path) -> Result<(), String> {
    match fs::remove_file(transaction_path) {
        Ok(()) => sync_service_directory(transaction_path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "Failed to clear service state transaction {}: {error}",
            transaction_path.display()
        )),
    }
}

fn recover_service_state_transaction(state_path: &Path) -> Result<(), String> {
    let transaction_path = service_state_transaction_path(state_path);
    let raw = match fs::read_to_string(&transaction_path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(uncertain_transaction(
                state_path,
                format!(
                    "Failed to read service state transaction {}: {error}",
                    transaction_path.display()
                ),
            ))
        }
    };
    let transaction = replay_members(state_path, &transaction_path, &raw)
        .map_err(|error| uncertain_transaction(state_path, error))?;
    finish_publication(state_path, &transaction)
}

// Every failure here leaves the prior journal available for another replay.
// Journal retirement is separate because publication may already be durable.
fn replay_members(
    state_path: &Path,
    transaction_path: &Path,
    raw: &str,
) -> Result<ServiceStateTransaction, String> {
    let transaction: ServiceStateTransaction = serde_json::from_str(raw).map_err(|error| {
        format!(
            "Invalid service state transaction {}: {error}",
            transaction_path.display()
        )
    })?;
    // A previous writer may have stopped just after renaming the journal.
    sync_service_directory(transaction_path)?;
    let handoff_path = remote_view_handoff_registry_path(state_path);
    let handoff_temp = write_temporary(
        &handoff_path,
        &transaction.handoff_payload,
        "remote-view handoff registry",
    )?;
    let owner_registry_path = runtime_owner_registry_path(state_path);
    let owner_registry_temp = match transaction
        .owner_registry_payload
        .as_deref()
        .map(|payload| write_temporary(&owner_registry_path, payload, "runtime-owner registry"))
        .transpose()
    {
        Ok(value) => value,
        Err(error) => {
            let _ = fs::remove_file(&handoff_temp);
            return Err(error);
        }
    };
    let lifecycle_registry_path = runtime_lifecycle_registry_path(state_path);
    let lifecycle_registry_temp = match transaction
        .lifecycle_registry_payload
        .as_deref()
        .map(|payload| {
            write_temporary(
                &lifecycle_registry_path,
                payload,
                "runtime-lifecycle registry",
            )
        })
        .transpose()
    {
        Ok(value) => value,
        Err(error) => {
            let _ = fs::remove_file(&handoff_temp);
            if let Some(owner_registry_temp) = owner_registry_temp.as_ref() {
                let _ = fs::remove_file(owner_registry_temp);
            }
            return Err(error);
        }
    };
    let state_temp = match write_temporary(state_path, &transaction.state_payload, "service state")
    {
        Ok(value) => value,
        Err(error) => {
            let _ = fs::remove_file(&handoff_temp);
            if let Some(owner_registry_temp) = owner_registry_temp.as_ref() {
                let _ = fs::remove_file(owner_registry_temp);
            }
            if let Some(lifecycle_registry_temp) = lifecycle_registry_temp.as_ref() {
                let _ = fs::remove_file(lifecycle_registry_temp);
            }
            return Err(error);
        }
    };
    replace_from_temporary(&handoff_temp, &handoff_path, "remote-view handoff registry")?;
    if let Some(owner_registry_temp) = owner_registry_temp.as_ref() {
        replace_from_temporary(
            owner_registry_temp,
            &owner_registry_path,
            "runtime-owner registry",
        )?;
    }
    if let Some(lifecycle_registry_temp) = lifecycle_registry_temp.as_ref() {
        replace_from_temporary(
            lifecycle_registry_temp,
            &lifecycle_registry_path,
            "runtime-lifecycle registry",
        )?;
    }
    replace_from_temporary(&state_temp, state_path, "service state")?;
    Ok(transaction)
}

fn serialize_journal(transaction: &ServiceStateTransaction) -> Result<Arc<String>, String> {
    let mut payload = serde_json::to_string_pretty(transaction)
        .map_err(|error| format!("Failed to serialize service state transaction: {error}"))?;
    payload.push('\n');
    Ok(Arc::new(payload))
}

fn recovery_guidance(state_path: &Path) -> String {
    let path = std::path::absolute(state_path).unwrap_or_else(|_| state_path.to_owned());
    let argument =
        super::service_access::service_commands::shell_quote_command_arg(&path.to_string_lossy());
    format!("Preserve the journal. Inspect the primary file without replay using agent-browser service state validate --path {argument} --json. Resolve the reported storage failure and verify the original request before continuing.")
}

fn uncertain_transaction(state_path: &Path, error: String) -> String {
    format!("{error}; service_state_transaction_recovery_required: outcome=uncertain. A retained journal may publish this change on recovery; do not retry the operation. {}", recovery_guidance(state_path))
}

/// A failed rollback or journal retirement can leave the new generation
/// replayable. Preserve the initiating failure even when cleanup also fails.
fn rollback_failure(
    state_path: &Path,
    primary: String,
    restores: impl IntoIterator<Item = Result<(), String>>,
) -> String {
    let failures: Vec<_> = restores.into_iter().filter_map(Result::err).collect();
    if !failures.is_empty() {
        return uncertain_transaction(
            state_path,
            format!("{primary}; rollback failed: {}", failures.join("; ")),
        );
    }
    match sync_service_directory(state_path)
        .and_then(|()| clear_service_state_transaction(&service_state_transaction_path(state_path)))
    {
        Ok(()) => format!("{primary}; service_state_transaction outcome=aborted"),
        Err(cleanup) => uncertain_transaction(
            state_path,
            format!("{primary}; rollback journal cleanup failed: {cleanup}"),
        ),
    }
}

fn commit_service_state_transaction(
    store: &JsonServiceStateStore,
    transaction: &ServiceStateTransaction,
) -> Result<(), String> {
    if let Some(parent) = store.path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            format!(
                "Failed to create service state directory {}: {error}",
                parent.display()
            )
        })?;
    }
    recover_service_state_transaction(&store.path)
        .map_err(|error| format!("new save not started; recovering prior transaction: {error}"))?;
    let mut transaction = transaction.clone();
    merge_current_remote_view_handoff_registry(&store.path, &mut transaction)?;
    let handoff_path = remote_view_handoff_registry_path(&store.path);
    let owner_registry_path = runtime_owner_registry_path(&store.path);
    let lifecycle_registry_path = runtime_lifecycle_registry_path(&store.path);
    let transaction_path = service_state_transaction_path(&store.path);
    let prior_handoff = prior_registry(&handoff_path)?;
    let prior_owner_registry = prior_registry(&owner_registry_path)?;
    let prior_lifecycle_registry = prior_registry(&lifecycle_registry_path)?;

    store.fail_at(ServiceStateSaveBoundary::HandoffWrite)?;
    let handoff_temp = write_temporary(
        &handoff_path,
        &transaction.handoff_payload,
        "remote-view handoff registry",
    )?;
    if let Err(error) = store.fail_at(ServiceStateSaveBoundary::OwnerRegistryWrite) {
        let _ = fs::remove_file(&handoff_temp);
        return Err(error);
    }
    let owner_registry_temp = match transaction
        .owner_registry_payload
        .as_deref()
        .map(|payload| write_temporary(&owner_registry_path, payload, "runtime-owner registry"))
        .transpose()
    {
        Ok(value) => value,
        Err(error) => {
            let _ = fs::remove_file(&handoff_temp);
            return Err(error);
        }
    };
    if let Err(error) = store.fail_at(ServiceStateSaveBoundary::LifecycleRegistryWrite) {
        let _ = fs::remove_file(&handoff_temp);
        if let Some(owner_registry_temp) = owner_registry_temp.as_ref() {
            let _ = fs::remove_file(owner_registry_temp);
        }
        return Err(error);
    }
    let lifecycle_registry_temp = match transaction
        .lifecycle_registry_payload
        .as_deref()
        .map(|payload| {
            write_temporary(
                &lifecycle_registry_path,
                payload,
                "runtime-lifecycle registry",
            )
        })
        .transpose()
    {
        Ok(value) => value,
        Err(error) => {
            let _ = fs::remove_file(&handoff_temp);
            if let Some(owner_registry_temp) = owner_registry_temp.as_ref() {
                let _ = fs::remove_file(owner_registry_temp);
            }
            return Err(error);
        }
    };
    if let Err(error) = store.fail_at(ServiceStateSaveBoundary::StateWrite) {
        let _ = fs::remove_file(&handoff_temp);
        if let Some(owner_registry_temp) = owner_registry_temp.as_ref() {
            let _ = fs::remove_file(owner_registry_temp);
        }
        if let Some(lifecycle_registry_temp) = lifecycle_registry_temp.as_ref() {
            let _ = fs::remove_file(lifecycle_registry_temp);
        }
        return Err(error);
    }
    let state_temp = write_temporary(&store.path, &transaction.state_payload, "service state")?;
    let transaction_payload = match transaction.prepared_journal.take() {
        Some(payload) => payload,
        None => serialize_journal(&transaction)?,
    };
    let transaction_temp = write_temporary(
        &transaction_path,
        &transaction_payload,
        "service state transaction",
    )?;
    replace_from_temporary(
        &transaction_temp,
        &transaction_path,
        "service state transaction",
    )?;

    // The redo record must survive before any member is replaced.
    sync_service_directory(&transaction_path)
        .map_err(|error| uncertain_transaction(&store.path, error))?;
    if let Err(error) = store.fail_at(ServiceStateSaveBoundary::HandoffRename) {
        let _ = fs::remove_file(&handoff_temp);
        if let Some(owner_registry_temp) = owner_registry_temp.as_ref() {
            let _ = fs::remove_file(owner_registry_temp);
        }
        if let Some(lifecycle_registry_temp) = lifecycle_registry_temp.as_ref() {
            let _ = fs::remove_file(lifecycle_registry_temp);
        }
        let _ = fs::remove_file(&state_temp);
        return Err(rollback_failure(&store.path, error, []));
    }
    if let Err(error) =
        replace_from_temporary(&handoff_temp, &handoff_path, "remote-view handoff registry")
    {
        if let Some(owner_registry_temp) = owner_registry_temp.as_ref() {
            let _ = fs::remove_file(owner_registry_temp);
        }
        if let Some(lifecycle_registry_temp) = lifecycle_registry_temp.as_ref() {
            let _ = fs::remove_file(lifecycle_registry_temp);
        }
        let _ = fs::remove_file(&state_temp);
        return Err(rollback_failure(&store.path, error, []));
    }

    if let Some(owner_registry_temp) = owner_registry_temp.as_ref() {
        let owner_registry_result = store
            .fail_at(ServiceStateSaveBoundary::OwnerRegistryRename)
            .and_then(|()| {
                replace_from_temporary(
                    owner_registry_temp,
                    &owner_registry_path,
                    "runtime-owner registry",
                )
            });
        if let Err(error) = owner_registry_result {
            let restore_result = restore_file(&handoff_path, prior_handoff.as_deref());
            let _ = fs::remove_file(owner_registry_temp);
            let _ = fs::remove_file(&state_temp);
            return Err(rollback_failure(&store.path, error, [restore_result]));
        }
    }

    if let Some(lifecycle_registry_temp) = lifecycle_registry_temp.as_ref() {
        let lifecycle_registry_result = store
            .fail_at(ServiceStateSaveBoundary::LifecycleRegistryRename)
            .and_then(|()| {
                replace_from_temporary(
                    lifecycle_registry_temp,
                    &lifecycle_registry_path,
                    "runtime-lifecycle registry",
                )
            });
        if let Err(error) = lifecycle_registry_result {
            let owner_restore_result =
                restore_file(&owner_registry_path, prior_owner_registry.as_deref());
            let handoff_restore_result = restore_file(&handoff_path, prior_handoff.as_deref());
            let _ = fs::remove_file(lifecycle_registry_temp);
            let _ = fs::remove_file(&state_temp);
            return Err(rollback_failure(
                &store.path,
                error,
                [owner_restore_result, handoff_restore_result],
            ));
        }
    }

    let state_result = store
        .fail_at(ServiceStateSaveBoundary::StateRename)
        .and_then(|()| replace_from_temporary(&state_temp, &store.path, "service state"));
    if let Err(error) = state_result {
        let owner_restore_result =
            restore_file(&owner_registry_path, prior_owner_registry.as_deref());
        let lifecycle_restore_result = restore_file(
            &lifecycle_registry_path,
            prior_lifecycle_registry.as_deref(),
        );
        let handoff_restore_result = restore_file(&handoff_path, prior_handoff.as_deref());
        let _ = fs::remove_file(&state_temp);
        return Err(rollback_failure(
            &store.path,
            error,
            [
                owner_restore_result,
                lifecycle_restore_result,
                handoff_restore_result,
            ],
        ));
    }
    finish_publication(&store.path, &transaction)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServiceStateFileLockMode {
    Shared,
    Exclusive,
}

impl ServiceStateFileLockMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Exclusive => "exclusive",
        }
    }
}

/// Snapshot with shared repository admission and serialized effect custody.
pub(crate) struct ServiceStateEffectSnapshot {
    pub(crate) state: ServiceState,
    _guard: ServiceStateFileGuard,
    _effect_fence: ServiceStateFileGuard,
}
impl agent_browser_service_model::BrowserIdleRetirementGuard for ServiceStateEffectSnapshot {}

struct ServiceStateFileGuard {
    file: File,
    token: u64,
    acquired_at: Instant,
    holder: Option<(PathBuf, DurableServiceStateLockHolder)>,
}

impl ServiceStateFileGuard {
    fn set_phase(&mut self, phase: &'static str) {
        let Some((path, holder)) = self.holder.as_mut() else {
            return;
        };
        holder.phase = phase.to_string();
        holder.hold_elapsed_ms = elapsed_millis(self.acquired_at.elapsed());
        if persist_durable_service_state_lock_holder(path, holder).is_err() {
            record_service_state_lock_terminal(
                "file",
                "holder_phase_update",
                "exclusive",
                "holder_telemetry_write_failed",
                Duration::ZERO,
            );
        }
    }

    fn set_state_summary(&mut self, state: &ServiceState, state_bytes: Option<usize>) {
        let Some((path, holder)) = self.holder.as_mut() else {
            return;
        };
        holder.hold_elapsed_ms = elapsed_millis(self.acquired_at.elapsed());
        holder.state_bytes = state_bytes.map(|value| value.min(u64::MAX as usize) as u64);
        holder.state_revision = Some(state.state_revision());
        holder.job_count = Some(state.jobs.len().min(u64::MAX as usize) as u64);
        holder.session_count = Some(state.sessions.len().min(u64::MAX as usize) as u64);
        holder.profile_count = Some(state.profiles.len().min(u64::MAX as usize) as u64);
        if persist_durable_service_state_lock_holder(path, holder).is_err() {
            record_service_state_lock_terminal(
                "file",
                "holder_state_summary_update",
                "exclusive",
                "holder_telemetry_write_failed",
                Duration::ZERO,
            );
        }
    }
}

impl Deref for ServiceStateFileGuard {
    type Target = File;

    fn deref(&self) -> &Self::Target {
        &self.file
    }
}

impl Drop for ServiceStateFileGuard {
    fn drop(&mut self) {
        if let Some((path, holder)) = self.holder.as_ref() {
            clear_durable_service_state_lock_holder(path, &holder.holder_token);
        }
        record_service_state_lock_released(self.token);
    }
}

/// Refuse ingress when the existing exclusive writer lock proves an active
/// SQLite cutover. This admission observation does not wait for in-flight work.
pub(crate) fn sqlite_maintenance_refusal(
    action: &str,
    id: Option<&str>,
    observed_at_ingress: bool,
) -> Option<crate::connection::Response> {
    if matches!(
        action,
        "worker_status"
            | "service_status"
            | "service_contracts"
            | "service_state_validate"
            | "browser_discover"
            | "task_briefing"
            | "task_operation_lookup"
            | "failure_log"
            | "launch_status"
    ) {
        return None;
    }
    if !observed_at_ingress && !sqlite_maintenance_active() {
        return None;
    }

    use super::service_failure::{
        ServiceEffectState, ServiceFailureAxis, ServiceFailurePhase, ServiceFailureRecourse,
        ServiceRetryDisposition,
    };
    let failure = ServiceFailureRecourse {
        schema_version: agent_browser_service_model::SERVICE_FAILURE_RECOURSE_SCHEMA_VERSION
            .to_owned(),
        code: "service_state_maintenance".to_owned(),
        axis: ServiceFailureAxis::ServiceState,
        phase: ServiceFailurePhase::IngressValidation,
        effect_state: ServiceEffectState::NoEffect,
        retry_disposition: ServiceRetryDisposition::RetrySameRequest,
        recommended_action: "retry_after_maintenance".to_owned(),
        reuse_allowed: true,
        safe_next_actions: vec!["inspect_service_status".to_owned()],
        ..Default::default()
    };
    Some(crate::connection::Response {
        id: id.map(str::to_owned),
        error: Some(
            "Service State maintenance refused this delivery before dispatch. Retry after maintenance. Inspect any earlier uncertain delivery first."
                .to_owned(),
        ),
        failure: Some(serde_json::json!(failure)),
        ..Default::default()
    })
}

#[cfg(target_os = "linux")]
pub(crate) fn sqlite_maintenance_active() -> bool {
    default_service_state_path().is_ok_and(|state| sqlite_cutover_lock_is_active(&state))
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn sqlite_maintenance_active() -> bool {
    false
}

#[cfg(target_os = "linux")]
fn sqlite_cutover_lock_is_active(state: &Path) -> bool {
    let Ok(holder) = bound_service_state_lock_holder(state) else {
        return false;
    };
    if holder.operation != "sqlite_cutover" || holder.mode != "exclusive" {
        return false;
    }
    let Ok(guard) = File::open(service_state_lock_path(state)) else {
        return false;
    };
    if !matches!(
        guard.try_lock_shared(),
        Err(std::fs::TryLockError::WouldBlock)
    ) {
        return false;
    }
    matches!(
        observe_process(holder.pid),
        ProcessObservation::Observed(identity)
            if holder.start_token.is_some() && holder.start_token == identity.start_token
    ) && bound_service_state_lock_holder(state)
        .is_ok_and(|current| current.holder_token == holder.holder_token)
}

fn service_state_lock_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(SERVICE_STATE_FILENAME);
    path.with_file_name(format!("{file_name}.lock"))
}

fn service_state_lock_holder_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(SERVICE_STATE_FILENAME);
    path.with_file_name(format!("{file_name}.lock-holder.json"))
}

fn service_state_retirement_fence_path(path: &Path) -> PathBuf {
    let file_name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{file_name}.retirement"))
}

/// Cross-process elapsed time within one boot. Attribution verifies the exact
/// process start identity before comparing timestamps. Legacy or unsupported
/// clocks remain unknown rather than reusing a frozen sidecar sample.
fn service_state_monotonic_millis() -> Option<u64> {
    #[cfg(unix)]
    {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: clock_gettime writes only to the initialized timespec.
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) } != 0 {
            return None;
        }
        u64::try_from(time.tv_sec)
            .ok()?
            .checked_mul(1000)?
            .checked_add(u64::try_from(time.tv_nsec).ok()? / 1_000_000)
    }
    #[cfg(not(unix))]
    None
}

fn current_service_state_lock_holder(
    operation: &'static str,
    mode: ServiceStateFileLockMode,
    wait: Duration,
) -> DurableServiceStateLockHolder {
    let pid = std::process::id();
    let start_token = match observe_process(pid) {
        ProcessObservation::Observed(identity) => identity.start_token,
        ProcessObservation::Missing | ProcessObservation::Failed { .. } => None,
    };
    let local_token = SERVICE_STATE_LOCK_TOKEN.fetch_add(1, Ordering::Relaxed);
    let executable_generation = format!(
        "{}:{}",
        env!("CARGO_PKG_VERSION"),
        option_env!("AGENT_BROWSER_BUILD_SOURCE_REVISION").unwrap_or("unknown")
    );
    DurableServiceStateLockHolder {
        schema_version: SERVICE_STATE_LOCK_HOLDER_SCHEMA_VERSION.to_string(),
        holder_token: format!(
            "{pid}:{}:{local_token}",
            start_token.as_deref().unwrap_or("unknown")
        ),
        pid,
        start_token,
        executable_generation,
        operation: operation.to_string(),
        mode: mode.as_str().to_string(),
        phase: "holding".to_string(),
        acquired_at_unix_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
        acquired_at_monotonic_ms: service_state_monotonic_millis(),
        wait_ms: elapsed_millis(wait),
        hold_elapsed_ms: 0,
        state_bytes: None,
        state_revision: None,
        job_count: None,
        session_count: None,
        profile_count: None,
    }
}

fn persist_durable_service_state_lock_holder(
    path: &Path,
    holder: &DurableServiceStateLockHolder,
) -> Result<(), String> {
    let payload = format!(
        "{}\n",
        serde_json::to_string_pretty(holder)
            .map_err(|error| format!("Failed to serialize Service State lock holder: {error}"))?
    );
    // Lock diagnostics expire with the process and are outside the transaction.
    let temp_path = temp_state_path(path);
    fs::write(&temp_path, payload)
        .map_err(|error| format!("Failed to stage Service State lock holder: {error}"))?;
    replace_from_temporary(&temp_path, path, "Service State lock holder")
}

fn persist_service_state_lock_token(file: &mut File, holder_token: &str) -> Result<(), String> {
    file.seek(SeekFrom::Start(0))
        .map_err(|error| format!("Failed to seek Service State lock token: {error}"))?;
    file.set_len(0)
        .map_err(|error| format!("Failed to truncate Service State lock token: {error}"))?;
    file.write_all(format!("{holder_token}\n").as_bytes())
        .map_err(|error| format!("Failed to write Service State lock token: {error}"))?;
    file.sync_data()
        .map_err(|error| format!("Failed to sync Service State lock token: {error}"))
}

fn clear_durable_service_state_lock_holder(path: &Path, holder_token: &str) {
    let current = fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<DurableServiceStateLockHolder>(&raw).ok());
    if current
        .as_ref()
        .is_some_and(|holder| holder.holder_token == holder_token)
    {
        let _ = fs::remove_file(path);
    }
}

fn bound_service_state_lock_holder(
    state_path: &Path,
) -> Result<DurableServiceStateLockHolder, &'static str> {
    let path = service_state_lock_holder_path(state_path);
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err("holder_status=unknown_missing")
        }
        Err(_) => return Err("holder_status=unknown_unreadable"),
    };
    let holder = match serde_json::from_str::<DurableServiceStateLockHolder>(&raw) {
        Ok(holder) if holder.schema_version == SERVICE_STATE_LOCK_HOLDER_SCHEMA_VERSION => holder,
        Ok(_) => return Err("holder_status=unknown_schema"),
        Err(_) => return Err("holder_status=unknown_corrupt"),
    };
    let lock_token = match fs::read_to_string(service_state_lock_path(state_path)) {
        Ok(token) if !token.trim().is_empty() => token,
        Ok(_) => return Err("holder_status=unknown_lock_token_missing"),
        Err(_) => return Err("holder_status=unknown_lock_token_unreadable"),
    };
    if lock_token.trim() != holder.holder_token {
        return Err("holder_status=unknown_token_mismatch");
    }
    Ok(holder)
}

fn durable_service_state_lock_holder_attribution(state_path: &Path) -> String {
    let holder = match bound_service_state_lock_holder(state_path) {
        Ok(holder) => holder,
        Err(reason) => return reason.to_string(),
    };
    match observe_process(holder.pid) {
        ProcessObservation::Observed(identity)
            if holder.start_token.is_some() && holder.start_token == identity.start_token =>
        {
            let hold_elapsed_ms = holder
                .acquired_at_monotonic_ms
                .zip(service_state_monotonic_millis())
                .and_then(|(acquired, now)| now.checked_sub(acquired))
                .map(|elapsed| elapsed.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            let state_bytes = holder
                .state_bytes
                .map(|value| value.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            let state_revision = holder
                .state_revision
                .map(|value| value.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            let job_count = holder
                .job_count
                .map(|value| value.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            let session_count = holder
                .session_count
                .map(|value| value.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            let profile_count = holder
                .profile_count
                .map(|value| value.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            format!(
                "holder_status=active; holder_pid={}; holder_start_token={}; holder_generation={}; holder_operation={}; holder_mode={}; holder_phase={}; holder_token={}; holder_acquired_at_unix_ms={}; holder_wait_ms={}; holder_hold_elapsed_ms={}; holder_state_bytes={}; holder_state_revision={}; holder_job_count={}; holder_session_count={}; holder_profile_count={}",
                holder.pid,
                holder.start_token.as_deref().unwrap_or("unknown"),
                holder.executable_generation,
                holder.operation,
                holder.mode,
                holder.phase,
                holder.holder_token,
                holder.acquired_at_unix_ms,
                holder.wait_ms,
                hold_elapsed_ms,
                state_bytes,
                state_revision,
                job_count,
                session_count,
                profile_count,
            )
        }
        ProcessObservation::Observed(identity)
            if holder.start_token.is_none() || identity.start_token.is_none() =>
        {
            format!(
                "holder_status=unknown_identity; holder_pid={}; holder_generation={}; holder_operation={}; holder_mode={}; holder_phase={}",
                holder.pid,
                holder.executable_generation,
                holder.operation,
                holder.mode,
                holder.phase
            )
        }
        ProcessObservation::Observed(_) => format!(
            "holder_status=stale_identity; holder_pid={}; holder_operation={}",
            holder.pid, holder.operation
        ),
        ProcessObservation::Missing => format!(
            "holder_status=stale_missing; holder_pid={}; holder_operation={}",
            holder.pid, holder.operation
        ),
        ProcessObservation::Failed { .. } => format!(
            "holder_status=unknown_observation; holder_pid={}; holder_operation={}",
            holder.pid, holder.operation
        ),
    }
}

fn acquire_service_state_file_lock(
    state_path: &Path,
    mode: ServiceStateFileLockMode,
) -> Result<ServiceStateFileGuard, String> {
    acquire_service_state_file_lock_until(
        state_path,
        mode,
        Instant::now() + DEFAULT_SERVICE_STATE_LOCK_TIMEOUT,
        "direct_file_lock",
    )
}

fn acquire_service_state_file_lock_until(
    state_path: &Path,
    mode: ServiceStateFileLockMode,
    deadline: Instant,
    operation: &'static str,
) -> Result<ServiceStateFileGuard, String> {
    let started = Instant::now();
    if let Some(parent) = state_path.parent() {
        fs::create_dir_all(parent).map_err(|err| {
            format!(
                "Failed to create service state directory {}: {}",
                parent.display(),
                err
            )
        })?;
    }
    let lock_path = service_state_lock_path(state_path);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|err| {
            format!(
                "Failed to open service state lock {}: {}",
                lock_path.display(),
                err
            )
        })?;
    loop {
        let result = match mode {
            ServiceStateFileLockMode::Shared => file.try_lock_shared(),
            ServiceStateFileLockMode::Exclusive => file.try_lock(),
        };
        match result {
            Ok(()) => {
                let wait = started.elapsed();
                let token =
                    record_service_state_lock_acquired("file", operation, mode.as_str(), wait);
                let holder = if mode == ServiceStateFileLockMode::Exclusive {
                    let holder_path = service_state_lock_holder_path(state_path);
                    let holder = current_service_state_lock_holder(operation, mode, wait);
                    if let Err(error) =
                        persist_service_state_lock_token(&mut file, &holder.holder_token)
                    {
                        record_service_state_lock_terminal(
                            "file",
                            operation,
                            mode.as_str(),
                            "holder_lock_token_write_failed",
                            wait,
                        );
                        record_service_state_lock_released(token);
                        return Err(error);
                    }
                    if persist_durable_service_state_lock_holder(&holder_path, &holder).is_ok() {
                        Some((holder_path, holder))
                    } else {
                        record_service_state_lock_terminal(
                            "file",
                            operation,
                            mode.as_str(),
                            "holder_telemetry_write_failed",
                            started.elapsed(),
                        );
                        None
                    }
                } else {
                    None
                };
                return Ok(ServiceStateFileGuard {
                    file,
                    token,
                    acquired_at: Instant::now(),
                    holder,
                });
            }
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() >= deadline => {
                record_service_state_lock_timeout(
                    "file",
                    operation,
                    mode.as_str(),
                    started.elapsed(),
                );
                let holder_attribution = match file.try_lock_shared() {
                    Err(std::fs::TryLockError::WouldBlock) => {
                        durable_service_state_lock_holder_attribution(state_path)
                    }
                    Ok(()) => {
                        let _ = file.unlock();
                        let fence_path = service_state_retirement_fence_path(state_path);
                        let retirement = OpenOptions::new()
                            .read(true)
                            .write(true)
                            .open(service_state_lock_path(&fence_path));
                        match retirement.map(|file| file.try_lock_shared()) {
                            Ok(Err(std::fs::TryLockError::WouldBlock)) => format!(
                                "{}; holder_lock_scope=retirement_fence; state_lock_mode=shared; recovery_command=agent-browser service jobs --json; recovery_action=inspect_before_retry",
                                durable_service_state_lock_holder_attribution(&fence_path)
                            ),
                            _ => "holder_status=unknown_shared_readers_or_released_race; recovery_command=agent-browser service jobs --json; recovery_action=inspect_before_retry".to_string(),
                        }
                    }
                    Err(_) => "holder_status=unknown_lock_probe".to_string(),
                };
                return Err(format!(
                    "service_state_lock_timeout: file lock; waited_ms={}; {}",
                    started.elapsed().as_millis(),
                    holder_attribution
                ));
            }
            Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(2)),
            Err(error) => {
                record_service_state_lock_terminal(
                    "file",
                    operation,
                    mode.as_str(),
                    "error",
                    started.elapsed(),
                );
                return Err(format!(
                    "Failed to acquire service state lock {}: {}",
                    lock_path.display(),
                    error
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::service_model::{
        BrowserHealth, BrowserHost, BrowserProcess, BrowserProfile, BrowserSession,
        DisplayAllocation, RemoteViewAcquisitionLease, RemoteViewHandoff, SitePolicy,
    };
    use crate::runtime_owner_transfer::{ProfileOwner, ProfileOwnerState};
    use crate::test_utils::EnvGuard;
    use std::collections::BTreeMap;

    fn unique_state_path(label: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "agent-browser-{label}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ))
            .join("state.json")
    }

    #[test]
    fn unavailable_production_inventory_preserves_readable_state_and_fences_capacity() {
        use crate::native::presentation_capacity::{
            CapacityLimitingResource, PresentationCapacityAuthority, PresentationCapacityConfig,
            PresentationRequest, PresentationSlot, PresentationSlotState, PressureAdmission,
        };
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_PRODUCTION_PRESENTATION_INVENTORY_PATH",
            "AGENT_BROWSER_PRESENTATION_PROVIDER_INVENTORY_PATH",
        ]);
        let path = unique_state_path("inventory-outage");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        guard.set(
            "AGENT_BROWSER_PRODUCTION_PRESENTATION_INVENTORY_PATH",
            path.with_file_name("missing-inventory.json")
                .to_str()
                .unwrap(),
        );
        guard.remove("AGENT_BROWSER_PRESENTATION_PROVIDER_INVENTORY_PATH");
        let mut slot = PresentationSlot::warm_idle("slot").with_binding("route", "display");
        slot.state = PresentationSlotState::Active;
        slot.browser_id = Some("incumbent".into());
        let mut initial = ServiceState::default();
        initial.presentation_capacity = Some(
            PresentationCapacityAuthority::new(
                PresentationCapacityConfig {
                    warm_minimum: 0,
                    hard_maximum: 1,
                    human_priority_reserve: 0,
                    recovery_reserve: 0,
                    max_queue_depth: 64,
                },
                vec![slot.clone()],
            )
            .unwrap(),
        );
        let bytes = serde_json::to_vec(&initial).unwrap();
        fs::write(&path, &bytes).unwrap();
        let store = JsonServiceStateStore::new(&path);
        let state = store
            .load()
            .expect("inventory outage must not disable state reads");
        assert_eq!(
            fs::read(&path).unwrap(),
            bytes,
            "read must not write custody"
        );
        let mut capacity = state.presentation_capacity.clone().unwrap();
        assert!(capacity.admission_error().is_some());
        assert_eq!(capacity.slots(), [slot]);
        assert_eq!(
            crate::native::presentation_capacity::reconcile_authoritative_bindings(
                &mut capacity,
                &state,
            ),
            0
        );
        assert_eq!(
            capacity
                .projection(PressureAdmission::admit(2))
                .pressure_admitted_maximum,
            0
        );
        assert!(
            !crate::native::presentation_capacity::binding_warnings(&capacity, &state).is_empty()
        );
        let before = capacity.clone();
        for bound in [false, true] {
            let request = PresentationRequest::recovery("recover").for_browser("incumbent");
            let decision = if bound {
                crate::native::presentation_capacity::request_bound_recovery(
                    &mut capacity,
                    request,
                    PressureAdmission::admit(2),
                    &state,
                    "route",
                    "display",
                )
            } else {
                capacity.request(request, PressureAdmission::admit(2))
            };
            assert_eq!(
                decision.limiting_resource(),
                Some(CapacityLimitingResource::InventoryAdmission)
            );
            assert_eq!(
                capacity, before,
                "refusal must not enqueue or alter custody"
            );
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn command_lock_timeout_overrides_are_independently_scoped() {
        let first = service_state_lock_timeout_override(Some(12_345)).unwrap();
        let second = service_state_lock_timeout_override(Some(23_456)).unwrap();
        let first_token = first.token;
        let second_token = second.token;

        {
            let overrides = SERVICE_STATE_COMMAND_LOCK_TIMEOUT_OVERRIDES
                .get()
                .unwrap()
                .lock()
                .unwrap();
            assert_eq!(overrides.get(&first_token), Some(&12_345));
            assert_eq!(overrides.get(&second_token), Some(&23_456));
        }

        drop(first);
        {
            let overrides = SERVICE_STATE_COMMAND_LOCK_TIMEOUT_OVERRIDES
                .get()
                .unwrap()
                .lock()
                .unwrap();
            assert!(!overrides.contains_key(&first_token));
            assert_eq!(overrides.get(&second_token), Some(&23_456));
        }

        drop(second);
        assert!(!SERVICE_STATE_COMMAND_LOCK_TIMEOUT_OVERRIDES
            .get()
            .unwrap()
            .lock()
            .unwrap()
            .contains_key(&second_token));
    }

    #[test]
    fn test_build_default_state_path_never_targets_process_home_without_explicit_escape_hatch() {
        let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME"]);
        let claimed_live_home = std::env::temp_dir().join(format!(
            "agent-browser-claimed-live-home-{}",
            std::process::id()
        ));
        guard.set("HOME", claimed_live_home.to_str().unwrap());
        guard.remove("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME");

        let state_path = default_service_state_path().unwrap();
        assert!(!state_path.starts_with(&claimed_live_home));
        assert!(state_path.starts_with(std::env::temp_dir()));
        assert!(state_path.ends_with(".agent-browser/service/state.json"));
    }

    fn runtime_owner(label: &str) -> ProfileOwner {
        ProfileOwner {
            owner_id: format!("owner-{label}"),
            profile_identity_digest: format!("{:0<64}", label),
            state: ProfileOwnerState::Ready,
            owner_generation: 1,
            browser_id: format!("browser-{label}"),
            daemon_session_route: format!("session-{label}"),
            process_instance_digest: "1".repeat(64),
            browser_family: "chrome".to_string(),
            cdp_endpoint_identity_digest: "2".repeat(64),
            target_set_digest: "3".repeat(64),
            pending_transfer: None,
            last_transition: None,
        }
    }

    fn runtime_registry(label: &str) -> RuntimeOwnerRegistry {
        let owner = runtime_owner(label);
        let mut registry = RuntimeOwnerRegistry::from_owner(owner.clone());
        crate::runtime_owner_transfer::edit_registry_fixture(&mut registry)
            .lifecycle_rows
            .insert(
                owner.browser_id.clone(),
                RuntimeLifecycleRecord {
                    logical_browser_id: owner.browser_id,
                    profile_identity_digest: owner.profile_identity_digest,
                    owner_generation: owner.owner_generation,
                    ..RuntimeLifecycleRecord::default()
                },
            );
        registry
    }

    #[test]
    fn managed_native_focus_retains_current_profile_policy_without_loading_jobs() {
        let path = unique_state_path("native-focus-policy");
        let repo = LockedServiceStateRepository::new(JsonServiceStateStore::new(&path));
        let state = production_scale_state();
        repo.store.save(&state).unwrap();
        let command = serde_json::json!({"action":"view_focus","operatorFocus":true,"browserId":"browser:owned"});
        let current = repo.load_snapshot().unwrap();
        let selected = repo.load_operator_focus_context(&command).unwrap();
        for (id, profile) in &current.profiles {
            assert_eq!(selected.profiles[id].access_policy, profile.access_policy);
        }
        assert!(!current.jobs.is_empty());
        assert!(selected.jobs.is_empty());
        // Legacy policy derives from session ownership. An unversioned source
        // must follow the canonical migration before authorization.
        fs::write(
            &path,
            serde_json::json!({"profiles":{"legacy":{"id":"legacy"}}}).to_string(),
        )
        .unwrap();
        let legacy = repo.load_operator_focus_context(&command).unwrap();
        assert!(legacy.profiles["legacy"].access_policy.is_some());
        assert_eq!(
            legacy.profiles["legacy"].access_policy,
            repo.load_snapshot().unwrap().profiles["legacy"].access_policy
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn missing_state_file_loads_default_state() {
        let store = JsonServiceStateStore::new(unique_state_path("missing-service-state"));

        let state = store.load().expect("missing state should load default");

        assert_eq!(state, ServiceState::default());
    }

    #[test]
    fn clearing_an_already_recovered_transaction_is_idempotent() {
        let path = unique_state_path("already-recovered-service-state-transaction");
        let transaction_path = service_state_transaction_path(&path);

        clear_service_state_transaction(&transaction_path)
            .expect("a transaction recovered by another process should already be clear");

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn save_and_load_round_trips_service_state() {
        let path = unique_state_path("round-trip-service-state");
        let store = JsonServiceStateStore::new(&path);
        let state = ServiceState {
            browsers: BTreeMap::from([(
                "browser-1".to_string(),
                BrowserProcess {
                    id: "browser-1".to_string(),
                    host: BrowserHost::DockerHeaded,
                    health: BrowserHealth::Ready,
                    ..BrowserProcess::default()
                },
            )]),
            site_policies: BTreeMap::from([(
                "google".to_string(),
                SitePolicy {
                    id: "google".to_string(),
                    origin_pattern: "https://accounts.google.com".to_string(),
                    manual_login_preferred: true,
                    ..SitePolicy::default()
                },
            )]),
            ..ServiceState::default()
        };

        store.save(&state).expect("state should save");
        let loaded = store.load().expect("state should load");

        assert_eq!(loaded.browsers, state.browsers);
        assert_eq!(
            loaded.site_policies["google"].origin_pattern,
            "https://accounts.google.com"
        );
        assert_eq!(
            loaded.site_policy_source("google"),
            Some(super::super::service_model::ServiceEntitySource::PersistedState)
        );
        assert_eq!(
            loaded.site_policy_source("microsoft"),
            Some(super::super::service_model::ServiceEntitySource::Builtin)
        );
        assert_eq!(store.path(), path.as_path());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn persisted_revision_probe_matches_full_state_and_rejects_invalid_json() {
        let path = unique_state_path("persisted-revision-probe");
        let store = JsonServiceStateStore::new(&path);
        let state = ServiceState {
            state_revision: 73,
            jobs: BTreeMap::from([(
                "retained-job".to_string(),
                crate::native::service_model::ServiceJob {
                    id: "retained-job".to_string(),
                    action: "reconcile".to_string(),
                    result: Some(serde_json::json!({ "payload": "x".repeat(4096) })),
                    ..crate::native::service_model::ServiceJob::default()
                },
            )]),
            ..ServiceState::default()
        };
        store.save(&state).expect("state should save");

        assert_eq!(
            store
                .load_revision_without_recovery()
                .expect("revision probe should read current state"),
            store
                .load_without_recovery()
                .expect("full state should remain readable")
                .state_revision
        );

        fs::write(&path, b"{ invalid json")
            .expect("invalid revision-probe fixture should be written");
        let error = store
            .load_revision_without_recovery()
            .expect_err("invalid state must not yield a revision");
        assert!(error.starts_with("Invalid service state JSON "), "{error}");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn large_remote_view_lease_state_round_trips_on_a_constrained_tokio_worker() {
        let path = unique_state_path("large-remote-view-lease-state");
        let store = JsonServiceStateStore::new(&path);
        let nested_readiness = serde_json::json!({
            "state": "pending",
            "evidence": {
                "route": {
                    "display": {
                        "probe": {
                            "attempts": [{
                                "result": {
                                    "details": {
                                        "message": "synthetic bounded fixture"
                                    }
                                }
                            }]
                        }
                    }
                }
            }
        });
        let remote_view_acquisition_leases = (0..640)
            .map(|index| {
                let id = format!("lease-{index}");
                (
                    id.clone(),
                    RemoteViewAcquisitionLease {
                        id,
                        browser_id: "browser-1".to_string(),
                        session_id: "session-1".to_string(),
                        route_id: "route-1".to_string(),
                        display_allocation_id: "display-1".to_string(),
                        previous_display_allocation: Some(DisplayAllocation {
                            id: "display-1".to_string(),
                            readiness: Some(nested_readiness.clone()),
                            ..DisplayAllocation::default()
                        }),
                        ..RemoteViewAcquisitionLease::default()
                    },
                )
            })
            .collect();
        store
            .save(&ServiceState {
                remote_view_acquisition_leases,
                ..ServiceState::default()
            })
            .expect("large fixture should save");
        let embedded = serde_json::from_str::<serde_json::Value>(
            &fs::read_to_string(&path).expect("large fixture JSON should be readable"),
        )
        .expect("large fixture JSON should parse as a value");

        let runtime =
            crate::native::daemon::build_runtime(1).expect("fixture daemon runtime should build");
        let (decoded, loaded, revision) = runtime.block_on(async move {
            tokio::spawn(async move {
                let decoded = decode_service_state_value(&embedded);
                let result = store.load();
                if let Ok(state) = result.as_ref() {
                    store
                        .save(state)
                        .expect("large service state should save from a constrained worker");
                }
                let revision = store.load_revision_without_recovery();
                (decoded, result, revision)
            })
            .await
            .expect("service-state loader task should not crash")
        });

        let decoded = decoded.expect("large embedded fixture should decode");
        let loaded = loaded.expect("large fixture should load from disk");

        assert_eq!(decoded.remote_view_acquisition_leases.len(), 640);
        assert_eq!(loaded.remote_view_acquisition_leases.len(), 640);
        assert_eq!(
            revision.expect("revision probe should use its bounded JSON stack"),
            loaded.state_revision
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn locked_repository_mutates_and_loads_snapshot() {
        let path = unique_state_path("repository-service-state");
        let repository = LockedServiceStateRepository::new(JsonServiceStateStore::new(&path));

        let result = repository
            .mutate(|state| {
                state.browsers.insert(
                    "browser-1".to_string(),
                    BrowserProcess {
                        id: "browser-1".to_string(),
                        host: BrowserHost::LocalHeaded,
                        health: BrowserHealth::Ready,
                        ..BrowserProcess::default()
                    },
                );
                Ok("mutated")
            })
            .expect("repository mutation should save");

        let state = repository
            .load_snapshot()
            .expect("repository snapshot should load");

        assert_eq!(result, "mutated");
        assert_eq!(state.browsers["browser-1"].health, BrowserHealth::Ready);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn service_state_file_lock_excludes_an_independent_writer() {
        let path = unique_state_path("cross-process-service-state-lock");
        let first = acquire_service_state_file_lock(&path, ServiceStateFileLockMode::Exclusive)
            .expect("first writer should acquire the service-state lock");
        let lock_path = service_state_lock_path(&path);
        let second = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_path)
            .expect("second writer should open the stable lock file");

        let error = second
            .try_lock()
            .expect_err("an independent writer must not enter while the lock is held");

        assert!(matches!(error, std::fs::TryLockError::WouldBlock));
        drop(first);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn route_repository_lock_acquisition_is_bounded() {
        let path = unique_state_path("bounded-service-state-lock");
        let held = acquire_service_state_file_lock(&path, ServiceStateFileLockMode::Exclusive)
            .expect("fixture should hold the service-state lock");
        let repository = LockedServiceStateRepository::new(JsonServiceStateStore::new(&path));
        let timeouts_before = service_state_lock_diagnostics().counters.file_timeouts;

        let started = Instant::now();
        let error = repository
            .load_snapshot_with_lock_timeout(Duration::from_millis(10))
            .expect_err("repository must not wait indefinitely for the file lock");

        assert!(error.contains("service_state_lock_timeout"));
        assert!(started.elapsed() < Duration::from_secs(1));
        let diagnostics = service_state_lock_diagnostics();
        assert!(diagnostics.counters.file_timeouts > timeouts_before);
        assert!(diagnostics.recent.iter().any(|activity| {
            activity.lock_kind == "file"
                && activity.operation == "snapshot"
                && activity.phase == "timeout"
                && activity.hold_ms.is_none()
        }));
        drop(held);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn stable_snapshot_readers_share_the_service_state_file_lock() {
        let path = unique_state_path("shared-service-state-snapshot-lock");
        let store = JsonServiceStateStore::new(&path);
        store
            .save(&ServiceState::default())
            .expect("fixture state should save");
        let first_reader = acquire_service_state_file_lock(&path, ServiceStateFileLockMode::Shared)
            .expect("first snapshot reader should acquire the shared lock");
        let repository = LockedServiceStateRepository::new(store);

        let snapshot = repository
            .load_snapshot_with_lock_timeout(Duration::from_millis(20))
            .expect("a stable snapshot reader should not exclude another reader");

        assert!(snapshot.jobs.is_empty());
        drop(first_reader);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn stable_snapshot_reader_does_not_wait_for_the_process_mutation_mutex() {
        let path = unique_state_path("snapshot-with-process-mutation-mutex-held");
        let store = JsonServiceStateStore::new(&path);
        store
            .save(&ServiceState::default())
            .expect("fixture state should save");
        let lock = SERVICE_STATE_MUTATION_LOCK.get_or_init(|| Mutex::new(()));
        let process_guard = lock
            .lock()
            .expect("fixture should hold the process mutation mutex");
        let repository = LockedServiceStateRepository::new(store);

        let snapshot = repository
            .load_snapshot_with_lock_timeout(Duration::from_millis(20))
            .expect("stable snapshot reads should not use the mutation mutex");

        assert!(snapshot.jobs.is_empty());
        drop(process_guard);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn process_mutation_holder_metadata_clears_when_guard_drops() {
        let lock = SERVICE_STATE_MUTATION_LOCK.get_or_init(|| Mutex::new(()));
        let guard = acquire_service_state_process_lock(
            lock,
            Instant::now() + Duration::from_millis(20),
            "fixture_mutation",
        )
        .expect("fixture mutation should acquire the process mutex");
        assert_eq!(
            *SERVICE_STATE_ACTIVE_MUTATION
                .get_or_init(|| Mutex::new(None))
                .lock()
                .expect("holder metadata should remain readable"),
            Some("fixture_mutation")
        );

        drop(guard);

        assert_eq!(
            *SERVICE_STATE_ACTIVE_MUTATION
                .get_or_init(|| Mutex::new(None))
                .lock()
                .expect("holder metadata should remain readable"),
            None
        );
    }

    #[test]
    fn service_state_lock_diagnostics_track_active_and_released_file_holds() {
        let path = unique_state_path("service-state-file-lock-telemetry");
        let guard = acquire_service_state_file_lock_until(
            &path,
            ServiceStateFileLockMode::Exclusive,
            Instant::now() + Duration::from_millis(20),
            "telemetry_file_fixture",
        )
        .expect("fixture file lock should be acquired");

        let active = service_state_lock_diagnostics();
        assert!(active.active.iter().any(|activity| {
            activity.lock_kind == "file"
                && activity.operation == "telemetry_file_fixture"
                && activity.phase == "holding"
                && activity.mode == "exclusive"
        }));

        drop(guard);

        let released = service_state_lock_diagnostics();
        assert!(!released
            .active
            .iter()
            .any(|activity| activity.operation == "telemetry_file_fixture"));
        assert!(released.recent.iter().any(|activity| {
            activity.operation == "telemetry_file_fixture"
                && activity.phase == "released"
                && activity.hold_ms.is_some()
        }));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn durable_holder_records_safe_timing_and_coarse_state_summary_only() {
        let path = unique_state_path("service-state-durable-holder-summary");
        let mut state = ServiceState::default();
        state.jobs.insert(
            "private-job-marker".to_string(),
            crate::native::service_model::ServiceJob {
                id: "private-job-marker".to_string(),
                result: Some(serde_json::json!({
                    "url": "https://private.example.invalid/secret"
                })),
                ..crate::native::service_model::ServiceJob::default()
            },
        );
        state.sessions.insert(
            "private-session-marker".to_string(),
            BrowserSession {
                id: "private-session-marker".to_string(),
                ..BrowserSession::default()
            },
        );
        state.profiles.insert(
            "private-profile-marker".to_string(),
            BrowserProfile {
                id: "private-profile-marker".to_string(),
                name: "private-profile-marker".to_string(),
                user_data_dir: Some("/private/profile/path".to_string()),
                ..BrowserProfile::default()
            },
        );

        let mut guard = acquire_service_state_file_lock_until(
            &path,
            ServiceStateFileLockMode::Exclusive,
            Instant::now() + Duration::from_millis(20),
            "durable_holder_summary_fixture",
        )
        .expect("fixture file lock should be acquired");
        guard.set_state_summary(&state, Some(9_642_672));
        guard.set_phase("commit_prepared");

        let holder_path = service_state_lock_holder_path(&path);
        let raw = fs::read_to_string(&holder_path).expect("holder sidecar should be readable");
        let holder: DurableServiceStateLockHolder =
            serde_json::from_str(&raw).expect("holder sidecar should be valid JSON");
        assert_eq!(holder.state_bytes, Some(9_642_672));
        assert_eq!(holder.state_revision, Some(0));
        assert_eq!(holder.job_count, Some(1));
        assert_eq!(holder.session_count, Some(1));
        assert_eq!(holder.profile_count, Some(1));
        assert_eq!(holder.phase, "commit_prepared");
        for private_marker in [
            "private-job-marker",
            "private-session-marker",
            "private-profile-marker",
            "private.example.invalid",
            "/private/profile/path",
        ] {
            assert!(
                !raw.contains(private_marker),
                "leaked {private_marker}: {raw}"
            );
        }

        drop(guard);
        assert!(!holder_path.exists());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn process_lock_diagnostics_cleanup_and_recover_after_unwind() {
        let lock = Box::leak(Box::new(Mutex::new(())));
        let panic_result = std::panic::catch_unwind(|| {
            let _guard = acquire_service_state_process_lock(
                lock,
                Instant::now() + Duration::from_millis(20),
                "telemetry_unwind_fixture",
            )
            .expect("fixture process lock should be acquired");
            panic!("intentional lock-guard unwind");
        });
        assert!(panic_result.is_err());
        assert!(!service_state_lock_diagnostics()
            .active
            .iter()
            .any(|activity| activity.operation == "telemetry_unwind_fixture"));

        let recoveries_before = service_state_lock_diagnostics()
            .counters
            .process_poison_recoveries;
        let recovered = acquire_service_state_process_lock(
            lock,
            Instant::now() + Duration::from_millis(20),
            "telemetry_poison_recovery_fixture",
        )
        .expect("a poisoned process mutex should be safely recovered");
        drop(recovered);
        let diagnostics = service_state_lock_diagnostics();
        assert!(diagnostics.counters.process_poison_recoveries > recoveries_before);
        assert!(diagnostics.recent.iter().any(|activity| {
            activity.operation == "telemetry_poison_recovery_fixture"
                && activity.phase == "released"
        }));
    }

    #[test]
    fn process_lock_timeout_is_recorded_without_a_false_active_contender() {
        let lock = Box::leak(Box::new(Mutex::new(())));
        let held = lock.lock().expect("fixture should hold the process mutex");
        let timeouts_before = service_state_lock_diagnostics().counters.process_timeouts;

        let error = match acquire_service_state_process_lock(
            lock,
            Instant::now() + Duration::from_millis(10),
            "telemetry_process_timeout_fixture",
        ) {
            Ok(_) => panic!("contender should time out before mutation entry"),
            Err(error) => error,
        };
        assert!(error.starts_with("service_state_lock_timeout: process mutation lock"));
        let diagnostics = service_state_lock_diagnostics();
        assert!(diagnostics.counters.process_timeouts > timeouts_before);
        assert!(!diagnostics
            .active
            .iter()
            .any(|activity| activity.operation == "telemetry_process_timeout_fixture"));
        assert!(diagnostics.recent.iter().any(|activity| {
            activity.lock_kind == "process"
                && activity.operation == "telemetry_process_timeout_fixture"
                && activity.phase == "timeout"
                && activity.hold_ms.is_none()
        }));
        drop(held);
    }

    #[test]
    fn file_lock_diagnostics_cleanup_after_early_return() {
        fn acquire_and_return(path: &Path) -> Result<(), &'static str> {
            let _guard = acquire_service_state_file_lock_until(
                path,
                ServiceStateFileLockMode::Shared,
                Instant::now() + Duration::from_millis(20),
                "telemetry_early_return_fixture",
            )
            .expect("fixture file lock should be acquired");
            Err("cancelled")
        }

        let path = unique_state_path("service-state-lock-early-return");
        assert_eq!(acquire_and_return(&path), Err("cancelled"));
        let diagnostics = service_state_lock_diagnostics();
        assert!(!diagnostics
            .active
            .iter()
            .any(|activity| activity.operation == "telemetry_early_return_fixture"));
        assert!(diagnostics.recent.iter().any(|activity| {
            activity.operation == "telemetry_early_return_fixture" && activity.phase == "released"
        }));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn service_state_lock_diagnostics_are_bounded() {
        for _ in 0..(SERVICE_STATE_LOCK_RECENT_CAPACITY + 5) {
            record_service_state_lock_terminal(
                "process",
                "telemetry_capacity_fixture",
                "exclusive",
                "error",
                Duration::from_millis(1),
            );
        }

        let diagnostics = service_state_lock_diagnostics();
        assert_eq!(
            diagnostics.recent_capacity,
            SERVICE_STATE_LOCK_RECENT_CAPACITY
        );
        assert_eq!(diagnostics.recent.len(), SERVICE_STATE_LOCK_RECENT_CAPACITY);
    }

    #[test]
    fn json_backed_persistence_does_not_hold_the_process_mutation_mutex() {
        struct BlockingSaveStore {
            path: PathBuf,
            save_entered: Arc<std::sync::Barrier>,
            save_release: Arc<std::sync::Barrier>,
        }

        impl ServiceStateStore for BlockingSaveStore {
            fn load(&self) -> Result<ServiceState, String> {
                Ok(ServiceState::default())
            }

            fn save(&self, _state: &ServiceState) -> Result<(), String> {
                self.save_entered.wait();
                self.save_release.wait();
                Ok(())
            }

            fn state_path(&self) -> Option<&Path> {
                Some(&self.path)
            }
        }

        let path = unique_state_path("blocking-save-process-mutex");
        let save_entered = Arc::new(std::sync::Barrier::new(2));
        let save_release = Arc::new(std::sync::Barrier::new(2));
        let repository = LockedServiceStateRepository::new(BlockingSaveStore {
            path: path.clone(),
            save_entered: Arc::clone(&save_entered),
            save_release: Arc::clone(&save_release),
        });
        let mutation = std::thread::spawn(move || repository.mutate(|_| Ok(())));

        save_entered.wait();
        let process_lock_available = SERVICE_STATE_MUTATION_LOCK
            .get_or_init(|| Mutex::new(()))
            .try_lock()
            .is_ok();
        save_release.wait();

        mutation
            .join()
            .expect("mutation thread should not panic")
            .expect("mutation should finish after save is released");
        assert!(
            process_lock_available,
            "durable serialization and commit must not retain the process mutex"
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn prepared_noop_mutation_does_not_advance_service_state_revision() {
        let path = unique_state_path("prepared-noop-revision");
        let store = JsonServiceStateStore::new(&path);
        let mut fixture = ServiceState::default();
        fixture.state_revision = 41;
        store.save(&fixture).expect("fixture should save");
        let repository = LockedServiceStateRepository::new(store);
        let before = repository
            .load_snapshot()
            .expect("baseline state should be readable");

        let result = repository
            .mutate(|_state| Ok("unchanged"))
            .expect("no-op mutation should succeed");
        let persisted = repository
            .load_snapshot()
            .expect("persisted state should remain readable");

        assert_eq!(result, "unchanged");
        assert_eq!(persisted.state_revision, 41);
        assert_eq!(persisted, before);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn prepared_noop_mutation_replays_after_concurrent_revision_change() {
        struct StaleNoopStore {
            path: PathBuf,
            state: Arc<Mutex<ServiceState>>,
            load_count: Arc<std::sync::atomic::AtomicUsize>,
        }

        impl ServiceStateStore for StaleNoopStore {
            fn load(&self) -> Result<ServiceState, String> {
                self.load_without_recovery()
            }

            fn load_without_recovery(&self) -> Result<ServiceState, String> {
                let load_index = self
                    .load_count
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut state = self.state.lock().unwrap();
                if load_index == 1 {
                    state.state_revision += 1;
                }
                Ok(state.clone())
            }

            fn save(&self, _state: &ServiceState) -> Result<(), String> {
                Err("unexpected_noop_save".to_string())
            }

            fn state_path(&self) -> Option<&Path> {
                Some(&self.path)
            }

            fn supports_prepared_save(&self) -> bool {
                true
            }

            fn prepare_save(
                &self,
                _state: &ServiceState,
            ) -> Result<Option<ServiceStateTransaction>, String> {
                Err("unexpected_noop_prepare".to_string())
            }

            fn save_prepared(&self, _transaction: &ServiceStateTransaction) -> Result<(), String> {
                Err("unexpected_noop_commit".to_string())
            }
        }

        let path = unique_state_path("prepared-stale-noop-replay");
        let mut initial = ServiceState::default();
        initial.state_revision = 7;
        let state = Arc::new(Mutex::new(initial));
        let load_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let repository = LockedServiceStateRepository::new(StaleNoopStore {
            path: path.clone(),
            state: Arc::clone(&state),
            load_count: Arc::clone(&load_count),
        });
        let mutator_count = std::sync::atomic::AtomicUsize::new(0);

        repository
            .mutate(|_state| {
                mutator_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            })
            .expect("no-op mutation should replay from the newer revision");

        assert_eq!(mutator_count.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(load_count.load(std::sync::atomic::Ordering::SeqCst), 3);
        assert_eq!(state.lock().unwrap().state_revision, 8);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn prepared_mutation_converges_after_two_adjacent_revision_changes() {
        struct TwiceStalePreparedStore {
            path: PathBuf,
            state: Arc<Mutex<ServiceState>>,
            load_count: Arc<std::sync::atomic::AtomicUsize>,
            commit_count: Arc<std::sync::atomic::AtomicUsize>,
        }

        impl ServiceStateStore for TwiceStalePreparedStore {
            fn load(&self) -> Result<ServiceState, String> {
                self.load_without_recovery()
            }

            fn load_without_recovery(&self) -> Result<ServiceState, String> {
                let load_index = self
                    .load_count
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut state = self.state.lock().unwrap();
                // The baseline performs optimistic baseline and commit loads at
                // indices 0 and 1, then 2 and 3. Both commit loads lose an
                // adjacent revision race. The repaired replay replaces the
                // second optimistic pair with one exclusive load at index 2.
                if matches!(load_index, 1 | 3) {
                    state.state_revision += 1;
                }
                Ok(state.clone())
            }

            fn save(&self, _state: &ServiceState) -> Result<(), String> {
                Err("unexpected_unprepared_save".to_string())
            }

            fn state_path(&self) -> Option<&Path> {
                Some(&self.path)
            }

            fn supports_prepared_save(&self) -> bool {
                true
            }

            fn prepare_save(
                &self,
                state: &ServiceState,
            ) -> Result<Option<ServiceStateTransaction>, String> {
                Ok(Some(ServiceStateTransaction {
                    prepared_journal: None,
                    #[cfg(target_os = "linux")]
                    sqlite: None,
                    state_payload: serde_json::to_string(state).unwrap(),
                    handoff_payload: String::new(),
                    owner_registry_payload: None,
                    lifecycle_registry_payload: None,
                }))
            }

            fn save_prepared(&self, transaction: &ServiceStateTransaction) -> Result<(), String> {
                self.commit_count
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                *self.state.lock().unwrap() =
                    serde_json::from_str(&transaction.state_payload).unwrap();
                Ok(())
            }
        }

        let path = unique_state_path("prepared-twice-stale-convergence");
        let state = Arc::new(Mutex::new(ServiceState::default()));
        let load_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let commit_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let repository = LockedServiceStateRepository::new(TwiceStalePreparedStore {
            path: path.clone(),
            state: Arc::clone(&state),
            load_count: Arc::clone(&load_count),
            commit_count: Arc::clone(&commit_count),
        });
        let mutator_count = std::sync::atomic::AtomicUsize::new(0);

        let result = repository
            .mutate(|candidate| {
                mutator_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                candidate.jobs.insert(
                    "authentication-observation".to_string(),
                    crate::native::service_model::ServiceJob {
                        id: "authentication-observation".to_string(),
                        action: "service_authentication_run_resume".to_string(),
                        ..crate::native::service_model::ServiceJob::default()
                    },
                );
                Ok("recorded")
            })
            .expect("a pure mutation should converge after repeated adjacent writers");

        let state = state.lock().unwrap();
        assert_eq!(result, "recorded");
        assert_eq!(mutator_count.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(load_count.load(std::sync::atomic::Ordering::SeqCst), 3);
        assert_eq!(commit_count.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(state.state_revision, 2);
        assert_eq!(
            state
                .jobs
                .keys()
                .filter(|id| id.as_str() == "authentication-observation")
                .count(),
            1
        );
        assert!(service_state_lock_diagnostics()
            .recent
            .iter()
            .any(|activity| activity.operation == "prepared_contended_commit"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn prepared_transactions_serialize_competing_writers_before_commit() {
        struct BlockingPreparedStore {
            path: PathBuf,
            state: Arc<Mutex<ServiceState>>,
            prepare_entered: Arc<std::sync::Barrier>,
            prepare_release: Arc<std::sync::Barrier>,
            block_first_prepare: Arc<std::sync::atomic::AtomicBool>,
        }

        impl ServiceStateStore for BlockingPreparedStore {
            fn load(&self) -> Result<ServiceState, String> {
                Ok(self.state.lock().unwrap().clone())
            }

            fn load_without_recovery(&self) -> Result<ServiceState, String> {
                self.load()
            }

            fn save(&self, _state: &ServiceState) -> Result<(), String> {
                Err("unexpected_unprepared_save".to_string())
            }

            fn state_path(&self) -> Option<&Path> {
                Some(&self.path)
            }

            fn supports_prepared_save(&self) -> bool {
                true
            }

            fn prepare_save(
                &self,
                state: &ServiceState,
            ) -> Result<Option<ServiceStateTransaction>, String> {
                if self
                    .block_first_prepare
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    self.prepare_entered.wait();
                    self.prepare_release.wait();
                }
                Ok(Some(ServiceStateTransaction {
                    prepared_journal: None,
                    #[cfg(target_os = "linux")]
                    sqlite: None,
                    state_payload: serde_json::to_string(state).unwrap(),
                    handoff_payload: String::new(),
                    owner_registry_payload: None,
                    lifecycle_registry_payload: None,
                }))
            }

            fn save_prepared(&self, transaction: &ServiceStateTransaction) -> Result<(), String> {
                *self.state.lock().unwrap() =
                    serde_json::from_str(&transaction.state_payload).unwrap();
                Ok(())
            }
        }

        let path = unique_state_path("serialized-prepared-transaction");
        let state = Arc::new(Mutex::new(ServiceState::default()));
        let prepare_entered = Arc::new(std::sync::Barrier::new(2));
        let prepare_release = Arc::new(std::sync::Barrier::new(2));
        let block_first_prepare = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let first_repository = LockedServiceStateRepository::new(BlockingPreparedStore {
            path: path.clone(),
            state: Arc::clone(&state),
            prepare_entered: Arc::clone(&prepare_entered),
            prepare_release: Arc::clone(&prepare_release),
            block_first_prepare: Arc::clone(&block_first_prepare),
        });
        let second_repository = LockedServiceStateRepository::new(BlockingPreparedStore {
            path: path.clone(),
            state: Arc::clone(&state),
            prepare_entered: Arc::clone(&prepare_entered),
            prepare_release: Arc::clone(&prepare_release),
            block_first_prepare,
        });
        let first = std::thread::spawn(move || {
            first_repository.mutate(|state| {
                state.jobs.insert(
                    "first".to_string(),
                    crate::native::service_model::ServiceJob::default(),
                );
                Ok(())
            })
        });

        prepare_entered.wait();
        let second = std::thread::spawn(move || {
            second_repository.mutate(|state| {
                state.jobs.insert(
                    "second".to_string(),
                    crate::native::service_model::ServiceJob::default(),
                );
                Ok(())
            })
        });
        prepare_release.wait();

        first.join().unwrap().unwrap();
        second.join().unwrap().unwrap();
        let state = state.lock().unwrap();
        assert_eq!(state.state_revision, 2);
        assert!(state.jobs.contains_key("first"));
        assert!(state.jobs.contains_key("second"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn realistic_state_mixed_burst_has_no_lock_timeouts_or_duplicate_effects() {
        const READER_COUNT: usize = 6;
        const WRITER_COUNT: usize = 2;
        const MINIMUM_FIXTURE_BYTES: usize = 2_900_000;

        let path = unique_state_path("realistic-mixed-service-state-burst");
        let store = JsonServiceStateStore::new(&path);
        let mut fixture = ServiceState::default();
        let payload = "x".repeat(20_000);
        for index in 0..150 {
            let id = format!("retained-job-{index:03}");
            fixture.jobs.insert(
                id.clone(),
                crate::native::service_model::ServiceJob {
                    id,
                    action: ["launch", "remote_view_open", "tab_new", "viewport"][index % 4]
                        .to_string(),
                    result: Some(serde_json::json!({ "boundedFixturePayload": payload.clone() })),
                    ..crate::native::service_model::ServiceJob::default()
                },
            );
        }
        store.save(&fixture).expect("realistic fixture should save");
        let fixture_bytes = fs::metadata(&path)
            .expect("realistic fixture should exist")
            .len() as usize;
        assert!(
            fixture_bytes >= MINIMUM_FIXTURE_BYTES,
            "fixture was {fixture_bytes} bytes"
        );

        let start = Arc::new(std::sync::Barrier::new(READER_COUNT + WRITER_COUNT + 1));
        let lock_timeout_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let duplicate_effect_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut workers = Vec::new();
        for _ in 0..READER_COUNT {
            let path = path.clone();
            let start = Arc::clone(&start);
            let lock_timeout_count = Arc::clone(&lock_timeout_count);
            workers.push(std::thread::spawn(move || {
                start.wait();
                let repository =
                    LockedServiceStateRepository::new(JsonServiceStateStore::new(path));
                if let Err(error) = repository.load_snapshot() {
                    if error.starts_with("service_state_lock_timeout:") {
                        lock_timeout_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                    return Err(error);
                }
                Ok(())
            }));
        }
        for writer_index in 0..WRITER_COUNT {
            let path = path.clone();
            let start = Arc::clone(&start);
            let duplicate_effect_count = Arc::clone(&duplicate_effect_count);
            workers.push(std::thread::spawn(move || {
                start.wait();
                let repository =
                    LockedServiceStateRepository::new(JsonServiceStateStore::new(path));
                let effect_id = format!("burst-effect-{writer_index}");
                repository.mutate(|state| {
                    if state.jobs.contains_key(&effect_id) {
                        duplicate_effect_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        return Ok(());
                    }
                    state.jobs.insert(
                        effect_id.clone(),
                        crate::native::service_model::ServiceJob {
                            id: effect_id.clone(),
                            action: if writer_index == 0 {
                                "tab_new".to_string()
                            } else {
                                "remote_view_open".to_string()
                            },
                            ..crate::native::service_model::ServiceJob::default()
                        },
                    );
                    Ok(())
                })
            }));
        }

        let started = Instant::now();
        start.wait();
        for worker in workers {
            worker
                .join()
                .expect("burst worker should not panic")
                .expect("burst worker should finish with a classified outcome");
        }
        assert_eq!(
            lock_timeout_count.load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        assert_eq!(
            duplicate_effect_count.load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        let final_state = store.load().expect("final burst state should load");
        assert_eq!(final_state.state_revision, WRITER_COUNT as u64);
        assert!(final_state.jobs.contains_key("burst-effect-0"));
        assert!(final_state.jobs.contains_key("burst-effect-1"));
        let elapsed = started.elapsed();
        let diagnostics = service_state_lock_diagnostics();
        let mut hold_samples = diagnostics
            .recent
            .iter()
            .filter_map(|activity| activity.hold_ms)
            .collect::<Vec<_>>();
        hold_samples.sort_unstable();
        let p95_index = hold_samples
            .len()
            .saturating_mul(95)
            .div_ceil(100)
            .saturating_sub(1);
        let hold_p95_ms = hold_samples.get(p95_index).copied().unwrap_or_default();
        let hold_max_ms = hold_samples.last().copied().unwrap_or_default();
        eprintln!(
            "service_state_burst_receipt fixture_bytes={fixture_bytes} readers={READER_COUNT} writers={WRITER_COUNT} lock_timeouts=0 duplicate_effects=0 elapsed_ms={} lock_hold_samples={} lock_hold_p95_ms={hold_p95_ms} lock_hold_max_ms={hold_max_ms}",
            elapsed.as_millis(),
            hold_samples.len(),
        );
        assert!(hold_p95_ms < elapsed_millis(DEFAULT_SERVICE_STATE_LOCK_TIMEOUT));
        assert!(hold_max_ms < elapsed_millis(DEFAULT_SERVICE_STATE_LOCK_TIMEOUT));
        assert!(elapsed < Duration::from_secs(10));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    fn production_scale_state() -> ServiceState {
        let mut state = ServiceState::default();
        let payload = "x".repeat(45_000);
        for index in 0..200 {
            let id = format!("retained-job-{index:03}");
            state.jobs.insert(
                id.clone(),
                crate::native::service_model::ServiceJob {
                    id,
                    action: ["launch", "snapshot", "click", "tab_new"][index % 4].to_string(),
                    result: Some(serde_json::json!({ "boundedFixturePayload": payload.clone() })),
                    ..crate::native::service_model::ServiceJob::default()
                },
            );
        }
        for index in 0..261 {
            let id = format!("retained-session-{index:03}");
            state.sessions.insert(
                id.clone(),
                BrowserSession {
                    id,
                    ..BrowserSession::default()
                },
            );
        }
        for index in 0..91 {
            let id = format!("retained-profile-{index:03}");
            state.profiles.insert(
                id.clone(),
                BrowserProfile {
                    id: id.clone(),
                    name: id,
                    ..BrowserProfile::default()
                },
            );
        }
        state.unknown_fields.insert(
            "futureSyntheticAuthorityMetadata".to_string(),
            serde_json::json!({ "opaqueRevision": 7, "interpreted": false }),
        );
        state
    }

    fn production_scale_repository(
        path: PathBuf,
    ) -> LockedServiceStateRepository<JsonServiceStateStore> {
        #[cfg(target_os = "linux")]
        if path.is_dir() {
            return LockedServiceStateRepository::for_installation(path)
                .expect("selected production-scale store should reopen");
        }
        LockedServiceStateRepository::new(JsonServiceStateStore::new(path))
    }

    #[test]
    fn production_scale_mutation_helper() {
        let Some(state_path) = std::env::var_os("AGENT_BROWSER_TEST_PRODUCTION_SCALE_STATE_PATH")
        else {
            return;
        };
        let outcome_path = PathBuf::from(
            std::env::var_os("AGENT_BROWSER_TEST_PRODUCTION_SCALE_OUTCOME_PATH")
                .expect("production-scale helper outcome path should be supplied"),
        );
        let repository = production_scale_repository(PathBuf::from(state_path));
        let effect_id = std::env::var("AGENT_BROWSER_TEST_PRODUCTION_SCALE_EFFECT_ID")
            .unwrap_or_else(|_| "slow-preparation-effect".to_string());
        let mut mutator_invocations = 0_u64;
        let outcome = repository.mutate(|state| {
            mutator_invocations += 1;
            state.jobs.insert(
                effect_id.clone(),
                crate::native::service_model::ServiceJob {
                    id: effect_id.clone(),
                    action: "snapshot".to_string(),
                    ..crate::native::service_model::ServiceJob::default()
                },
            );
            Ok(())
        });
        let outcome = match outcome {
            Ok(()) => format!("ok:{mutator_invocations}"),
            Err(error) => format!("error:{error}"),
        };
        fs::write(outcome_path, outcome).expect("helper outcome should be recorded");
    }

    fn run_foreground_revision_writer(path: &Path, effect_id: &str, outcome_path: &Path) {
        let mut child = std::process::Command::new(
            std::env::current_exe().expect("current Rust test executable should resolve"),
        )
        .args([
            "--exact",
            "native::service_store::tests::production_scale_mutation_helper",
            "--nocapture",
        ])
        .env("AGENT_BROWSER_TEST_PRODUCTION_SCALE_STATE_PATH", path)
        .env(
            "AGENT_BROWSER_TEST_PRODUCTION_SCALE_OUTCOME_PATH",
            outcome_path,
        )
        .env("AGENT_BROWSER_TEST_PRODUCTION_SCALE_EFFECT_ID", effect_id)
        .env_remove("AGENT_BROWSER_TEST_FOREGROUND_PRECOMMIT_BARRIER_ROOT")
        .env_remove("AGENT_BROWSER_TEST_FOREGROUND_LEGACY_OPTIMISTIC_RETRY")
        .spawn()
        .expect("foreground revision writer should start");
        assert!(
            child
                .wait()
                .expect("foreground revision writer should exit")
                .success(),
            "foreground revision writer process failed"
        );
        assert_eq!(
            fs::read_to_string(outcome_path)
                .expect("foreground revision writer should record its outcome"),
            "ok:1"
        );
        fs::remove_file(outcome_path).expect("writer outcome should be removed after readback");
    }

    fn persist_foreground_projection_under_churn(
        path: &Path,
        session_id: &str,
        barrier_root: &Path,
        writer_prefix: &str,
    ) -> (Result<(), String>, usize) {
        std::env::set_var(
            "AGENT_BROWSER_TEST_FOREGROUND_PRECOMMIT_BARRIER_ROOT",
            barrier_root,
        );
        let path_for_thread = path.to_path_buf();
        let session_for_thread = session_id.to_string();
        let (sender, receiver) = std::sync::mpsc::channel();
        let projection = std::thread::spawn(move || {
            let repository =
                LockedServiceStateRepository::new(JsonServiceStateStore::new(path_for_thread));
            let result =
                crate::native::service_health::persist_service_browser_record_in_repository(
                    &repository,
                    &session_for_thread,
                    BrowserHost::LocalHeaded,
                    BrowserHealth::Ready,
                    Some(std::process::id()),
                    Some("http://127.0.0.1:9222".to_string()),
                    None,
                    Some(crate::native::service_lifecycle::ServiceLaunchMetadata::default()),
                    None,
                );
            sender
                .send(result)
                .expect("foreground projection result receiver should remain available");
        });

        let deadline = Instant::now() + Duration::from_secs(20);
        let mut writer_count = 0_usize;
        let result = loop {
            match receiver.try_recv() {
                Ok(result) => break result,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    panic!("foreground projection result channel disconnected")
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            assert!(
                Instant::now() < deadline,
                "foreground projection did not reach a terminal result"
            );
            let attempt = writer_count;
            let ready_path = barrier_root.with_extension(format!("attempt-{attempt}-ready"));
            if ready_path.exists() {
                let effect_id = format!("{writer_prefix}-writer-{attempt}");
                let outcome_path =
                    barrier_root.with_extension(format!("attempt-{attempt}-writer-outcome"));
                run_foreground_revision_writer(path, &effect_id, &outcome_path);
                fs::write(
                    barrier_root.with_extension(format!("attempt-{attempt}-release")),
                    b"release",
                )
                .expect("foreground projection attempt should be released");
                writer_count += 1;
            } else {
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        projection
            .join()
            .expect("foreground projection thread should not panic");
        for attempt in 0..writer_count {
            fs::remove_file(barrier_root.with_extension(format!("attempt-{attempt}-ready")))
                .expect("foreground ready barrier should be removed");
            fs::remove_file(barrier_root.with_extension(format!("attempt-{attempt}-release")))
                .expect("foreground release barrier should be removed");
        }
        (result, writer_count)
    }

    #[test]
    fn foreground_launch_projection_fixture_rejects_legacy_optimistic_retry() {
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_TEST_FOREGROUND_PRECOMMIT_BARRIER_ROOT",
            "AGENT_BROWSER_TEST_FOREGROUND_LEGACY_OPTIMISTIC_RETRY",
        ]);
        guard.set("AGENT_BROWSER_TEST_FOREGROUND_LEGACY_OPTIMISTIC_RETRY", "1");
        let path = unique_state_path("foreground-launch-legacy-optimistic-retry");
        let store = JsonServiceStateStore::new(&path);
        store
            .save(&ServiceState::default())
            .expect("legacy foreground launch fixture should save");
        let barrier = path.with_extension("legacy-foreground-barrier");

        let (result, writer_count) = persist_foreground_projection_under_churn(
            &path,
            "legacy-foreground-launch",
            &barrier,
            "legacy-foreground",
        );
        guard.remove("AGENT_BROWSER_TEST_FOREGROUND_PRECOMMIT_BARRIER_ROOT");
        guard.remove("AGENT_BROWSER_TEST_FOREGROUND_LEGACY_OPTIMISTIC_RETRY");

        let error = result.expect_err("legacy optimistic retry must lose the second revision race");
        assert!(
            error.starts_with("service_state_stale_revision:"),
            "{error}"
        );
        assert_eq!(writer_count, 2);
        let final_state = store
            .load()
            .expect("legacy red fixture state should remain readable");
        assert!(!final_state
            .browsers
            .contains_key("session:legacy-foreground-launch"));
        assert!(final_state.jobs.contains_key("legacy-foreground-writer-0"));
        assert!(final_state.jobs.contains_key("legacy-foreground-writer-1"));
        assert!(!service_state_lock_holder_path(&path).exists());
        assert!(!service_state_transaction_path(&path).exists());
        fs::remove_dir_all(path.parent().unwrap())
            .expect("legacy foreground fixture state should be removed");
    }

    #[test]
    fn foreground_launch_projection_converges_twice_under_cross_process_revision_churn() {
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_TEST_FOREGROUND_PRECOMMIT_BARRIER_ROOT",
            "AGENT_BROWSER_TEST_FOREGROUND_LEGACY_OPTIMISTIC_RETRY",
        ]);
        guard.remove("AGENT_BROWSER_TEST_FOREGROUND_LEGACY_OPTIMISTIC_RETRY");
        let path = unique_state_path("foreground-launch-cross-process-revision-churn");
        let store = JsonServiceStateStore::new(&path);
        store
            .save(&ServiceState::default())
            .expect("foreground launch fixture should save");

        let first_barrier = path.with_extension("first-foreground-barrier");
        let (first, first_writer_count) = persist_foreground_projection_under_churn(
            &path,
            "foreground-launch-one",
            &first_barrier,
            "foreground-one",
        );
        assert!(
            first.is_ok(),
            "first foreground launch projection failed: {first:?}"
        );

        let second_barrier = path.with_extension("second-foreground-barrier");
        let (second, second_writer_count) = persist_foreground_projection_under_churn(
            &path,
            "foreground-launch-two",
            &second_barrier,
            "foreground-two",
        );
        assert!(
            second.is_ok(),
            "second foreground launch projection failed: {second:?}"
        );
        guard.remove("AGENT_BROWSER_TEST_FOREGROUND_PRECOMMIT_BARRIER_ROOT");

        let final_state = store
            .load()
            .expect("foreground launch final state should remain readable");
        assert_eq!(first_writer_count, 1);
        assert_eq!(second_writer_count, 1);
        assert_eq!(final_state.state_revision, 4);
        for effect_id in ["foreground-one-writer-0", "foreground-two-writer-0"] {
            assert!(final_state.jobs.contains_key(effect_id));
        }
        for session_id in ["foreground-launch-one", "foreground-launch-two"] {
            let browser_id = format!("session:{session_id}");
            let browser = final_state
                .browsers
                .get(&browser_id)
                .unwrap_or_else(|| panic!("missing foreground browser projection {browser_id}"));
            assert_eq!(browser.active_session_ids, vec![session_id.to_string()]);
            assert_eq!(
                final_state
                    .browsers
                    .keys()
                    .filter(|id| id.as_str() == browser_id)
                    .count(),
                1
            );
        }
        assert!(
            !service_state_lock_holder_path(&path).exists(),
            "foreground launches must not retain a lock holder"
        );
        assert!(
            !service_state_transaction_path(&path).exists(),
            "foreground launches must not retain a transaction"
        );
        fs::remove_dir_all(path.parent().unwrap())
            .expect("foreground launch disposable state should be removed");
        assert!(
            !path.parent().unwrap().exists(),
            "foreground launch disposable state directory remained"
        );
    }

    #[test]
    fn production_scale_snapshot_helper() {
        let Some(state_path) =
            std::env::var_os("AGENT_BROWSER_TEST_PRODUCTION_SCALE_READER_STATE_PATH")
        else {
            return;
        };
        let outcome_path = PathBuf::from(
            std::env::var_os("AGENT_BROWSER_TEST_PRODUCTION_SCALE_READER_OUTCOME_PATH")
                .expect("production-scale reader outcome path should be supplied"),
        );
        let repository = production_scale_repository(PathBuf::from(state_path));
        let outcome = repository.load_snapshot().and_then(|state| {
            if state.jobs.len() < 200 || state.sessions.len() < 261 || state.profiles.len() < 91 {
                return Err("production_scale_reader_observed_incomplete_state".to_string());
            }
            Ok(format!("ok:{}", state.state_revision))
        });
        fs::write(
            outcome_path,
            outcome.unwrap_or_else(|error| format!("error:{error}")),
        )
        .expect("reader outcome should be recorded");
    }

    #[test]
    fn production_scale_independent_mutations_do_not_timeout_behind_slow_preparation() {
        exercise_production_scale_prepared_mutations(false);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sqlite_production_scale_independent_mutations_do_not_timeout_behind_slow_preparation() {
        exercise_production_scale_prepared_mutations(true);
    }

    fn exercise_production_scale_prepared_mutations(selected: bool) {
        const MINIMUM_FIXTURE_BYTES: u64 = 8 * 1024 * 1024;

        let path = unique_state_path("production-scale-cross-process-mutation");
        let ready_path = path.with_extension("helper-ready");
        let release_path = path.with_extension("helper-release");
        let outcome_path = path.with_extension("helper-outcome");
        let mut state = production_scale_state();
        state.state_revision = u64::from(selected);
        let (store, fixture_path) = if selected {
            #[cfg(target_os = "linux")]
            {
                let store = LockedServiceStateRepository::for_installation(path.clone())
                    .expect("production-scale fixture should select SQLite")
                    .store;
                (store, path.join("service.sqlite3"))
            }
            #[cfg(not(target_os = "linux"))]
            unreachable!("production-scale SQLite fixture requires Linux");
        } else {
            (JsonServiceStateStore::new(&path), path.clone())
        };
        store
            .save(&state)
            .expect("production-scale fixture should save");
        let fixture_bytes = fs::metadata(&fixture_path)
            .expect("production-scale fixture should exist")
            .len();
        assert!(
            fixture_bytes >= MINIMUM_FIXTURE_BYTES,
            "production-scale fixture was {fixture_bytes} bytes"
        );

        let mut child = std::process::Command::new(
            std::env::current_exe().expect("current Rust test executable should resolve"),
        )
        .args([
            "--exact",
            "native::service_store::tests::production_scale_mutation_helper",
            "--nocapture",
        ])
        .env("AGENT_BROWSER_TEST_PRODUCTION_SCALE_STATE_PATH", &path)
        .env(
            "AGENT_BROWSER_TEST_PRODUCTION_SCALE_READY_PATH",
            &ready_path,
        )
        .env(
            "AGENT_BROWSER_TEST_PRODUCTION_SCALE_RELEASE_PATH",
            &release_path,
        )
        .env(
            "AGENT_BROWSER_TEST_PRODUCTION_SCALE_OUTCOME_PATH",
            &outcome_path,
        )
        .spawn()
        .expect("production-scale mutation helper should start");

        let ready_deadline = Instant::now() + Duration::from_secs(10);
        while !ready_path.exists() {
            assert!(
                Instant::now() < ready_deadline,
                "production-scale mutation helper did not become ready"
            );
            std::thread::sleep(Duration::from_millis(2));
        }

        let mut readers = Vec::new();
        for index in 0..2 {
            let reader_outcome_path = path.with_extension(format!("reader-{index}-outcome"));
            let child = std::process::Command::new(
                std::env::current_exe().expect("current Rust test executable should resolve"),
            )
            .args([
                "--exact",
                "native::service_store::tests::production_scale_snapshot_helper",
                "--nocapture",
            ])
            .env(
                "AGENT_BROWSER_TEST_PRODUCTION_SCALE_READER_STATE_PATH",
                &path,
            )
            .env(
                "AGENT_BROWSER_TEST_PRODUCTION_SCALE_READER_OUTCOME_PATH",
                &reader_outcome_path,
            )
            .spawn()
            .expect("production-scale snapshot reader should start");
            readers.push((child, reader_outcome_path));
        }

        let repository = LockedServiceStateRepository::new(store.clone());
        let started = Instant::now();
        let contender = repository.mutate(|state| {
            state.jobs.insert(
                "contender-effect".to_string(),
                crate::native::service_model::ServiceJob {
                    id: "contender-effect".to_string(),
                    action: "click".to_string(),
                    ..crate::native::service_model::ServiceJob::default()
                },
            );
            Ok(())
        });
        let elapsed = started.elapsed();

        fs::write(&release_path, b"release").expect("helper should be released");
        assert!(child.wait().expect("helper should exit").success());
        for (mut reader, outcome_path) in readers {
            assert!(reader
                .wait()
                .expect("snapshot reader should exit")
                .success());
            let outcome = fs::read_to_string(outcome_path)
                .expect("snapshot reader should record its outcome");
            assert!(outcome.starts_with("ok:"), "{outcome}");
        }
        let helper_outcome = fs::read_to_string(&outcome_path)
            .expect("helper should record its terminal mutation outcome");
        let diagnostics = service_state_lock_diagnostics();
        let contender_commit = diagnostics
            .recent
            .iter()
            .rev()
            .find(|activity| {
                activity.lock_kind == "file"
                    && activity.operation == "prepared_commit"
                    && activity.mode == "exclusive"
                    && activity.phase == "released"
            })
            .expect("contender commit lock activity should be retained");
        let contender_commit_hold_ms = contender_commit
            .hold_ms
            .expect("released contender commit should expose hold duration");
        let contender_commit_wait_ms = contender_commit.wait_ms;
        let final_state = store
            .load()
            .expect("final production-scale state should load");
        let _ = fs::remove_dir_all(path.parent().unwrap());

        assert!(
            contender.is_ok(),
            "production-scale contender failed after {} ms: {}",
            elapsed.as_millis(),
            contender.expect_err("failed contender should retain its exact error")
        );
        assert_eq!(
            helper_outcome, "ok:2",
            "the stale prepared candidate should replay exactly once"
        );
        assert_eq!(final_state.state_revision, state.state_revision + 2);
        assert!(final_state.jobs.contains_key("contender-effect"));
        assert!(final_state.jobs.contains_key("slow-preparation-effect"));
        assert_eq!(
            final_state
                .jobs
                .keys()
                .filter(|id| id.as_str() == "slow-preparation-effect")
                .count(),
            1
        );
        assert!(
            contender_commit_wait_ms < 900,
            "production-scale contender commit used insufficient one-second lock-wait headroom: {contender_commit_wait_ms} ms"
        );
        assert!(
            contender_commit_hold_ms < 500,
            "production-scale exclusive commit held for {contender_commit_hold_ms} ms"
        );
        assert_eq!(
            final_state
                .unknown_fields
                .get("futureSyntheticAuthorityMetadata"),
            Some(&serde_json::json!({ "opaqueRevision": 7, "interpreted": false }))
        );
        eprintln!(
            "production_scale_cross_process_receipt fixture_bytes={fixture_bytes} contender_elapsed_ms={} commit_wait_ms={contender_commit_wait_ms} commit_hold_ms={contender_commit_hold_ms} helper_outcome={helper_outcome}",
            elapsed.as_millis(),
        );
    }

    #[test]
    fn production_scale_independent_mutation_survives_slow_current_load() {
        const MINIMUM_FIXTURE_BYTES: u64 = 8 * 1024 * 1024;

        let path = unique_state_path("production-scale-slow-current-load");
        let ready_path = path.with_extension("load-current-ready");
        let release_path = path.with_extension("load-current-release");
        let outcome_path = path.with_extension("holder-outcome");
        let store = JsonServiceStateStore::new(&path);
        store
            .save(&production_scale_state())
            .expect("production-scale fixture should save");
        let fixture_bytes = fs::metadata(&path)
            .expect("production-scale fixture should exist")
            .len();
        assert!(
            fixture_bytes >= MINIMUM_FIXTURE_BYTES,
            "production-scale fixture was {fixture_bytes} bytes"
        );

        let mut holder = std::process::Command::new(
            std::env::current_exe().expect("current Rust test executable should resolve"),
        )
        .args([
            "--exact",
            "native::service_store::tests::production_scale_mutation_helper",
            "--nocapture",
        ])
        .env("AGENT_BROWSER_TEST_PRODUCTION_SCALE_STATE_PATH", &path)
        .env(
            "AGENT_BROWSER_TEST_PRODUCTION_SCALE_OUTCOME_PATH",
            &outcome_path,
        )
        .env(
            "AGENT_BROWSER_TEST_PRODUCTION_SCALE_LOAD_CURRENT_READY_PATH",
            &ready_path,
        )
        .env(
            "AGENT_BROWSER_TEST_PRODUCTION_SCALE_LOAD_CURRENT_RELEASE_PATH",
            &release_path,
        )
        .env(
            "AGENT_BROWSER_TEST_PRODUCTION_SCALE_FULL_LOAD_DELAY_MS",
            "1200",
        )
        .spawn()
        .expect("production-scale holder should start");

        let ready_deadline = Instant::now() + Duration::from_secs(10);
        while !ready_path.exists() {
            assert!(
                Instant::now() < ready_deadline,
                "holder did not reach prepared_commit/load_current"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        fs::write(&release_path, b"release").expect("holder should be released");

        let repository = LockedServiceStateRepository::new(JsonServiceStateStore::new(&path));
        let started = Instant::now();
        let contender = repository.mutate(|state| {
            state.jobs.insert(
                "slow-load-contender-effect".to_string(),
                crate::native::service_model::ServiceJob {
                    id: "slow-load-contender-effect".to_string(),
                    action: "reconcile".to_string(),
                    ..crate::native::service_model::ServiceJob::default()
                },
            );
            Ok(())
        });
        let elapsed = started.elapsed();

        assert!(holder.wait().expect("holder should exit").success());
        let holder_outcome =
            fs::read_to_string(&outcome_path).expect("holder outcome should be recorded");
        let final_state = store.load().expect("final state should remain readable");
        assert!(
            !service_state_lock_holder_path(&path).exists(),
            "completed processes must clear the holder sidecar"
        );
        assert!(
            !service_state_transaction_path(&path).exists(),
            "completed processes must clear the transaction"
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());

        assert!(
            contender.is_ok(),
            "production-scale contender failed after {} ms: {}",
            elapsed.as_millis(),
            contender.expect_err("failed contender should retain its exact error")
        );
        assert_eq!(holder_outcome, "ok:1");
        assert_eq!(final_state.state_revision, 2);
        assert!(final_state.jobs.contains_key("slow-preparation-effect"));
        assert!(final_state.jobs.contains_key("slow-load-contender-effect"));
        eprintln!(
            "production_scale_slow_load_receipt fixture_bytes={fixture_bytes} contender_elapsed_ms={}",
            elapsed.as_millis()
        );
    }

    #[test]
    fn idle_retirement_publication_helper() {
        let Some(path) = std::env::var_os("AGENT_BROWSER_TEST_RETIREMENT_PUBLICATION_PATH") else {
            return;
        };
        let repository =
            LockedServiceStateRepository::new(JsonServiceStateStore::new(PathBuf::from(path)))
                .with_lock_timeout(Duration::from_millis(50));
        repository
            .load_snapshot()
            .expect("independent diagnostic reads remain available");
        let result = repository.mutate(|state| {
            state.viewer_leases.insert(
                "controller-after-retirement".into(),
                crate::native::service_model::ViewerLease {
                    id: "controller-after-retirement".into(),
                    browser_id: Some("guarded-browser".into()),
                    viewer_role: "controller".into(),
                    state: "active".into(),
                    ..Default::default()
                },
            );
            Ok(())
        });
        if std::env::var_os("AGENT_BROWSER_TEST_RETIREMENT_EXPECT_BLOCKED").is_some() {
            assert!(result
                .unwrap_err()
                .starts_with("service_state_lock_timeout:"));
        } else {
            result.unwrap();
        }
    }

    #[test]
    fn retirement_effect_allows_recovery_snapshot_without_releasing_custody() {
        let path = unique_state_path("retirement-recovery-snapshot");
        let store = JsonServiceStateStore::new(&path);
        store.save(&ServiceState::default()).unwrap();
        let repository = LockedServiceStateRepository::new(store);
        let guarded = repository.hold_snapshot_for_effect().unwrap();
        let observed = repository.load_snapshot_with_lock_timeout(Duration::from_millis(20));
        drop(guarded);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
        observed.expect("recovery diagnostics must read while retirement is paused");
    }

    #[tokio::test]
    async fn retirement_handoff_recovery_remains_bounded_and_preserves_identity() {
        let path = unique_state_path("retirement-handoff-recovery");
        let store = JsonServiceStateStore::new(&path);
        let state = ServiceState {
            runtime_owner_registry: runtime_registry("a"),
            jobs: BTreeMap::from([(
                "retained-job".into(),
                crate::native::service_model::ServiceJob {
                    id: "retained-job".into(),
                    ..Default::default()
                },
            )]),
            ..ServiceState::default()
        };
        store.save(&state).unwrap();
        // Only the contending callers are bounded. Taking the fence writes its
        // holder record to disk, which can outlast 20 ms on a busy machine.
        let guarded = LockedServiceStateRepository::new(JsonServiceStateStore::new(&path))
            .hold_snapshot_for_effect()
            .unwrap();
        let repository =
            LockedServiceStateRepository::new(store).with_lock_timeout(Duration::from_millis(20));
        let owner = runtime_owner("a");
        let request = crate::runtime_owner_transfer::OwnerTransferRequest {
            mode: crate::runtime_adoption::BrowserAdoptionMode::CooperativeTransfer,
            logical_browser_id: owner.browser_id.clone(),
            profile_identity_digest: owner.profile_identity_digest.clone(),
            expected_owner_id: Some(owner.owner_id.clone()),
            expected_owner_generation: owner.owner_generation,
            candidate_owner_id: "candidate-owner".into(),
            candidate_daemon_session_route: "candidate-session".into(),
            process_instance_digest: owner.process_instance_digest.clone(),
            browser_family: owner.browser_family.clone(),
            cdp_endpoint_identity_digest: owner.cdp_endpoint_identity_digest.clone(),
            target_set_digest: owner.target_set_digest.clone(),
            selected_target_identity_digest: "4".repeat(64),
            transfer_nonce_digest: "5".repeat(64),
        };
        let authority =
            crate::native::runtime_lifecycle::RuntimeLifecycleAuthority::new(&repository);
        let error = authority.begin_transfer(request.clone()).unwrap_err();
        assert!(error.starts_with("service_state_lock_timeout:"), "{error}");
        assert!(
            error.contains("holder_lock_scope=retirement_fence"),
            "{error}"
        );
        assert!(
            error.contains("recovery_command=agent-browser service jobs --json"),
            "{error}"
        );
        let snapshot = repository.load_snapshot().unwrap();
        assert_eq!(snapshot, guarded.state);
        let jobs = crate::native::service_jobs::service_commands::handle_service_jobs(
            &serde_json::json!({"serviceState": snapshot, "jobId": "retained-job"}),
        )
        .await
        .expect("the recommended job inspection must remain executable");
        assert_eq!(jobs["job"]["id"], "retained-job");
        assert!(
            repository.hold_snapshot_for_effect().is_err(),
            "retirements stay serialized"
        );
        drop(guarded);
        let proposal = authority
            .begin_transfer(request)
            .expect("handoff can proceed after retirement releases");
        assert_eq!(
            proposal.request.candidate_daemon_session_route,
            "candidate-session"
        );
        let after = repository.load_snapshot().unwrap();
        let retained = after
            .runtime_owner_registry
            .owner(&owner.profile_identity_digest)
            .unwrap();
        assert_eq!(retained.browser_id, owner.browser_id);
        assert_eq!(
            retained.process_instance_digest,
            owner.process_instance_digest
        );
        assert_eq!(retained.target_set_digest, owner.target_set_digest);
        assert!(retained.pending_transfer.is_some());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn retirement_snapshot_recovers_interrupted_transaction_before_shared_admission() {
        let path = unique_state_path("retirement-transaction-recovery");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let state = ServiceState {
            runtime_owner_registry: runtime_registry("b"),
            ..Default::default()
        };
        let transaction = prepare_service_state_transaction(&state).unwrap();
        fs::write(
            service_state_transaction_path(&path),
            serde_json::to_vec(&transaction).unwrap(),
        )
        .unwrap();
        let repository = LockedServiceStateRepository::new(JsonServiceStateStore::new(&path));
        let guarded = repository.hold_snapshot_for_effect().unwrap();
        assert!(!service_state_transaction_path(&path).exists());
        assert_eq!(guarded.state, repository.load_snapshot().unwrap());
        assert_eq!(
            guarded.state.runtime_owner_registry,
            state.runtime_owner_registry
        );
        drop(guarded);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn durable_holder_reports_current_elapsed_time_and_unknown_legacy_clock() {
        let path = unique_state_path("holder-current-duration");
        let guard =
            acquire_service_state_file_lock(&path, ServiceStateFileLockMode::Exclusive).unwrap();
        let holder_path = service_state_lock_holder_path(&path);
        let mut holder: DurableServiceStateLockHolder =
            serde_json::from_slice(&fs::read(&holder_path).unwrap()).unwrap();
        holder.acquired_at_monotonic_ms = Some(service_state_monotonic_millis().unwrap() - 5_000);
        holder.acquired_at_unix_ms = u128::MAX;
        holder.hold_elapsed_ms = 1;
        persist_durable_service_state_lock_holder(&holder_path, &holder).unwrap();
        let observed = durable_service_state_lock_holder_attribution(&path);
        let elapsed: u64 = observed
            .split("holder_hold_elapsed_ms=")
            .nth(1)
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(elapsed >= 5_000, "{observed}");
        holder.acquired_at_monotonic_ms = None;
        persist_durable_service_state_lock_holder(&holder_path, &holder).unwrap();
        let legacy = durable_service_state_lock_holder_attribution(&path);
        assert!(legacy.contains("holder_status=active;"), "{legacy}");
        assert!(
            legacy.contains("holder_hold_elapsed_ms=unknown;"),
            "{legacy}"
        );
        drop(guard);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn idle_retirement_guard_excludes_independent_controller_publication_and_releases() {
        let path = unique_state_path("idle-retirement-publication");
        let store = JsonServiceStateStore::new(&path);
        store.save(&ServiceState::default()).unwrap();
        let repository = LockedServiceStateRepository::new(store.clone());
        let guarded = repository.hold_snapshot_for_effect().unwrap();
        let child = |blocked: bool| {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "native::service_store::tests::idle_retirement_publication_helper",
                    "--test-threads=1",
                ])
                .env("AGENT_BROWSER_TEST_RETIREMENT_PUBLICATION_PATH", &path)
                .env_remove("AGENT_BROWSER_TEST_RETIREMENT_EXPECT_BLOCKED");
            if blocked {
                command.env("AGENT_BROWSER_TEST_RETIREMENT_EXPECT_BLOCKED", "1");
            }
            command.output().unwrap()
        };
        let blocked = child(true);
        assert!(
            blocked.status.success(),
            "{}",
            String::from_utf8_lossy(&blocked.stderr)
        );
        assert!(!guarded
            .state
            .viewer_leases
            .contains_key("controller-after-retirement"));
        assert!(!store
            .load()
            .unwrap()
            .viewer_leases
            .contains_key("controller-after-retirement"));
        drop(guarded);
        let admitted = child(false);
        assert!(
            admitted.status.success(),
            "{}",
            String::from_utf8_lossy(&admitted.stderr)
        );
        assert!(repository
            .load_snapshot()
            .unwrap()
            .viewer_leases
            .contains_key("controller-after-retirement"));
        assert!(!service_state_lock_holder_path(&path).exists());
        assert!(
            !service_state_lock_holder_path(&service_state_retirement_fence_path(&path)).exists()
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn cross_process_file_lock_helper() {
        let Some(state_path) = std::env::var_os("AGENT_BROWSER_TEST_LOCK_HELPER_STATE_PATH") else {
            return;
        };
        let ready_path = PathBuf::from(
            std::env::var_os("AGENT_BROWSER_TEST_LOCK_HELPER_READY_PATH")
                .expect("lock helper ready path should be supplied"),
        );
        let release_path = PathBuf::from(
            std::env::var_os("AGENT_BROWSER_TEST_LOCK_HELPER_RELEASE_PATH")
                .expect("lock helper release path should be supplied"),
        );
        let _guard = acquire_service_state_file_lock(
            Path::new(&state_path),
            ServiceStateFileLockMode::Exclusive,
        )
        .expect("child process should acquire the fixture file lock");
        fs::write(&ready_path, b"ready").expect("child should publish lock readiness");
        if std::env::var_os("AGENT_BROWSER_TEST_LOCK_HELPER_EXIT_WITHOUT_DROP").is_some() {
            std::process::exit(0);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while !release_path.exists() {
            assert!(
                Instant::now() < deadline,
                "parent did not release helper lock"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn independent_process_file_lock_timeout_is_classified_before_mutation() {
        let path = unique_state_path("cross-process-service-state-lock");
        let ready_path = path.with_extension("helper-ready");
        let release_path = path.with_extension("helper-release");
        let mut child = std::process::Command::new(
            std::env::current_exe().expect("current Rust test executable should resolve"),
        )
        .args([
            "--exact",
            "native::service_store::tests::cross_process_file_lock_helper",
            "--nocapture",
        ])
        .env("AGENT_BROWSER_TEST_LOCK_HELPER_STATE_PATH", &path)
        .env("AGENT_BROWSER_TEST_LOCK_HELPER_READY_PATH", &ready_path)
        .env("AGENT_BROWSER_TEST_LOCK_HELPER_RELEASE_PATH", &release_path)
        .spawn()
        .expect("cross-process lock helper should start");
        let child_pid = child.id();
        let ready_deadline = Instant::now() + Duration::from_secs(5);
        while !ready_path.exists() {
            assert!(
                Instant::now() < ready_deadline,
                "cross-process lock helper did not become ready"
            );
            std::thread::sleep(Duration::from_millis(2));
        }

        let repository = LockedServiceStateRepository::new(JsonServiceStateStore::new(&path));
        let error = repository
            .mutate_with_lock_timeout(Duration::from_millis(20), |state| {
                state.state_revision = 999;
                Ok(())
            })
            .expect_err("independent process lock must block mutation entry");
        assert!(error.starts_with("service_state_lock_timeout: file lock; waited_ms="));
        match observe_process(child_pid) {
            ProcessObservation::Observed(identity) if identity.start_token.is_some() => {
                assert!(error.contains("holder_status=active"), "{error}");
                assert!(
                    error.contains(&format!("holder_pid={child_pid}")),
                    "{error}"
                );
                for field in [
                    "holder_acquired_at_unix_ms=",
                    "holder_wait_ms=",
                    "holder_hold_elapsed_ms=",
                    "holder_state_bytes=unknown",
                    "holder_state_revision=unknown",
                    "holder_job_count=unknown",
                    "holder_session_count=unknown",
                    "holder_profile_count=unknown",
                ] {
                    assert!(error.contains(field), "missing {field}: {error}");
                }
            }
            ProcessObservation::Observed(_) => {
                assert!(error.contains("holder_status=unknown_identity"), "{error}");
            }
            ProcessObservation::Missing => {
                assert!(error.contains("holder_status=stale_missing"), "{error}");
            }
            ProcessObservation::Failed { .. } => {
                assert!(error.contains("holder_status=unknown_"), "{error}");
            }
        }
        assert!(
            error.contains("holder_operation=direct_file_lock"),
            "{error}"
        );
        assert!(error.contains("holder_phase=holding"), "{error}");
        assert!(error.contains("holder_generation="), "{error}");

        fs::write(&release_path, b"release").expect("parent should release helper lock");
        assert!(child.wait().expect("lock helper should exit").success());
        assert!(
            !service_state_lock_holder_path(&path).exists(),
            "released helper must clear its exact holder sidecar"
        );
        assert!(
            !path.exists(),
            "blocked mutation must not create Service State"
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn crashed_file_lock_holder_is_stale_and_a_successor_clears_its_residue() {
        let path = unique_state_path("crashed-file-lock-holder");
        let ready_path = path.with_extension("helper-ready");
        let release_path = path.with_extension("unused-helper-release");
        let mut child = std::process::Command::new(
            std::env::current_exe().expect("current Rust test executable should resolve"),
        )
        .args([
            "--exact",
            "native::service_store::tests::cross_process_file_lock_helper",
            "--nocapture",
        ])
        .env("AGENT_BROWSER_TEST_LOCK_HELPER_STATE_PATH", &path)
        .env("AGENT_BROWSER_TEST_LOCK_HELPER_READY_PATH", &ready_path)
        .env("AGENT_BROWSER_TEST_LOCK_HELPER_RELEASE_PATH", &release_path)
        .env("AGENT_BROWSER_TEST_LOCK_HELPER_EXIT_WITHOUT_DROP", "1")
        .spawn()
        .expect("crashing lock helper should start");
        let ready_deadline = Instant::now() + Duration::from_secs(5);
        while !ready_path.exists() {
            assert!(
                Instant::now() < ready_deadline,
                "crashing lock helper did not become ready"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(child.wait().expect("crashing helper should exit").success());

        let stale = durable_service_state_lock_holder_attribution(&path);
        assert!(stale.starts_with("holder_status=stale_missing;"), "{stale}");
        let guard = acquire_service_state_file_lock(&path, ServiceStateFileLockMode::Exclusive)
            .expect("successor should acquire the OS-released lock");
        drop(guard);
        assert!(!service_state_lock_holder_path(&path).exists());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn durable_file_lock_holder_attribution_fails_closed_for_untrusted_sidecars() {
        let path = unique_state_path("file-lock-holder-attribution");
        let holder_path = service_state_lock_holder_path(&path);
        fs::create_dir_all(path.parent().unwrap()).expect("fixture directory should exist");

        fs::write(&holder_path, b"not-json").expect("corrupt holder fixture should write");
        assert_eq!(
            durable_service_state_lock_holder_attribution(&path),
            "holder_status=unknown_corrupt"
        );

        let stale = DurableServiceStateLockHolder {
            schema_version: SERVICE_STATE_LOCK_HOLDER_SCHEMA_VERSION.to_string(),
            holder_token: "stale-holder".to_string(),
            pid: std::process::id(),
            start_token: Some("definitely-not-this-process".to_string()),
            executable_generation: "fixture-generation".to_string(),
            operation: "prepared_commit".to_string(),
            mode: "exclusive".to_string(),
            phase: "holding".to_string(),
            acquired_at_unix_ms: 0,
            acquired_at_monotonic_ms: None,
            wait_ms: 0,
            hold_elapsed_ms: 0,
            state_bytes: None,
            state_revision: None,
            job_count: None,
            session_count: None,
            profile_count: None,
        };
        fs::write(
            &holder_path,
            serde_json::to_vec(&stale).expect("stale holder should serialize"),
        )
        .expect("stale holder fixture should write");
        fs::write(service_state_lock_path(&path), b"stale-holder\n")
            .expect("matching lock token fixture should write");
        let attribution = durable_service_state_lock_holder_attribution(&path);
        assert!(attribution.starts_with("holder_status=stale_identity;"));
        assert!(attribution.contains("holder_operation=prepared_commit"));

        fs::write(service_state_lock_path(&path), b"different-holder\n")
            .expect("mismatched lock token fixture should write");
        assert_eq!(
            durable_service_state_lock_holder_attribution(&path),
            "holder_status=unknown_token_mismatch"
        );

        fs::remove_file(&holder_path).expect("holder fixture should be removable");
        assert_eq!(
            durable_service_state_lock_holder_attribution(&path),
            "holder_status=unknown_missing"
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn maintenance_admission_requires_a_live_cutover_lock_with_exact_custody() {
        let path = unique_state_path("maintenance-cutover-admission");
        assert!(!sqlite_cutover_lock_is_active(&path));

        let ordinary = acquire_service_state_file_lock_until(
            &path,
            ServiceStateFileLockMode::Exclusive,
            Instant::now(),
            "prepared_commit",
        )
        .unwrap();
        assert!(!sqlite_cutover_lock_is_active(&path));
        drop(ordinary);

        let cutover = acquire_service_state_file_lock_until(
            &path,
            ServiceStateFileLockMode::Exclusive,
            Instant::now(),
            "sqlite_cutover",
        )
        .unwrap();
        assert!(sqlite_cutover_lock_is_active(&path));
        let holder = bound_service_state_lock_holder(&path).unwrap();
        assert_eq!(holder.pid, std::process::id());
        let mut stale = holder.clone();
        stale.start_token = Some("stale-owner".into());
        persist_durable_service_state_lock_holder(&service_state_lock_holder_path(&path), &stale)
            .unwrap();
        assert!(!sqlite_cutover_lock_is_active(&path));

        drop(cutover);
        persist_durable_service_state_lock_holder(&service_state_lock_holder_path(&path), &holder)
            .unwrap();
        assert!(!sqlite_cutover_lock_is_active(&path));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn durable_remote_view_handoffs_survive_a_legacy_state_writer() {
        let path = unique_state_path("legacy-writer-remote-view-handoff");
        let store = JsonServiceStateStore::new(&path);
        let handoff = RemoteViewHandoff {
            id: "handoff-a".to_string(),
            state: "ready".to_string(),
            browser_id: Some("browser-a".to_string()),
            session_name: Some("session-a".to_string()),
            view_stream_provider: Some(
                crate::native::service_model::ViewStreamProvider::RdpGateway,
            ),
            ..RemoteViewHandoff::default()
        };
        store
            .save(&ServiceState {
                remote_view_handoffs: BTreeMap::from([(handoff.id.clone(), handoff)]),
                ..ServiceState::default()
            })
            .expect("handoff should save");

        let mut legacy_state: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(&path).expect("saved state should be readable"),
        )
        .expect("saved state should be JSON");
        legacy_state
            .as_object_mut()
            .expect("service state should be an object")
            .remove("remoteViewHandoffs");
        fs::write(
            &path,
            serde_json::to_string_pretty(&legacy_state).expect("legacy state should serialize"),
        )
        .expect("legacy writer should replace the primary state file");

        let loaded = store
            .load()
            .expect("state should load after legacy rewrite");

        assert_eq!(loaded.remote_view_handoffs["handoff-a"].id, "handoff-a");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    fn ready_handoff() -> RemoteViewHandoff {
        let mut current_handoff = RemoteViewHandoff {
            id: "handoff-a".to_string(),
            state: "ready".to_string(),
            browser_id: Some("browser-a".to_string()),
            target_id: Some("target-new".to_string()),
            ..RemoteViewHandoff::default()
        };
        current_handoff.presentation_receipt = Some(
            crate::native::service_model::DurableHandoffPresentationReceipt {
                schema_version: "agent-browser.durable-handoff-presentation.v1".to_string(),
                generation: 2,
                dashboard_deployment_generation: "generation-new".to_string(),
                logical_browser_id: "browser-a".to_string(),
                daemon_owner_generation: Some(2),
                process_instance_digest: Some("process-new".to_string()),
                target_id: "target-new".to_string(),
                required_stream_provider:
                    crate::native::service_model::ViewStreamProvider::RdpGateway,
                observed_stream_provider:
                    crate::native::service_model::ViewStreamProvider::RdpGateway,
                route_id: "route-new".to_string(),
                display_allocation_id: "display-new".to_string(),
                observed_at: "2026-08-17T00:00:00Z".to_string(),
                state: "ready".to_string(),
            },
        );
        current_handoff
    }

    #[test]
    fn aborted_save_preserves_the_previous_presentation_generation() {
        let next = ready_handoff();
        let mut prior = next.clone();
        prior.target_id = Some("target-old".into());
        let receipt = prior.presentation_receipt.as_mut().unwrap();
        receipt.generation = 1;
        receipt.target_id = "target-old".into();
        let state = |handoff: &RemoteViewHandoff| ServiceState {
            remote_view_handoffs: BTreeMap::from([(handoff.id.clone(), handoff.clone())]),
            ..ServiceState::default()
        };
        for boundary in [
            ServiceStateSaveBoundary::OwnerRegistryRename,
            ServiceStateSaveBoundary::LifecycleRegistryRename,
            ServiceStateSaveBoundary::StateRename,
            ServiceStateSaveBoundary::HandoffRename,
        ] {
            let path = unique_state_path("aborted-presentation");
            JsonServiceStateStore::new(&path)
                .save(&state(&prior))
                .unwrap();
            let error = JsonServiceStateStore::with_save_fault(&path, boundary)
                .save(&state(&next))
                .unwrap_err();
            assert!(error.contains("outcome=aborted"), "{error}");
            let loaded = JsonServiceStateStore::new(&path).load().unwrap();
            assert_eq!(
                loaded.remote_view_handoffs["handoff-a"], prior,
                "{boundary:?}"
            );
            fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn newer_handoff_presentation_generation_survives_a_stale_state_save() {
        let path = unique_state_path("stale-writer-remote-view-presentation");
        let store = JsonServiceStateStore::new(&path);
        let current_handoff = ready_handoff();
        store
            .save(&ServiceState {
                remote_view_handoffs: BTreeMap::from([(
                    current_handoff.id.clone(),
                    current_handoff.clone(),
                )]),
                ..ServiceState::default()
            })
            .expect("newer presentation should save");

        let stale_handoff = RemoteViewHandoff {
            id: "handoff-a".to_string(),
            state: "resolving".to_string(),
            browser_id: Some("browser-a".to_string()),
            target_id: Some("target-old".to_string()),
            ..RemoteViewHandoff::default()
        };
        let stale_transaction = store
            .prepare_save(&ServiceState {
                remote_view_handoffs: BTreeMap::from([(stale_handoff.id.clone(), stale_handoff)]),
                ..ServiceState::default()
            })
            .unwrap()
            .expect("stale legacy payload should prepare");
        let mut merged = stale_transaction.clone();
        assert!(merged.prepared_journal.is_some());
        merge_current_remote_view_handoff_registry(&path, &mut merged).unwrap();
        assert!(merged.prepared_journal.is_none());
        let journal = serialize_journal(&merged).unwrap();
        let replay: ServiceStateTransaction = serde_json::from_str(&journal).unwrap();
        let registry: RemoteViewHandoffRegistry =
            serde_json::from_str(&replay.handoff_payload).unwrap();
        assert_eq!(registry.handoffs["handoff-a"], current_handoff);

        fs::write(&path, stale_transaction.state_payload)
            .expect("legacy writer should replace primary state");
        fs::write(
            remote_view_handoff_registry_path(&path),
            stale_transaction.handoff_payload,
        )
        .expect("legacy writer should replace the known handoff sidecar");

        let loaded = store.load().expect("merged handoff should load");
        assert_eq!(loaded.remote_view_handoffs["handoff-a"], current_handoff);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn durable_runtime_owner_registry_survives_a_legacy_state_writer() {
        let path = unique_state_path("legacy-writer-runtime-owner-registry");
        let store = JsonServiceStateStore::new(&path);
        let owner = runtime_owner("legacy");
        store
            .save(&ServiceState {
                runtime_owner_registry: RuntimeOwnerRegistry::from_owner(owner.clone()),
                ..ServiceState::default()
            })
            .expect("runtime owner should save");

        let mut legacy_state: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(&path).expect("saved state should be readable"),
        )
        .expect("saved state should be JSON");
        legacy_state
            .as_object_mut()
            .expect("service state should be an object")
            .remove("runtimeOwnerRegistry");
        fs::write(
            &path,
            serde_json::to_string_pretty(&legacy_state).expect("legacy state should serialize"),
        )
        .expect("legacy writer should replace the primary state file");

        let loaded = store
            .load()
            .expect("state should load after legacy rewrite");

        assert_eq!(
            loaded
                .runtime_owner_registry
                .owner(&owner.profile_identity_digest),
            Some(&owner)
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn lifecycle_sidecar_preserves_new_evidence_without_breaking_legacy_registry_readers() {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct LegacyRuntimeOwnerRegistry {
            revision: u64,
            owners: BTreeMap<String, ProfileOwner>,
        }

        let path = unique_state_path("legacy-compatible-runtime-lifecycle-registry");
        let store = JsonServiceStateStore::new(&path);
        let owner = runtime_owner("lifecycle");
        let registry = runtime_registry("lifecycle");
        store
            .save(&ServiceState {
                runtime_owner_registry: registry.clone(),
                ..ServiceState::default()
            })
            .expect("runtime lifecycle should save");

        let state_raw = fs::read_to_string(&path).expect("state should be readable");
        let owner_raw = fs::read_to_string(runtime_owner_registry_path(&path))
            .expect("owner registry should be readable");
        let lifecycle_raw = fs::read_to_string(runtime_lifecycle_registry_path(&path))
            .expect("lifecycle sidecar should be readable");
        assert!(!state_raw.contains("lifecycleRecords"));
        assert!(!owner_raw.contains("lifecycleRecords"));
        assert!(lifecycle_raw.contains("records"));
        assert!(lifecycle_raw.contains(&owner.browser_id));
        let state_json: serde_json::Value =
            serde_json::from_str(&state_raw).expect("state should be valid JSON");
        let legacy_state_registry: LegacyRuntimeOwnerRegistry =
            serde_json::from_value(state_json["runtimeOwnerRegistry"].clone())
                .expect("legacy state reader should accept the embedded registry");
        let owner_json: serde_json::Value =
            serde_json::from_str(&owner_raw).expect("owner sidecar should be valid JSON");
        let legacy_owner_registry: LegacyRuntimeOwnerRegistry =
            serde_json::from_value(owner_json["registry"].clone())
                .expect("legacy owner reader should accept the durable registry");
        assert_eq!(legacy_state_registry.revision, registry.revision());
        assert_eq!(&legacy_state_registry.owners, registry.owners());
        assert_eq!(legacy_owner_registry.revision, registry.revision());
        assert_eq!(&legacy_owner_registry.owners, registry.owners());

        let loaded = store.load().expect("new reader should merge the sidecar");
        assert_eq!(loaded.runtime_owner_registry, registry);

        // A present lifecycle sidecar replaces even conflicting owner-sidecar
        // evidence. Its historical revision does not advance owner authority.
        let mut owner_sidecar = registry.clone();
        crate::runtime_owner_transfer::edit_registry_fixture(&mut owner_sidecar)
            .registry_revision += 7;
        let owner_sidecar_snapshot: RuntimeOwnerPersistenceSnapshot = serde_json::from_value(
            serde_json::to_value(&owner_sidecar).expect("owner fixture should serialize"),
        )
        .expect("owner fixture should retain the persistence wire shape");
        fs::write(
            runtime_owner_registry_path(&path),
            runtime_owner_registry_payload(&owner_sidecar_snapshot).unwrap(),
        )
        .unwrap();
        fs::write(
            runtime_lifecycle_registry_path(&path),
            serde_json::to_string(&DurableRuntimeLifecycleRegistry {
                schema_version: RUNTIME_LIFECYCLE_REGISTRY_SCHEMA_VERSION.to_string(),
                registry_revision: u64::MAX,
                records: BTreeMap::new(),
            })
            .unwrap(),
        )
        .unwrap();
        let loaded = store
            .load()
            .expect("present empty lifecycle sidecar should win");
        assert_eq!(
            loaded.runtime_owner_registry,
            owner_sidecar.persistence_projection_without_lifecycle_records()
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn interrupted_prepared_save_reports_outcome_and_recovers_concurrent_handoff() {
        for (sync, expected) in [
            (1, "outcome=uncertain"),
            (2, "outcome=uncertain"),
            (3, "outcome=committed"),
        ] {
            let path = unique_state_path("prepared-save-sync");
            let store = JsonServiceStateStore::new(&path);
            let prepared = store
                .prepare_save(&ServiceState {
                    runtime_owner_registry: runtime_registry("after"),
                    ..ServiceState::default()
                })
                .unwrap()
                .unwrap();
            // A peer added this handoff after preparation. It has no separate
            // presentation receipt that could hide replay of a stale journal.
            let handoff = RemoteViewHandoff {
                id: "peer".into(),
                state: "resolving".into(),
                ..RemoteViewHandoff::default()
            };
            store
                .save(&ServiceState {
                    remote_view_handoffs: BTreeMap::from([(handoff.id.clone(), handoff.clone())]),
                    ..ServiceState::default()
                })
                .unwrap();
            FAIL_DIRECTORY_SYNC.set(sync);
            let error = store.save_prepared(&prepared).unwrap_err();
            assert!(error.contains(expected), "sync {sync}: {error}");
            assert!(error.contains("do not retry"), "{error}");
            for _ in 0..2 {
                let loaded = JsonServiceStateStore::new(&path).load().unwrap();
                assert_eq!(loaded.remote_view_handoffs["peer"], handoff);
                assert!(loaded
                    .runtime_owner_registry
                    .lifecycle_records()
                    .contains_key("browser-after"));
            }
            fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn interrupted_prior_recovery_does_not_claim_the_new_save_committed() {
        let path = unique_state_path("prior-recovery");
        let store = JsonServiceStateStore::new(&path);
        let state = |label| ServiceState {
            runtime_owner_registry: runtime_registry(label),
            ..ServiceState::default()
        };
        FAIL_DIRECTORY_SYNC.set(1);
        store.save(&state("first")).unwrap_err();

        // The prior publication succeeds but its final directory sync fails.
        FAIL_DIRECTORY_SYNC.set(3);
        let error = store.save(&state("second")).unwrap_err();
        assert!(error.contains("new save not started"), "{error}");
        assert!(error.contains("prior transaction"), "{error}");
        assert!(error.contains("outcome=committed"), "{error}");
        let loaded = JsonServiceStateStore::new(&path).load().unwrap();
        let records = loaded.runtime_owner_registry.lifecycle_records();
        assert!(records.contains_key("browser-first"));
        assert!(!records.contains_key("browser-second"));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn failed_rollback_retirement_reports_both_errors_and_possible_replay() {
        let path = unique_state_path("rollback-retirement");
        let store = JsonServiceStateStore::with_save_fault(
            &path,
            ServiceStateSaveBoundary::OwnerRegistryRename,
        );
        FAIL_DIRECTORY_SYNC.set(2);
        let error = store
            .save(&ServiceState {
                runtime_owner_registry: runtime_registry("after"),
                ..ServiceState::default()
            })
            .unwrap_err();
        assert!(error.contains("OwnerRegistryRename"), "{error}");
        assert!(error.contains("injected I/O error"), "{error}");
        assert!(error.contains("outcome=uncertain"), "{error}");
        assert!(error.contains("do not retry"), "{error}");
        for _ in 0..2 {
            let loaded = JsonServiceStateStore::new(&path).load().unwrap();
            assert!(loaded
                .runtime_owner_registry
                .lifecycle_records()
                .contains_key("browser-after"));
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn interrupted_replay_keeps_journal_until_all_registries_are_published() {
        let path = unique_state_path("partial-replay");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let transaction = prepare_service_state_transaction(&ServiceState {
            runtime_owner_registry: runtime_registry("after"),
            ..ServiceState::default()
        })
        .unwrap();
        let journal = service_state_transaction_path(&path);
        fs::write(&journal, serde_json::to_vec(&transaction).unwrap()).unwrap();
        fs::write(&path, b"truncated").unwrap();
        let lifecycle = runtime_lifecycle_registry_path(&path);
        fs::create_dir(&lifecycle).unwrap();
        let error = JsonServiceStateStore::new(&path).load().unwrap_err();
        assert!(error.contains("runtime-lifecycle registry"), "{error}");
        assert!(error.contains("outcome=uncertain"), "{error}");
        assert!(error.contains("do not retry"), "{error}");
        assert!(
            error.contains("agent-browser service state validate --path"),
            "{error}"
        );
        assert!(error.contains(path.to_str().unwrap()), "{error}");
        assert!(!error.contains("service status"), "{error}");
        assert!(journal.exists());
        assert_eq!(fs::read(&path).unwrap(), b"truncated");
        fs::remove_dir(&lifecycle).unwrap();
        for _ in 0..2 {
            let loaded = JsonServiceStateStore::new(&path).load().unwrap();
            assert!(loaded
                .runtime_owner_registry
                .lifecycle_records()
                .contains_key("browser-after"));
            assert!(!journal.exists());
            for (target, expected) in [
                (path.clone(), &transaction.state_payload),
                (
                    remote_view_handoff_registry_path(&path),
                    &transaction.handoff_payload,
                ),
                (
                    runtime_owner_registry_path(&path),
                    transaction.owner_registry_payload.as_ref().unwrap(),
                ),
                (
                    lifecycle.clone(),
                    transaction.lifecycle_registry_payload.as_ref().unwrap(),
                ),
            ] {
                assert_eq!(fs::read_to_string(target).unwrap(), *expected);
            }
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn interrupted_rollback_preserves_published_bytes_until_replacement() {
        let path = unique_state_path("interrupted-rollback");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"published").unwrap();
        // Block staging before the previous generation can be fully written.
        fs::create_dir(temp_state_path(&path)).unwrap();
        assert!(restore_file(&path, Some(b"previous")).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"published");
        fs::remove_dir(temp_state_path(&path)).unwrap();
        restore_file(&path, Some(b"previous")).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"previous");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn four_file_service_state_commit_is_atomic_at_every_write_and_rename_boundary() {
        for boundary in [
            ServiceStateSaveBoundary::HandoffWrite,
            ServiceStateSaveBoundary::OwnerRegistryWrite,
            ServiceStateSaveBoundary::LifecycleRegistryWrite,
            ServiceStateSaveBoundary::StateWrite,
            ServiceStateSaveBoundary::HandoffRename,
            ServiceStateSaveBoundary::OwnerRegistryRename,
            ServiceStateSaveBoundary::LifecycleRegistryRename,
            ServiceStateSaveBoundary::StateRename,
        ] {
            let path = unique_state_path(&format!("atomic-service-state-{boundary:?}"));
            let baseline_store = JsonServiceStateStore::new(&path);
            baseline_store
                .save(&ServiceState {
                    remote_view_handoffs: BTreeMap::from([(
                        "handoff-before".to_string(),
                        RemoteViewHandoff {
                            id: "handoff-before".to_string(),
                            state: "ready".to_string(),
                            ..RemoteViewHandoff::default()
                        },
                    )]),
                    runtime_owner_registry: runtime_registry("before"),
                    ..ServiceState::default()
                })
                .expect("baseline state should save");

            let failing_store = JsonServiceStateStore::with_save_fault(&path, boundary);
            let error = failing_store
                .save(&ServiceState {
                    browsers: BTreeMap::from([(
                        "browser-after".to_string(),
                        BrowserProcess {
                            id: "browser-after".to_string(),
                            ..BrowserProcess::default()
                        },
                    )]),
                    remote_view_handoffs: BTreeMap::from([(
                        "handoff-after".to_string(),
                        RemoteViewHandoff {
                            id: "handoff-after".to_string(),
                            state: "ready".to_string(),
                            ..RemoteViewHandoff::default()
                        },
                    )]),
                    runtime_owner_registry: runtime_registry("after"),
                    ..ServiceState::default()
                })
                .expect_err("injected boundary must fail the transaction");
            assert!(error.contains("injected_service_state_save_failure"));

            let loaded = baseline_store
                .load()
                .expect("failed transaction must leave a readable baseline");
            assert!(loaded.remote_view_handoffs.contains_key("handoff-before"));
            assert!(!loaded.remote_view_handoffs.contains_key("handoff-after"));
            assert!(loaded
                .runtime_owner_registry
                .owner(&runtime_owner("before").profile_identity_digest)
                .is_some());
            assert!(loaded
                .runtime_owner_registry
                .owner(&runtime_owner("after").profile_identity_digest)
                .is_none());
            assert!(loaded
                .runtime_owner_registry
                .lifecycle_records()
                .contains_key("browser-before"));
            assert!(!loaded
                .runtime_owner_registry
                .lifecycle_records()
                .contains_key("browser-after"));
            assert!(!loaded.browsers.contains_key("browser-after"));
            assert!(!service_state_transaction_path(&path).exists());
            let _ = fs::remove_dir_all(path.parent().unwrap());
        }
    }

    #[test]
    fn invalid_state_file_returns_error() {
        let path = unique_state_path("bad-service-state");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not-json").unwrap();
        let store = JsonServiceStateStore::new(&path);

        let err = store.load().expect_err("invalid state should fail");

        assert!(err.contains("Invalid service state JSON"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn load_backfills_derived_incidents() {
        let path = unique_state_path("service-state-incidents");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{
  "events": [
    {
      "id": "event-1",
      "timestamp": "2026-04-22T00:00:00Z",
      "kind": "reconciliation_error",
      "message": "Failed to reconcile service state"
    }
  ]
}"#,
        )
        .unwrap();
        let store = JsonServiceStateStore::new(&path);

        let state = store.load().expect("state should load");

        assert_eq!(
            state.incidents,
            vec![crate::native::service_model::ServiceIncident {
                id: "service".to_string(),
                label: "Service incidents".to_string(),
                state: crate::native::service_model::ServiceIncidentState::Service,
                severity: crate::native::service_model::ServiceIncidentSeverity::Error,
                escalation: crate::native::service_model::ServiceIncidentEscalation::ServiceTriage,
                recommended_action: "Inspect service logs, reconciliation state, and recent jobs."
                    .to_string(),
                latest_timestamp: "2026-04-22T00:00:00Z".to_string(),
                latest_message: "Failed to reconcile service state".to_string(),
                latest_kind: "reconciliation_error".to_string(),
                event_ids: vec!["event-1".to_string()],
                ..crate::native::service_model::ServiceIncident::default()
            }]
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
