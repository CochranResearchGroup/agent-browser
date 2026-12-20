use super::{
    import::{registration_projection, verify_import, MigrationSource},
    RegistrationStore, ServiceState,
};
use rusqlite::{params, Connection, TransactionBehavior};
use serde_json::Value;
use std::collections::BTreeMap;

const OPERATION_MAPS: [&str; 8] = [
    "jobs",
    "jobExecutionWorkers",
    "authenticationRuns",
    "challengeTasks",
    "profileRecoveryReceipts",
    "profileResetReceipts",
    "profileLifecycleEffectReceipts",
    "profileLeaseReconcileReceipts",
];

pub(super) fn initialize(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS operation_import(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1)
         );
         CREATE TABLE IF NOT EXISTS operation_records(
            family TEXT NOT NULL,
            id TEXT NOT NULL CHECK(length(id)>0),
            body TEXT NOT NULL CHECK(json_valid(body) AND json_type(body)='object'),
            PRIMARY KEY(family,id)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS operation_events(
            position INTEGER PRIMARY KEY CHECK(position>=0),
            body TEXT NOT NULL CHECK(json_valid(body) AND json_type(body)='object')
         );",
    )
}

impl RegistrationStore {
    /// Stage the operation evidence for this exact legacy source, in the same
    /// transaction as its completeness marker. Repeat staging verifies the
    /// original records without rewriting or dispatching operations.
    pub(in crate::native::service_store) fn stage_operations(
        &mut self,
        source: &MigrationSource,
    ) -> Result<(), String> {
        self.stage_operations_with(source, |_| {})
    }

    fn stage_operations_with(
        &mut self,
        source: &MigrationSource,
        mut checkpoint: impl FnMut(bool),
    ) -> Result<(), String> {
        let _guard = MigrationSource::lock(&source.path)?;
        source.verify_current()?;
        let expected = OperationRecords::from_state(source.state())?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| error.to_string())?;
        verify_import(
            &tx,
            &source.digest,
            &registration_projection(source.state()),
        )?;
        if !has_import(&tx)? {
            expected.write(&tx)?;
        }
        expected.verify(&tx)?;
        source.verify_current()?;
        checkpoint(false);
        tx.commit().map_err(|error| error.to_string())?;
        checkpoint(true);
        Ok(())
    }
}

fn has_import(connection: &Connection) -> Result<bool, String> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM operation_import WHERE singleton=1)",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())
}

#[derive(PartialEq, Eq)]
struct OperationRecords {
    records: BTreeMap<String, BTreeMap<String, Value>>,
    events: Vec<Value>,
}

impl OperationRecords {
    fn empty() -> Self {
        Self {
            records: OPERATION_MAPS
                .into_iter()
                .map(|family| (family.to_owned(), BTreeMap::new()))
                .collect(),
            events: Vec::new(),
        }
    }

    // Use the model's persisted serialization for challenge and authentication
    // records. The adapter never interprets or updates their authority.
    fn from_state(state: &ServiceState) -> Result<Self, String> {
        let mut envelope = serde_json::to_value(state).map_err(|error| error.to_string())?;
        let fields = envelope
            .as_object_mut()
            .expect("Service State is an object");
        let mut projection = Self::empty();
        for (family, records) in &mut projection.records {
            if let Some(value) = fields.remove(family) {
                *records = serde_json::from_value(value).map_err(|error| error.to_string())?;
            }
        }
        let events = fields
            .remove("events")
            .ok_or("sqlite_migration_missing_events")?;
        projection.events = serde_json::from_value(events).map_err(|error| error.to_string())?;
        Ok(projection)
    }

