//! Staged durable handoff intent and lifecycle evidence.

use super::{
    import::{registration_projection, verify_import, MigrationSource},
    RegistrationStore,
};
use crate::native::service_store::{
    load_remote_view_handoff_registry, load_remote_view_presentation_registry,
    load_runtime_lifecycle_registry, load_runtime_owner_registry,
    merge_remote_view_handoff_registries, RemoteViewHandoffRegistry, ServiceState,
    REMOTE_VIEW_HANDOFFS_SCHEMA_VERSION, REMOTE_VIEW_PRESENTATIONS_SCHEMA_VERSION,
    RUNTIME_LIFECYCLE_REGISTRY_SCHEMA_VERSION, RUNTIME_OWNER_REGISTRY_SCHEMA_VERSION,
};
use agent_browser_lease_authority::RuntimeLifecycleRecord;
use agent_browser_service_model::{
    DisplayAllocation, PresentationCapacityAuthority, RemoteViewAcquisitionLease,
    RemoteViewHandoff, RemoteViewRoute, RoutePoolEntry, RuntimeOwnerPersistenceSnapshot,
    ViewerLease,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

/// The caller holds the legacy repository fence and has rejected any surviving
/// publication journal. Presentation receipts can update a retained identity
/// but cannot establish that a handoff still exists.
pub(super) fn reconcile_source_handoffs(
    path: &Path,
    state: &mut ServiceState,
) -> Result<(), String> {
    let compatibility = load_remote_view_handoff_registry(path)?;
    let mut presentation = load_remote_view_presentation_registry(path)?;
    let owners = load_runtime_owner_registry(path)?;
    let lifecycle = load_runtime_lifecycle_registry(path)?;
    for (found, expected) in [
        (
            compatibility.schema_version.as_str(),
            REMOTE_VIEW_HANDOFFS_SCHEMA_VERSION,
        ),
        (
            presentation.schema_version.as_str(),
            REMOTE_VIEW_PRESENTATIONS_SCHEMA_VERSION,
        ),
        (
            owners.schema_version.as_str(),
            RUNTIME_OWNER_REGISTRY_SCHEMA_VERSION,
        ),
        (
            lifecycle.schema_version.as_str(),
            RUNTIME_LIFECYCLE_REGISTRY_SCHEMA_VERSION,
        ),
    ] {
        if !found.is_empty() && found != expected {
            return Err(format!(
                "sqlite_migration_handoff_sidecar_schema_unsupported:{found}"
            ));
        }
    }
    for registry in [&compatibility.handoffs, &presentation.handoffs] {
        for (id, handoff) in registry {
            if id.trim().is_empty() || *id != handoff.id {
                return Err(format!("sqlite_migration_ambiguous_mapping:handoff:{id}"));
            }
        }
    }
    let primary = std::mem::take(&mut state.remote_view_handoffs);
    let mut retained = if compatibility.schema_version.is_empty() {
        let mut retained = primary.clone();
        retained.extend(compatibility.handoffs);
        retained
    } else {
        // The versioned compatibility registry is a complete publication.
        // Primary-only records can predate a removal from that registry.
        compatibility.handoffs
    };
    let mut primary_overlap = BTreeMap::new();
    for (id, record) in primary {
        if record.state == "deleted" {
            retained.insert(id, record);
        } else if retained.contains_key(&id) {
            primary_overlap.insert(id, record);
        }
    }
    presentation.handoffs.retain(|id, candidate| {
        retained.get(id).is_some_and(|record| {
            record.state != "deleted"
                && (candidate.state == "deleted"
                    || candidate
                        .presentation_receipt
                        .as_ref()
                        .is_some_and(|receipt| {
                            candidate.browser_id.as_deref()
                                == Some(receipt.logical_browser_id.as_str())
                                && candidate.target_id.as_deref()
                                    == Some(receipt.target_id.as_str())
                        }))
        })
    });
    let tombstones: BTreeMap<_, _> = retained
        .iter()
        .filter(|(_, record)| record.state == "deleted")
        .map(|(id, record)| (id.clone(), record.clone()))
        .collect();
    let retained = merge_remote_view_handoff_registries(
        RemoteViewHandoffRegistry {
            schema_version: String::new(),
            handoffs: primary_overlap,
        },
        RemoteViewHandoffRegistry {
            schema_version: String::new(),
            handoffs: retained,
        },
    );
    state.remote_view_handoffs =
        merge_remote_view_handoff_registries(presentation, retained).handoffs;
    state.remote_view_handoffs.extend(tombstones);
    super::super::restore_owner_evidence(state, owners, lifecycle);
    Ok(())
}

pub(super) fn initialize(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS handoff_import(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            source_digest BLOB NOT NULL CHECK(length(source_digest)=32),
            body TEXT NOT NULL CHECK(json_valid(body))
        );
        CREATE TABLE IF NOT EXISTS handoff_evidence(
            family TEXT NOT NULL CHECK(family IN (
                'handoff','display','route','route_pool','acquisition','viewer','lifecycle'
            )),
            id TEXT NOT NULL CHECK(length(trim(id))>0),
            body TEXT NOT NULL CHECK(json_valid(body) AND json_extract(body,
                CASE WHEN family='lifecycle' THEN '$.logicalBrowserId' ELSE '$.id' END
            ) IS id),
            PRIMARY KEY(family,id)
        ) WITHOUT ROWID;",
    )
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HandoffMetadata {
    owner_registry: RuntimeOwnerPersistenceSnapshot,
    lifecycle_registry_revision: u64,
    boot_hosts: BTreeMap<String, String>,
    presentation_capacity: Option<PresentationCapacityAuthority>,
}

#[derive(Debug, PartialEq, Eq)]
struct HandoffEvidence {
    metadata: HandoffMetadata,
    handoffs: BTreeMap<String, RemoteViewHandoff>,
    displays: BTreeMap<String, DisplayAllocation>,
    routes: BTreeMap<String, RemoteViewRoute>,
    route_pool: BTreeMap<String, RoutePoolEntry>,
    acquisitions: BTreeMap<String, RemoteViewAcquisitionLease>,
    viewers: BTreeMap<String, ViewerLease>,
    lifecycle: BTreeMap<String, RuntimeLifecycleRecord>,
}

impl HandoffEvidence {
    fn from_source(source: &MigrationSource) -> Result<Self, String> {
        let state = source.state();
        let agent_browser_service_model::RuntimeOwnerPersistenceParts {
            owner_registry,
            lifecycle_registry_revision,
            lifecycle_records,
        } = super::super::owner_evidence(state);
        let lifecycle = load_runtime_lifecycle_registry(&source.path)?;
        let lifecycle_registry_revision = if lifecycle.schema_version.is_empty() {
            lifecycle_registry_revision
        } else {
            lifecycle.registry_revision
        };
        Ok(Self {
            metadata: HandoffMetadata {
                owner_registry,
                lifecycle_registry_revision,
                boot_hosts: state.boot_hosts.clone(),
                presentation_capacity: state.presentation_capacity.clone(),
            },
            handoffs: state.remote_view_handoffs.clone(),
            displays: state.display_allocations.clone(),
            routes: state.remote_view_routes.clone(),
            route_pool: state.route_pool.clone(),
            acquisitions: state.remote_view_acquisition_leases.clone(),
            viewers: state.viewer_leases.clone(),
            lifecycle: lifecycle_records,
        })
    }

    fn write(&self, connection: &Connection, digest: &[u8; 32]) -> Result<(), String> {
        let body = serde_json::to_string(&self.metadata).map_err(|error| error.to_string())?;
        connection
            .execute(
                "INSERT INTO handoff_import(singleton,source_digest,body) VALUES (1,?1,?2)",
                params![digest.as_slice(), body],
            )
            .map_err(|error| error.to_string())?;
        write_records(connection, "handoff", &self.handoffs)?;
        write_records(connection, "display", &self.displays)?;
        write_records(connection, "route", &self.routes)?;
        write_records(connection, "route_pool", &self.route_pool)?;
        write_records(connection, "acquisition", &self.acquisitions)?;
        write_records(connection, "viewer", &self.viewers)?;
        write_records(connection, "lifecycle", &self.lifecycle)
    }

    fn read(connection: &Connection, body: &str) -> Result<Self, String> {
        Ok(Self {
            metadata: serde_json::from_str(body).map_err(|error| error.to_string())?,
            handoffs: read_records(connection, "handoff")?,
            displays: read_records(connection, "display")?,
            routes: read_records(connection, "route")?,
            route_pool: read_records(connection, "route_pool")?,
            acquisitions: read_records(connection, "acquisition")?,
            viewers: read_records(connection, "viewer")?,
            lifecycle: read_records(connection, "lifecycle")?,
        })
    }
}

fn write_records<T: Serialize>(
    connection: &Connection,
    family: &str,
    records: &BTreeMap<String, T>,
) -> Result<(), String> {
    let mut statement = connection
        .prepare("INSERT INTO handoff_evidence(family,id,body) VALUES (?1,?2,?3)")
        .map_err(|error| error.to_string())?;
    for (id, record) in records {
        let body = serde_json::to_string(record).map_err(|error| error.to_string())?;
        statement
            .execute(params![family, id, body])
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn read_records<T: DeserializeOwned>(
    connection: &Connection,
    family: &str,
) -> Result<BTreeMap<String, T>, String> {
    let mut statement = connection
        .prepare("SELECT id,body FROM handoff_evidence WHERE family=?1 ORDER BY id")
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([family], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| error.to_string())?;
    rows.map(|row| {
        let (id, body) = row.map_err(|error| error.to_string())?;
        let record = serde_json::from_str(&body).map_err(|error| error.to_string())?;
        Ok((id, record))
    })
    .collect()
}

fn read_import(connection: &Connection) -> Result<Option<(Vec<u8>, String)>, String> {
    connection
        .query_row(
            "SELECT source_digest,body FROM handoff_import WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())
}

pub(in crate::native::service_store) fn verify_handoffs_in_transaction(
    connection: &Connection,
    source: &MigrationSource,
) -> Result<(), String> {
    verify_import(
        connection,
        &source.digest,
        &registration_projection(source.state()),
    )?;
    verify_evidence(
        connection,
        &source.digest,
        &HandoffEvidence::from_source(source)?,
    )
}

fn verify_evidence(
    connection: &Connection,
    digest: &[u8; 32],
    expected: &HandoffEvidence,
) -> Result<(), String> {
    let (staged_digest, body) =
        read_import(connection)?.ok_or("sqlite_migration_unstaged_handoffs")?;
    if staged_digest != digest.as_slice() {
        return Err("sqlite_migration_staged_source_changed".into());
    }
    if HandoffEvidence::read(connection, &body)? != *expected {
        return Err("sqlite_migration_handoff_roundtrip_mismatch".into());
    }
    Ok(())
}

/// Reconstruct retained handoff intent for inspection. Old provider URLs,
/// viewer leases and exact process/route readiness remain evidence in SQLite.
pub(super) fn read_handoffs(
    connection: &Connection,
    state: &mut ServiceState,
) -> Result<(), String> {
    if read_import(connection)?.is_none() {
        return Ok(());
    }
    let mut handoffs = read_records::<RemoteViewHandoff>(connection, "handoff")?;
    handoffs.retain(|_, handoff| handoff.state != "deleted");
    for handoff in handoffs.values_mut() {
        handoff.state = "requires_revalidation".into();
        handoff.last_route_id = None;
        handoff.last_route_pool_entry_id = None;
        handoff.last_display_allocation_id = None;
        handoff.last_resolution = None;
        if let Some(receipt) = handoff.presentation_receipt.as_mut() {
            // The next exact presentation must advance the retained generation.
            receipt.state = "requires_revalidation".into();
            receipt.dashboard_deployment_generation.clear();
            receipt.daemon_owner_generation = None;
            receipt.process_instance_digest = None;
            receipt.route_id.clear();
            receipt.display_allocation_id.clear();
        }
    }
    state.remote_view_handoffs = handoffs;
    Ok(())
}

impl RegistrationStore {
    pub(in crate::native::service_store) fn stage_handoffs(
        &mut self,
        source: &MigrationSource,
    ) -> Result<(), String> {
        let _guard = MigrationSource::lock(&source.path)?;
        source.verify_current()?;
        let expected = HandoffEvidence::from_source(source)?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| error.to_string())?;
        verify_import(
            &tx,
            &source.digest,
            &registration_projection(source.state()),
        )?;
        if read_import(&tx)?.is_none() {
            expected.write(&tx, &source.digest)?;
        }
        verify_evidence(&tx, &source.digest, &expected)?;
        source.verify_current()?;
        tx.commit().map_err(|error| error.to_string())
    }

    pub(in crate::native::service_store) fn verify_handoffs(
        &self,
        source: &MigrationSource,
    ) -> Result<(), String> {
        let _guard = MigrationSource::lock(&source.path)?;
        source.verify_current()?;
        let tx = self
            .0
            .unchecked_transaction()
            .map_err(|error| error.to_string())?;
        verify_handoffs_in_transaction(&tx, source)?;
        source.verify_current()?;
        tx.commit().map_err(|error| error.to_string())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, path::PathBuf};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("sqlite-handoffs-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sqlite_handoffs_reopen_preserves_retained_intent_without_old_visibility() {
        let dir = Fixture::new();
        let path = dir.0.join("state.json");
        let database = dir.0.join("staged.sqlite");
        fs::write(
            &path,
            serde_json::to_vec(&json!({
                "remoteViewHandoffs": {
                    "kept": {
                        "id": "kept",
                        "state": "ready",
                        "browserId": "browser-one",
                        "lastRouteId": "stale-route",
                        "lastResolution": {"operatorVisible": {"state": "ready"}},
                        "intent": {"viewerMode": "observe"}
                    },
                    "gone": {
                        "id": "gone",
                        "state": "deleted",
                        "browserId": "browser-two"
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let source = MigrationSource::capture(&path).unwrap();
        {
            let mut store = RegistrationStore::open(&database).unwrap();
            store.stage_registrations(&source).unwrap();
            store.stage_handoffs(&source).unwrap();
        }
        let mut reopened = RegistrationStore::open(&database).unwrap();
        reopened.stage_handoffs(&source).unwrap();
        reopened.verify_handoffs(&source).unwrap();
        let snapshot = reopened.snapshot().unwrap();
        let retained = snapshot.remote_view_handoffs.get("kept").unwrap();
        assert_eq!(retained.browser_id.as_deref(), Some("browser-one"));
        assert_eq!(retained.intent, json!({"viewerMode": "observe"}));
        assert!(retained.last_route_id.is_none());
        assert!(retained.last_resolution.is_none());
        assert!(!snapshot.remote_view_handoffs.contains_key("gone"));
    }

    fn write_json(path: &Path, body: &serde_json::Value) {
        fs::write(path, serde_json::to_vec(body).unwrap()).unwrap();
    }

    fn handoff(id: &str, browser: &str, generation: u64) -> serde_json::Value {
        json!({
            "id": id,
            "state": "ready",
            "browserId": browser,
            "profileId": "profile-one",
            "targetId": "target-one",
            "lastRouteId": "route-one",
            "lastResolution": {"status":"ready"},
            "intent": {"viewerMode":"observe"},
            "presentationReceipt": {
                "schemaVersion": "fixture.v1",
                "generation": generation,
                "dashboardDeploymentGeneration": "prior-deployment",
                "logicalBrowserId": browser,
                "daemonOwnerGeneration": 4,
                "processInstanceDigest": "prior-process",
                "targetId": "target-one",
                "requiredStreamProvider":"rdp_gateway",
                "observedStreamProvider":"rdp_gateway",
                "routeId": "route-one",
                "displayAllocationId": "display-one",
                "observedAt": "2026-01-01T00:00:00Z",
                "state": "ready"
            }
        })
    }

    #[test]
    fn sqlite_handoffs_newer_evidence_cannot_resurrect_removed_link_or_grant_viewer_after_reopen() {
        use crate::native::service_store::{
            remote_view_handoff_registry_path, remote_view_presentation_registry_path,
            runtime_lifecycle_registry_path, runtime_owner_registry_path,
        };

        let fixture = Fixture::new();
        let path = fixture.0.join("state.json");
        let database = fixture.0.join("staged.sqlite");
        write_json(
            &path,
            &json!({
                "stateRevision": 12,
                "remoteViewHandoffs": {"gone": handoff("gone", "browser-old", 1)},
                "viewerLeases": {
                    "viewer-one": {"id":"viewer-one","state":"active","viewerRole":"controller","bootEpoch":"previous-boot"}
                },
            }),
        );
        let compatibility = remote_view_handoff_registry_path(&path);
        write_json(
            &compatibility,
            &json!({
                "schemaVersion": REMOTE_VIEW_HANDOFFS_SCHEMA_VERSION,
                "handoffs": {"kept": handoff("kept", "browser-old", 1)},
            }),
        );
        write_json(
            &remote_view_presentation_registry_path(&path),
            &json!({
                "schemaVersion": REMOTE_VIEW_PRESENTATIONS_SCHEMA_VERSION,
                "handoffs": {
                    "kept": handoff("kept", "browser-exact", 2),
                    "gone": handoff("gone", "browser-old", 10)
                },
            }),
        );
        write_json(
            &runtime_owner_registry_path(&path),
            &json!({
                "schemaVersion": RUNTIME_OWNER_REGISTRY_SCHEMA_VERSION,
                "registry": {"revision": 4},
            }),
        );
        write_json(
            &runtime_lifecycle_registry_path(&path),
            &json!({
                "schemaVersion": RUNTIME_LIFECYCLE_REGISTRY_SCHEMA_VERSION,
                "registryRevision": 8,
                "records": {
                    "browser-exact": {
                        "logicalBrowserId": "browser-exact",
                        "profileIdentityDigest": "profile-digest",
                        "ownerGeneration": 4,
                        "bootEpoch": "previous-boot",
                        "terminalEvidence": ["captured-owner-history"],
                    }
                },
            }),
        );

        let source = MigrationSource::capture(&path).unwrap();
        let mut store = RegistrationStore::open(&database).unwrap();
        store.stage_registrations(&source).unwrap();
        store.stage_handoffs(&source).unwrap();
        drop(store);

        let mut store = RegistrationStore::open(&database).unwrap();
        store.stage_handoffs(&source).unwrap();
        store.verify_handoffs(&source).unwrap();
        let snapshot = store.snapshot().unwrap();
        assert_eq!(snapshot.remote_view_handoffs.len(), 1);
        let retained = &snapshot.remote_view_handoffs["kept"];
        assert_eq!(retained.browser_id.as_deref(), Some("browser-exact"));
        assert_eq!(retained.intent, json!({"viewerMode": "observe"}));
        assert_eq!(retained.state, "requires_revalidation");
        let receipt = retained.presentation_receipt.as_ref().unwrap();
        assert_eq!(receipt.generation, 2);
        assert_eq!(receipt.state, "requires_revalidation");
        assert!(receipt.process_instance_digest.is_none());
        assert!(receipt.route_id.is_empty());
        use crate::native::remote_view_handoff::{
            apply_remote_view_handoff_route_hints, remote_view_handoff_ready_owner_session,
        };
        let mut command =
            json!({"action":"service_remote_view_handoff_resolve", "handoffId":"kept"});
        apply_remote_view_handoff_route_hints(&snapshot, &mut command);
        assert_eq!(command["browserId"], "browser-exact");
        assert!(remote_view_handoff_ready_owner_session(&snapshot, retained).is_none());
        let mut deleted =
            json!({"action":"service_remote_view_handoff_resolve", "handoffId":"gone"});
        apply_remote_view_handoff_route_hints(&snapshot, &mut deleted);
        assert!(deleted.get("browserId").is_none());
        assert!(snapshot.viewer_leases.is_empty());
        assert!(snapshot.remote_view_routes.is_empty());

        let (_, metadata) = read_import(&store.0).unwrap().unwrap();
        let evidence = HandoffEvidence::read(&store.0, &metadata).unwrap();
        assert_eq!(evidence.metadata.lifecycle_registry_revision, 8);
        assert_eq!(evidence.lifecycle["browser-exact"].owner_generation, 4);
        assert_eq!(
            evidence.lifecycle["browser-exact"].boot_epoch.as_deref(),
            Some("previous-boot")
        );
        assert_eq!(
            evidence.handoffs["kept"]
                .presentation_receipt
                .as_ref()
                .unwrap()
                .generation,
            2
        );
        assert_eq!(evidence.viewers["viewer-one"].viewer_role, "controller");

        // A writer removes the surviving link after capture. Existing staging
        // cannot verify or restage that stale capture, and deleting a link does
        // not create a staged replacement or overwrite the retained receipt.
        write_json(
            &compatibility,
            &json!({
                "schemaVersion": REMOTE_VIEW_HANDOFFS_SCHEMA_VERSION, "handoffs": {},
            }),
        );
        assert_eq!(
            store.verify_handoffs(&source).unwrap_err(),
            "sqlite_migration_source_changed"
        );
        let refreshed = MigrationSource::capture(&path).unwrap();
        assert!(refreshed.state().remote_view_handoffs.is_empty());
        assert_eq!(
            store.stage_handoffs(&refreshed).unwrap_err(),
            "sqlite_migration_staged_source_changed"
        );
    }

    #[test]
    fn sqlite_handoffs_roll_back_failed_publication_and_retry_same_source() {
        let fixture = Fixture::new();
        let path = fixture.0.join("state.json");
        let database = fixture.0.join("staged.sqlite");
        write_json(
            &path,
            &json!({
                "remoteViewHandoffs": {"kept": handoff("kept", "browser-exact", 1)},
                "viewerLeases": {"viewer-one":{"id":"viewer-one"}},
            }),
        );
        let source = MigrationSource::capture(&path).unwrap();
        let mut store = RegistrationStore::open(&database).unwrap();
        store.stage_registrations(&source).unwrap();
        store.0.execute_batch(
            "CREATE TRIGGER fail_viewer BEFORE INSERT ON handoff_evidence
             WHEN NEW.family='viewer' BEGIN SELECT RAISE(ABORT,'injected publication failure'); END;"
        ).unwrap();

        let error = store.stage_handoffs(&source).unwrap_err();
        assert!(error.contains("injected publication failure"), "{error}");
        assert!(store.snapshot().unwrap().remote_view_handoffs.is_empty());
        assert_eq!(
            store.verify_handoffs(&source).unwrap_err(),
            "sqlite_migration_unstaged_handoffs"
        );
        drop(store);

        let mut store = RegistrationStore::open(&database).unwrap();
        store.0.execute_batch("DROP TRIGGER fail_viewer").unwrap();
        store.stage_handoffs(&source).unwrap();
        store.verify_handoffs(&source).unwrap();
        assert_eq!(
            store.snapshot().unwrap().remote_view_handoffs["kept"]
                .browser_id
                .as_deref(),
            Some("browser-exact")
        );
    }
}
