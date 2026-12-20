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
    let can_attempt = matches!(
        obstacle,
        "sqlite_primary_unreadable" | "sqlite_primary_absent"
    ) && report.summary.health == BackupHealth::Verified;
    let mut blocked = None;
    let mut candidate = None;
    if restore && can_attempt {
        match restore_candidate(primary, legacy) {
            Ok(path) => candidate = Some(path),
            Err(error) => blocked = Some(error),
        }
    }
    let next_action = if candidate.is_some() {
        VERIFY_AUTHORITY
    } else if can_attempt && !restore {
        "Run agent-browser service recover --restore --json to stage a configuration candidate if the retained source verifies."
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
        "priorEffects": "unknown",
        "knownEffects": if candidate.is_some() {"configuration_candidate_staged"} else {"none"},
        "stagingMayHaveStarted": blocked.is_some(),
        "candidate": candidate,
        "restoreBlocked": blocked,
        "nextAction": next_action,
    }))
}

fn restore_candidate(primary: &Path, legacy: &Path) -> Result<std::path::PathBuf, String> {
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
