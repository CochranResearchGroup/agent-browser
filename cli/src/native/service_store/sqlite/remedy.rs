//! Offline configuration recovery for the local Service State owner.
use super::{
    backup::{recover_configuration, restore_staged_configuration, BackupHealth},
    import::MigrationSource,
};
use crate::native::service_store::{JsonServiceStateStore, ServiceStateStore};
use rusqlite::{Connection, ErrorCode, OpenFlags};
use serde_json::{json, Value};
use std::{fs, path::Path};

const MANUAL_REVIEW: &str = "Review retained registration and account evidence. Resolve uncertain prior requests before issuing a fresh authorized request.";
const VERIFIED_CONTINUATION: &str = "Service can reconstruct the committed configuration rows exactly. Resolve uncertain prior requests, then use normal authorized profile inspection, reset, or acquisition to verify access and current occupancy.";
const VERIFY_AUTHORITY: &str = "Review the candidate alongside retained records and current occupancy. Once authoritative Service State is available, use the normal authorized profile repair, reset, or acquisition command.";

fn primary_obstacle(primary: &Path) -> &'static str {
    match fs::symlink_metadata(primary) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return "sqlite_primary_absent"
        }
        Ok(metadata) if metadata.file_type().is_file() => {}
        _ => return "sqlite_primary_unavailable",
    }
    let health = Connection::open_with_flags(primary, OpenFlags::SQLITE_OPEN_READ_ONLY).and_then(
        |connection| {
            connection.busy_timeout(std::time::Duration::ZERO)?;
            connection.query_row("PRAGMA quick_check(1)", [], |row| row.get::<_, String>(0))
        },
    );
    match health {
        Ok(result) if result == "ok" => "sqlite_primary_readable",
        Err(error)
            if matches!(
                error.sqlite_error_code(),
                Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
            ) =>
        {
            "sqlite_primary_busy"
        }
        _ => "sqlite_primary_unreadable",
    }
}