    fn write(&self, connection: &Connection) -> Result<(), String> {
        let mut records = connection
            .prepare("INSERT INTO operation_records(family,id,body) VALUES (?1,?2,?3)")
            .map_err(|error| error.to_string())?;
        for (family, rows) in &self.records {
            for (id, body) in rows {
                records
                    .execute(params![family, id, body.to_string()])
                    .map_err(|error| error.to_string())?;
            }
        }
        let mut events = connection
            .prepare("INSERT INTO operation_events(position,body) VALUES (?1,?2)")
            .map_err(|error| error.to_string())?;
        for (position, event) in self.events.iter().enumerate() {
            let position = i64::try_from(position).map_err(|error| error.to_string())?;
            events
                .execute(params![position, event.to_string()])
                .map_err(|error| error.to_string())?;
        }
        connection
            .execute("INSERT INTO operation_import(singleton) VALUES (1)", [])
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    fn read(connection: &Connection) -> Result<Self, String> {
        let mut result = Self::empty();
        let mut records = connection
            .prepare("SELECT family,id,body FROM operation_records")
            .map_err(|error| error.to_string())?;
        let mut rows = records.query([]).map_err(|error| error.to_string())?;
        while let Some(row) = rows.next().map_err(|error| error.to_string())? {
            let family: String = row.get(0).map_err(|error| error.to_string())?;
            let id: String = row.get(1).map_err(|error| error.to_string())?;
            let body: String = row.get(2).map_err(|error| error.to_string())?;
            result
                .records
                .get_mut(&family)
                .ok_or_else(|| format!("sqlite_migration_unknown_operation_family:{family}"))?
                .insert(
                    id,
                    serde_json::from_str(&body).map_err(|error| error.to_string())?,
                );
        }
        let mut events = connection
            .prepare("SELECT position,body FROM operation_events ORDER BY position")
            .map_err(|error| error.to_string())?;
        let mut rows = events.query([]).map_err(|error| error.to_string())?;
        while let Some(row) = rows.next().map_err(|error| error.to_string())? {
            let position: i64 = row.get(0).map_err(|error| error.to_string())?;
            if usize::try_from(position).ok() != Some(result.events.len()) {
                return Err("sqlite_migration_operation_event_order_invalid".into());
            }
            let body: String = row.get(1).map_err(|error| error.to_string())?;
            result
                .events
                .push(serde_json::from_str(&body).map_err(|error| error.to_string())?);
        }
        Ok(result)
    }

    fn verify(&self, connection: &Connection) -> Result<(), String> {
        if !has_import(connection)? {
            return Err("sqlite_migration_unstaged_operations".into());
        }
        if *self != Self::read(connection)? {
            return Err("sqlite_migration_operation_roundtrip_mismatch".into());
        }
        Ok(())
    }

    fn apply(self, state: &mut ServiceState) -> Result<(), String> {
        let mut envelope = serde_json::to_value(&*state).map_err(|error| error.to_string())?;
        let fields = envelope
            .as_object_mut()
            .expect("Service State is an object");
        for (family, records) in self.records {
            fields.insert(family, Value::Object(records.into_iter().collect()));
        }
        fields.insert("events".into(), Value::Array(self.events));
        let mut recovered: ServiceState =
            serde_json::from_value(envelope).map_err(|error| error.to_string())?;
        recovered.entity_sources = std::mem::take(&mut state.entity_sources);
        *state = recovered;
        Ok(())
    }
}

/// Restore the migration projection only when its completeness marker is
/// committed. The caller must keep the connection in its read transaction.
pub(super) fn read_operations(
    connection: &Connection,
    state: &mut ServiceState,
) -> Result<(), String> {
    if has_import(connection)? {
        OperationRecords::read(connection)?.apply(state)?;
    }
    Ok(())
}

pub(super) fn verify_operations(
    connection: &Connection,
    expected: &ServiceState,
) -> Result<(), String> {
    OperationRecords::from_state(expected)?.verify(connection)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, path::PathBuf, process::Command};

    const CHILD_DIR: &str = "AGENT_BROWSER_SQLITE_OPERATION_TEST_DIR";
    const CHILD_BOUNDARY: &str = "AGENT_BROWSER_SQLITE_OPERATION_TEST_BOUNDARY";
    const ABRUPT_EXIT: i32 = 79;

    #[test]
    fn operation_import_crash_child() {
        let Some(dir) = std::env::var_os(CHILD_DIR).map(PathBuf::from) else {
            return;
        };
        let after_commit = std::env::var(CHILD_BOUNDARY).unwrap() == "after";
        let source = MigrationSource::capture(&dir.join("state.json")).unwrap();
        let mut store = RegistrationStore::open(&dir.join("operations.sqlite")).unwrap();
        store
            .stage_operations_with(&source, |committed| {
                if committed == after_commit {
                    std::process::exit(ABRUPT_EXIT);
                }
            })
            .unwrap();
        panic!("operation migration did not reach the requested checkpoint");
    }

