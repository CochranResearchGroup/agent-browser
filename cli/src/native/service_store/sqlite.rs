//! Staged registration store. Production continues to use the JSON repository.
pub(super) mod backup;
pub(super) mod cutover;
pub(super) mod handoffs;
pub(super) mod import;
pub(super) mod operations;
pub(super) mod remedy;

use super::ServiceState;
use crate::native::service_model::BrowserProfile;
use rusqlite::{params, Connection, TransactionBehavior};
use std::path::Path;

pub(super) struct RegistrationStore(Connection);

impl RegistrationStore {
    /// Stage registrations separately from the Browser Runtime session catalog.
    pub(super) fn open(path: &Path) -> Result<Self, String> {
        let db = Connection::open(path).map_err(|e| e.to_string())?;
        db.busy_timeout(std::time::Duration::ZERO)
            .map_err(|e| e.to_string())?;
        db.execute_batch(
            "PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS registrations(
                id TEXT PRIMARY KEY NOT NULL CHECK(length(id)>0),
                body TEXT NOT NULL CHECK(json_valid(body) AND json_extract(body,'$.id') IS id)
             ) WITHOUT ROWID;",
        )
        .map_err(|e| e.to_string())?;
        import::initialize(&db).map_err(|e| e.to_string())?;
        handoffs::initialize(&db).map_err(|e| e.to_string())?;
        operations::initialize(&db).map_err(|e| e.to_string())?;
        Ok(Self(db))
    }

    /// A change set never implies deletion of an omitted profile.
    pub(super) fn put(&mut self, profiles: &[BrowserProfile]) -> Result<(), String> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        {
            let mut write = tx
                .prepare(
                    "INSERT INTO registrations(id,body) VALUES (?1,?2)
                 ON CONFLICT(id) DO UPDATE SET body=excluded.body
                 WHERE registrations.body <> excluded.body",
                )
                .map_err(|e| e.to_string())?;
            for profile in profiles {
                let body = serde_json::to_string(profile).map_err(|e| e.to_string())?;
                write
                    .execute(params![profile.id, body])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    /// Load a staging projection for Service discovery, never for authorization.
    pub(super) fn snapshot(&self) -> Result<ServiceState, String> {
        let tx = self.0.unchecked_transaction().map_err(|e| e.to_string())?;
        let mut state = Self::read_profiles(&tx)?;
        import::read_configuration(&tx, &mut state)?;
        operations::read_operations(&tx, &mut state)?;
        handoffs::read_handoffs(&tx, &mut state)?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(state)
    }

    fn read_profiles(connection: &Connection) -> Result<ServiceState, String> {
        let mut stmt = connection
            .prepare("SELECT id,body FROM registrations")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        let mut state = ServiceState::default();
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let id: String = row.get(0).map_err(|e| e.to_string())?;
            let body: String = row.get(1).map_err(|e| e.to_string())?;
            let profile: BrowserProfile = serde_json::from_str(&body).map_err(|e| e.to_string())?;
            if profile.id != id {
                return Err("registration_identity_mismatch".into());
            }
            state.profiles.insert(id, profile);
        }
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn sqlite_registration_survives_reopen_and_rolls_back_partial_changes() {
        let dir = std::env::temp_dir().join(format!("sqlite-profile-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("service.sqlite");
        let runtime = Connection::open(dir.join("runtime.sqlite3")).unwrap();
        runtime.execute_batch("BEGIN IMMEDIATE").unwrap();
        let profile = |id: &str| BrowserProfile {
            id: id.into(),
            name: id.into(),
            shared_service_ids: vec!["example".into()],
            target_service_ids: vec![id.into()],
            persistent: true,
            ..Default::default()
        };
        let mut store = RegistrationStore::open(&path).unwrap();
        let mut first = profile("one");
        let second = profile("two");
        store.put(&[first.clone(), second.clone()]).unwrap();
        drop(store);
        let mut store = RegistrationStore::open(&path).unwrap();
        let response = crate::native::stream::service_profile_lookup_response_for_state(
            Some("service-name=example&login-id=one"),
            &store.snapshot().unwrap(),
        )
        .unwrap();
        assert_eq!(response["rankedProfiles"][0]["profileId"], "one");
        store.0.execute_batch("CREATE TRIGGER forbid_second BEFORE UPDATE ON registrations WHEN OLD.id='two' BEGIN SELECT RAISE(ABORT,'unrelated change'); END;").unwrap();
        first.name = "updated".into();
        store.put(&[first.clone(), second.clone()]).unwrap();
        let mut failed = first.clone();
        failed.name = "uncommitted".into();
        let mut other = second.clone();
        other.name = "blocked".into();
        assert!(store
            .put(&[failed, other])
            .unwrap_err()
            .contains("unrelated change"));
        drop(store);
        let saved = RegistrationStore::open(&path).unwrap().snapshot().unwrap();
        assert_eq!(saved.profiles["one"].name, "updated");
        assert_eq!(saved.profiles["two"].name, "two");
        drop(runtime);
        fs::remove_dir_all(dir).unwrap();
    }
}