pub(in crate::native::service_store) fn run(
    primary: &Path,
    legacy: &Path,
    restore: bool,
) -> Result<Value, String> {
    let uses_legacy = primary.parent() == Some(legacy)
        && fs::symlink_metadata(legacy).is_ok_and(|m| m.file_type().is_file());
    let obstacle = if uses_legacy {
        match JsonServiceStateStore::new(legacy).load_without_recovery() {
            Ok(_) => "legacy_primary_readable",
            Err(_) => "legacy_primary_unreadable",
        }
    } else {
        primary_obstacle(primary)
    };
    let report = recover_configuration(primary, None)?;
    #[cfg(not(target_os = "linux"))]
    let (continuation, currentness, active_commit) = ("unverified", "unknown", false);
    #[cfg(target_os = "linux")]
    let (obstacle, report, continuation, currentness, active_commit) = {
        let mut continuation = "unverified";
        let mut currentness = "unknown";
        let mut active_commit = false;
        let mut obstacle = obstacle;
        let mut report = report;
        if primary.parent() == Some(legacy)
            && legacy.is_dir()
            && matches!(
                obstacle,
                "sqlite_primary_readable" | "sqlite_primary_unreadable"
            )
        {
            match super::cutover::inspect_primary(legacy) {
                Ok(evidence) => {
                    if obstacle == "sqlite_primary_readable" && !evidence.readable {
                        obstacle = "sqlite_primary_unreadable";
                    }
                    if evidence.configuration_reconstructible {
                        continuation = "exact_committed_rows_reconstructible";
                    }
                    active_commit = evidence.configuration.is_some();
                    super::backup::qualify_report(
                        &mut report,
                        evidence.revision,
                        evidence.configuration.as_ref(),
                    );
                    if active_commit && report.summary.health == BackupHealth::Verified {
                        currentness = "corroborated";
                    } else if report.summary.health == BackupHealth::Stale {
                        currentness = "stale";
                    }
                }
                Err(error) if error.contains("database is locked") => {
                    obstacle = "sqlite_primary_busy";
                }
                Err(_) => obstacle = "sqlite_primary_unreadable",
            }
        }
        (obstacle, report, continuation, currentness, active_commit)
    };
    let missing_primary = matches!(
        obstacle,
        "sqlite_primary_unreadable" | "sqlite_primary_absent"
    );
    let can_attempt = missing_primary
        && report.summary.health == BackupHealth::Verified
        && (active_commit || report.summary.through_revision.is_none());
    let attempted = restore && can_attempt;
    let mut blocked = if restore && missing_primary && !can_attempt {
        match report.summary.health {
            BackupHealth::Stale => Some("sqlite_backup_generation_stale".into()),
            BackupHealth::Verified => Some("sqlite_configuration_commit_unavailable".into()),
            _ => None,
        }
    } else {
        None
    };
    let mut candidate = None;
    if attempted {
        match restore_candidate(primary, legacy, active_commit) {
            Ok(path) => candidate = Some(path),
            Err(error) => blocked = Some(error),
        }
    }
    let next_action = if continuation == "exact_committed_rows_reconstructible" {
        VERIFIED_CONTINUATION
    } else if candidate.is_some() {
        VERIFY_AUTHORITY
    } else if can_attempt && !restore {
        "Run agent-browser service recover --restore --json to stage a configuration candidate if current commit metadata or the retained migration source verifies."
    } else if obstacle == "sqlite_primary_busy" {
        "Allow the current Service State writer to finish, then inspect again."
    } else if matches!(
        obstacle,
        "sqlite_primary_readable" | "legacy_primary_readable"
    ) {
        "Inspect normal Service status and resolve any uncertain prior request before continuing."
    } else {
        MANUAL_REVIEW
    };
    let profiles = report
        .profiles
        .iter()
        .map(|profile| json!({"id": profile.id, "name": profile.name}))
        .collect::<Vec<_>>();
    Ok(json!({
        "schemaVersion": "agent-browser.service-state-recovery.v1",
        "obstacle": obstacle,
        "backup": report.summary,
        "profiles": profiles,
        "discoveryAuthority": "historical_only",
        "backupCurrentness": currentness,
        "configurationContinuation": continuation,
        "priorEffects": "unknown",
        "knownEffects": if candidate.is_some() {"configuration_candidate_staged"} else {"none"},
        "stagingMayHaveStarted": attempted && blocked.is_some(),
        "candidate": candidate,
        "restoreBlocked": blocked,
        "nextAction": next_action,
    }))
}