    #[test]
    fn operation_import_atomic_across_process_exit() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                fs::remove_dir_all(&self.0).unwrap();
            }
        }

        let dir = std::env::temp_dir().join(format!(
            "service-sqlite-operation-crash-{}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        let fixture = Fixture(dir);
        let source_path = fixture.0.join("state.json");
        let staged = fixture.0.join("operations.sqlite");
        let provenance = json!({"requestId":"request-1","jobId":"job-1","action":"close"});
        let failure = json!({
            "code": "outcome_uncertain",
            "effectState": "effect_uncertain",
            "retryDisposition": "inspect_before_retry",
            "recommendedAction": "inspect_operation",
            "executableNextAction": {"kind":"inspect_operation","jobId":"job-1"}
        });
        let terminal = json!({
            "schemaVersion":"agent-browser.service-terminal-outcome.v1",
            "state":"failed",
            "phase":"commit",
            "effectState":"effect_uncertain",
            "retryDisposition":"inspect_before_retry",
            "failure": failure,
            "provenance": provenance,
            "completedAt":"2026-01-01T00:00:02Z"
        });
        let initial = json!({
            "stateRevision": 7,
            "jobs": {
                "job-1": {
                    "id":"job-1","action":"close","state":"failed",
                    "provenance": provenance,"terminalOutcome": terminal,"failure": failure,
                    "result":{"effectId":"original-effect","dispatchCount":1}
                },
                "job-2": {"id":"job-2","action":"open","state":"running"}
            },
            "jobExecutionWorkers": {
                "job-2": {
                    "provenance":{"jobId":"job-2"},"startedAt":"2026-01-01T00:00:01Z",
                    "hostId":null,"bootEpoch":"boot","pidNamespace":"ns","pid":42,"startToken":"token"
                }
            },
            "events":[
                {"id":"event-z","kind":"reconciliation"},
                {"id":"event-a","kind":"job_terminal","provenance":provenance,"terminalOutcome":terminal}
            ]
        });
        let bytes = serde_json::to_vec(&initial).unwrap();
        fs::write(&source_path, &bytes).unwrap();
        let source = MigrationSource::capture(&source_path).unwrap();
        RegistrationStore::open(&staged)
            .unwrap()
            .stage_registrations(&source)
            .unwrap();

        let test_module = module_path!().split_once("::").unwrap().1;
        for boundary in ["before", "after"] {
            let output = Command::new(std::env::current_exe().unwrap())
                .arg(format!("{test_module}::operation_import_crash_child"))
                .args(["--exact", "--nocapture"])
                .env(CHILD_DIR, &fixture.0)
                .env(CHILD_BOUNDARY, boundary)
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(ABRUPT_EXIT),
                "child {boundary}: {:?}",
                output
            );
            let store = RegistrationStore::open(&staged).unwrap();
            let mut recovered = ServiceState::default();
            if boundary == "before" {
                assert!(verify_operations(&store.0, source.state()).is_err());
                read_operations(&store.0, &mut recovered).unwrap();
                assert!(recovered.jobs.is_empty());
                assert!(recovered.job_execution_workers.is_empty());
                assert!(recovered.events.is_empty());
            } else {
                verify_operations(&store.0, source.state()).unwrap();
                read_operations(&store.0, &mut recovered).unwrap();
                assert_eq!(recovered.jobs, source.state().jobs);
                assert_eq!(
                    recovered.job_execution_workers,
                    source.state().job_execution_workers
                );
                assert_eq!(recovered.events, source.state().events);
            }
        }

        let mut store = RegistrationStore::open(&staged).unwrap();
        store.stage_operations(&source).unwrap();
        let mut older = initial;
        older["stateRevision"] = json!(6);
        older["jobs"]["job-1"]["state"] = json!("running");
        older["jobs"]["job-1"]["terminalOutcome"] = serde_json::Value::Null;
        let older_path = fixture.0.join("older.json");
        fs::write(&older_path, serde_json::to_vec(&older).unwrap()).unwrap();
        let older = MigrationSource::capture(&older_path).unwrap();
        assert!(store.stage_operations(&older).is_err());
        let mut recovered = ServiceState::default();
        read_operations(&store.0, &mut recovered).unwrap();
        let job = serde_json::to_value(&recovered.jobs["job-1"]).unwrap();
        assert_eq!(job["state"], "failed");
        assert_eq!(job["result"]["effectId"], "original-effect");
        assert_eq!(job["result"]["dispatchCount"], 1);
        assert_eq!(
            job["terminalOutcome"]["failure"]["executableNextAction"],
            json!({"kind":"inspect_operation","jobId":"job-1"})
        );
        assert_eq!(fs::read(source_path).unwrap(), bytes);
    }
}