fn restore_candidate(
    primary: &Path,
    legacy: &Path,
    active_commit: bool,
) -> Result<std::path::PathBuf, String> {
    if active_commit {
        #[cfg(target_os = "linux")]
        return super::cutover::stage_active_recovery(legacy);
    }
    // The cutover retains a complete copy of the migration input, including
    // original sidecar names. That input corroborates backup bytes only.
    let retained_directory = legacy.join("legacy");
    let source = if fs::symlink_metadata(legacy).is_ok_and(|m| m.file_type().is_dir()) {
        if !fs::symlink_metadata(&retained_directory).is_ok_and(|m| m.file_type().is_dir()) {
            return Err("sqlite_recovery_source_unavailable".into());
        }
        retained_directory.join(
            legacy
                .file_name()
                .ok_or("sqlite_recovery_source_unavailable")?,
        )
    } else {
        legacy.to_owned()
    };
    if !fs::symlink_metadata(&source).is_ok_and(|m| m.file_type().is_file()) {
        return Err("sqlite_recovery_source_unavailable".into());
    }
    let source = MigrationSource::capture(&source)?;
    restore_staged_configuration(primary, &source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::service_store::sqlite::{import::MigrationSource, RegistrationStore};
    use std::{fs, path::PathBuf};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("sqlite-remedy-{}", uuid::Uuid::new_v4()));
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
    fn sqlite_remedy_reports_application_digest_damage() {
        let fixture = Fixture::new();
        let legacy = fixture.0.join("state.json");
        let store = super::super::cutover::open_installation(&legacy).unwrap();
        let primary = legacy.join("service.sqlite3");
        let db = Connection::open(&primary).unwrap();
        assert_eq!(
            db.execute(
                "UPDATE service_records SET body='null' WHERE family='stateRevision'",
                [],
            )
            .unwrap(),
            1
        );
        let physical: String = db
            .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
            .unwrap();
        assert_eq!(physical, "ok");
        assert!(store.load_without_recovery().is_err());
        let report = run(&primary, &legacy, false).unwrap();
        assert_eq!(report["obstacle"], "sqlite_primary_unreadable");
        assert_eq!(report["knownEffects"], "none");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sqlite_remedy_recovers_current_profile_rows_without_using_staging_as_authority() {
        use crate::native::{
            service_model::BrowserProfile,
            service_store::{LockedServiceStateRepository, ServiceStateRepository},
        };

        let fixture = Fixture::new();
        let legacy = fixture.0.join("state.json");
        let repository = LockedServiceStateRepository::for_installation(legacy.clone()).unwrap();
        let profile = BrowserProfile {
            id: "postcutover".into(),
            name: "Current fixture".into(),
            account_ids: vec!["ambiguous".into()],
            ..Default::default()
        };
        repository
            .mutate(|state| {
                state.profiles.insert(profile.id.clone(), profile.clone());
                Ok(())
            })
            .unwrap();
        let expected = repository.load_snapshot().unwrap();
        let primary = legacy.join("service.sqlite3");
        let db = Connection::open(&primary).unwrap();
        db.execute(
            "UPDATE service_records SET body='null' WHERE family='profiles' AND id='postcutover'",
            [],
        )
        .unwrap();

        let inspected = run(&primary, &legacy, false).unwrap();
        assert_eq!(inspected["obstacle"], "sqlite_primary_unreadable");
        assert_eq!(
            inspected["configurationContinuation"],
            "exact_committed_rows_reconstructible"
        );
        assert_eq!(inspected["backupCurrentness"], "corroborated");
        assert_eq!(
            inspected["backup"]["throughRevision"],
            expected.state_revision
        );
        assert_eq!(
            repository.load_snapshot().unwrap().profiles,
            expected.profiles
        );

        let restored = run(&primary, &legacy, true).unwrap();
        let candidate = PathBuf::from(restored["candidate"].as_str().unwrap());
        assert_ne!(candidate, primary);
        let staged = RegistrationStore::open(&candidate)
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(staged.profiles["postcutover"].account_ids, ["ambiguous"]);
        assert_eq!(run(&primary, &legacy, true).unwrap(), restored);
        let observed: String = db
            .query_row(
                "SELECT body FROM service_records WHERE family='profiles' AND id='postcutover'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(observed, "null");

        repository
            .mutate(|state| {
                state.boot_hosts.insert("fixture".into(), "boot".into());
                Ok(())
            })
            .unwrap();
        let archived: String = db
            .query_row(
                "SELECT observed_body FROM service_configuration_damage WHERE id='postcutover'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(archived, "null");
        assert_eq!(
            run(&primary, &legacy, false).unwrap()["obstacle"],
            "sqlite_primary_readable"
        );
        assert_eq!(
            repository.load_snapshot().unwrap().profiles,
            expected.profiles
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sqlite_remedy_refuses_stale_generation_after_failed_refresh() {
        use crate::native::{
            service_model::BrowserProfile,
            service_store::{LockedServiceStateRepository, ServiceStateRepository},
        };

        let fixture = Fixture::new();
        let legacy = fixture.0.join("state.json");
        let repository = LockedServiceStateRepository::for_installation(legacy.clone()).unwrap();
        let primary = legacy.join("service.sqlite3");
        let backup = legacy.join("service.sqlite3.recovery.json");
        let old_generation = fs::read(&backup).unwrap();
        fs::write(&backup, b"refresh conflict").unwrap();
        let error = repository
            .mutate(|state| {
                state.profiles.insert(
                    "current".into(),
                    BrowserProfile {
                        id: "current".into(),
                        name: "Committed fixture".into(),
                        ..Default::default()
                    },
                );
                Ok(())
            })
            .unwrap_err();
        assert!(error.contains("outcome=committed"));
        assert!(repository
            .load_snapshot()
            .unwrap()
            .profiles
            .contains_key("current"));
        fs::write(&backup, old_generation).unwrap();

        // Reopen independently while the authoritative rows are still intact.
        // A degraded generation must neither shadow the committed revision nor
        // be promoted by an explicit request to stage a recovery candidate.
        let committed_database = fs::read(&primary).unwrap();
        for _ in 0..2 {
            let report = run(&primary, &legacy, true).unwrap();
            assert_eq!(report["obstacle"], "sqlite_primary_readable");
            assert_eq!(report["backup"]["health"], "stale");
            assert_eq!(report["backupCurrentness"], "stale");
            assert_eq!(report["candidate"], Value::Null);
            assert_eq!(report["knownEffects"], "none");
            let reopened = LockedServiceStateRepository::for_installation(legacy.clone()).unwrap();
            let state = reopened.load_snapshot().unwrap();
            assert_eq!(state.state_revision, 1);
            assert_eq!(state.profiles["current"].name, "Committed fixture");
            assert_eq!(fs::read(&primary).unwrap(), committed_database);
        }

        let db = Connection::open(&primary).unwrap();
        db.execute(
            "DELETE FROM service_records WHERE family='profiles' AND id='current'",
            [],
        )
        .unwrap();

        let report = run(&primary, &legacy, true).unwrap();
        assert_eq!(report["obstacle"], "sqlite_primary_unreadable");
        assert_eq!(report["backup"]["health"], "stale");
        assert_eq!(report["backup"]["afterRevision"], 0);
        assert_eq!(report["backup"]["throughRevision"], 1);
        assert_eq!(report["backupCurrentness"], "stale");
        assert_eq!(report["candidate"], Value::Null);
        assert_eq!(report["configurationContinuation"], "unverified");
        assert!(repository.load_snapshot().is_err());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn sqlite_remedy_reconciles_stale_local_ownership_without_losing_registration() {
        use crate::native::{
            service_health::reconcile_service_state_in_repository,
            service_model::{
                BrowserHealth, BrowserProcess, BrowserProfile, BrowserSession, LeaseState,
            },
            service_store::{LockedServiceStateRepository, ServiceStateRepository},
        };

        let fixture = Fixture::new();
        let legacy = fixture.0.join("state.json");
        let profile_root = fixture.0.join("profile");
        fs::create_dir(&profile_root).unwrap();
        let repository = LockedServiceStateRepository::for_installation(legacy.clone()).unwrap();
        let retained = legacy.join("legacy/state.json");
        let legacy_bytes = fs::read(&retained).unwrap();
        let previous_boot = "linux:sqlite-recovery-fixture-previous-boot";
        let local_host = crate::process_identity::current_boot_host_id().unwrap();
        repository
            .mutate(|state| {
                state
                    .boot_hosts
                    .insert(previous_boot.into(), local_host.clone());
                state.profiles.insert(
                    "profile".into(),
                    BrowserProfile {
                        id: "profile".into(),
                        name: "Retained recovery profile".into(),
                        user_data_dir: Some(profile_root.to_string_lossy().into_owned()),
                        persistent: true,
                        ..Default::default()
                    },
                );
                state.browsers.insert(
                    "browser".into(),
                    BrowserProcess {
                        id: "browser".into(),
                        boot_epoch: Some(previous_boot.into()),
                        profile_id: Some("profile".into()),
                        health: BrowserHealth::Launching,
                        pid: Some(std::process::id()),
                        active_session_ids: vec!["session".into()],
                        ..Default::default()
                    },
                );
                state.sessions.insert(
                    "session".into(),
                    BrowserSession {
                        id: "session".into(),
                        boot_epoch: Some(previous_boot.into()),
                        profile_id: Some("profile".into()),
                        lease: LeaseState::Exclusive,
                        browser_ids: vec!["browser".into()],
                        ..Default::default()
                    },
                );
                Ok(())
            })
            .unwrap();

        let before = repository.load_snapshot().unwrap();
        assert_eq!(before.sessions["session"].lease, LeaseState::Exclusive);
        assert_eq!(before.browsers["browser"].pid, Some(std::process::id()));
        let primary = legacy.join("service.sqlite3");
        let generation = run(&primary, &legacy, false).unwrap()["backup"]["generation"].clone();

        for expected_expirations in [vec!["session".to_string()], Vec::new()] {
            let reopened = LockedServiceStateRepository::for_installation(legacy.clone()).unwrap();
            let summary = reconcile_service_state_in_repository(&reopened)
                .await
                .unwrap();
            assert_eq!(summary.expired_session_leases, expected_expirations);
            let after = reopened.load_snapshot().unwrap();
            assert!(after.browsers["browser"].pid.is_none());
            assert_eq!(after.sessions["session"].lease, LeaseState::Expired);
            assert_eq!(after.profiles, before.profiles);

            let report = run(&primary, &legacy, false).unwrap();
            assert_eq!(report["obstacle"], "sqlite_primary_readable");
            assert_eq!(report["backupCurrentness"], "corroborated");
            assert_eq!(report["backup"]["generation"], generation);
            assert_eq!(report["backup"]["throughRevision"], after.state_revision);
            assert_eq!(fs::read(&retained).unwrap(), legacy_bytes);
        }
    }

    #[test]
    fn sqlite_remedy_inspects_and_stages_without_replacing_unreadable_primary() {
        let fixture = Fixture::new();
        let legacy = fixture.0.join("state.json");
        let primary = fixture.0.join("service.sqlite");
        fs::write(
            &legacy,
            br#"{"stateRevision":21,"profiles":{"one":{"id":"one","name":"Fixture profile","accountIds":["ambiguous"],"siteAssociations":[{"sitePolicyId":"fixture","account":"ambiguous","organization":"unverified"}]}}}"#,
        )
        .unwrap();
        let source = MigrationSource::capture(&legacy).unwrap();
        let mut store = RegistrationStore::open(&primary).unwrap();
        store.stage_registrations(&source).unwrap();
        drop(store);
        let damaged = b"SQLite format 3\0";
        fs::write(&primary, damaged).unwrap();

        let report = run(&primary, &legacy, false).unwrap();
        assert_eq!(report["obstacle"], "sqlite_primary_unreadable");
        assert_eq!(report["backup"]["health"], "verified");
        assert_eq!(report["profiles"][0]["id"], "one");
        assert_eq!(report["knownEffects"], "none");
        assert_eq!(report["candidate"], Value::Null);

        let restored = run(&primary, &legacy, true).unwrap();
        let candidate = PathBuf::from(restored["candidate"].as_str().unwrap());
        assert_ne!(candidate, primary);
        let store = RegistrationStore::open(&candidate).unwrap();
        let snapshot = store.snapshot().unwrap();
        assert_eq!(snapshot.profiles["one"].name, "Fixture profile");
        assert_eq!(snapshot.profiles["one"].account_ids, ["ambiguous"]);
        assert_eq!(
            snapshot.profiles["one"].site_associations[0].account,
            "ambiguous"
        );
        assert_eq!(run(&primary, &legacy, true).unwrap(), restored);

        fs::remove_file(&legacy).unwrap();
        let report = run(&primary, &legacy, false).unwrap();
        assert_eq!(report["profiles"][0]["id"], "one");
        assert_eq!(report["backup"]["throughRevision"], Value::Null);
        assert_eq!(
            run(&primary, &legacy, true).unwrap()["candidate"],
            Value::Null
        );
        assert_eq!(fs::read(primary).unwrap(), damaged);
    }
}
