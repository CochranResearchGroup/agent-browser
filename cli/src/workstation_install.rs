//! Source-free Linux workstation installation.
//!
//! `--apply --json --progress-json` observes this invocation on stderr while
//! retaining one terminal stdout report. Observer heartbeats cannot advance
//! durable progress or validation deadlines.
//!
//! The workstation installer stages the release binary, support assets,
//! manifests, and rendered unit templates in a sealed generation before
//! atomically selecting it. Stable command and unit links resolve through that
//! selector without relying on a repository checkout or package manager at
//! runtime. Host provisioning stops with a resumable status when a fresh login
//! is required. Runtime reconciliation consumes the selected generation and
//! activates services only after canonical route projection and final doctor
//! readiness. Real-host apply requires a stable two-round runtime census before
//! unit quiescence or payload staging. Preflight also requires enough free disk
//! capacity before sudo or payload mutation begins. Fresh install and upgrade
//! share one durable transaction: census precedes candidate staging, host gates
//! precede admission drain, runtime ownership is receipted before selector
//! commit, and failures reverse to the prior selected generation when proven.
//! Preserve-mode reapply can reuse an accepted selection without starting a
//! transaction. Live readiness remains the responsibility of install doctor.
//! A first upgrade from the legacy mutable layout imports and seals the exact
//! installed binary, support tree, and unit files as the rollback generation
//! before converting stable entrypoints to generation-backed symlinks. Unit
//! types introduced after that legacy install remain inert until candidate
//! selection. On Linux, exact daemon identities are reconciled after that
//! controlled relocation only when the process start token and imported binary
//! digest still match. A schema-v1 live daemon without an owner record can
//! bootstrap the first receipted owner only from the explicit census reason
//! and only after exact daemon revocation. Historical presentation identifiers
//! remain scoped to their browser owner during census joins.
//! Failed reconciliation restores the exact prior active state of managed user
//! units and writes a private diagnostic receipt.
//! Operator recovery closes an exact retained admission drain only after the
//! old selector, candidate process absence, dashboard route, and stable census
//! prove that the failed transaction preserved its rollback generation.

use serde::Serialize;
use serde_json::Value;
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{exit, Child, Command, Output, Stdio};

use crate::runtime_replacement::{
    RuntimeReplacementDisposition, RuntimeReplacementPlan, RuntimeReplacementPolicy,
};

mod current_selection;
pub(crate) mod mcp_clients;
mod progress;
mod retention_hold;
#[cfg(target_os = "linux")]
mod terminal_shutdown;
mod writer;

#[cfg(target_os = "linux")]
pub(crate) use terminal_shutdown::terminal_host_deadline;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use terminal_shutdown::{terminal_host_fixture_writer, terminal_host_monotonic_nanos};

#[cfg(not(target_os = "linux"))]
pub(crate) fn terminal_host_deadline(_: u32, _: Option<u64>) -> Result<std::time::Instant, String> {
    Err("terminal_shutdown_requires_linux".into())
}

#[cfg(target_os = "linux")]
pub(crate) fn authorize_terminal_host_preparation(
    peer_pid: u32,
    socket_dir: &Path,
    digest: &str,
) -> Result<(), String> {
    terminal_shutdown::authorize_host_preparation(peer_pid, socket_dir, digest)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn authorize_terminal_host_preparation(_: u32, _: &Path, _: &str) -> Result<(), String> {
    Err("terminal_shutdown_requires_linux".into())
}
pub(crate) use writer::workstation_transaction_is_foreign;
use writer::WorkstationLock;

const INSTALL_SCHEMA_VERSION: &str = "agent-browser.workstation-install.v1";
const DEFAULT_DASHBOARD_PORT: u16 = 4848;
const DEFAULT_GUACAMOLE_PORT: u16 = 8092;
const MIN_WORKSTATION_FREE_DISK_BYTES: u64 = 6 * 1024 * 1024 * 1024;
// The shadow dashboard synchronously bootstraps its candidate service lane before
// binding. That bounded recovery may itself consume 20 seconds, so the installer
// must leave additional time for process startup and runtime-manifest hashing.
const DASHBOARD_CANDIDATE_START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);
const DASHBOARD_CANDIDATE_POLL_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(250);
// Candidate ownership transfer can overlap a maintenance reconciliation of the
// same large Service State file. Use the existing command-scoped wait instead
// of failing the reversible upgrade at the one-second interactive default.
const CANDIDATE_HANDOFF_STATE_LOCK_TIMEOUT_MS: &str = "30000";
const POST_COMMIT_DOCTOR_ATTEMPTS: usize = 4;
const POST_COMMIT_INSTALL_DOCTOR_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(75);
const POST_COMMIT_DOCTOR_RETRY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
const LEGACY_DAEMON_EXIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const LEGACY_DAEMON_EXIT_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(25);
// A reconcile may run as agent-browser-runtime-interlock.service, so stopping
// that service here would terminate the active reconciler before reactivation.
const WORKSTATION_RECONCILE_QUIESCE_UNITS: [&str; 3] = [
    "agent-browser-dashboard-backend.service",
    "agent-browser-runtime-interlock.timer",
    "agent-browser-guacamole-postgres-backup.timer",
];
const WORKSTATION_GENERATION_UNITS: [&str; 6] = [
    "agent-browser-dashboard-backend.service",
    "agent-browser-dashboard.service",
    "agent-browser-runtime-interlock.service",
    "agent-browser-runtime-interlock.timer",
    "agent-browser-guacamole-postgres-backup.service",
    "agent-browser-guacamole-postgres-backup.timer",
];
const GUACAMOLE_COMPOSE: &str = include_str!("../assets/workstation/guacamole/compose.yml");
const GUACAMOLE_ENVIRONMENT_EXAMPLE: &str =
    include_str!("../assets/workstation/guacamole/environment.example");
const GUACAMOLE_SCHEMA_GENERATOR: &str =
    include_str!("../assets/workstation/guacamole/generate-initdb.sh");
/// Rehydrates the sealed Guacamole template into container-local writable
/// storage before the upstream entrypoint installs generated extensions.
const GUACAMOLE_START_WRAPPER: &str =
    include_str!("../assets/workstation/guacamole/start-guacamole.sh");
const GUACAMOLE_BUNDLE_MANIFEST: &str =
    include_str!("../assets/workstation/guacamole/manifest.json");
const GUACAMOLE_INITDB: &str = include_str!("../assets/workstation/guacamole/init/001-initdb.sql");
const GUACAMOLE_DEFAULTS_EXTENSION_MANIFEST: &str =
    include_str!("../assets/workstation/guacamole/extensions/guac-manifest.json");
const GUACAMOLE_DEFAULTS_EXTENSION_SCRIPT: &str =
    include_str!("../assets/workstation/guacamole/extensions/agent-browser-defaults.js");
const ROUTE_POOL_READINESS_SCRIPT: &str =
    include_str!("../../scripts/smoke-rdp-guac-route-pool-readiness.js");
const RDP_GATEWAY_READINESS_SCRIPT: &str =
    include_str!("../../scripts/smoke-rdp-gateway-readiness.js");
const INSPECT_ROUTE_DISPLAYS_SCRIPT: &str =
    include_str!("../../scripts/inspect-rdp-route-displays.js");
const OPEN_ROUTE_DISPLAYS_SCRIPT: &str =
    include_str!("../../scripts/open-rdp-guac-route-displays.js");
const ROUTE_DISPLAY_SELECTION_SCRIPT: &str =
    include_str!("../../scripts/lib/rdp-route-display-selection.js");
const ROUTE_INVENTORY_SCRIPT: &str = include_str!("../../scripts/lib/rdp-route-inventory.js");
const AGENT_BROWSER_ENV_SCRIPT: &str = include_str!("../../scripts/lib/agent-browser-env.js");
const ROUTE_USER_POOL_SCRIPT: &str = include_str!("../../scripts/lib/rdp-route-user-pool.py");
const ENSURE_POSTGRES_SCRIPT: &str = include_str!("../../scripts/ensure-rdp-guac-postgres.sh");
const POSTGRES_DURABILITY_SCRIPT: &str =
    include_str!("../../scripts/guacamole-postgres-durability.sh");
const SYNC_ROUTE_POOL_SCRIPT: &str =
    include_str!("../../scripts/sync-rdp-guac-route-specific-user-pool.sh");
const GRANT_ROUTE_DISPLAY_ACCESS_SCRIPT: &str =
    include_str!("../../scripts/grant-rdp-route-display-access.sh");
const CONTROLLER_PACKAGE_JSON: &str = "{\n  \"private\": true,\n  \"type\": \"module\"\n}\n";
pub(crate) const CONTROLLER_ASSETS: [(&str, &str, bool); 23] = [
    (
        crate::connection::stable_time::WORKSTATION_LAUNCHER,
        include_str!("../../scripts/lib/stable-time-launcher.sh"),
        true,
    ),
    (
        "scripts/smoke-rdp-guac-route-pool-readiness.js",
        ROUTE_POOL_READINESS_SCRIPT,
        true,
    ),
    (
        "scripts/smoke-rdp-gateway-readiness.js",
        RDP_GATEWAY_READINESS_SCRIPT,
        true,
    ),
    (
        "scripts/inspect-rdp-route-displays.js",
        INSPECT_ROUTE_DISPLAYS_SCRIPT,
        true,
    ),
    (
        "scripts/open-rdp-guac-route-displays.js",
        OPEN_ROUTE_DISPLAYS_SCRIPT,
        true,
    ),
    (
        "scripts/ensure-rdp-guac-postgres.sh",
        ENSURE_POSTGRES_SCRIPT,
        true,
    ),
    (
        "scripts/guacamole-postgres-durability.sh",
        POSTGRES_DURABILITY_SCRIPT,
        true,
    ),
    (
        "scripts/sync-rdp-guac-route-specific-user-pool.sh",
        SYNC_ROUTE_POOL_SCRIPT,
        true,
    ),
    (
        "scripts/grant-rdp-route-display-access.sh",
        GRANT_ROUTE_DISPLAY_ACCESS_SCRIPT,
        true,
    ),
    (
        "scripts/lib/rdp-route-display-selection.js",
        ROUTE_DISPLAY_SELECTION_SCRIPT,
        false,
    ),
    (
        "scripts/lib/rdp-route-inventory.js",
        ROUTE_INVENTORY_SCRIPT,
        false,
    ),
    (
        "scripts/lib/agent-browser-env.js",
        AGENT_BROWSER_ENV_SCRIPT,
        false,
    ),
    (
        "scripts/lib/rdp-route-user-pool.py",
        ROUTE_USER_POOL_SCRIPT,
        false,
    ),
    (
        "teaching/workspace-siteguides-host.js",
        include_str!("../../packages/client/src/workspace-siteguides-host.js"),
        false,
    ),
    (
        "teaching/workspace-siteguides.js",
        include_str!("../../packages/client/src/workspace-siteguides.js"),
        false,
    ),
    (
        "teaching/playbooks.js",
        include_str!("../../packages/client/src/playbooks.js"),
        false,
    ),
    (
        "teaching/teaching-evidence.js",
        include_str!("../../packages/client/src/teaching-evidence.js"),
        false,
    ),
    (
        "teaching/teaching-evidence-http.js",
        include_str!("../../packages/client/src/teaching-evidence-http.js"),
        false,
    ),
    (
        "teaching/teaching-draft.js",
        include_str!("../../packages/client/src/teaching-draft.js"),
        false,
    ),
    (
        "teaching/teaching-review.js",
        include_str!("../../packages/client/src/teaching-review.js"),
        false,
    ),
    (
        "teaching/teaching-grilling.js",
        include_str!("../../packages/client/src/teaching-grilling.js"),
        false,
    ),
    (
        "teaching/teaching-media.js",
        include_str!("../../packages/client/src/teaching-media.js"),
        false,
    ),
    ("package.json", CONTROLLER_PACKAGE_JSON, false),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstallMode {
    DryRun,
    Apply,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkstationInstallArgs {
    mode: InstallMode,
    json: bool,
    force_browserless_upgrade: bool,
    runtime_replacement_policy: RuntimeReplacementPolicy,
    expected_runtime_replacement_plan_digest: Option<String>,
    dashboard_port: u16,
    guacamole_port: u16,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkstationPaths {
    root: String,
    binary: String,
    support_dir: String,
    unit_dir: String,
    guacamole_state_dir: String,
    guacamole_secret_file: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkstationInstallReport {
    schema_version: &'static str,
    success: bool,
    complete: bool,
    state: &'static str,
    mode: &'static str,
    mutated: bool,
    ready: bool,
    version: &'static str,
    dashboard_port: u16,
    guacamole_port: u16,
    host_plan: HostPlan,
    candidate_presentation_prerequisite: Value,
    /// Read-only classification of the Service State migration the candidate
    /// would stage after preflight and a stable runtime census.
    service_state_migration_preview: Value,
    /// Exact, secret-free consequences of an explicitly requested destructive
    /// runtime replacement. Preserve-mode installs omit this field.
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime_replacement_plan: Option<RuntimeReplacementPlan>,
    /// Read-only client inventory; older clients are retired after candidate selection.
    installed_mcp_clients: Value,
    paths: WorkstationPaths,
    phases: Vec<&'static str>,
    host_prepared: bool,
    session_refresh_required: bool,
    runtime_census_transaction: Option<String>,
    reconcile_receipt: Option<String>,
    next_action: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HostPlan {
    supported: bool,
    fixture_root: bool,
    architecture: String,
    operating_system: String,
    missing_commands: Vec<String>,
    available_disk_bytes: Option<u64>,
    minimum_disk_bytes: u64,
    disk_space_ready: bool,
    effective_groups: Vec<String>,
    actions: Vec<&'static str>,
}

pub fn run_workstation_command(args: &[String]) {
    let json = args.iter().any(|arg| arg == "--json");
    let subcommand = args
        .iter()
        .position(|arg| arg == "workstation")
        .map(|index| index + 1);
    let operation = subcommand
        .and_then(|index| args.get(index))
        .map(String::as_str);
    match operation {
        Some("reconcile") => run_workstation_reconcile(json),
        Some("backup") => run_workstation_backup(json),
        Some("status") => run_workstation_upgrade_status(json),
        Some("shutdown") => {
            #[cfg(target_os = "linux")]
            let result = terminal_shutdown::run(
                &args[subcommand.expect("matched a workstation operation") + 1..],
            );
            #[cfg(not(target_os = "linux"))]
            let result: Result<Value, String> = Err("terminal_shutdown_requires_linux".into());
            match result {
                Ok(value) => println!(
                    "{}",
                    serde_json::to_string_pretty(&value).expect("JSON value is serializable")
                ),
                Err(error) => {
                    if json {
                        println!("{}", serde_json::json!({"success":false,"error":error}));
                    } else {
                        eprintln!("{error}");
                    }
                    std::process::exit(1);
                }
            }
        }
        Some("live") => run_workstation_live_observation(json),
        Some("recover") => run_workstation_upgrade_recover(args, json),
        Some("finalize") => run_workstation_upgrade_finalize(json),
        Some("gc") => run_workstation_generation_gc(args, json),
        Some("retain-generation") => retention_hold::run(args, json),
        _ => run_workstation_install(args),
    }
}

pub fn run_install_transactions_command(args: &[String]) {
    let json = args.iter().any(|arg| arg == "--json");
    let result = (|| {
        let root = workstation_root()?;
        let operation = args
            .iter()
            .position(|arg| arg == "transactions")
            .and_then(|index| args.get(index + 1))
            .map(String::as_str)
            .unwrap_or("list");
        match operation {
            "list" => list_install_transactions(&root),
            "inspect" => {
                let transaction_id = parse_install_transaction_id(args, "inspect")?;
                inspect_install_transaction(&root, &transaction_id)
            }
            "resume" | "rollback" | "close" => {
                let guard = parse_install_transaction_mutation_guard(args, operation)?;
                let _lock = WorkstationLock::acquire(&root)?;
                match operation {
                    "resume" => resume_install_transaction(&root, &guard),
                    "rollback" => rollback_install_transaction(&root, &guard),
                    "close" => close_install_transaction(&root, &guard),
                    _ => unreachable!(),
                }
            }
            unknown => Err(format!("Unknown install transactions operation: {unknown}")),
        }
    })();
    match result {
        Ok(report) if json => println!(
            "{}",
            serde_json::to_string_pretty(&report)
                .unwrap_or_else(|_| r#"{"success":false,"error":"serialization failed"}"#.into())
        ),
        Ok(report) => {
            if let Some(rows) = report.get("transactions").and_then(Value::as_array) {
                if rows.is_empty() {
                    println!("No workstation install transactions.");
                }
                for row in rows {
                    println!(
                        "{} revision={} state={} candidate={} safe={}",
                        row.get("transactionId")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown"),
                        row.get("revision").and_then(Value::as_u64).unwrap_or(0),
                        row.get("state")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown"),
                        row.get("candidateGenerationId")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown"),
                        row.get("safeActions")
                            .and_then(Value::as_array)
                            .map(|actions| actions
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(","))
                            .unwrap_or_default(),
                    );
                }
            } else {
                println!(
                    "Transaction {} revision={} state={}",
                    report
                        .get("transactionId")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown"),
                    report.get("revision").and_then(Value::as_u64).unwrap_or(0),
                    report
                        .get("state")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown"),
                );
                if let Some(action) = report.get("nextSafeAction").and_then(Value::as_str) {
                    println!("Next safe action: {action}");
                }
            }
        }
        Err(error) => fail(&error, json),
    }
}

fn parse_install_transaction_id(args: &[String], operation: &str) -> Result<String, String> {
    let position = args
        .iter()
        .position(|arg| arg == "--transaction-id")
        .ok_or_else(|| {
            format!("install transactions {operation} requires --transaction-id <id>")
        })?;
    let transaction_id = args
        .get(position + 1)
        .filter(|value| valid_upgrade_transaction_id(value))
        .cloned()
        .ok_or_else(|| "--transaction-id requires an exact upgrade transaction ID".to_string())?;
    Ok(transaction_id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct InstallTransactionMutationGuard {
    transaction_id: String,
    expected_revision: u64,
    candidate_generation_id: String,
    census_digest: Option<String>,
}

fn parse_install_transaction_mutation_guard(
    args: &[String],
    operation: &str,
) -> Result<InstallTransactionMutationGuard, String> {
    let mut transaction_id = None;
    let mut expected_revision = None;
    let mut candidate_generation_id = None;
    let mut census = None;
    let mut index = 0;
    while index < args.len() {
        let argument = args[index].as_str();
        let slot = match argument {
            "--transaction-id" => Some(&mut transaction_id),
            "--expected-revision" => Some(&mut expected_revision),
            "--candidate-generation" => Some(&mut candidate_generation_id),
            "--census-digest" => Some(&mut census),
            "install" | "transactions" | "resume" | "rollback" | "close" | "--json" => None,
            unknown => {
                return Err(format!(
                    "Unknown install transactions {operation} argument: {unknown}"
                ))
            }
        };
        if let Some(slot) = slot {
            if slot.is_some() {
                return Err(format!("{argument} may be specified only once"));
            }
            index += 1;
            *slot = Some(
                args.get(index)
                    .filter(|value| !value.trim().is_empty())
                    .cloned()
                    .ok_or_else(|| format!("{argument} requires a value"))?,
            );
        }
        index += 1;
    }
    let transaction_id = transaction_id
        .filter(|value| valid_upgrade_transaction_id(value))
        .ok_or_else(|| {
            format!("install transactions {operation} requires --transaction-id <id>")
        })?;
    let expected_revision = expected_revision
        .ok_or_else(|| {
            format!("install transactions {operation} requires --expected-revision <revision>")
        })?
        .parse::<u64>()
        .map_err(|_| "--expected-revision requires a non-negative integer".to_string())?;
    let candidate_generation_id = candidate_generation_id.ok_or_else(|| {
        format!("install transactions {operation} requires --candidate-generation <generation>")
    })?;
    let census = census.ok_or_else(|| {
        format!("install transactions {operation} requires --census-digest <sha256|none>")
    })?;
    let census_digest = if census == "none" {
        None
    } else if census.len() == 64
        && census
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Some(census)
    } else {
        return Err("--census-digest requires an exact SHA-256 digest or 'none'".to_string());
    };
    Ok(InstallTransactionMutationGuard {
        transaction_id,
        expected_revision,
        candidate_generation_id,
        census_digest,
    })
}

fn load_guarded_install_transaction(
    root: &Path,
    guard: &InstallTransactionMutationGuard,
) -> Result<(PathBuf, crate::runtime_adoption::UpgradeTransaction), String> {
    let path = transaction_path(root, &guard.transaction_id);
    let transaction: crate::runtime_adoption::UpgradeTransaction = serde_json::from_slice(
        &fs::read(&path).map_err(display_io("read exact install transaction", &path))?,
    )
    .map_err(|error| format!("install_transaction_invalid:{}:{error}", path.display()))?;
    if transaction.transaction_id != guard.transaction_id
        || transaction.revision != guard.expected_revision
        || transaction.candidate_generation_id != guard.candidate_generation_id
        || transaction.runtime_census_digest != guard.census_digest
    {
        return Err("install_transaction_compare_and_swap_rejected".to_string());
    }
    Ok((path, transaction))
}

/// Return whether this transaction has crossed an ownership-effect seam that
/// cannot be treated as an effect-free or rollback-first upgrade. Full runtime
/// replacement receipts and ordinary cooperative lane transfers share this
/// forward-only invariant even though they use different durable records.
fn install_transaction_requires_forward_completion(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Result<bool, String> {
    use crate::runtime_adoption::{RuntimeLaneTransferState, UpgradeTransactionState};

    if crate::runtime_replacement::requires_forward_recovery(transaction)? {
        return Ok(true);
    }
    Ok(matches!(
        transaction.state,
        UpgradeTransactionState::GenerationCommitted
            | UpgradeTransactionState::PostCommitValidating
            | UpgradeTransactionState::Accepted
            | UpgradeTransactionState::OldGenerationRetirable
    ) || transaction
        .service_state_migration
        .as_ref()
        .is_some_and(|migration| migration.committed)
        || transaction.runtime_handoffs.iter().any(|handoff| {
            handoff.committed || handoff.source_finalized || handoff.irreversible_source_revocation
        })
        || transaction
            .runtime_host_convergence
            .as_ref()
            .is_some_and(|convergence| {
                convergence.lanes.iter().any(|lane| {
                    matches!(
                        lane.state,
                        RuntimeLaneTransferState::Committed | RuntimeLaneTransferState::Finalized
                    )
                })
            }))
}

fn install_transaction_effect_free(
    root: &Path,
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Result<(), String> {
    use crate::runtime_adoption::RuntimeLaneTransferState;

    if install_transaction_requires_forward_completion(transaction).unwrap_or(true) {
        return Err("install_transaction_forward_only".to_string());
    }
    if transaction
        .service_state_migration
        .as_ref()
        .is_some_and(|migration| migration.committed)
        || transaction
            .runtime_host_convergence
            .as_ref()
            .is_some_and(|convergence| {
                convergence.candidate_host.is_some()
                    || convergence
                        .lanes
                        .iter()
                        .any(|lane| lane.state != RuntimeLaneTransferState::CensusStable)
            })
    {
        return Err("install_transaction_zero_effect_proof_failed".to_string());
    }
    let paths = install_paths(root);
    if selected_generation_id(&paths).as_deref()
        == Some(transaction.candidate_generation_id.as_str())
    {
        return Err("install_transaction_candidate_is_selected".to_string());
    }
    Ok(())
}

fn close_install_transaction(
    root: &Path,
    guard: &InstallTransactionMutationGuard,
) -> Result<Value, String> {
    use crate::runtime_adoption::UpgradeTransactionState;

    let (path, mut transaction) = load_guarded_install_transaction(root, guard)?;
    // Preserve the precise outcome in terminal_result while persisting an enum
    // variant understood by selected generations that predate guarded close.
    if transaction.state == UpgradeTransactionState::ClosedZeroEffect {
        persist_upgrade_transition(
            &path,
            &mut transaction,
            UpgradeTransactionState::FailedPreservedOldGeneration,
            "closed_zero_effect_old_reader_compatible",
        )?;
        return Ok(serde_json::json!({
            "schemaVersion": "agent-browser.install-transaction-action.v1",
            "success": true,
            "changed": true,
            "action": "close",
            "transaction": install_transaction_summary(&transaction),
        }));
    }
    if !matches!(
        transaction.state,
        UpgradeTransactionState::BlockedAmbiguousRuntime
            | UpgradeTransactionState::BlockedInflightEffect
            | UpgradeTransactionState::BlockedCandidateIncompatible
            | UpgradeTransactionState::BlockedMigration
            | UpgradeTransactionState::RolledBackBeforeCommit
    ) {
        return Err(format!(
            "install_transaction_close_requires_zero_effect_terminal:{:?}",
            transaction.state
        ));
    }
    install_transaction_effect_free(root, &transaction)?;
    transaction.terminal_result = Some("closed_zero_effect".to_string());
    persist_upgrade_transition(
        &path,
        &mut transaction,
        UpgradeTransactionState::FailedPreservedOldGeneration,
        "closed_zero_effect",
    )?;
    Ok(serde_json::json!({
        "schemaVersion": "agent-browser.install-transaction-action.v1",
        "success": true,
        "changed": true,
        "action": "close",
        "transaction": install_transaction_summary(&transaction),
    }))
}

fn rollback_install_transaction(
    root: &Path,
    guard: &InstallTransactionMutationGuard,
) -> Result<Value, String> {
    use crate::runtime_adoption::UpgradeTransactionState;

    let (path, mut transaction) = load_guarded_install_transaction(root, guard)?;
    if install_transaction_requires_forward_completion(&transaction).unwrap_or(true) {
        return Err("install_transaction_forward_only".to_string());
    }
    if transaction.state == UpgradeTransactionState::RolledBackBeforeCommit {
        return Ok(serde_json::json!({
            "schemaVersion": "agent-browser.install-transaction-action.v1",
            "success": true,
            "changed": false,
            "action": "rollback",
            "transaction": install_transaction_summary(&transaction),
        }));
    }
    if matches!(
        transaction.state,
        UpgradeTransactionState::AdmissionDraining
            | UpgradeTransactionState::RuntimesTransferring
            | UpgradeTransactionState::PresentationsRebinding
            | UpgradeTransactionState::CandidateReady
            | UpgradeTransactionState::GenerationCommitted
            | UpgradeTransactionState::PostCommitValidating
    ) {
        validate_install_transaction_candidate(root, &transaction)?;
        validate_durable_runtime_handoff_replay(&transaction)?;
        let after_generation_commit = matches!(
            transaction.state,
            UpgradeTransactionState::GenerationCommitted
                | UpgradeTransactionState::PostCommitValidating
        );
        let (_, mut prepared) =
            rehydrate_prepared_payload_transaction(root, path, transaction, false)?;
        rollback_prepared_payload_transaction(
            &install_paths(root),
            &mut prepared,
            after_generation_commit,
            "operator_requested_exact_rollback",
        )?;
        return Ok(serde_json::json!({
            "schemaVersion": "agent-browser.install-transaction-action.v1",
            "success": true,
            "changed": true,
            "action": "rollback",
            "transaction": install_transaction_summary(&prepared.transaction),
        }));
    }
    if !matches!(
        transaction.state,
        UpgradeTransactionState::Planned
            | UpgradeTransactionState::CandidateStaged
            | UpgradeTransactionState::CandidatePreflightReady
            | UpgradeTransactionState::CensusStable
            | UpgradeTransactionState::StateSnapshotCreated
            | UpgradeTransactionState::StateMigrationStaged
            | UpgradeTransactionState::StateMigrationValidated
            | UpgradeTransactionState::BlockedAmbiguousRuntime
            | UpgradeTransactionState::BlockedInflightEffect
            | UpgradeTransactionState::BlockedCandidateIncompatible
            | UpgradeTransactionState::BlockedMigration
    ) {
        return Err(format!(
            "install_transaction_rollback_requires_durable_owner_recovery:{:?}",
            transaction.state
        ));
    }
    install_transaction_effect_free(root, &transaction)?;
    transaction.stop_reason = Some("operator_requested_rollback".to_string());
    persist_upgrade_transition(
        &path,
        &mut transaction,
        UpgradeTransactionState::RollbackBeforeCommit,
        "operator_rollback_before_commit",
    )?;
    transaction.terminal_result = Some("rolled_back_before_commit".to_string());
    persist_upgrade_transition(
        &path,
        &mut transaction,
        UpgradeTransactionState::RolledBackBeforeCommit,
        "rolled_back_before_commit",
    )?;
    Ok(serde_json::json!({
        "schemaVersion": "agent-browser.install-transaction-action.v1",
        "success": true,
        "changed": true,
        "action": "rollback",
        "transaction": install_transaction_summary(&transaction),
    }))
}

fn validate_durable_runtime_handoff_replay(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Result<(), String> {
    use crate::runtime_adoption::RuntimeLaneTransferState;

    let Some(convergence) = transaction.runtime_host_convergence.as_ref() else {
        return Ok(());
    };
    for lane in &convergence.lanes {
        if lane.state == RuntimeLaneTransferState::CensusStable {
            if transaction.state
                == crate::runtime_adoption::UpgradeTransactionState::RuntimesTransferring
            {
                return Err(format!(
                    "install_transaction_runtime_transfer_replay_evidence_missing:{}",
                    lane.session_name
                ));
            }
            continue;
        }
        let matched = transaction.runtime_handoffs.iter().any(|handoff| {
            handoff.source_session == lane.session_name
                && Some(handoff.candidate_session.as_str())
                    == lane.candidate_session_name.as_deref()
                && handoff.committed
                    == matches!(
                        lane.state,
                        RuntimeLaneTransferState::Committed | RuntimeLaneTransferState::Finalized
                    )
                && handoff.source_finalized == (lane.state == RuntimeLaneTransferState::Finalized)
        });
        if !matched {
            return Err(format!(
                "install_transaction_runtime_handoff_receipt_missing:{}",
                lane.session_name
            ));
        }
    }
    Ok(())
}

/// Return whether an interrupted transfer stopped before recording any owner
/// or candidate-host effect. This exact state may restart the transfer phase;
/// every partial transfer must instead replay its durable handoff receipts.
fn runtime_transfer_phase_is_effect_free(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> bool {
    transaction.runtime_handoffs.is_empty()
        && transaction
            .runtime_host_convergence
            .as_ref()
            .is_some_and(|convergence| {
                convergence.candidate_host.is_none()
                    && convergence.lanes.iter().all(|lane| {
                        lane.state
                            == crate::runtime_adoption::RuntimeLaneTransferState::CensusStable
                            && lane.candidate_session_name.is_none()
                            && lane.owner_generation_before.is_none()
                            && lane.owner_generation_after.is_none()
                            && lane.rollback_owner_generation.is_none()
                            && lane.observation_receipt_id.is_none()
                            && lane.commit_receipt_id.is_none()
                            && lane.rollback_receipt_id.is_none()
                    })
            })
}

fn resume_install_transaction(
    root: &Path,
    guard: &InstallTransactionMutationGuard,
) -> Result<Value, String> {
    use crate::runtime_adoption::UpgradeTransactionState;

    let (path, mut transaction) = load_guarded_install_transaction(root, guard)?;
    if matches!(
        transaction.state,
        UpgradeTransactionState::OperatorRecoveryRequired
            | UpgradeTransactionState::FailedPreservedOldGeneration
    ) && install_transaction_requires_forward_completion(&transaction)?
    {
        if crate::runtime_replacement::plan_from_upgrade_transaction(&transaction)?.is_some() {
            let receipt =
                crate::runtime_replacement::effect_receipt_from_upgrade_transaction(&transaction)?
                    .ok_or_else(|| {
                        "runtime_replacement_forward_resume_receipt_missing".to_string()
                    })?;
            if receipt.state == crate::runtime_replacement::RuntimeReplacementEffectState::Planned {
                return Err("runtime_replacement_forward_resume_effect_missing".to_string());
            }
        }
        transaction.stop_reason = None;
        transaction.terminal_result = None;
        persist_upgrade_transition(
            &path,
            &mut transaction,
            UpgradeTransactionState::RuntimesTransferring,
            "install_transaction_forward_resume",
        )?;
    }
    if transaction.state == UpgradeTransactionState::RuntimesTransferring
        && selected_generation_id(&install_paths(root)).as_deref()
            == Some(transaction.candidate_generation_id.as_str())
        && transaction
            .service_state_migration
            .as_ref()
            .is_some_and(|migration| migration.committed)
    {
        persist_upgrade_transition(
            &path,
            &mut transaction,
            UpgradeTransactionState::PostCommitValidating,
            "install_transaction_post_commit_resume",
        )?;
    }
    if transaction.state == UpgradeTransactionState::BlockedAmbiguousRuntime {
        install_transaction_effect_free(root, &transaction)?;
        validate_install_transaction_candidate(root, &transaction)?;
        let census = if env::var_os("AGENT_BROWSER_WORKSTATION_ROOT").is_some() {
            isolated_runtime_census()
        } else {
            collect_stable_runtime_census_with(
                crate::runtime_adoption::collect_host_runtime_census_round,
            )
        }
        .unwrap_or_else(|error| unknown_runtime_census(&error));
        crate::runtime_adoption::persist_runtime_census(
            &mut transaction,
            &census,
            &runtime_adoption_timestamp(),
        );
        write_private_json_atomic(&path, &transaction)?;
        if let Err(error) =
            prepare_service_state_migration_transaction(root, &path, &mut transaction)
        {
            transaction.stop_reason = Some(error.clone());
            if matches!(
                transaction.state,
                UpgradeTransactionState::StateSnapshotCreated
                    | UpgradeTransactionState::StateMigrationStaged
                    | UpgradeTransactionState::StateMigrationValidated
            ) {
                let _ = persist_upgrade_transition(
                    &path,
                    &mut transaction,
                    UpgradeTransactionState::BlockedMigration,
                    "blocked_migration_after_census_resume",
                );
            }
            write_private_json_atomic(&path, &transaction)?;
            return Err(format!(
                "install_transaction_resume_migration_blocked:{error}"
            ));
        }
    }
    if transaction.state == UpgradeTransactionState::BlockedMigration {
        install_transaction_effect_free(root, &transaction)?;
        validate_install_transaction_candidate(root, &transaction)?;
        transaction.stop_reason = None;
        if let Err(error) =
            prepare_service_state_migration_transaction(root, &path, &mut transaction)
        {
            transaction.stop_reason = Some(error.clone());
            if matches!(
                transaction.state,
                UpgradeTransactionState::StateSnapshotCreated
                    | UpgradeTransactionState::StateMigrationStaged
                    | UpgradeTransactionState::StateMigrationValidated
            ) {
                let _ = persist_upgrade_transition(
                    &path,
                    &mut transaction,
                    UpgradeTransactionState::BlockedMigration,
                    "blocked_migration_on_resume",
                );
            }
            write_private_json_atomic(&path, &transaction)?;
            return Err(format!(
                "install_transaction_resume_migration_blocked:{error}"
            ));
        }
    }
    if !matches!(
        transaction.state,
        UpgradeTransactionState::StateMigrationValidated
            | UpgradeTransactionState::AdmissionDraining
            | UpgradeTransactionState::RuntimesTransferring
            | UpgradeTransactionState::PresentationsRebinding
            | UpgradeTransactionState::CandidateReady
            | UpgradeTransactionState::GenerationCommitted
            | UpgradeTransactionState::PostCommitValidating
    ) {
        return Err(format!(
            "install_transaction_resume_requires_persisted_phase_replay:{:?}",
            transaction.state
        ));
    }
    if transaction.state == UpgradeTransactionState::StateMigrationValidated {
        install_transaction_effect_free(root, &transaction)?;
    }
    validate_install_transaction_candidate(root, &transaction)?;
    let (args, mut prepared) =
        rehydrate_prepared_payload_transaction(root, path, transaction, true)?;
    resume_prepared_payload_transaction(root, &args, &mut prepared)?;
    Ok(serde_json::json!({
        "schemaVersion": "agent-browser.install-transaction-action.v1",
        "success": true,
        "changed": true,
        "action": "resume",
        "transaction": install_transaction_summary(&prepared.transaction),
    }))
}

fn validate_install_transaction_candidate(
    root: &Path,
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Result<(), String> {
    let generation = install_paths(root)
        .generations_dir
        .join(&transaction.candidate_generation_id);
    validate_sealed_generation_tree(&generation)?;
    let binary_sha256 = workstation_file_sha256(&generation.join("bin/agent-browser"))?;
    let support_manifest_sha256 =
        workstation_file_sha256(&generation.join("support/manifest.json"))?;
    if binary_sha256 != transaction.candidate_binary_sha256
        || support_manifest_sha256 != transaction.candidate_support_manifest_sha256
    {
        return Err("install_transaction_candidate_generation_changed".to_string());
    }
    Ok(())
}

fn rehydrate_prepared_payload_transaction(
    root: &Path,
    transaction_path: PathBuf,
    mut transaction: crate::runtime_adoption::UpgradeTransaction,
    refresh_resume_deadline: bool,
) -> Result<(WorkstationInstallArgs, PreparedPayloadTransaction), String> {
    let paths = install_paths(root);
    let generation_path = paths
        .generations_dir
        .join(&transaction.candidate_generation_id);
    let manifest_path = generation_path.join("support/manifest.json");
    let manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).map_err(display_io(
        "read candidate support manifest",
        &manifest_path,
    ))?)
    .map_err(|error| format!("install_transaction_candidate_manifest_invalid:{error}"))?;
    let port = |key: &str| {
        manifest
            .get(key)
            .and_then(Value::as_u64)
            .and_then(|value| u16::try_from(value).ok())
            .filter(|value| *value > 0)
            .ok_or_else(|| format!("install_transaction_candidate_manifest_missing:{key}"))
    };
    let args = WorkstationInstallArgs {
        mode: InstallMode::Apply,
        json: true,
        force_browserless_upgrade: false,
        runtime_replacement_policy: crate::runtime_replacement::plan_from_upgrade_transaction(
            &transaction,
        )?
        .as_ref()
        .map(|plan| plan.policy)
        .unwrap_or(RuntimeReplacementPolicy::Preserve),
        expected_runtime_replacement_plan_digest:
            crate::runtime_replacement::plan_from_upgrade_transaction(&transaction)?
                .map(|plan| plan.plan_digest),
        dashboard_port: port("dashboardPort")?,
        guacamole_port: port("guacamolePort")?,
    };
    let rendered_units = WORKSTATION_GENERATION_UNITS
        .iter()
        .map(|name| {
            let path = generation_path.join("units").join(name);
            fs::read_to_string(&path)
                .map(|body| (*name, body))
                .map_err(display_io("read candidate generation unit", &path))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let previous_selector = transaction
        .old_generation_id
        .as_ref()
        .map(|generation| PathBuf::from("generations").join(generation));
    let expects_candidate = matches!(
        transaction.state,
        crate::runtime_adoption::UpgradeTransactionState::GenerationCommitted
            | crate::runtime_adoption::UpgradeTransactionState::PostCommitValidating
            | crate::runtime_adoption::UpgradeTransactionState::Accepted
    ) || (transaction.state
        == crate::runtime_adoption::UpgradeTransactionState::OperatorRecoveryRequired
        && install_transaction_requires_forward_completion(&transaction)?);
    let expected_selected = if expects_candidate {
        Some(transaction.candidate_generation_id.as_str())
    } else {
        transaction.old_generation_id.as_deref()
    };
    if selected_generation_id(&paths).as_deref() != expected_selected {
        return Err("install_transaction_selected_generation_changed".to_string());
    }
    if refresh_resume_deadline {
        let deadline = time::OffsetDateTime::now_utc() + time::Duration::minutes(10);
        let convergence = transaction
            .runtime_host_convergence
            .as_mut()
            .ok_or_else(|| "runtime_host_convergence_missing".to_string())?;
        convergence.deadline_at = deadline
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|error| format!("install_transaction_resume_deadline_invalid:{error}"))?;
        convergence.deadline_unix_seconds = deadline.unix_timestamp();
        transaction.revision = transaction
            .revision
            .checked_add(1)
            .ok_or_else(|| "upgrade_transaction_revision_exhausted".to_string())?;
        transaction
            .checkpoints
            .push(crate::runtime_adoption::UpgradeCheckpoint {
                name: "resume_requalified_before_admission".to_string(),
                transaction_revision: transaction.revision,
                recorded_at: runtime_adoption_timestamp(),
            });
        write_private_json_atomic(&transaction_path, &transaction)?;
    }
    let runtime_handoffs = transaction.runtime_handoffs.clone();
    let dashboard_candidate = rehydrate_dashboard_candidate(root, &transaction)?;
    Ok((
        args,
        PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: transaction.candidate_generation_id.clone(),
                generation_path,
                binary_sha256: transaction.candidate_binary_sha256.clone(),
                support_manifest_sha256: transaction.candidate_support_manifest_sha256.clone(),
                rendered_units,
            },
            transaction_path,
            transaction,
            previous_selector,
            runtime_handoffs,
            dashboard_candidate,
        },
    ))
}

fn rehydrate_dashboard_candidate(
    root: &Path,
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Result<Option<PreparedDashboardCandidate>, String> {
    if env::var_os("AGENT_BROWSER_WORKSTATION_ROOT").is_some()
        || transaction.state
            == crate::runtime_adoption::UpgradeTransactionState::StateMigrationValidated
        || crate::runtime_replacement::plan_from_upgrade_transaction(transaction)?.is_some()
    {
        return Ok(None);
    }
    let ingress_path = env::var_os("AGENT_BROWSER_DASHBOARD_INGRESS_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".agent-browser/dashboard-ingress.json"));
    let repository = crate::dashboard_ingress::DashboardIngressRepository::new(&ingress_path);
    let registry = repository.load()?;
    let backend = registry
        .candidate_backend()
        .filter(|backend| backend.generation_id == transaction.candidate_generation_id)
        .or_else(|| {
            (registry.selected_backend().generation_id == transaction.candidate_generation_id)
                .then(|| registry.selected_backend())
        })
        .or_else(|| {
            registry
                .fallback_backend()
                .filter(|backend| backend.generation_id == transaction.candidate_generation_id)
        })
        .cloned();
    let Some(backend) = backend else {
        if install_transaction_requires_forward_completion(transaction)? {
            return Ok(None);
        }
        return Err("install_transaction_dashboard_candidate_missing".to_string());
    };
    Ok(Some(PreparedDashboardCandidate {
        child: None,
        backend,
        ingress_path,
        staged_revision: registry.revision,
    }))
}

fn resume_prepared_payload_transaction(
    root: &Path,
    args: &WorkstationInstallArgs,
    prepared: &mut PreparedPayloadTransaction,
) -> Result<(), String> {
    use crate::runtime_adoption::UpgradeTransactionState;

    let isolated_root = env::var_os("AGENT_BROWSER_WORKSTATION_ROOT").is_some();
    let presentation_bypass =
        crate::runtime_replacement::plan_from_upgrade_transaction(&prepared.transaction)?.is_some();
    let mut paths = install_paths(root);
    let mut quiesced = None;

    if !isolated_root
        && !presentation_bypass
        && prepared.dashboard_candidate.is_none()
        && matches!(
            prepared.transaction.state,
            UpgradeTransactionState::RuntimesTransferring
                | UpgradeTransactionState::PresentationsRebinding
                | UpgradeTransactionState::CandidateReady
        )
        && install_transaction_requires_forward_completion(&prepared.transaction)?
    {
        if let Err(error) = prepare_dashboard_candidate_for_transaction(root, args, prepared) {
            return Err(rollback_resumed_transaction(
                &paths,
                prepared,
                false,
                quiesced.as_ref(),
                "resume_forward_candidate_dashboard_shadow_failed",
                error,
            ));
        }
    }

    if prepared.transaction.state == UpgradeTransactionState::StateMigrationValidated
        && !isolated_root
    {
        if let Err(error) = prepare_workstation_host(true) {
            return Err(rollback_resumed_transaction(
                &paths,
                prepared,
                false,
                quiesced.as_ref(),
                "resume_host_dependency_precondition_failed",
                error,
            ));
        }
        if workstation_group_refresh_required() {
            return Err(rollback_resumed_transaction(
                &paths,
                prepared,
                false,
                quiesced.as_ref(),
                "resume_operator_login_refresh_required",
                "log out and back in or reboot before resuming this exact transaction".to_string(),
            ));
        }
        if let Err(error) = prepare_dashboard_candidate_for_transaction(root, args, prepared) {
            return Err(rollback_resumed_transaction(
                &paths,
                prepared,
                false,
                quiesced.as_ref(),
                "resume_candidate_dashboard_shadow_failed",
                error,
            ));
        }
    }
    if prepared.transaction.state == UpgradeTransactionState::StateMigrationValidated {
        if let Err(error) = activate_prepared_payload_transaction(prepared, &paths, isolated_root) {
            return Err(rollback_resumed_transaction(
                &paths,
                prepared,
                false,
                quiesced.as_ref(),
                "resume_candidate_activation_failed",
                error,
            ));
        }
    } else if matches!(
        prepared.transaction.state,
        UpgradeTransactionState::AdmissionDraining
            | UpgradeTransactionState::RuntimesTransferring
            | UpgradeTransactionState::PresentationsRebinding
    ) {
        if let Err(error) = resume_activation_from_durable_phase(prepared, &paths, isolated_root) {
            if crate::runtime_replacement::requires_forward_recovery(&prepared.transaction)
                .unwrap_or(true)
            {
                prepared.transaction.stop_reason = Some(error.clone());
                prepared.transaction.terminal_result =
                    Some("forward_runtime_replacement_required".to_string());
                let transition = persist_upgrade_transition(
                    &prepared.transaction_path,
                    &mut prepared.transaction,
                    UpgradeTransactionState::OperatorRecoveryRequired,
                    "runtime_replacement_forward_recovery_required_on_resume",
                );
                return Err(transition.err().map_or(error.clone(), |transition| {
                    format!("{error}; recovery receipt failed: {transition}")
                }));
            }
            return Err(rollback_resumed_transaction(
                &paths,
                prepared,
                false,
                quiesced.as_ref(),
                "resume_durable_activation_phase_failed",
                error,
            ));
        }
    }
    if prepared.transaction.state == UpgradeTransactionState::CandidateReady && !isolated_root {
        match quiesce_existing_user_units(&paths) {
            Ok(snapshot) => quiesced = Some(snapshot),
            Err(error) => {
                return Err(rollback_resumed_transaction(
                    &paths,
                    prepared,
                    false,
                    None,
                    "resume_user_unit_quiesce_failed",
                    error,
                ))
            }
        }
    }
    if prepared.transaction.state == UpgradeTransactionState::CandidateReady {
        if let Err(error) = commit_prepared_payload_transaction(&paths, args, prepared) {
            return Err(rollback_resumed_transaction(
                &paths,
                prepared,
                false,
                quiesced.as_ref(),
                "resume_generation_commit_failed",
                error,
            ));
        }
    }
    paths = install_paths(root);
    if prepared.transaction.state == UpgradeTransactionState::GenerationCommitted {
        if let Err(error) = begin_post_commit_validation(&paths, prepared) {
            return Err(rollback_resumed_transaction(
                &paths,
                prepared,
                true,
                quiesced.as_ref(),
                "resume_post_commit_validation_transition_failed",
                error,
            ));
        }
    }
    if prepared.transaction.state != UpgradeTransactionState::PostCommitValidating {
        return Err(format!(
            "install_transaction_resume_phase_not_replayable:{:?}",
            prepared.transaction.state
        ));
    }
    converge_installed_mcp_clients(&paths, prepared)?;
    let validation = if isolated_root || presentation_bypass {
        match isolated_post_commit_validation(&paths, prepared) {
            Ok(validation) => validation,
            Err(error) => {
                return Err(rollback_resumed_transaction(
                    &paths,
                    prepared,
                    true,
                    quiesced.as_ref(),
                    "resume_isolated_post_commit_validation_failed",
                    error,
                ))
            }
        }
    } else if presentation_bypass {
        let transitional_source_sessions = permitted_stale_source_sessions(
            &prepared.runtime_handoffs,
            &prepared.transaction.runtime_migrations,
        );
        if let Err(error) = reconcile_workstation_locked_for_upgrade(
            root,
            &paths,
            Some(&prepared.transaction),
            &transitional_source_sessions,
        ) {
            return Err(rollback_resumed_transaction(
                &paths,
                prepared,
                true,
                quiesced.as_ref(),
                "resume_post_commit_reconciliation_failed",
                error,
            ));
        }
        match isolated_post_commit_validation(&paths, prepared) {
            Ok(_) => PostCommitValidationReceipt {
                dashboard_summary: "runtime_replacement_reconciled_selected_generation_validated"
                    .to_string(),
                presentation_summary:
                    "runtime_replacement_stable_census_proved_no_owned_live_browser".to_string(),
            },
            Err(error) => {
                return Err(rollback_resumed_transaction(
                    &paths,
                    prepared,
                    true,
                    quiesced.as_ref(),
                    "resume_runtime_replacement_post_commit_readiness_unproven",
                    error,
                ))
            }
        }
    } else {
        let transitional_source_sessions = permitted_stale_source_sessions(
            &prepared.runtime_handoffs,
            &prepared.transaction.runtime_migrations,
        );
        if let Err(error) = reconcile_workstation_locked_for_upgrade(
            root,
            &paths,
            Some(&prepared.transaction),
            &transitional_source_sessions,
        ) {
            return Err(rollback_resumed_transaction(
                &paths,
                prepared,
                true,
                quiesced.as_ref(),
                "resume_post_commit_reconciliation_failed",
                error,
            ));
        }
        if let Err(error) = promote_dashboard_candidate_to_managed_backend(&paths, args, prepared) {
            return Err(rollback_resumed_transaction(
                &paths,
                prepared,
                true,
                quiesced.as_ref(),
                "resume_managed_dashboard_promotion_failed",
                error,
            ));
        }
        match validate_post_commit_transaction(root, &paths, prepared) {
            Ok(validation) => validation,
            Err(error) => {
                return Err(rollback_resumed_transaction(
                    &paths,
                    prepared,
                    true,
                    quiesced.as_ref(),
                    "resume_post_commit_readiness_unproven",
                    error,
                ))
            }
        }
    };
    if let Err(error) = accept_prepared_payload_transaction(
        &paths,
        prepared,
        validation,
        (!isolated_root).then_some(paths.binary.as_path()),
    ) {
        if matches!(
            prepared.transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::Accepted
                | crate::runtime_adoption::UpgradeTransactionState::OperatorRecoveryRequired
        ) {
            return Err(error);
        }
        return Err(rollback_resumed_transaction(
            &paths,
            prepared,
            true,
            quiesced.as_ref(),
            "resume_transaction_acceptance_failed",
            error,
        ));
    }
    Ok(())
}

fn rollback_resumed_transaction(
    paths: &InstallPaths,
    prepared: &mut PreparedPayloadTransaction,
    after_generation_commit: bool,
    quiesced: Option<&QuiescedUserUnits>,
    stop_reason: &str,
    error: String,
) -> String {
    let rollback = rollback_prepared_payload_transaction(
        paths,
        prepared,
        after_generation_commit,
        stop_reason,
    );
    let restore = quiesced
        .map(|snapshot| restore_previously_active_user_units(paths, &paths.root, &[], snapshot));
    let mut errors = vec![error];
    if let Err(rollback) = rollback {
        errors.push(rollback);
    }
    if let Some(Err(restore)) = restore {
        errors.push(format!(
            "workstation user unit restoration failed: {restore}"
        ));
    }
    errors.join("; ")
}

fn install_transaction_safe_actions(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Vec<&'static str> {
    use crate::runtime_adoption::UpgradeTransactionState::*;
    if install_transaction_requires_forward_completion(transaction).unwrap_or(true) {
        return match transaction.state {
            OperatorRecoveryRequired => vec!["inspect", "resume"],
            Accepted => vec!["inspect", "finalize"],
            OldGenerationRetirable => vec!["inspect", "review_gc"],
            FailedEffectUncertain => vec!["inspect"],
            _ => vec!["inspect", "resume"],
        };
    }
    match transaction.state {
        Planned
        | CandidateStaged
        | CandidatePreflightReady
        | CensusStable
        | StateSnapshotCreated
        | StateMigrationStaged => vec!["inspect", "rollback"],
        StateMigrationValidated
        | AdmissionDraining
        | RuntimesTransferring
        | PresentationsRebinding
        | CandidateReady
        | GenerationCommitted
        | PostCommitValidating => vec!["inspect", "resume", "rollback"],
        OperatorRecoveryRequired => vec!["inspect", "recover"],
        Accepted => vec!["inspect", "finalize"],
        OldGenerationRetirable => vec!["inspect", "review_gc"],
        BlockedAmbiguousRuntime | BlockedMigration => {
            vec!["inspect", "resume", "rollback", "close"]
        }
        BlockedInflightEffect | BlockedCandidateIncompatible => {
            vec!["inspect", "rollback", "close"]
        }
        RollbackBeforeCommit
        | RollbackAfterCommit
        | FailedPreservedOldGeneration
        | FailedEffectUncertain => vec!["inspect"],
        RolledBackBeforeCommit => vec!["inspect", "close"],
        RolledBackAfterCommit => vec!["inspect"],
        ClosedZeroEffect => vec!["inspect", "close"],
    }
}

/// Returns the redacted operator-facing transaction fields, including every
/// compare-and-swap value required by guarded transaction mutations.
fn install_transaction_summary(transaction: &crate::runtime_adoption::UpgradeTransaction) -> Value {
    let migration = transaction.service_state_migration.as_ref();
    let replacement_plan = crate::runtime_replacement::plan_from_upgrade_transaction(transaction)
        .ok()
        .flatten();
    let replacement_receipt =
        crate::runtime_replacement::effect_receipt_from_upgrade_transaction(transaction)
            .ok()
            .flatten();
    serde_json::json!({
        "transactionId": transaction.transaction_id,
        "revision": transaction.revision,
        "state": transaction.state,
        "candidateGenerationId": transaction.candidate_generation_id,
        "oldGenerationId": transaction.old_generation_id,
        "runtimeCensusStable": transaction.runtime_census_digest.is_some(),
        "runtimeCensusDigest": transaction.runtime_census_digest,
        "migrationStatus": migration.map(|record| record.status.as_str()),
        "sourceStateSchema": migration.map(|record| record.source_state_schema.as_str()),
        "targetStateSchema": migration.map(|record| record.target_state_schema.as_str()),
        "rollbackReady": migration.is_some_and(|record| record.rollback_ready),
        "runtimeHandoffCount": transaction.runtime_handoffs.len(),
        "outstandingOwnerObligationCount": transaction.runtime_handoffs.iter().filter(|handoff| handoff.committed && !handoff.source_finalized).count(),
        "stopReason": transaction.stop_reason,
        "terminalResult": transaction.terminal_result,
        "runtimeReplacementPolicy": replacement_plan.as_ref().map(|plan| plan.policy),
        "runtimeReplacementPlanDigest": replacement_plan.as_ref().map(|plan| plan.plan_digest.as_str()),
        "runtimeReplacementDisposition": replacement_plan.as_ref().map(|plan| plan.disposition),
        "runtimeReplacementProfilesPreserved": replacement_plan.as_ref().map(|plan| plan.profiles_preserved),
        "runtimeReplacementLiveStateWillEnd": replacement_plan.as_ref().map(|plan| plan.live_state_will_end),
        "runtimeReplacementEffectState": replacement_receipt.as_ref().map(|receipt| receipt.state),
        "runtimeReplacementSourceExitProven": replacement_receipt.as_ref().map(|receipt| receipt.source_exit_proven),
        "runtimeReplacementClosedSessionCount": replacement_receipt.as_ref().map(|receipt| receipt.closed_sessions.len()),
        "runtimeReplacementForcedBrowserCount": replacement_receipt.as_ref().map(|receipt| receipt.forced_browser_ids.len()),
        "safeActions": install_transaction_safe_actions(transaction),
    })
}

fn list_install_transactions(root: &Path) -> Result<Value, String> {
    let transaction_dir = root.join(".agent-browser/runtime-adoption/transactions");
    let mut rows = Vec::new();
    let entries = match fs::read_dir(&transaction_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(serde_json::json!({
                "schemaVersion": "agent-browser.install-transactions-list.v1",
                "transactions": [],
                "count": 0,
            }))
        }
        Err(error) => return Err(format!("install_transactions_list_failed:{error}")),
    };
    for entry in entries.filter_map(Result::ok).filter(|entry| {
        entry.path().is_file()
            && entry.path().extension().and_then(|value| value.to_str()) == Some("json")
            && entry
                .path()
                .file_stem()
                .and_then(|value| value.to_str())
                .is_some_and(valid_upgrade_transaction_id)
    }) {
        let path = entry.path();
        let transaction: crate::runtime_adoption::UpgradeTransaction = serde_json::from_slice(
            &fs::read(&path).map_err(display_io("read install transaction", &path))?,
        )
        .map_err(|error| format!("install_transaction_invalid:{}:{error}", path.display()))?;
        rows.push(install_transaction_summary(&transaction));
    }
    rows.sort_by(|left, right| {
        left.get("transactionId")
            .and_then(Value::as_str)
            .cmp(&right.get("transactionId").and_then(Value::as_str))
    });
    Ok(serde_json::json!({
        "schemaVersion": "agent-browser.install-transactions-list.v1",
        "count": rows.len(),
        "transactions": rows,
    }))
}

fn inspect_install_transaction(root: &Path, transaction_id: &str) -> Result<Value, String> {
    let path = transaction_path(root, transaction_id);
    let transaction: crate::runtime_adoption::UpgradeTransaction = serde_json::from_slice(
        &fs::read(&path).map_err(display_io("read exact install transaction", &path))?,
    )
    .map_err(|error| format!("install_transaction_invalid:{}:{error}", path.display()))?;
    if transaction.transaction_id != transaction_id {
        return Err("install_transaction_identity_mismatch".to_string());
    }
    let mut summary = install_transaction_summary(&transaction);
    let next_safe_action = install_transaction_safe_actions(&transaction)
        .into_iter()
        .find(|action| *action != "inspect")
        .unwrap_or("none");
    let object = summary
        .as_object_mut()
        .expect("install transaction summary is an object");
    object.insert(
        "schemaVersion".to_string(),
        Value::String("agent-browser.install-transaction-inspect.v1".to_string()),
    );
    object.insert(
        "nextSafeAction".to_string(),
        Value::String(next_safe_action.to_string()),
    );
    object.insert(
        "checkpoints".to_string(),
        serde_json::to_value(&transaction.checkpoints)
            .map_err(|error| format!("install_transaction_serialize_failed:{error}"))?,
    );
    object.insert(
        "serviceStateMigration".to_string(),
        serde_json::to_value(&transaction.service_state_migration)
            .map_err(|error| format!("install_transaction_serialize_failed:{error}"))?,
    );
    object.insert(
        "runtimeHandoffs".to_string(),
        Value::Array(
            transaction
                .runtime_handoffs
                .iter()
                .map(|handoff| {
                    serde_json::json!({
                        "sourceSession": handoff.source_session,
                        "candidateSession": handoff.candidate_session,
                        "mode": handoff.mode,
                        "committed": handoff.committed,
                        "sourceFinalized": handoff.source_finalized,
                        "rollbackRequiresOperatorRecovery": handoff.source_finalized || handoff.irreversible_source_revocation,
                    })
                })
                .collect(),
        ),
    );
    Ok(summary)
}

fn run_workstation_upgrade_recover(args: &[String], json: bool) {
    let result = (|| {
        if !cfg!(target_os = "linux") {
            return Err("workstation upgrade recovery is only supported on Linux".to_string());
        }
        let transaction_id = parse_recovery_transaction_id(args)?;
        let root = workstation_root()?;
        let _lock = WorkstationLock::acquire(&root)?;
        recover_operator_required_upgrade_for_root(
            &root,
            &transaction_id,
            env::var_os("AGENT_BROWSER_WORKSTATION_ROOT").is_some(),
        )
    })();
    match result {
        Ok(report) if json => println!(
            "{}",
            serde_json::to_string_pretty(&report)
                .unwrap_or_else(|_| r#"{"success":false,"error":"serialization failed"}"#.into())
        ),
        Ok(report) => println!(
            "Workstation transaction {} was recovered to the preserved generation; runtime admission is open.",
            report
                .get("transactionId")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
        ),
        Err(error) => fail(&error, json),
    }
}

fn parse_recovery_transaction_id(args: &[String]) -> Result<String, String> {
    let mut transaction_id = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "install" | "workstation" | "recover" | "--json" => {}
            "--transaction-id" => {
                if transaction_id.is_some() {
                    return Err("--transaction-id may be specified only once".to_string());
                }
                index += 1;
                transaction_id = Some(
                    args.get(index)
                        .filter(|value| valid_upgrade_transaction_id(value))
                        .cloned()
                        .ok_or_else(|| {
                            "--transaction-id requires an exact upgrade transaction ID".to_string()
                        })?,
                );
            }
            unknown => return Err(format!("Unknown workstation recovery argument: {unknown}")),
        }
        index += 1;
    }
    transaction_id.ok_or_else(|| "workstation recovery requires --transaction-id <id>".to_string())
}

fn valid_upgrade_transaction_id(value: &str) -> bool {
    value.starts_with("upgrade-")
        && value.len() > "upgrade-".len()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Closes one exact failed transaction only after proving that it preserved
/// the sealed old generation and no candidate executable or dashboard ingress
/// retains effect authority. Pre-admission census blocks have no drain to own;
/// every later recovery state must still own the matching drain.
fn recover_operator_required_upgrade_for_root(
    root: &Path,
    expected_transaction_id: &str,
    isolated_root: bool,
) -> Result<Value, String> {
    recover_operator_required_upgrade_with_runtime(
        root,
        expected_transaction_id,
        isolated_root,
        complete_accepted_upgrade_supervisor_transition,
        current_selection::validate_forward_recovery,
    )
}

fn recover_operator_required_upgrade_with_runtime(
    root: &Path,
    expected_transaction_id: &str,
    isolated_root: bool,
    complete_supervisor: impl FnOnce(&Path, &str) -> Result<Value, String>,
    validate_selection: impl FnOnce(&InstallPaths, &str, &Value) -> Result<(), String>,
) -> Result<Value, String> {
    use crate::runtime_adoption::UpgradeTransactionState;

    if !valid_upgrade_transaction_id(expected_transaction_id) {
        return Err("workstation_recovery_transaction_id_invalid".to_string());
    }
    let paths = install_paths(root);
    let adoption_root = root.join(".agent-browser/runtime-adoption");
    let transaction_path = adoption_root
        .join("transactions")
        .join(format!("{expected_transaction_id}.json"));
    let mut transaction: crate::runtime_adoption::UpgradeTransaction =
        serde_json::from_slice(&fs::read(&transaction_path).map_err(display_io(
            "read operator recovery transaction",
            &transaction_path,
        ))?)
        .map_err(|error| format!("Operator recovery transaction is invalid: {error}"))?;
    if transaction.transaction_id != expected_transaction_id {
        return Err("workstation_recovery_transaction_evidence_mismatch".to_string());
    }
    let operator_recovery_checkpoint_present = transaction
        .checkpoints
        .iter()
        .any(|checkpoint| checkpoint.name == "operator_recovery_verified_old_generation");
    let pre_admission_recovery_checkpoint_present = transaction
        .checkpoints
        .iter()
        .any(|checkpoint| checkpoint.name == "pre_admission_census_block_recovered");
    let pre_admission_inflight_block = transaction.state
        == UpgradeTransactionState::BlockedInflightEffect
        && transaction.stop_reason.as_deref() == Some("installer_lock_busy");
    let recoverable = match transaction.state {
        UpgradeTransactionState::OperatorRecoveryRequired => true,
        UpgradeTransactionState::Accepted => {
            transaction.terminal_result.as_deref() == Some("accepted")
        }
        UpgradeTransactionState::BlockedAmbiguousRuntime => true,
        UpgradeTransactionState::BlockedInflightEffect => pre_admission_inflight_block,
        UpgradeTransactionState::FailedPreservedOldGeneration => {
            operator_recovery_checkpoint_present || pre_admission_recovery_checkpoint_present
        }
        _ => false,
    };
    if !recoverable {
        return Err(format!(
            "workstation_recovery_requires_operator_recovery_state:{:?}",
            transaction.state
        ));
    }
    // Current selected-payload and process proof below determines recovery.
    // Historical checkpoint labels are diagnostic evidence, not permission.
    let accepted_forward_recovery = matches!(transaction.state, UpgradeTransactionState::Accepted)
        || (transaction.state == UpgradeTransactionState::OperatorRecoveryRequired
            && transaction.old_generation_id.as_deref()
                != Some(transaction.candidate_generation_id.as_str()));
    if accepted_forward_recovery
        && selected_generation_id(&paths).as_deref()
            == Some(transaction.candidate_generation_id.as_str())
    {
        let selected_executable = paths
            .generations_dir
            .join(&transaction.candidate_generation_id)
            .join("bin/agent-browser");
        validate_sealed_generation_tree(
            &paths
                .generations_dir
                .join(&transaction.candidate_generation_id),
        )?;
        if !isolated_root
            && !crate::runtime_adoption::upgrade_runtime_preservation_proven(&transaction)
        {
            return Err("workstation_forward_recovery_runtime_preservation_unproven".into());
        }
        let supervisor = if isolated_root {
            serde_json::json!({"state": "isolated_not_configured"})
        } else {
            complete_supervisor(&selected_executable, &transaction.transaction_id)?
        };
        let dashboard_ingress_path = env::var_os("AGENT_BROWSER_DASHBOARD_INGRESS_STATE")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join(".agent-browser/dashboard-ingress.json"));
        let mut dashboard =
            crate::dashboard_ingress::dashboard_ingress_status_for_path(&dashboard_ingress_path);
        if !isolated_root {
            // A committed candidate can be healthy while its dashboard remains
            // staged after a failed post-commit doctor. Continue that exact
            // transaction's existing promotion, then retain physical proof.
            if dashboard
                .pointer("/selectedBackend/generationId")
                .and_then(Value::as_str)
                != Some(transaction.candidate_generation_id.as_str())
            {
                if dashboard
                    .pointer("/candidateBackend/generationId")
                    .and_then(Value::as_str)
                    != Some(transaction.candidate_generation_id.as_str())
                {
                    return Err("workstation_forward_recovery_staged_dashboard_mismatch".into());
                }
                validate_install_transaction_candidate(root, &transaction)?;
                if candidate_install_custody_from_transaction(&transaction)?.is_none() {
                    return Err("workstation_forward_recovery_dashboard_custody_missing".into());
                }
                let (args, mut prepared) = rehydrate_prepared_payload_transaction(
                    root,
                    transaction_path.clone(),
                    transaction.clone(),
                    false,
                )?;
                promote_dashboard_candidate_to_managed_backend(&paths, &args, &mut prepared)?;
                transaction = prepared.transaction;
                dashboard = crate::dashboard_ingress::dashboard_ingress_status_for_path(
                    &dashboard_ingress_path,
                );
            }
            validate_selection(&paths, &transaction.candidate_generation_id, &dashboard)?;
        }
        let presentation_absent = dashboard
            .get("presentationReceipt")
            .is_none_or(Value::is_null);
        transaction.dashboard_validation_summary = Some(if isolated_root {
            "isolated_candidate_payload_validated".into()
        } else {
            "candidate_dashboard_generation_health_validated".into()
        });
        transaction.presentation_validation_summary = Some(if isolated_root {
            "isolated_source_fixture_has_no_live_presentations".into()
        } else if presentation_absent {
            "operator_journey_deferred_nonblocking".into()
        } else {
            "authenticated_candidate_dashboard_and_operator_journey_ready".into()
        });
        transaction.terminal_result = Some("accepted".to_string());
        transaction.stop_reason = None;
        if transaction.state != UpgradeTransactionState::Accepted {
            // External physical proof may overlap a coordinator transition.
            // Recheck the original fence around the bounded acceptance write;
            // completion obtains its own lock after this mutation returns.
            with_transaction_candidate_install_custody(&paths, &mut transaction, |transaction| {
                persist_upgrade_transition(
                    &transaction_path,
                    transaction,
                    UpgradeTransactionState::Accepted,
                    "accepted_after_supervisor_transition_recovery",
                )
            })?;
        }
        ensure_transaction_candidate_install_completed(&paths, &transaction)?;
        return Ok(serde_json::json!({
            "schemaVersion": "agent-browser.workstation-upgrade-recovery.v1",
            "success": true,
            "changed": true,
            "transactionId": transaction.transaction_id,
            "state": transaction.state,
            "selectedGenerationId": transaction.candidate_generation_id,
            "direction": "forward",
            "supervisor": supervisor,
        }));
    }
    let old_generation_id = transaction
        .old_generation_id
        .as_deref()
        .ok_or_else(|| "workstation_recovery_old_generation_missing".to_string())?
        .to_string();
    if selected_generation_id(&paths).as_deref() != Some(old_generation_id.as_str()) {
        return Err("workstation_recovery_old_generation_not_selected".to_string());
    }
    validate_sealed_generation_tree(&paths.generations_dir.join(&old_generation_id))?;
    let candidate_matches_preserved_generation =
        transaction.candidate_generation_id == old_generation_id;

    if pre_admission_inflight_block {
        transaction.stop_reason = Some("pre_admission_inflight_block_recovered".to_string());
        transaction.terminal_result = Some("old_generation_preserved".to_string());
        persist_upgrade_transition(
            &transaction_path,
            &mut transaction,
            UpgradeTransactionState::FailedPreservedOldGeneration,
            "pre_admission_inflight_block_recovered",
        )?;
        return Ok(serde_json::json!({
            "schemaVersion": "agent-browser.workstation-upgrade-recovery.v1",
            "success": true,
            "changed": true,
            "transactionId": transaction.transaction_id,
            "state": transaction.state,
            "selectedGenerationId": old_generation_id,
            "candidatePayloadStaged": false,
            "runtimeObservation": {"advisory":true,"available":false,"complete":false,"reason":"no_census_was_required_for_effect_free_recovery"},
        }));
    }

    let dashboard_ingress_path = env::var_os("AGENT_BROWSER_DASHBOARD_INGRESS_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".agent-browser/dashboard-ingress.json"));
    let dashboard_ingress =
        crate::dashboard_ingress::dashboard_ingress_status_for_path(&dashboard_ingress_path);
    let candidate_selected = dashboard_ingress
        .pointer("/selectedBackend/generationId")
        .and_then(Value::as_str)
        == Some(transaction.candidate_generation_id.as_str());
    let candidate_staged = dashboard_ingress
        .pointer("/candidateBackend/generationId")
        .and_then(Value::as_str)
        == Some(transaction.candidate_generation_id.as_str());
    let candidate_fallback = dashboard_ingress
        .pointer("/fallbackBackend/generationId")
        .and_then(Value::as_str)
        == Some(transaction.candidate_generation_id.as_str());
    if (!candidate_matches_preserved_generation && candidate_selected) || candidate_staged {
        return Err("workstation_recovery_candidate_dashboard_still_routed".to_string());
    }
    if candidate_fallback {
        let repository =
            crate::dashboard_ingress::DashboardIngressRepository::new(&dashboard_ingress_path);
        let registry = repository.load()?;
        repository.retire_fallback(registry.revision, &transaction.candidate_generation_id)?;
        if !isolated_root {
            let command_env = workstation_command_env(&paths);
            restart_stable_dashboard_ingress(&paths, &paths.support_dir, &command_env)?;
        }
    }
    let runtime_host_ingress_path =
        crate::runtime_host_ingress::RuntimeHostIngressRepository::default_path();
    if runtime_host_ingress_path.is_file() {
        let repository = crate::runtime_host_ingress::RuntimeHostIngressRepository::new(
            runtime_host_ingress_path,
        );
        let ingress = repository.load()?;
        if (!candidate_matches_preserved_generation
            && ingress.selected_backend().generation_id == transaction.candidate_generation_id)
            || ingress.candidate_backend().is_some_and(|candidate| {
                candidate.generation_id == transaction.candidate_generation_id
            })
        {
            return Err("workstation_recovery_candidate_runtime_host_still_routed".to_string());
        }
    }

    let mut live_process_references = std::collections::BTreeMap::new();
    collect_process_generation_references_excluding_pid(
        &paths,
        &mut live_process_references,
        std::process::id(),
    );
    if !candidate_matches_preserved_generation
        && live_process_references.contains_key(&transaction.candidate_generation_id)
        && operator_recovery_can_stop_rolled_back_candidate_host(&transaction)
    {
        stop_candidate_runtime_host(&paths, &transaction)?;
        live_process_references.clear();
        collect_process_generation_references_excluding_pid(
            &paths,
            &mut live_process_references,
            std::process::id(),
        );
    }
    if !candidate_matches_preserved_generation
        && live_process_references.contains_key(&transaction.candidate_generation_id)
    {
        return Err("workstation_recovery_candidate_process_still_live".to_string());
    }

    let census = if isolated_root {
        isolated_runtime_census()
    } else {
        collect_stable_runtime_census_with(
            crate::runtime_adoption::collect_host_runtime_census_round,
        )
    }
    .unwrap_or_else(|error| unknown_runtime_census(&error));

    let pre_admission_census_block =
        transaction.state == UpgradeTransactionState::BlockedAmbiguousRuntime;
    let changed = matches!(
        transaction.state,
        UpgradeTransactionState::OperatorRecoveryRequired
            | UpgradeTransactionState::BlockedAmbiguousRuntime
    );
    if changed {
        let checkpoint = if pre_admission_census_block {
            "pre_admission_census_block_recovered"
        } else {
            "operator_recovery_verified_old_generation"
        };
        transaction.stop_reason = Some(checkpoint.to_string());
        transaction.terminal_result = Some("old_generation_preserved".to_string());
        persist_upgrade_transition(
            &transaction_path,
            &mut transaction,
            UpgradeTransactionState::FailedPreservedOldGeneration,
            checkpoint,
        )?;
    }
    Ok(serde_json::json!({
        "schemaVersion": "agent-browser.workstation-upgrade-recovery.v1",
        "success": true,
        "changed": changed,
        "transactionId": transaction.transaction_id,
        "state": transaction.state,
        "selectedGenerationId": old_generation_id,
        "candidateGenerationEqualsPreservedGeneration": candidate_matches_preserved_generation,
        "candidateProcessAbsent": true,
        "candidateDashboardRouteAbsent": true,
        "candidateRuntimeHostRouteAbsent": true,
        "runtimeCensusStable": census.activation_allowed,
        "runtimeObservation": live_work_observation(Ok(census)),
    }))
}

fn operator_recovery_can_stop_rolled_back_candidate_host(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> bool {
    use crate::runtime_adoption::{RuntimeLaneTransferState, UpgradeTransactionState};

    transaction.state == UpgradeTransactionState::OperatorRecoveryRequired
        && transaction
            .runtime_host_convergence
            .as_ref()
            .is_some_and(|convergence| {
                convergence.candidate_host.is_some()
                    && !convergence.lanes.is_empty()
                    && convergence.lanes.iter().all(|lane| {
                        lane.state == RuntimeLaneTransferState::RolledBack
                            && lane.rollback_owner_generation.is_some_and(|rollback| {
                                lane.owner_generation_after
                                    .is_some_and(|candidate| rollback > candidate)
                            })
                            && lane
                                .rollback_receipt_id
                                .as_deref()
                                .is_some_and(|receipt| !receipt.trim().is_empty())
                    })
            })
}

/// Capture current beliefs for the operator. This observation never grants or
/// withholds permission, starts a browser, or creates an upgrade transaction.
fn live_work_observation(
    observed: Result<crate::runtime_adoption::StableRuntimeCensus, String>,
) -> Value {
    match observed {
        Ok(census) => serde_json::json!({
            "schemaVersion": "agent-browser.workstation-live-observation.v1",
            "success": true, "advisory": true, "operatorControlsUpgrade": true,
            "observedAt": runtime_adoption_timestamp(), "available": true,
            "complete": census.activation_allowed, "runtimes": census.records,
            "nextAction": "operator_decides_whether_to_upgrade",
        }),
        Err(error) => serde_json::json!({
            "schemaVersion": "agent-browser.workstation-live-observation.v1",
            "success": true, "advisory": true, "operatorControlsUpgrade": true,
            "observedAt": runtime_adoption_timestamp(), "available": false,
            "complete": false, "runtimes": Value::Null,
            "warnings": [{"code":"runtime_observation_unavailable", "message":error}],
            "nextAction": "inspect_current_processes_or_retry_observation_then_decide_whether_to_upgrade",
        }),
    }
}

fn run_workstation_live_observation(json: bool) {
    let report = live_work_observation(collect_stable_host_runtime_census());
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).expect("live observation is JSON")
        );
    } else {
        println!("Live-work observation (advisory; the operator decides whether to upgrade):");
        println!(
            "{}",
            serde_json::to_string_pretty(&report).expect("live observation is JSON")
        );
    }
}

fn unknown_runtime_census(error: &str) -> crate::runtime_adoption::StableRuntimeCensus {
    use crate::runtime_adoption::{
        RuntimeCensusRecord, RuntimeClassification, RuntimeDisposition, StableRuntimeCensus,
    };
    StableRuntimeCensus {
        schema_version: crate::runtime_adoption::RUNTIME_ADOPTION_SCHEMA_VERSION.into(),
        digest: workstation_bytes_sha256(error.as_bytes()),
        registry_revision: 0,
        activation_allowed: false,
        records: vec![RuntimeCensusRecord {
            logical_browser_id: "runtime-observation-unavailable".into(),
            session_names: Vec::new(),
            profile_identity_digest: String::new(),
            observed_sources: Vec::new(),
            classification: RuntimeClassification::InsufficientEvidence,
            disposition: RuntimeDisposition::ManualPreservation,
            reason_codes: vec!["runtime_observation_unavailable".into(), error.into()],
        }],
    }
}

pub(crate) fn observe_host_runtime_census() -> crate::runtime_adoption::StableRuntimeCensus {
    collect_stable_host_runtime_census().unwrap_or_else(|error| unknown_runtime_census(&error))
}

fn run_workstation_upgrade_status(json: bool) {
    let result = workstation_upgrade_status_json();
    match result {
        Ok(report) if json => println!(
            "{}",
            serde_json::to_string_pretty(&report)
                .unwrap_or_else(|_| r#"{"success":false,"error":"serialization failed"}"#.into())
        ),
        Ok(report) => {
            let selected = report
                .get("selectedGenerationId")
                .and_then(Value::as_str)
                .unwrap_or("none");
            let state = report
                .pointer("/latestTransaction/state")
                .and_then(Value::as_str)
                .unwrap_or("none");
            println!("Selected generation: {selected}");
            println!("Latest transaction: {state}");
        }
        Err(error) => fail(&error, json),
    }
}

fn run_workstation_upgrade_finalize(json: bool) {
    let result = (|| {
        if !cfg!(target_os = "linux") {
            return Err("workstation upgrade finalization is only supported on Linux".to_string());
        }
        let root = workstation_root()?;
        let _lock = WorkstationLock::acquire(&root)?;
        finalize_accepted_upgrade_for_root(&root)
    })();
    match result {
        Ok(report) if json => println!(
            "{}",
            serde_json::to_string_pretty(&report)
                .unwrap_or_else(|_| r#"{"success":false,"error":"serialization failed"}"#.into())
        ),
        Ok(report) => println!(
            "Workstation upgrade {} is finalized; rollback generation is now eligible for reviewed GC.",
            report
                .get("transactionId")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
        ),
        Err(error) => fail(&error, json),
    }
}

fn finalize_accepted_upgrade_for_root(root: &Path) -> Result<Value, String> {
    use crate::runtime_adoption::UpgradeTransactionState;

    let transaction_dir = root.join(".agent-browser/runtime-adoption/transactions");
    let Some((path, mut transaction)) = latest_upgrade_transaction_entry(&transaction_dir)? else {
        return Err("workstation_upgrade_finalize_requires_a_transaction".to_string());
    };
    if transaction.state == UpgradeTransactionState::OldGenerationRetirable {
        return Ok(serde_json::json!({
            "schemaVersion": "agent-browser.workstation-upgrade-finalize.v1",
            "success": true,
            "transactionId": transaction.transaction_id,
            "state": transaction.state,
            "changed": false,
        }));
    }
    if transaction.state != UpgradeTransactionState::Accepted {
        return Err(format!(
            "workstation_upgrade_finalize_requires_accepted_transaction:{}",
            serde_json::to_value(transaction.state)
                .ok()
                .and_then(|value| value.as_str().map(str::to_string))
                .unwrap_or_else(|| "unknown".to_string())
        ));
    }
    let status = workstation_upgrade_status_for_root(root)?;
    persist_upgrade_transition(
        &path,
        &mut transaction,
        UpgradeTransactionState::OldGenerationRetirable,
        "old_generation_retirable_after_review",
    )?;
    Ok(serde_json::json!({
        "schemaVersion": "agent-browser.workstation-upgrade-finalize.v1",
        "success": true,
        "transactionId": transaction.transaction_id,
        "state": transaction.state,
        "changed": true,
        "readinessObservation": status,
        "advisory": true,
    }))
}

pub(crate) fn workstation_upgrade_status_json() -> Result<Value, String> {
    let root = workstation_root()?;
    workstation_upgrade_status_for_root(&root)
}

fn workstation_upgrade_status_for_root(root: &Path) -> Result<Value, String> {
    let paths = install_paths(root);
    let transaction_dir = root.join(".agent-browser/runtime-adoption/transactions");
    let latest = latest_upgrade_transaction(&transaction_dir)?;
    let selected_generation = selected_generation_id(&paths);
    let dashboard_ingress_path = env::var_os("AGENT_BROWSER_DASHBOARD_INGRESS_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".agent-browser/dashboard-ingress.json"));
    let dashboard_ingress =
        crate::dashboard_ingress::dashboard_ingress_status_for_path(&dashboard_ingress_path);
    let state_schema_compatibility = workstation_state_schema_compatibility(root);
    let readiness = workstation_upgrade_readiness(
        &paths,
        selected_generation.as_deref(),
        latest.as_ref(),
        &dashboard_ingress,
    );
    let summary = latest.as_ref().map(|transaction| {
        let progress = upgrade_transaction_progress(transaction, time::OffsetDateTime::now_utc());
        serde_json::json!({
            "transactionId": transaction.transaction_id,
            "state": transaction.state,
            "revision": transaction.revision,
            "phaseStartedAt": progress["phaseStartedAt"],
            "phaseElapsedMs": progress["phaseElapsedMs"],
            "lastProgressAt": progress["lastProgressAt"],
            "deadlineAt": progress["deadlineAt"],
            "deadlineScope": "runtime_host_convergence",
            "progressObservedAt": progress["observedAt"],
            "oldGenerationId": transaction.old_generation_id,
            "candidateGenerationId": transaction.candidate_generation_id,
            "runtimeMigrations": transaction.runtime_migrations.iter().map(|migration| serde_json::json!({
                "logicalBrowserId": migration.logical_browser_id,
                "classification": migration.classification,
                "disposition": migration.disposition,
                "receipted": migration.adoption_receipt_id.is_some(),
                "reasonCodes": migration.reason_codes,
            })).collect::<Vec<_>>(),
            "dashboardValidationSummary": transaction.dashboard_validation_summary,
            "presentationValidationSummary": transaction.presentation_validation_summary,
            "mcpClientRetirement": transaction.successor_fields.get("mcpClientRetirement"),
            "mcpClientPopulation": transaction.successor_fields.get(mcp_clients::POPULATION_FIELD),
            "mcpClientRecovery": transaction.successor_fields.get(mcp_clients::RECOVERY_FIELD),
            "terminalResult": transaction.terminal_result,
            "stopReason": transaction.stop_reason,
            "serviceStateMigration": transaction.service_state_migration,
            "classification": install_transaction_classification(transaction),
            "safeActions": install_transaction_safe_actions(transaction),
        })
    });
    Ok(serde_json::json!({
        "schemaVersion": "agent-browser.workstation-upgrade-status.v1",
        "success": true,
        "ready": readiness.get("ready").cloned().unwrap_or(Value::Bool(false)),
        "selectedGenerationId": selected_generation,
        "readiness": readiness,
        "dashboardIngress": dashboard_ingress,
        "stateSchemaCompatibility": state_schema_compatibility,
        "latestTransaction": summary,
    }))
}

/// Projects recorded progress without treating a status read as a heartbeat.
/// Older transactions expose an unknown phase start unless a named checkpoint
/// proves it. The deadline governs runtime-host convergence, not the build.
fn upgrade_transaction_progress(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
    now: time::OffsetDateTime,
) -> Value {
    let phase = serde_json::to_value(transaction.state).unwrap_or(Value::Null);
    let recorded = transaction
        .successor_fields
        .get("installProgress")
        .filter(|value| value["phase"] == phase);
    let phase_start = recorded
        .and_then(|value| value["phaseStartedAt"].as_str())
        .or_else(|| {
            transaction
                .checkpoints
                .iter()
                .rev()
                .find(|checkpoint| Some(checkpoint.name.as_str()) == phase.as_str())
                .map(|checkpoint| checkpoint.recorded_at.as_str())
        });
    let elapsed = phase_start
        .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .and_then(|start| {
            u64::try_from(
                (now.unix_timestamp_nanos() / 1_000_000 - i128::from(start.timestamp_millis()))
                    .max(0),
            )
            .ok()
        });
    serde_json::json!({
        "phaseStartedAt": phase_start,
        "phaseElapsedMs": elapsed,
        "lastProgressAt": transaction.checkpoints.last().map(|checkpoint| &checkpoint.recorded_at),
        "deadlineAt": transaction.runtime_host_convergence.as_ref().map(|record| &record.deadline_at),
        "observedAt": now.format(&time::format_description::well_known::Rfc3339).ok(),
    })
}

fn install_transaction_classification(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> &'static str {
    use crate::runtime_adoption::UpgradeTransactionState::*;
    if transaction.terminal_result.as_deref() == Some("closed_zero_effect")
        || transaction.checkpoints.iter().any(|checkpoint| {
            checkpoint.name == "closed_zero_effect"
                || checkpoint.name == "closed_zero_effect_old_reader_compatible"
        })
    {
        return "terminal_zero_effect_history";
    }
    match transaction.state {
        Accepted => "accepted",
        OldGenerationRetirable => "rollback_window_reviewed",
        ClosedZeroEffect | RolledBackBeforeCommit => "terminal_zero_effect_history",
        RolledBackAfterCommit | FailedPreservedOldGeneration => "terminal_rolled_back_history",
        OperatorRecoveryRequired | FailedEffectUncertain => "failed_operator_required",
        BlockedAmbiguousRuntime
        | BlockedInflightEffect
        | BlockedCandidateIncompatible
        | BlockedMigration => "terminal_blocked_open",
        _ => "active_convergence",
    }
}

fn workstation_state_schema_compatibility(root: &Path) -> Value {
    let path = root.join(".agent-browser/service/state.json");
    let raw = match crate::native::service_state_source::read_document(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == io::ErrorKind::NotFound => "{}\n".to_string(),
        Err(error) => {
            return serde_json::json!({
                "compatible": false,
                "status": "unreadable",
                "error": error.to_string(),
            })
        }
    };
    match crate::native::service_state_migration::plan_service_state_migration(&raw) {
        Ok(plan) => serde_json::json!({
            "compatible": plan.forward_reader_available,
            "status": plan.status,
            "sourceStateSchema": plan.source_state_schema,
            "targetStateSchema": plan.target_state_schema,
            "sourceProfileLeaseSchema": plan.source_profile_lease_schema,
            "targetProfileLeaseSchema": plan.target_profile_lease_schema,
            "oldReaderCompatible": plan.old_reader_compatible,
            "principalAuthorityPolicy": plan.principal_authority_policy,
            "stableIdentityPolicy": plan.stable_identity_policy,
        }),
        Err(error) => serde_json::json!({
            "compatible": false,
            "status": "blocked",
            "error": error,
        }),
    }
}

fn workstation_upgrade_readiness(
    paths: &InstallPaths,
    selected_generation_id: Option<&str>,
    transaction: Option<&crate::runtime_adoption::UpgradeTransaction>,
    dashboard_ingress: &Value,
) -> Value {
    use crate::runtime_adoption::UpgradeTransactionState;

    let generation_ready = |generation_id: &str| {
        validate_sealed_generation_tree(&paths.generations_dir.join(generation_id)).is_ok()
    };
    let payload_ready = selected_generation_id.is_some_and(generation_ready);
    let dashboard_ingress_ready = dashboard_ingress
        .get("dashboardIngressReady")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let operator_journey_ready = dashboard_ingress
        .get("operatorJourneyReady")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut current_selection_evidence = Value::Null;
    let (upgrade_state, selected_generation_ready, runtime_convergence_ready, rollback_ready) =
        if let Some(transaction) = transaction {
            let candidate_selected =
                selected_generation_id == Some(transaction.candidate_generation_id.as_str());
            let old_selected = selected_generation_id == transaction.old_generation_id.as_deref();
            let zero_effect_terminal = matches!(
                transaction.state,
                UpgradeTransactionState::ClosedZeroEffect
                    | UpgradeTransactionState::RolledBackBeforeCommit
                    | UpgradeTransactionState::FailedPreservedOldGeneration
            );
            let expects_candidate = matches!(
                transaction.state,
                UpgradeTransactionState::GenerationCommitted
                    | UpgradeTransactionState::PostCommitValidating
                    | UpgradeTransactionState::Accepted
                    | UpgradeTransactionState::OldGenerationRetirable
            );
            let expects_old = matches!(
                transaction.state,
                UpgradeTransactionState::Planned
                    | UpgradeTransactionState::CandidateStaged
                    | UpgradeTransactionState::CandidatePreflightReady
                    | UpgradeTransactionState::CensusStable
                    | UpgradeTransactionState::StateSnapshotCreated
                    | UpgradeTransactionState::StateMigrationStaged
                    | UpgradeTransactionState::StateMigrationValidated
                    | UpgradeTransactionState::AdmissionDraining
                    | UpgradeTransactionState::RuntimesTransferring
                    | UpgradeTransactionState::PresentationsRebinding
                    | UpgradeTransactionState::CandidateReady
                    | UpgradeTransactionState::BlockedAmbiguousRuntime
                    | UpgradeTransactionState::BlockedInflightEffect
                    | UpgradeTransactionState::BlockedCandidateIncompatible
                    | UpgradeTransactionState::BlockedMigration
                    | UpgradeTransactionState::RollbackBeforeCommit
                    | UpgradeTransactionState::RolledBackBeforeCommit
                    | UpgradeTransactionState::ClosedZeroEffect
                    | UpgradeTransactionState::FailedPreservedOldGeneration
            );
            let current_selected = if zero_effect_terminal && !old_selected && !candidate_selected {
                let proof = selected_generation_id
                    .ok_or_else(|| "current_selection_missing".to_string())
                    .and_then(|id| current_selection::validate(paths, id, dashboard_ingress));
                current_selection_evidence = serde_json::json!({
                    "ready": proof.is_ok(),
                    "error": proof.as_ref().err(),
                });
                proof.is_ok()
            } else {
                false
            };
            let selected_ready = current_selected
                || (expects_candidate && candidate_selected && payload_ready)
                || (expects_old
                    && old_selected
                    && transaction
                        .old_generation_id
                        .as_deref()
                        .is_none_or(generation_ready));
            let runtime_ready = (zero_effect_terminal
                || crate::runtime_adoption::upgrade_runtime_preservation_proven(transaction))
                && !matches!(
                    transaction.state,
                    UpgradeTransactionState::BlockedAmbiguousRuntime
                        | UpgradeTransactionState::BlockedInflightEffect
                        | UpgradeTransactionState::BlockedCandidateIncompatible
                        | UpgradeTransactionState::OperatorRecoveryRequired
                        | UpgradeTransactionState::FailedEffectUncertain
                );
            // Finalization explicitly relinquishes rollback authority, so
            // reviewed GC may remove the old payload without degrading the
            // selected runtime's readiness.
            let rollback_ready =
                rollback_readiness_generation(transaction).is_none_or(generation_ready);
            (
                serde_json::to_value(transaction.state)
                    .unwrap_or_else(|_| Value::String("unknown".to_string())),
                selected_ready,
                runtime_ready,
                rollback_ready,
            )
        } else {
            (
                Value::String("none".to_string()),
                payload_ready,
                payload_ready,
                true,
            )
        };
    let transaction_terminal = transaction.is_none_or(|transaction| {
        matches!(
            transaction.state,
            UpgradeTransactionState::Accepted
                | UpgradeTransactionState::OldGenerationRetirable
                | UpgradeTransactionState::ClosedZeroEffect
                | UpgradeTransactionState::RolledBackBeforeCommit
                | UpgradeTransactionState::RolledBackAfterCommit
                | UpgradeTransactionState::FailedPreservedOldGeneration
        )
    });
    let ready = payload_ready
        && selected_generation_ready
        && runtime_convergence_ready
        && dashboard_ingress_ready
        && rollback_ready
        && transaction_terminal;

    serde_json::json!({
        "payloadReady": payload_ready,
        "selectedGenerationReady": selected_generation_ready,
        "currentSelectionEvidence": current_selection_evidence,
        "runtimeConvergenceReady": runtime_convergence_ready,
        "upgradeTransactionState": upgrade_state,
        "dashboardIngressReady": dashboard_ingress_ready,
        "operatorJourneyReady": operator_journey_ready,
        "rollbackReady": rollback_ready,
        "ready": ready,
    })
}

/// The latest transaction remains a readiness dependency until finalization
/// relinquishes rollback. GC and doctor must use the same dependency.
fn rollback_readiness_generation(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Option<&str> {
    (transaction.state != crate::runtime_adoption::UpgradeTransactionState::OldGenerationRetirable)
        .then_some(transaction.old_generation_id.as_deref())
        .flatten()
}

#[cfg(all(test, unix))]
#[path = "workstation_install/retention_readiness_tests.rs"]
mod retention_readiness_tests;

fn latest_upgrade_transaction(
    transaction_dir: &Path,
) -> Result<Option<crate::runtime_adoption::UpgradeTransaction>, String> {
    latest_upgrade_transaction_entry(transaction_dir)
        .map(|entry| entry.map(|(_, transaction)| transaction))
}

fn latest_upgrade_transaction_entry(
    transaction_dir: &Path,
) -> Result<Option<(PathBuf, crate::runtime_adoption::UpgradeTransaction)>, String> {
    latest_matching_upgrade_transaction_entry(transaction_dir, |_| true)
}

fn latest_matching_upgrade_transaction_entry(
    transaction_dir: &Path,
    matches: impl Fn(&crate::runtime_adoption::UpgradeTransaction) -> bool,
) -> Result<Option<(PathBuf, crate::runtime_adoption::UpgradeTransaction)>, String> {
    let entries = match fs::read_dir(transaction_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "Unable to read runtime transaction directory {}: {error}",
                transaction_dir.display()
            ));
        }
    };
    let mut candidates = Vec::new();
    for entry in entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().and_then(|value| value.to_str()) == Some("json"))
    {
        let path = entry.path();
        let modified = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .map_err(display_io("inspect runtime transaction", &path))?;
        let body = fs::read(&path).map_err(display_io("read runtime transaction", &path))?;
        let transaction: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&body).map_err(|error| {
                format!("Runtime transaction {} is invalid: {error}", path.display())
            })?;
        if !matches(&transaction) {
            continue;
        }
        let planned_at = transaction
            .checkpoints
            .iter()
            .find(|checkpoint| checkpoint.name == "transaction_planned")
            .or_else(|| transaction.checkpoints.first())
            .and_then(|checkpoint| {
                chrono::DateTime::parse_from_rfc3339(&checkpoint.recorded_at).ok()
            })
            .map(|timestamp| timestamp.timestamp_millis() as i128 * 1_000_000)
            .unwrap_or_else(|| {
                modified
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_nanos() as i128)
                    .unwrap_or(i128::MIN)
            });
        candidates.push((planned_at, modified, path, transaction));
    }
    candidates.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| right.1.cmp(&left.1))
            .then_with(|| right.2.cmp(&left.2))
    });
    let Some((_, _, path, transaction)) = candidates.into_iter().next() else {
        return Ok(None);
    };
    Ok(Some((path, transaction)))
}

fn run_workstation_generation_gc(args: &[String], json: bool) {
    let result = (|| {
        let mode = if args.iter().any(|arg| arg == "--apply") {
            if args.iter().any(|arg| arg == "--dry-run") {
                return Err("workstation gc modes are mutually exclusive".to_string());
            }
            InstallMode::Apply
        } else if args.iter().any(|arg| arg == "--dry-run") {
            InstallMode::DryRun
        } else {
            return Err(
                "Choose exactly one of --dry-run or --apply for workstation gc".to_string(),
            );
        };
        let root = workstation_root()?;
        let paths = install_paths(&root);
        let _lock = if mode == InstallMode::Apply {
            Some(WorkstationLock::acquire(&root)?)
        } else {
            None
        };
        workstation_generation_gc_locked(&root, &paths, mode)
    })();
    match result {
        Ok(report) if json => println!(
            "{}",
            serde_json::to_string_pretty(&report)
                .unwrap_or_else(|_| r#"{"success":false,"error":"serialization failed"}"#.into())
        ),
        Ok(report) => println!(
            "Generation GC {}: {} candidate(s), {} removed.",
            report
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("unknown"),
            report
                .get("candidates")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0),
            report
                .get("removed")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0)
        ),
        Err(error) => fail(&error, json),
    }
}

fn workstation_generation_gc_locked(
    root: &Path,
    paths: &InstallPaths,
    mode: InstallMode,
) -> Result<Value, String> {
    let retention = generation_retention_plan(root, paths, mode == InstallMode::Apply)?;
    let finalizable_transaction_ids = retention.finalizable_transaction_ids.clone();
    let references = retention.references;
    let mut retained = Vec::new();
    let mut candidates = Vec::new();
    let entries = match fs::read_dir(&paths.generations_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(serde_json::json!({
                "schemaVersion": "agent-browser.workstation-generation-gc.v1",
                "success": true,
                "mode": if mode == InstallMode::Apply { "apply" } else { "dry-run" },
                "selectedGenerationId": selected_generation_id(paths),
                "previousHealthyGenerationId": retention.previous_healthy_generation_id,
                "finalizableTransactionIds": finalizable_transaction_ids.clone(),
                "finalizedTransactionIds": if mode == InstallMode::Apply {
                    finalizable_transaction_ids.clone()
                } else {
                    Vec::<String>::new()
                },
                "candidates": [],
                "retained": [],
                "removed": [],
            }));
        }
        Err(error) => {
            return Err(format!(
                "Unable to read runtime generations {}: {error}",
                paths.generations_dir.display()
            ));
        }
    };
    for entry in entries.filter_map(Result::ok) {
        if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
            continue;
        }
        let generation_id = entry.file_name().to_string_lossy().to_string();
        if let Some(reasons) = references.get(&generation_id) {
            retained.push(serde_json::json!({
                "generationId": generation_id,
                "reasonCodes": reasons,
            }));
        } else {
            validate_sealed_generation_tree(&entry.path())?;
            candidates.push(generation_id);
        }
    }
    candidates.sort();
    retained.sort_by(|left, right| {
        left.get("generationId")
            .and_then(Value::as_str)
            .cmp(&right.get("generationId").and_then(Value::as_str))
    });
    let mut removed = Vec::new();
    if mode == InstallMode::Apply {
        for generation_id in &candidates {
            let generation_path = paths.generations_dir.join(generation_id);
            remove_generation_tree(&generation_path)?;
            removed.push(generation_id.clone());
        }
    }
    Ok(serde_json::json!({
        "schemaVersion": "agent-browser.workstation-generation-gc.v1",
        "success": true,
        "mode": if mode == InstallMode::Apply { "apply" } else { "dry-run" },
        "selectedGenerationId": selected_generation_id(paths),
        "previousHealthyGenerationId": retention.previous_healthy_generation_id,
        "finalizableTransactionIds": finalizable_transaction_ids.clone(),
        "finalizedTransactionIds": if mode == InstallMode::Apply {
            finalizable_transaction_ids.clone()
        } else {
            Vec::<String>::new()
        },
        "candidates": candidates,
        "retained": retained,
        "removed": removed,
    }))
}

#[cfg(test)]
fn generation_references(
    root: &Path,
    paths: &InstallPaths,
) -> Result<std::collections::BTreeMap<String, Vec<String>>, String> {
    Ok(generation_retention_plan(root, paths, false)?.references)
}

fn generation_retention_plan(
    root: &Path,
    paths: &InstallPaths,
    finalize_eligible: bool,
) -> Result<crate::runtime_retention::GenerationRetentionPlan, String> {
    let holds = retention_hold::references(root, paths)?;
    let selected = selected_generation_id(paths);
    let transaction_dir = root.join(".agent-browser/runtime-adoption/transactions");
    let mut transactions = Vec::new();
    let mut transaction_paths = std::collections::BTreeMap::new();
    if let Ok(entries) = fs::read_dir(&transaction_dir) {
        for entry in entries.filter_map(Result::ok).filter(|entry| {
            entry.path().extension().and_then(|value| value.to_str()) == Some("json")
        }) {
            let path = entry.path();
            let transaction: crate::runtime_adoption::UpgradeTransaction =
                serde_json::from_slice(&fs::read(&path).map_err(display_io(
                    "read runtime transaction for generation gc",
                    &path,
                ))?)
                .map_err(|error| format!("Runtime transaction blocks generation gc: {error}"))?;
            transaction_paths.insert(transaction.transaction_id.clone(), path);
            transactions.push(transaction);
        }
    }
    let plan = crate::runtime_retention::plan_generation_retention(
        selected.as_deref(),
        &transactions,
        chrono::Utc::now(),
    );
    // Read before any finalization effects. Older terminal history is not a
    // dependency, but doctor still checks the latest transaction's old payload.
    let latest = latest_upgrade_transaction(&transaction_dir)?;
    if finalize_eligible {
        for transaction_id in &plan.finalizable_transaction_ids {
            let transaction = transactions
                .iter_mut()
                .find(|transaction| &transaction.transaction_id == transaction_id)
                .ok_or_else(|| "retention_transaction_disappeared".to_string())?;
            let expected_revision = transaction.revision;
            crate::runtime_adoption::transition_upgrade_transaction(
                transaction,
                expected_revision,
                crate::runtime_adoption::UpgradeTransactionState::OldGenerationRetirable,
                "retention_window_elapsed",
                &runtime_adoption_timestamp(),
            )?;
            let path = transaction_paths
                .get(transaction_id)
                .ok_or_else(|| "retention_transaction_path_missing".to_string())?;
            write_private_json_atomic(path, transaction)?;
        }
    }
    let mut references = plan.references.clone();
    if let Some(transaction) = latest.as_ref().filter(|transaction| {
        !plan
            .finalizable_transaction_ids
            .contains(&transaction.transaction_id)
    }) {
        if let Some(generation) = rollback_readiness_generation(transaction) {
            references
                .entry(generation.to_string())
                .or_insert_with(|| vec!["latest_transaction_rollback_readiness".to_string()]);
        }
    }
    for (generation, reasons) in holds {
        references.entry(generation).or_default().extend(reasons);
    }
    collect_process_generation_references(paths, &mut references);
    collect_supervisor_generation_references(root, paths, &mut references)?;
    for reasons in references.values_mut() {
        reasons.sort();
        reasons.dedup();
    }
    Ok(crate::runtime_retention::GenerationRetentionPlan { references, ..plan })
}

fn collect_process_generation_references(
    paths: &InstallPaths,
    references: &mut std::collections::BTreeMap<String, Vec<String>>,
) {
    collect_process_generation_references_from(Path::new("/proc"), paths, references);
}

fn collect_process_generation_references_excluding_pid(
    paths: &InstallPaths,
    references: &mut std::collections::BTreeMap<String, Vec<String>>,
    excluded_pid: u32,
) {
    collect_process_generation_references_from_impl(
        Path::new("/proc"),
        paths,
        references,
        Some(excluded_pid),
    );
}

/// Adds references for exact process executables rooted in an immutable
/// generation. The proc root is injectable so the cleanup safety boundary is
/// deterministic without starting or signaling a process in tests.
fn collect_process_generation_references_from(
    proc_root: &Path,
    paths: &InstallPaths,
    references: &mut std::collections::BTreeMap<String, Vec<String>>,
) {
    collect_process_generation_references_from_impl(proc_root, paths, references, None);
}

fn collect_process_generation_references_from_impl(
    proc_root: &Path,
    paths: &InstallPaths,
    references: &mut std::collections::BTreeMap<String, Vec<String>>,
    excluded_pid: Option<u32>,
) {
    let Ok(entries) = fs::read_dir(proc_root) else {
        return;
    };
    for entry in entries.filter_map(Result::ok).filter(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        name.bytes().all(|byte| byte.is_ascii_digit()) && name.parse::<u32>().ok() != excluded_pid
    }) {
        let Ok(executable) = fs::read_link(entry.path().join("exe")) else {
            continue;
        };
        if let Some(generation) = generation_id_from_path(&executable, &paths.generations_dir) {
            references
                .entry(generation)
                .or_default()
                .push("live_process".to_string());
        }
    }
}

fn collect_supervisor_generation_references(
    root: &Path,
    paths: &InstallPaths,
    references: &mut std::collections::BTreeMap<String, Vec<String>>,
) -> Result<(), String> {
    let manifests = root.join(".config/agent-browser/session-supervisors");
    let entries = match fs::read_dir(&manifests) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "Unable to read session supervisor manifests {}: {error}",
                manifests.display()
            ));
        }
    };
    for entry in entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().and_then(|value| value.to_str()) == Some("json"))
    {
        let path = entry.path();
        let manifest: Value = serde_json::from_slice(
            &fs::read(&path).map_err(display_io("read session supervisor manifest", &path))?,
        )
        .map_err(|error| format!("Session supervisor manifest blocks generation gc: {error}"))?;
        if let Some(executable) = manifest.get("executablePath").and_then(Value::as_str) {
            if let Some(generation) =
                generation_id_from_path(Path::new(executable), &paths.generations_dir)
            {
                references
                    .entry(generation)
                    .or_default()
                    .push("session_supervisor".to_string());
            }
        }
    }
    Ok(())
}

fn generation_id_from_path(path: &Path, generations_dir: &Path) -> Option<String> {
    path.strip_prefix(generations_dir)
        .ok()
        .and_then(|relative| relative.components().next())
        .map(|component| component.as_os_str().to_string_lossy().to_string())
}

fn workstation_candidate_presentation_prerequisite(
    root: &Path,
    paths: &InstallPaths,
    isolated_root: bool,
) -> Value {
    let installed_entrypoint_exists = fs::symlink_metadata(&paths.binary).is_ok();
    let existing_install = selected_generation_id(paths).is_some() || installed_entrypoint_exists;
    if isolated_root || !existing_install {
        return serde_json::json!({
            "schemaVersion": "agent-browser.candidate-presentation-prerequisite.v1",
            "proofPhase": "bootstrap",
            "required": false,
            "ready": true,
            "eligibleHandoffCount": 0,
            "eligibleHandoffIds": [],
            "candidateProofRequiredAfterStaging": true,
            "blockerCounts": {},
            "nextAction": "not_required_for_fresh_or_isolated_install",
        });
    }
    let state_path = root.join(".agent-browser/service/state.json");
    match crate::native::service_state_source::load_existing(&state_path) {
        Ok(state) => {
            let mut prerequisite =
                crate::dashboard_ingress::candidate_presentation_bootstrap_prerequisite(&state);
            prerequisite["required"] = Value::Bool(false);
            prerequisite["installationBlocking"] = Value::Bool(false);
            prerequisite
        }
        Err(error) => serde_json::json!({
            "schemaVersion": "agent-browser.candidate-presentation-prerequisite.v1",
            "proofPhase": "bootstrap",
            "required": false,
            "installationBlocking": false,
            "ready": false,
            "eligibleHandoffCount": 0,
            "eligibleHandoffIds": [],
            "candidateProofRequiredAfterStaging": true,
            "blockerCounts": {"service_state_unreadable": 1},
            "nextAction": "repair_service_state_before_candidate_staging",
            "error": error,
        }),
    }
}

/// Retain the legacy operator-choice flag without a browserless admission gate.
/// Live-work observations are advisory; unproved targets remain preserved.
fn authorize_browserless_upgrade_override(prerequisite: &mut Value) -> Result<(), String> {
    let census = observe_host_runtime_census();
    prerequisite["ready"] = Value::Bool(true);
    prerequisite["overrideRequested"] = Value::Bool(true);
    prerequisite["overrideApplied"] = Value::Bool(true);
    prerequisite["overrideReason"] = Value::String("operator_requested_upgrade".into());
    prerequisite["overrideRuntimeCensusDigest"] = Value::String(census.digest.clone());
    prerequisite["runtimeObservation"] = live_work_observation(Ok(census));
    prerequisite["nextAction"] = Value::String("proceed_with_requested_upgrade".into());
    Ok(())
}

enum SelectedPreservingReapply {
    AlreadyAccepted(PathBuf),
    ConfigurationPlan,
}

fn selected_preserving_reapply(
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    reviewed_candidate: Option<&ReviewedCandidatePayload>,
) -> Result<Option<SelectedPreservingReapply>, String> {
    use crate::runtime_adoption::UpgradeTransactionState::{Accepted, OldGenerationRetirable};

    let Some(selected) = selected_generation_id(paths) else {
        return Ok(None);
    };
    let (requested, binary_sha256, support_sha256) = match reviewed_candidate {
        Some(candidate) => {
            candidate_generation_identity_from_source(paths, args, &candidate.source)
        }
        None => candidate_generation_identity(paths, args),
    }?;
    let generation = paths.generations_dir.join(&selected);
    let manifest_path = generation.join("generation.json");
    let manifest: Value = serde_json::from_slice(
        &fs::read(&manifest_path)
            .map_err(display_io("read selected generation", &manifest_path))?,
    )
    .map_err(|error| format!("selected_generation_manifest_invalid:{error}"))?;
    let selected_binary = manifest.get("binarySha256").and_then(Value::as_str);
    if requested != selected && selected_binary != Some(binary_sha256.as_str()) {
        return Ok(None);
    }
    validate_generation_install_preconditions(paths)?;
    if manifest["schemaVersion"] != "agent-browser.runtime-generation.v1"
        || manifest["generationId"].as_str() != Some(selected.as_str())
        || selected_binary != Some(binary_sha256.as_str())
    {
        return Err("selected_generation_identity_changed; run install doctor".to_string());
    }
    let selected_support = manifest
        .get("supportManifestSha256")
        .and_then(Value::as_str)
        .ok_or("selected_generation_support_identity_missing; run install doctor")?;
    let transaction_dir = paths
        .root
        .join(".agent-browser/runtime-adoption/transactions");
    let (receipt, transaction) =
        latest_matching_upgrade_transaction_entry(&transaction_dir, |transaction| {
            matches!(transaction.state, Accepted | OldGenerationRetirable)
                && transaction.candidate_generation_id == selected
                && transaction.candidate_binary_sha256 == binary_sha256
                && transaction.candidate_support_manifest_sha256 == selected_support
        })?
        .ok_or("selected_generation_acceptance_unproven; inspect install transactions")?;
    if receipt != transaction_path(&paths.root, &transaction.transaction_id) {
        return Err("selected_generation_transaction_identity_changed".to_string());
    }
    validate_install_transaction_candidate(&paths.root, &transaction)?;
    let selected_binary_path = generation.join("bin/agent-browser");
    let entrypoint = fs::canonicalize(&paths.binary)
        .map_err(display_io("resolve installed executable", &paths.binary))?;
    if entrypoint
        != fs::canonicalize(&selected_binary_path).map_err(display_io(
            "resolve selected executable",
            &selected_binary_path,
        ))?
    {
        return Err("selected_generation_entrypoint_changed; run install doctor".to_string());
    }
    if requested != selected || support_sha256 != selected_support {
        return Ok(Some(SelectedPreservingReapply::ConfigurationPlan));
    }
    if let Some(candidate) = reviewed_candidate {
        let installed = transaction.successor_fields.get("candidateArtifact");
        if installed.is_none_or(|binding| {
            binding["candidateId"].as_str() != Some(candidate.binding.candidate_id.as_str())
                || binding["artifactSealSha256"].as_str()
                    != Some(candidate.binding.artifact_seal_sha256.as_str())
        }) {
            return Err(
                "selected_generation_artifact_binding_changed; inspect install transactions"
                    .to_string(),
            );
        }
    }
    Ok(Some(SelectedPreservingReapply::AlreadyAccepted(receipt)))
}

fn run_workstation_install(args: &[String]) {
    run_workstation_install_with_candidate(args, None);
}

pub(crate) fn run_reviewed_candidate_install(
    binary_path: &Path,
    manifest_bytes: &[u8],
    closure_bytes: &[u8],
    sealed_artifact_bytes: &[u8],
    json: bool,
    progress_json: bool,
) -> ! {
    let observer = progress_json
        .then(|| progress::Observer::start().unwrap_or_else(|error| fail(&error, json)));
    progress::phase("reviewing_candidate");
    let candidate = ReviewedCandidatePayload::from_documents(
        binary_path.to_path_buf(),
        manifest_bytes,
        closure_bytes,
        sealed_artifact_bytes,
    )
    .unwrap_or_else(|error| fail(&error, json));
    candidate
        .source
        .verify()
        .unwrap_or_else(|error| fail(&error, json));
    let mut args = vec![
        "install".to_string(),
        "workstation".to_string(),
        "--apply".to_string(),
    ];
    if json {
        args.push("--json".to_string());
    }
    run_workstation_install_with_observer(&args, Some(candidate), observer);
    std::process::exit(0);
}

fn run_workstation_install_with_candidate(
    args: &[String],
    reviewed_candidate: Option<ReviewedCandidatePayload>,
) {
    run_workstation_install_with_observer(args, reviewed_candidate, None);
}

fn run_workstation_install_with_observer(
    args: &[String],
    reviewed_candidate: Option<ReviewedCandidatePayload>,
    progress_observer: Option<progress::Observer>,
) {
    let parsed = match parse_workstation_install_args(args) {
        Ok(parsed) => parsed,
        Err(error) => fail(&error, args.iter().any(|arg| arg == "--json")),
    };
    if !cfg!(target_os = "linux") {
        fail(
            "agent-browser install workstation is only supported on Linux",
            parsed.json,
        );
    }

    // Reviewed external payloads are checked through their sealed asset closure
    // and candidate backend. Ordinary installation uses this executable's assets
    // and must fail before creating any installation state or starting effects.
    if reviewed_candidate.is_none() {
        if let Err(error) = crate::dashboard_ingress::validate_dashboard_asset_manifest(
            &crate::native::stream::runtime_manifest_json(),
        ) {
            fail(&error, parsed.json);
        }
    }

    let root = match workstation_root() {
        Ok(root) => root,
        Err(error) => fail(&error, parsed.json),
    };
    let progress_observer = progress_observer.or_else(|| {
        args.iter()
            .any(|arg| arg == "--progress-json")
            .then(|| progress::Observer::start().unwrap_or_else(|error| fail(&error, parsed.json)))
    });
    let mut paths = install_paths(&root);
    let mut phases = vec!["plan-validated"];
    let isolated_root = env::var_os("AGENT_BROWSER_WORKSTATION_ROOT").is_some();
    let host_plan = build_host_plan(isolated_root, &root);
    let runtime_replacement_plan = if parsed.runtime_replacement_policy
        == RuntimeReplacementPolicy::FullShutdown
    {
        let plan =
            crate::runtime_replacement::plan_runtime_replacement(parsed.runtime_replacement_policy)
                .unwrap_or_else(|error| fail(&error, parsed.json));
        if parsed.mode == InstallMode::Apply {
            if let Some(expected) = parsed
                .expected_runtime_replacement_plan_digest
                .as_deref()
                .filter(|expected| plan.plan_digest != *expected)
            {
                fail(
                    &format!(
                        "runtime_replacement_plan_changed:expected={expected}:current={}",
                        plan.plan_digest
                    ),
                    parsed.json,
                );
            }
            if plan.disposition != RuntimeReplacementDisposition::ReadyForFullShutdown {
                fail(
                    &format!("runtime_replacement_blocked:{:?}", plan.blockers),
                    parsed.json,
                );
            }
        }
        Some(plan)
    } else {
        None
    };
    let _install_lock = if parsed.mode == InstallMode::Apply {
        match WorkstationLock::acquire(&root) {
            Ok(lock) => Some(lock),
            Err(error) => {
                let message = record_blocked_upgrade_transaction(
                    &root,
                    &paths,
                    &parsed,
                    crate::runtime_adoption::UpgradeTransactionState::BlockedInflightEffect,
                    "installer_lock_busy",
                )
                .map(|path| format!("{error}; transaction: {}", path.display()))
                .unwrap_or(error);
                fail(&message, parsed.json)
            }
        }
    } else {
        None
    };
    let reapply = if parsed.mode == InstallMode::Apply
        && parsed.runtime_replacement_policy == RuntimeReplacementPolicy::Preserve
    {
        match selected_preserving_reapply(&paths, &parsed, reviewed_candidate.as_ref()) {
            Ok(reapply) => reapply,
            Err(error) => {
                drop(_install_lock);
                fail(&error, parsed.json);
            }
        }
    } else {
        None
    };
    let should_apply = parsed.mode == InstallMode::Apply && reapply.is_none();
    let mut candidate_presentation_prerequisite = if reapply.is_some() {
        // Legacy Service State loads can replay a journal. A preserving reapply
        // must not open that path merely to populate bootstrap diagnostics.
        serde_json::json!({
            "schemaVersion": "agent-browser.candidate-presentation-prerequisite.v1",
            "proofPhase": "not_started",
            "required": false,
            "ready": false,
        })
    } else {
        workstation_candidate_presentation_prerequisite(&root, &paths, isolated_root)
    };
    let mut browserless_upgrade_override_applied = false;
    if parsed.runtime_replacement_policy == RuntimeReplacementPolicy::FullShutdown {
        candidate_presentation_prerequisite["ready"] = Value::Bool(true);
        candidate_presentation_prerequisite["overrideRequested"] = Value::Bool(true);
        candidate_presentation_prerequisite["overrideApplied"] = Value::Bool(true);
        candidate_presentation_prerequisite["overrideReason"] =
            Value::String("reviewed_full_shutdown_runtime_replacement".to_string());
        candidate_presentation_prerequisite["runtimeReplacementPlanDigest"] = Value::String(
            runtime_replacement_plan
                .as_ref()
                .map(|plan| plan.plan_digest.clone())
                .unwrap_or_default(),
        );
        candidate_presentation_prerequisite["nextAction"] =
            Value::String("proceed_with_reviewed_full_shutdown".to_string());
        browserless_upgrade_override_applied = true;
    }
    if reapply.is_none()
        && parsed.force_browserless_upgrade
        && !isolated_root
        && candidate_presentation_prerequisite
            .get("ready")
            .and_then(Value::as_bool)
            != Some(true)
    {
        if let Err(error) =
            authorize_browserless_upgrade_override(&mut candidate_presentation_prerequisite)
        {
            drop(_install_lock);
            fail(&error, parsed.json);
        }
        browserless_upgrade_override_applied = true;
    }
    let service_state_migration_preview = workstation_service_state_migration_preview(&root);
    if reapply.is_none() && !host_plan.disk_space_ready {
        let mut error = format!(
                "workstation installation requires at least {} bytes of free disk space; {} bytes are available",
                host_plan.minimum_disk_bytes,
                host_plan.available_disk_bytes.unwrap_or(0)
            );
        if parsed.mode == InstallMode::Apply {
            if let Ok(path) = record_blocked_upgrade_transaction(
                &root,
                &paths,
                &parsed,
                crate::runtime_adoption::UpgradeTransactionState::BlockedCandidateIncompatible,
                "host_disk_precondition_failed",
            ) {
                error.push_str(&format!("; transaction: {}", path.display()));
            }
        }
        drop(_install_lock);
        fail(&error, parsed.json);
    }
    if reapply.is_none() && !host_plan.supported {
        let mut error = if native_workstation() {
            "native workstation installation requires Ubuntu 24.04 x86_64 with bash and systemctl"
        } else {
            "workstation installation requires Ubuntu 24.04 x86_64 with apt-get, apt-cache, bash, sudo, and systemctl"
        }.to_string();
        if parsed.mode == InstallMode::Apply {
            if let Ok(path) = record_blocked_upgrade_transaction(
                &root,
                &paths,
                &parsed,
                crate::runtime_adoption::UpgradeTransactionState::BlockedCandidateIncompatible,
                "host_platform_precondition_failed",
            ) {
                error.push_str(&format!("; transaction: {}", path.display()));
            }
        }
        drop(_install_lock);
        fail(&error, parsed.json);
    }
    let mut apply_quiesced_user_units = None;
    let mut runtime_census_transaction = None;
    let mut host_prepared = false;
    let mut session_refresh_required = false;
    let mut reconcile_receipt = None;
    let mut workstation_ready = false;
    let mut next_action =
        "workstation substrate provisioning is required before service activation".to_string();
    let already_accepted = matches!(
        &reapply,
        Some(SelectedPreservingReapply::AlreadyAccepted(_))
    );
    match reapply {
        Some(SelectedPreservingReapply::AlreadyAccepted(path)) => {
            phases.push("accepted-generation-reused");
            runtime_census_transaction = Some(path.display().to_string());
            next_action =
                "run agent-browser install doctor --json for current workstation readiness"
                    .to_string();
        }
        Some(SelectedPreservingReapply::ConfigurationPlan) => {
            phases.push("same-binary-configuration-plan");
            next_action =
                "review the requested configuration and choose a supported preserving transition"
                    .to_string();
        }
        None => {}
    }
    let mut prepared_payload = if should_apply {
        progress::phase("preparing_payload");
        let preparation = match reviewed_candidate.as_ref() {
            Some(candidate) => prepare_coordinated_reviewed_candidate_payload_transaction(
                &root,
                &paths,
                &parsed,
                isolated_root,
                runtime_replacement_plan.as_ref(),
                candidate,
            ),
            None => prepare_payload_transaction_with_replacement(
                &root,
                &paths,
                &parsed,
                isolated_root,
                runtime_replacement_plan.as_ref(),
            ),
        };
        let prepared = match preparation {
            Ok(prepared) => prepared,
            Err(error) => fail(&error, parsed.json),
        };
        runtime_census_transaction = Some(prepared.transaction_path.display().to_string());
        phases.extend([
            "payload-staged",
            "units-staged",
            "candidate-preflight-ready",
            "runtime-census-stable",
        ]);
        if reviewed_candidate.is_some() {
            phases.push("sealed-candidate-bound");
        }
        Some(prepared)
    } else {
        None
    };

    if should_apply && !isolated_root {
        if let Err(error) = prepare_workstation_host(parsed.json) {
            if let Some(prepared) = prepared_payload.as_mut() {
                let _ = rollback_prepared_payload_transaction(
                    &paths,
                    prepared,
                    false,
                    "host_dependency_precondition_failed",
                );
            }
            fail_with_user_unit_restoration(
                &error,
                parsed.json,
                &paths,
                apply_quiesced_user_units.as_ref(),
            );
        }
        phases.push("host-dependencies-prepared");
        host_prepared = true;
        session_refresh_required = workstation_group_refresh_required();
        if session_refresh_required {
            if let Some(prepared) = prepared_payload.as_mut() {
                if let Err(error) = rollback_prepared_payload_transaction(
                    &paths,
                    prepared,
                    false,
                    "operator_login_refresh_required",
                ) {
                    fail(&error, parsed.json);
                }
            }
            next_action =
                "log out and back in or reboot, then rerun workstation installation".to_string();
        }
    }

    if should_apply && !session_refresh_required {
        let prepared = prepared_payload
            .as_mut()
            .expect("apply always prepares one payload transaction");
        if !isolated_root && !browserless_upgrade_override_applied {
            if let Err(error) =
                prepare_dashboard_candidate_for_transaction(&root, &parsed, prepared)
            {
                let rollback = rollback_prepared_payload_transaction(
                    &paths,
                    prepared,
                    false,
                    "candidate_dashboard_shadow_failed",
                );
                fail(
                    &rollback
                        .err()
                        .map_or(error.clone(), |rollback| format!("{error}; {rollback}")),
                    parsed.json,
                );
            }
            phases.push("candidate-dashboard-shadow-ready");
        }
        if let Err(error) = activate_prepared_payload_transaction(prepared, &paths, isolated_root) {
            if crate::runtime_replacement::requires_forward_recovery(&prepared.transaction)
                .unwrap_or(true)
            {
                prepared.transaction.stop_reason = Some(error.clone());
                prepared.transaction.terminal_result =
                    Some("forward_runtime_replacement_required".to_string());
                let transition = persist_upgrade_transition(
                    &prepared.transaction_path,
                    &mut prepared.transaction,
                    crate::runtime_adoption::UpgradeTransactionState::OperatorRecoveryRequired,
                    "runtime_replacement_forward_recovery_required",
                );
                let message = transition.err().map_or_else(
                    || {
                        let base = format!(
                            "{error}; forward recovery required; transaction: {}",
                            prepared.transaction_path.display()
                        );
                        base
                    },
                    |transition| format!("{error}; recovery receipt failed: {transition}"),
                );
                fail(&message, parsed.json);
            }
            let rollback_error = rollback_prepared_payload_transaction(
                &paths,
                prepared,
                false,
                "candidate_activation_failed",
            )
            .err();
            fail(
                &rollback_error.map_or(error.clone(), |rollback| format!("{error}; {rollback}")),
                parsed.json,
            );
        }
        phases.extend([
            "admission-draining",
            "runtimes-transferred",
            "presentations-rebound",
            "candidate-ready",
        ]);
        if !isolated_root {
            match quiesce_existing_user_units(&paths) {
                Ok(quiesced) => apply_quiesced_user_units = Some(quiesced),
                Err(error) => {
                    let _ = rollback_prepared_payload_transaction(
                        &paths,
                        prepared,
                        false,
                        "user_unit_quiesce_failed",
                    );
                    fail(&error, parsed.json);
                }
            }
        }
        if let Err(error) = commit_prepared_payload_transaction(&paths, &parsed, prepared) {
            let _ = rollback_prepared_payload_transaction(
                &paths,
                prepared,
                false,
                "generation_commit_failed",
            );
            fail_with_user_unit_restoration(
                &error,
                parsed.json,
                &paths,
                apply_quiesced_user_units.as_ref(),
            );
        }
        phases.push("payload-committed");
        paths = install_paths(&root);
        if let Err(error) = begin_post_commit_validation(&paths, prepared) {
            let rollback = rollback_prepared_payload_transaction(
                &paths,
                prepared,
                true,
                "post_commit_validation_transition_failed",
            );
            fail(
                &rollback
                    .err()
                    .map_or(error.clone(), |rollback| format!("{error}; {rollback}")),
                parsed.json,
            );
        }
        phases.push("post-commit-validating");

        let validation = if !isolated_root {
            let transitional_source_sessions = permitted_stale_source_sessions(
                &prepared.runtime_handoffs,
                &prepared.transaction.runtime_migrations,
            );
            let reconcile = match reconcile_workstation_locked_for_upgrade(
                &root,
                &paths,
                Some(&prepared.transaction),
                &transitional_source_sessions,
            ) {
                Ok(reconcile) => reconcile,
                Err(error) => {
                    let rollback = rollback_prepared_payload_transaction(
                        &paths,
                        prepared,
                        true,
                        "post_commit_reconciliation_failed",
                    );
                    let message = rollback
                        .err()
                        .map_or(error.clone(), |rollback| format!("{error}; {rollback}"));
                    fail_with_user_unit_restoration(
                        &message,
                        parsed.json,
                        &paths,
                        apply_quiesced_user_units.as_ref(),
                    );
                }
            };
            phases.push("workstation-reconciled");
            workstation_ready = true;
            reconcile_receipt = Some(reconcile.receipt_path);
            next_action =
                "run agent-browser install doctor --json and review the installed workstation state"
                    .to_string();
            if browserless_upgrade_override_applied {
                isolated_post_commit_validation(&paths, prepared)
                    .map(|_| PostCommitValidationReceipt {
                        dashboard_summary:
                            "browserless_override_reconciled_selected_generation_validated"
                                .to_string(),
                        presentation_summary:
                            "browserless_override_stable_census_proved_no_owned_live_browser"
                                .to_string(),
                    })
                    .unwrap_or_else(|error| {
                        let rollback = rollback_prepared_payload_transaction(
                            &paths,
                            prepared,
                            true,
                            "browserless_post_commit_readiness_unproven",
                        );
                        let message = rollback
                            .err()
                            .map_or(error.clone(), |rollback| format!("{error}; {rollback}"));
                        fail_with_user_unit_restoration(
                            &message,
                            parsed.json,
                            &paths,
                            apply_quiesced_user_units.as_ref(),
                        );
                    })
            } else {
                if let Err(error) =
                    promote_dashboard_candidate_to_managed_backend(&paths, &parsed, prepared)
                {
                    let rollback = rollback_prepared_payload_transaction(
                        &paths,
                        prepared,
                        true,
                        "managed_dashboard_promotion_failed",
                    );
                    let message = rollback
                        .err()
                        .map_or(error.clone(), |rollback| format!("{error}; {rollback}"));
                    fail_with_user_unit_restoration(
                        &message,
                        parsed.json,
                        &paths,
                        apply_quiesced_user_units.as_ref(),
                    );
                }
                phases.push("candidate-dashboard-managed");
                match validate_post_commit_transaction(&root, &paths, prepared) {
                    Ok(validation) => validation,
                    Err(error) => {
                        let rollback = rollback_prepared_payload_transaction(
                            &paths,
                            prepared,
                            true,
                            "post_commit_readiness_unproven",
                        );
                        let message = rollback
                            .err()
                            .map_or(error.clone(), |rollback| format!("{error}; {rollback}"));
                        fail_with_user_unit_restoration(
                            &message,
                            parsed.json,
                            &paths,
                            apply_quiesced_user_units.as_ref(),
                        );
                    }
                }
            }
        } else {
            isolated_post_commit_validation(&paths, prepared)
                .unwrap_or_else(|error| fail(&error, parsed.json))
        };
        if let Err(error) = accept_prepared_payload_transaction(
            &paths,
            prepared,
            validation,
            (!isolated_root).then_some(paths.binary.as_path()),
        ) {
            if matches!(
                prepared.transaction.state,
                crate::runtime_adoption::UpgradeTransactionState::Accepted
                    | crate::runtime_adoption::UpgradeTransactionState::OperatorRecoveryRequired
            ) {
                fail(&error, parsed.json);
            }
            let rollback = rollback_prepared_payload_transaction(
                &paths,
                prepared,
                true,
                "transaction_acceptance_failed",
            );
            fail(
                &rollback
                    .err()
                    .map_or(error.clone(), |rollback| format!("{error}; {rollback}")),
                parsed.json,
            );
        }
        if !isolated_root {
            phases.push("session-supervisors-transitioned");
        }
    }

    let report = WorkstationInstallReport {
        schema_version: INSTALL_SCHEMA_VERSION,
        success: !session_refresh_required,
        complete: workstation_ready || already_accepted,
        state: if already_accepted {
            "already_selected"
        } else if workstation_ready {
            "ready"
        } else if session_refresh_required {
            "relogin_required"
        } else if should_apply {
            "payload_installed"
        } else {
            "planned"
        },
        mode: match parsed.mode {
            InstallMode::DryRun => "dry-run",
            InstallMode::Apply => "apply",
        },
        mutated: should_apply,
        ready: workstation_ready,
        version: env!("CARGO_PKG_VERSION"),
        dashboard_port: parsed.dashboard_port,
        guacamole_port: parsed.guacamole_port,
        host_plan,
        candidate_presentation_prerequisite,
        service_state_migration_preview,
        runtime_replacement_plan,
        installed_mcp_clients: mcp_clients::inventory(&root)
            .and_then(|inventory| serde_json::to_value(inventory).map_err(|e| e.to_string()))
            .unwrap_or_else(|error| serde_json::json!({"state": "unavailable", "error": error})),
        paths: WorkstationPaths {
            root: root.display().to_string(),
            binary: paths.binary.display().to_string(),
            support_dir: paths.support_dir.display().to_string(),
            unit_dir: paths.unit_dir.display().to_string(),
            guacamole_state_dir: paths.guacamole_state_dir.display().to_string(),
            guacamole_secret_file: paths.guacamole_secret_file.display().to_string(),
        },
        phases,
        host_prepared,
        session_refresh_required,
        runtime_census_transaction,
        reconcile_receipt,
        next_action,
    };

    let progress_emission = progress_observer.map(progress::Observer::finish);
    if parsed.json {
        let output = if let Some(emission) = progress_emission {
            serde_json::to_value(&report).and_then(|mut output| {
                output["progressEmission"] = emission;
                serde_json::to_string_pretty(&output)
            })
        } else {
            serde_json::to_string_pretty(&report)
        };
        println!(
            "{}",
            output.unwrap_or_else(|_| r#"{"success":false,"error":"serialization failed"}"#.into())
        );
    } else {
        match (report.mode, report.state) {
            ("apply", "planned") => {
                println!(
                    "Workstation install configuration plan for agent-browser {}. No changes made.",
                    report.version
                );
                println!("  Proposed dashboard port: {}", report.dashboard_port);
                println!("  Proposed Guacamole port: {}", report.guacamole_port);
            }
            (_, "already_selected") => {
                println!(
                    "Agent Browser {} is already selected. No changes made.",
                    report.version
                );
                if let Some(path) = &report.runtime_census_transaction {
                    println!("  Accepted transaction: {path}");
                }
            }
            _ => println!(
                "Workstation install {} complete for agent-browser {}.",
                report.mode, report.version
            ),
        }
        println!("  Binary: {}", report.paths.binary);
        println!("  Support: {}", report.paths.support_dir);
        println!("  Units: {}", report.paths.unit_dir);
        println!("  Ready: {}", if report.ready { "yes" } else { "no" });
        println!(
            "  Migration: {}",
            report
                .service_state_migration_preview
                .pointer("/plan/status")
                .and_then(Value::as_str)
                .unwrap_or("blocked")
        );
        println!("  Next: {}", report.next_action);
    }
    if session_refresh_required {
        exit(75);
    }
}

fn complete_accepted_upgrade_supervisor_transition(
    executable: &Path,
    parent_admission_transaction_id: &str,
) -> Result<Value, String> {
    complete_accepted_upgrade_supervisor_transition_with(
        executable,
        crate::session_supervisor::rebind_supervisors_after_accepted_upgrade,
        || {
            crate::runtime_host_supervisor_takeover::ensure_selected_runtime_host_supervised_with_admission(
                Some(parent_admission_transaction_id),
            )
        },
    )
}

fn complete_accepted_upgrade_supervisor_transition_with<T: Serialize>(
    executable: &Path,
    rebind: impl FnOnce(&Path) -> Result<Value, String>,
    takeover: impl FnOnce() -> Result<T, String>,
) -> Result<Value, String> {
    let rebound = rebind(executable)?;
    if rebound.get("reboundCount").and_then(Value::as_u64) == Some(0) {
        return Ok(rebound);
    }
    let takeover = serde_json::to_value(takeover()?)
        .map_err(|error| format!("encode supervisor takeover outcome: {error}"))?;
    Ok(serde_json::json!({
        "rebind": rebound,
        "takeover": takeover,
    }))
}

/// Builds the source-free Service State migration preview without creating the
/// artifact directory, backup, receipt, or any other installed-runtime state.
fn workstation_service_state_migration_preview(root: &Path) -> Value {
    let state_path = root.join(".agent-browser/service/state.json");
    let artifact_directory = root.join(".agent-browser/runtime-adoption/transaction-artifacts");
    let raw = match crate::native::service_state_source::read_document(&state_path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == io::ErrorKind::NotFound => "{}\n".to_string(),
        Err(error) => {
            return serde_json::json!({
                "schemaVersion": "agent-browser.service-state-migration-preview.v1",
                "mutation": false,
                "status": "blocked_unreadable",
                "authoritativeStatePath": state_path.display().to_string(),
                "error": error.to_string(),
                "nextAction": "Repair Service State readability before any apply.",
            })
        }
    };
    match crate::native::service_state_migration::preview_service_state_migration(
        &raw,
        &state_path,
        &artifact_directory,
    ) {
        Ok(preview) => serde_json::to_value(preview).unwrap_or_else(|error| {
            serde_json::json!({
                "schemaVersion": "agent-browser.service-state-migration-preview.v1",
                "mutation": false,
                "status": "blocked_serialization",
                "error": error.to_string(),
            })
        }),
        Err(error) => serde_json::json!({
            "schemaVersion": "agent-browser.service-state-migration-preview.v1",
            "mutation": false,
            "status": "blocked",
            "authoritativeStatePath": state_path.display().to_string(),
            "error": error,
            "nextAction": "Use a compatible candidate reader or restore the selected generation. Do not rewrite unknown state.",
        }),
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReconcileStep {
    name: &'static str,
    success: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkstationReconcileReport {
    schema_version: &'static str,
    success: bool,
    version: &'static str,
    steps: Vec<ReconcileStep>,
    route_pool: Vec<Value>,
    receipt_path: String,
}

fn run_workstation_reconcile(json: bool) {
    match reconcile_runtime_maintenance() {
        Ok(report) => println!("{}", runtime_reconcile_output(&report, json)),
        Err(error) if json => fail(&error, true),
        Err(error) => fail(
            &format!(
                "Runtime reconciliation failed: {}. Inspect: agent-browser install doctor --json.",
                runtime_reconcile_log_field(Some(&error), "unknown error")
            ),
            false,
        ),
    }
}

/// Routine output projects only bounded summary fields. Full diagnostics remain
/// opt-in JSON and in the single overwritten private runtime-monitor receipt.
fn runtime_reconcile_output(report: &Value, json: bool) -> String {
    if json {
        return serde_json::to_string_pretty(report)
            .unwrap_or_else(|_| r#"{"success":false,"error":"serialization failed"}"#.into());
    }
    format!(
        "Runtime reconciliation {}: {}. Inspect: agent-browser install doctor --json.",
        runtime_reconcile_log_field(report.get("state").and_then(Value::as_str), "unknown"),
        runtime_reconcile_log_field(report.get("summary").and_then(Value::as_str), "no summary"),
    )
}

fn runtime_reconcile_log_field(value: Option<&str>, fallback: &str) -> String {
    let mut bounded = String::new();
    for character in value.unwrap_or(fallback).chars() {
        let character = if character.is_control() {
            ' '
        } else {
            character
        };
        if bounded.len() + character.len_utf8() > 256 {
            break;
        }
        bounded.push(character);
    }
    bounded
}

fn reconcile_runtime_maintenance() -> Result<Value, String> {
    if !cfg!(target_os = "linux") {
        return Err("runtime reconciliation is only supported on Linux".to_string());
    }
    let root = workstation_root()?;
    let paths = install_paths(&root);
    let receipt_path = root.join(".agent-browser/convergence/runtime-monitor.json");
    let previous = read_runtime_monitor_receipt(&receipt_path)?;
    let now = runtime_monitor_epoch_seconds();
    let executor_binary_sha256 = workstation_file_sha256(&paths.binary)?;
    let same_executor = previous
        .as_ref()
        .and_then(|value| value.get("executorBinarySha256"))
        .and_then(Value::as_str)
        == Some(executor_binary_sha256.as_str());
    let previous_failures = previous
        .as_ref()
        .and_then(|value| value.get("consecutiveFailures"))
        .and_then(Value::as_u64)
        .filter(|_| same_executor)
        .unwrap_or(0);
    let next_eligible = previous
        .as_ref()
        .and_then(|value| value.get("nextEligibleAtEpochSeconds"))
        .and_then(Value::as_u64)
        .filter(|_| same_executor)
        .unwrap_or(0);
    if runtime_monitor_backoff_applies(previous.as_ref(), &executor_binary_sha256, now) {
        let report = serde_json::json!({
            "schemaVersion": "agent-browser.runtime-monitor.v1",
            "executorBinarySha256": executor_binary_sha256,
            "success": true,
            "state": "backoff",
            "skipped": true,
            "observedAt": runtime_adoption_timestamp(),
            "observedAtEpochSeconds": now,
            "consecutiveFailures": previous_failures,
            "nextEligibleAtEpochSeconds": next_eligible,
            "incident": previous.as_ref().and_then(|value| value.get("incident")).cloned(),
            "summary": "effect backoff remains active",
            "receiptPath": receipt_path.display().to_string(),
        });
        write_private_json_atomic(&receipt_path, &report)?;
        return Ok(report);
    }

    let started_at = runtime_adoption_timestamp();
    let result: Result<Value, String> = (|| {
        let _lock = WorkstationLock::acquire(&root)?;
        require_installed_payload(&paths)?;
        ensure_route_users(&paths, &workstation_command_env(&paths))?;
        use crate::native::service_store::ServiceStateRepository;
        let repository =
            crate::native::service_store::LockedServiceStateRepository::default_json()?;
        let mut lifecycle_reconcile_attempts = 0_u8;
        let completed_runtime_lifecycles = loop {
            lifecycle_reconcile_attempts = lifecycle_reconcile_attempts.saturating_add(1);
            match repository.mutate(|state| {
                Ok(crate::native::service_health::reconcile_absent_runtime_lifecycles(state))
            }) {
                Ok(completed) => break completed,
                Err(error)
                    if error.starts_with("service_state_stale_revision:")
                        && lifecycle_reconcile_attempts < 3 =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            }
        };
        let service_effects = repository.mutate(|state| {
            let process_gc = crate::native::service_resources::service_gc_unattended_response(state);
            if process_gc.get("applied").and_then(Value::as_bool) != Some(true) {
                return Err(format!(
                    "unattended_process_gc_failed:{}",
                    process_gc
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("candidate_effect_failed")
                ));
            }
            let retained_state = crate::native::service_retained_state::service_commands::automatically_prune_retained_service_state(state, true);
            let profile_errors = retained_state
                .pointer("/removed/orphanedProfileErrors")
                .and_then(Value::as_object)
                .map(|errors| errors.len())
                .unwrap_or(0);
            if profile_errors != 0 {
                return Err(format!(
                    "unattended_profile_retention_failed:{profile_errors}"
                ));
            }
            let resources = crate::native::service_resources::service_resources_response(state);
            let (lifecycle_record_count, missing_cleanup_obligation_count) =
                runtime_cleanup_obligation_counts(state);
            Ok(serde_json::json!({
                "completedRuntimeLifecycles": completed_runtime_lifecycles,
                "processGc": process_gc,
                "retainedState": retained_state,
                "resources": resources,
                "cleanupObligations": {
                    "trackedCount": lifecycle_record_count,
                    "missingCount": missing_cleanup_obligation_count,
                },
            }))
        })?;
        let normalized_terminal_transactions =
            normalize_terminal_install_transactions_for_old_reader(&root)?;
        let generation_gc = workstation_generation_gc_locked(&root, &paths, InstallMode::Apply)?;
        Ok(serde_json::json!({
            "routeUsers": {
                "reconciled": true,
                "credentialContract": "non_pam_sha512",
            },
            "service": service_effects,
            "normalizedTerminalTransactionIds": normalized_terminal_transactions,
            "generations": generation_gc,
        }))
    })();

    match result {
        Ok(effects) => {
            let report = serde_json::json!({
                "schemaVersion": "agent-browser.runtime-monitor.v1",
                "executorBinarySha256": executor_binary_sha256,
                "success": true,
                "state": "healthy",
                "skipped": false,
                "startedAt": started_at,
                "completedAt": runtime_adoption_timestamp(),
                "observedAtEpochSeconds": runtime_monitor_epoch_seconds(),
                "consecutiveFailures": 0,
                "nextEligibleAtEpochSeconds": Value::Null,
                "incident": Value::Null,
                "effects": effects,
                "summary": "unattended reconciliation and retention completed",
                "receiptPath": receipt_path.display().to_string(),
            });
            write_private_json_atomic(&receipt_path, &report)?;
            Ok(report)
        }
        Err(error) if runtime_monitor_blocked_by_active_upgrade(&root, &error) => {
            let report = serde_json::json!({
                "schemaVersion": "agent-browser.runtime-monitor.v1",
                "executorBinarySha256": executor_binary_sha256,
                "success": true,
                "state": "healthy",
                "skipped": true,
                "startedAt": started_at,
                "completedAt": runtime_adoption_timestamp(),
                "observedAtEpochSeconds": runtime_monitor_epoch_seconds(),
                "consecutiveFailures": 0,
                "nextEligibleAtEpochSeconds": Value::Null,
                "incident": Value::Null,
                "effects": {
                    "activeUpgrade": {
                        "state": "in_progress",
                        "maintenanceOwner": "workstation_install",
                    },
                },
                "summary": "active workstation upgrade owns reconciliation; unattended pass skipped",
                "receiptPath": receipt_path.display().to_string(),
            });
            write_private_json_atomic(&receipt_path, &report)?;
            Ok(report)
        }
        Err(error) => {
            let consecutive_failures = previous_failures.saturating_add(1);
            let backoff_seconds = runtime_monitor_backoff_seconds(consecutive_failures);
            let next_eligible_at = now.saturating_add(backoff_seconds);
            let incident = (consecutive_failures >= 3).then(|| serde_json::json!({
                "type": "runtime_reconciliation_repeated_failure",
                "severity": "error",
                "state": "active",
                "failureCount": consecutive_failures,
                "reason": error.clone(),
                "recommendedAction": "Inspect the runtime monitor receipt and install doctor before retrying effects.",
            }));
            let report = serde_json::json!({
                "schemaVersion": "agent-browser.runtime-monitor.v1",
                "executorBinarySha256": executor_binary_sha256,
                "success": false,
                "state": if incident.is_some() { "incident" } else { "degraded" },
                "skipped": false,
                "startedAt": started_at,
                "completedAt": runtime_adoption_timestamp(),
                "observedAtEpochSeconds": runtime_monitor_epoch_seconds(),
                "consecutiveFailures": consecutive_failures,
                "nextEligibleAtEpochSeconds": next_eligible_at,
                "backoffSeconds": backoff_seconds,
                "incident": incident,
                "error": error,
                "summary": "unattended reconciliation failed and entered bounded backoff",
                "receiptPath": receipt_path.display().to_string(),
            });
            write_private_json_atomic(&receipt_path, &report)?;
            Err(format!(
                "runtime reconciliation failed; receipt: {}",
                receipt_path.display()
            ))
        }
    }
}

fn runtime_cleanup_obligation_counts(
    state: &crate::native::service_model::ServiceState,
) -> (usize, usize) {
    let lanes = state.runtime_resource_lanes();
    let lane_browser_ids = lanes
        .iter()
        .map(|lane| lane.browser_id)
        .collect::<std::collections::BTreeSet<_>>();
    let missing_cleanup_obligation_count = state
        .browsers
        .keys()
        .filter(|browser_id| {
            state.browser_process_identities.contains_key(*browser_id)
                && !lane_browser_ids.contains(browser_id.as_str())
        })
        .count();
    (lanes.len(), missing_cleanup_obligation_count)
}

fn read_runtime_monitor_receipt(path: &Path) -> Result<Option<Value>, String> {
    match fs::read(path) {
        Ok(body) => serde_json::from_slice(&body).map(Some).map_err(|error| {
            format!(
                "Invalid runtime monitor receipt {}: {error}",
                path.display()
            )
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "Unable to read runtime monitor receipt {}: {error}",
            path.display()
        )),
    }
}

fn runtime_monitor_epoch_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn runtime_monitor_backoff_seconds(consecutive_failures: u64) -> u64 {
    let exponent = consecutive_failures.saturating_sub(1).min(3) as u32;
    300_u64.saturating_mul(2_u64.saturating_pow(exponent))
}

fn runtime_monitor_backoff_applies(
    previous: Option<&Value>,
    executor_sha256: &str,
    now: u64,
) -> bool {
    previous.is_some_and(|receipt| {
        receipt.get("executorBinarySha256").and_then(Value::as_str) == Some(executor_sha256)
            && receipt
                .get("nextEligibleAtEpochSeconds")
                .and_then(Value::as_u64)
                .is_some_and(|next_eligible| next_eligible > now)
    })
}

fn runtime_monitor_blocked_by_active_upgrade(_root: &Path, error: &str) -> bool {
    error.starts_with("workstation reconciliation is already active:")
}

pub(crate) fn runtime_monitor_status_json() -> Value {
    let root = match workstation_root() {
        Ok(root) => root,
        Err(error) => {
            return serde_json::json!({
                "schemaVersion": "agent-browser.runtime-monitor-status.v1",
                "ready": false,
                "state": "unavailable",
                "error": error,
            });
        }
    };
    let receipt_path = root.join(".agent-browser/convergence/runtime-monitor.json");
    let now = runtime_monitor_epoch_seconds();
    match read_runtime_monitor_receipt(&receipt_path) {
        Ok(Some(receipt)) => {
            let observed_at = receipt
                .get("observedAtEpochSeconds")
                .and_then(Value::as_u64);
            let age_seconds = observed_at.map(|observed| now.saturating_sub(observed));
            let fresh = age_seconds.is_some_and(|age| age <= 900);
            let healthy = receipt.get("state").and_then(Value::as_str) == Some("healthy")
                && receipt.get("success").and_then(Value::as_bool) == Some(true);
            serde_json::json!({
                "schemaVersion": "agent-browser.runtime-monitor-status.v1",
                "ready": fresh && healthy,
                "state": if !fresh { "stale" } else { receipt.get("state").and_then(Value::as_str).unwrap_or("unknown") },
                "fresh": fresh,
                "ageSeconds": age_seconds,
                "maximumAgeSeconds": 900,
                "receiptPath": receipt_path,
                "receipt": receipt,
            })
        }
        Ok(None) => {
            let paths = install_paths(&root);
            let generation_age = fs::symlink_metadata(&paths.current_selector)
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| std::time::SystemTime::now().duration_since(modified).ok())
                .map(|age| age.as_secs());
            let grace = generation_age.is_some_and(|age| age <= 900);
            serde_json::json!({
                "schemaVersion": "agent-browser.runtime-monitor-status.v1",
                "ready": grace,
                "state": if grace { "bootstrap_grace" } else { "missing" },
                "fresh": false,
                "ageSeconds": Value::Null,
                "maximumAgeSeconds": 900,
                "receiptPath": receipt_path,
            })
        }
        Err(error) => serde_json::json!({
            "schemaVersion": "agent-browser.runtime-monitor-status.v1",
            "ready": false,
            "state": "invalid",
            "fresh": false,
            "maximumAgeSeconds": 900,
            "receiptPath": receipt_path,
            "error": error,
        }),
    }
}

#[cfg(test)]
fn workstation_reconcile_failure_receipt(error: &str) -> Value {
    let recorded_at_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default();
    serde_json::json!({
        "schemaVersion": "agent-browser.workstation-reconcile-failure.v1",
        "success": false,
        "version": env!("CARGO_PKG_VERSION"),
        "recordedAtUnixMs": recorded_at_unix_ms,
        "error": error,
    })
}

fn reconcile_workstation_locked_for_upgrade(
    root: &Path,
    paths: &InstallPaths,
    expected_upgrade: Option<&crate::runtime_adoption::UpgradeTransaction>,
    transitional_source_sessions: &[String],
) -> Result<WorkstationReconcileReport, String> {
    require_installed_payload(paths)?;
    if !native_workstation() {
        require_effective_groups()?;
    }
    let support_root = &paths.support_dir;
    let candidate_runtime_socket_dir = expected_upgrade
        .map(|upgrade| candidate_runtime_host_socket_dir(&upgrade.transaction_id))
        .transpose()?;
    let mut command_env =
        workstation_reconcile_command_env(paths, candidate_runtime_socket_dir.as_deref());
    if let Some(expected_upgrade) = expected_upgrade {
        command_env.push((
            crate::runtime_adoption::RUNTIME_ADMISSION_TRANSACTION_ID_ENV.to_string(),
            expected_upgrade.transaction_id.clone(),
        ));
        command_env.push((
            crate::runtime_adoption::RUNTIME_ADMISSION_TRANSACTION_REVISION_ENV.to_string(),
            expected_upgrade.revision.to_string(),
        ));
    }
    let quiesced_user_units = quiesce_existing_user_units(paths)?;
    let reconcile_result = reconcile_workstation_after_quiesce(
        root,
        paths,
        support_root,
        command_env.clone(),
        expected_upgrade,
        transitional_source_sessions,
    );
    complete_reconcile_with_unit_restore(reconcile_result, || {
        restore_previously_active_user_units(
            paths,
            support_root,
            &command_env,
            &quiesced_user_units,
        )
    })
}

fn reconcile_workstation_after_quiesce(
    root: &Path,
    paths: &InstallPaths,
    support_root: &Path,
    command_env: Vec<(String, String)>,
    expected_upgrade: Option<&crate::runtime_adoption::UpgradeTransaction>,
    transitional_source_sessions: &[String],
) -> Result<WorkstationReconcileReport, String> {
    let scripts_dir = support_root.join("scripts");
    let guacamole_dir = support_root.join("guacamole");
    let guacamole_env = paths.guacamole_state_dir.join(".env");
    let mut steps = vec![ReconcileStep {
        name: "existing-user-units-quiesced",
        success: true,
    }];
    inject_failure("existing-user-units-quiesced")?;

    run_required(
        paths
            .binary
            .to_str()
            .ok_or_else(|| "invalid installed agent-browser path".to_string())?,
        &["install"],
        support_root,
        &command_env,
        false,
        "install Chrome for Testing",
    )?;
    steps.push(ReconcileStep {
        name: "chrome-ready",
        success: true,
    });

    if native_workstation() {
        crate::install::verify_native_workstation_prerequisites()?;
        steps.push(ReconcileStep {
            name: "native-provider-and-authority-ready",
            success: true,
        });
        activate_user_units(paths, support_root, &command_env)?;
        steps.push(ReconcileStep {
            name: "user-services-active",
            success: true,
        });
        if expected_upgrade.is_some() {
            restart_stable_dashboard_ingress(paths, support_root, &command_env)?;
        }
        verify_final_doctors(
            paths,
            support_root,
            &command_env,
            expected_upgrade,
            transitional_source_sessions,
        )?;
        steps.push(ReconcileStep {
            name: "final-doctors-ready",
            success: true,
        });
        let receipt_path = root.join(".agent-browser/convergence/workstation-latest.json");
        let report = WorkstationReconcileReport {
            schema_version: "agent-browser.workstation-reconcile.v1",
            success: true,
            version: env!("CARGO_PKG_VERSION"),
            steps,
            route_pool: Vec::new(),
            receipt_path: receipt_path.display().to_string(),
        };
        write_private_json(&receipt_path, &report)?;
        return Ok(report);
    }

    let volume_inspect = run_status(
        "docker",
        &["volume", "inspect", "agent-browser-guacamole-postgres-data"],
        support_root,
        &command_env,
        false,
    );
    if volume_inspect.is_err() {
        run_required(
            "docker",
            &["volume", "create", "agent-browser-guacamole-postgres-data"],
            support_root,
            &command_env,
            false,
            "create PostgreSQL named volume",
        )?;
    }
    steps.push(ReconcileStep {
        name: "postgres-volume-ready",
        success: true,
    });

    reconcile_postgres_password_from_retained_container(paths, support_root, &command_env)?;
    steps.push(ReconcileStep {
        name: "postgres-credentials-aligned",
        success: true,
    });

    let retained_compose_project =
        retained_postgres_compose_project_name(support_root, &command_env)?;
    let compose_args = guacamole_compose_args(
        &guacamole_env,
        &paths.guacamole_secret_file,
        &guacamole_dir.join("compose.yml"),
        retained_compose_project.as_deref(),
    );
    run_required_owned(
        "docker",
        &compose_args,
        support_root,
        &command_env,
        false,
        "start pinned Guacamole stack",
    )?;
    steps.push(ReconcileStep {
        name: "guacamole-stack-ready",
        success: true,
    });

    let durability_script = scripts_dir.join("guacamole-postgres-durability.sh");
    run_required(
        "bash",
        &[
            durability_script
                .to_str()
                .ok_or_else(|| "invalid installed durability script path".to_string())?,
            "record-identity",
        ],
        support_root,
        &command_env,
        false,
        "record PostgreSQL continuity identity",
    )?;
    run_required(
        "bash",
        &[
            durability_script
                .to_str()
                .ok_or_else(|| "invalid installed durability script path".to_string())?,
            "status",
        ],
        support_root,
        &command_env,
        false,
        "verify PostgreSQL continuity",
    )?;
    steps.push(ReconcileStep {
        name: "postgres-continuity-ready",
        success: true,
    });

    ensure_route_users(paths, &command_env)?;
    steps.push(ReconcileStep {
        name: "route-users-ready",
        success: true,
    });

    let header_user = env::var("USER").unwrap_or_else(|_| "agent-browser".to_string());
    let guacamole_port = env_file_value(&guacamole_env, "AGENT_BROWSER_GUACAMOLE_HTTP_PORT")
        .unwrap_or_else(|| DEFAULT_GUACAMOLE_PORT.to_string());
    ensure_guacamole_header_user(&header_user, &guacamole_port, support_root, &command_env)?;
    steps.push(ReconcileStep {
        name: "guacamole-header-user-ready",
        success: true,
    });

    run_required(
        "bash",
        &[scripts_dir
            .join("sync-rdp-guac-route-specific-user-pool.sh")
            .to_str()
            .ok_or_else(|| "invalid installed route sync path".to_string())?],
        support_root,
        &command_env,
        true,
        "synchronize canonical Guacamole route records",
    )?;
    steps.push(ReconcileStep {
        name: "route-records-ready",
        success: true,
    });

    run_required(
        "node",
        &[scripts_dir
            .join("open-rdp-guac-route-displays.js")
            .to_str()
            .ok_or_else(|| "invalid installed route opener path".to_string())?],
        support_root,
        &command_env,
        true,
        "open canonical Guacamole route displays",
    )?;
    steps.push(ReconcileStep {
        name: "route-displays-opened",
        success: true,
    });

    run_required(
        "bash",
        &[
            scripts_dir
                .join("grant-rdp-route-display-access.sh")
                .to_str()
                .ok_or_else(|| "invalid installed display grant path".to_string())?,
            "--apply",
        ],
        support_root,
        &command_env,
        true,
        "grant operator route display access",
    )?;
    steps.push(ReconcileStep {
        name: "route-display-access-ready",
        success: true,
    });

    let route_pool = route_readiness(&scripts_dir, support_root, &command_env)?;
    reconcile_authoritative_route_pool(&paths.binary, &route_pool, support_root, &command_env)?;
    steps.push(ReconcileStep {
        name: "authoritative-route-pool-projected",
        success: true,
    });

    update_canonical_runtime_env(root, &route_pool)?;
    activate_user_units(paths, support_root, &command_env)?;
    steps.push(ReconcileStep {
        name: "user-services-active",
        success: true,
    });
    if expected_upgrade.is_some() {
        restart_stable_dashboard_ingress(paths, support_root, &command_env)?;
        steps.push(ReconcileStep {
            name: "stable-dashboard-ingress-refreshed",
            success: true,
        });
    }

    let final_route_pool = route_readiness(&scripts_dir, support_root, &command_env)?;
    reconcile_authoritative_route_pool(
        &paths.binary,
        &final_route_pool,
        support_root,
        &command_env,
    )?;
    steps.push(ReconcileStep {
        name: "final-route-pool-projected",
        success: true,
    });

    verify_final_doctors(
        paths,
        support_root,
        &command_env,
        expected_upgrade,
        transitional_source_sessions,
    )?;
    steps.push(ReconcileStep {
        name: "final-doctors-ready",
        success: true,
    });

    let receipt_path = root.join(".agent-browser/convergence/workstation-latest.json");
    let report = WorkstationReconcileReport {
        schema_version: "agent-browser.workstation-reconcile.v1",
        success: true,
        version: env!("CARGO_PKG_VERSION"),
        steps,
        route_pool: final_route_pool,
        receipt_path: receipt_path.display().to_string(),
    };
    write_private_json(&receipt_path, &report)?;
    Ok(report)
}

fn ensure_guacamole_header_user(
    header_user: &str,
    guacamole_port: &str,
    support_root: &Path,
    command_env: &[(String, String)],
) -> Result<(), String> {
    if header_user.is_empty()
        || !header_user
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._@-".contains(character))
    {
        return Err("Guacamole header user contains unsupported characters".to_string());
    }

    run_required_owned(
        "curl",
        &[
            "--fail".to_string(),
            "--silent".to_string(),
            "--show-error".to_string(),
            "--connect-timeout".to_string(),
            "5".to_string(),
            "--max-time".to_string(),
            "10".to_string(),
            "--retry".to_string(),
            "30".to_string(),
            "--retry-delay".to_string(),
            "3".to_string(),
            "--retry-max-time".to_string(),
            "180".to_string(),
            "--retry-all-errors".to_string(),
            "--output".to_string(),
            "/dev/null".to_string(),
            format!("http://127.0.0.1:{guacamole_port}/guacamole/"),
        ],
        support_root,
        command_env,
        false,
        "wait for the local Guacamole application",
    )?;

    // Header authentication may successfully create the PostgreSQL account
    // while an overlapping first-start request returns a duplicate-key 500.
    // Treat the database postcondition as authoritative, not the HTTP status.
    let token_request = run_status_owned(
        "curl",
        &[
            "--fail".to_string(),
            "--silent".to_string(),
            "--show-error".to_string(),
            "--connect-timeout".to_string(),
            "5".to_string(),
            "--max-time".to_string(),
            "30".to_string(),
            "--request".to_string(),
            "POST".to_string(),
            "--header".to_string(),
            format!("Remote-User: {header_user}"),
            "--header".to_string(),
            "Content-Type: application/x-www-form-urlencoded".to_string(),
            "--data".to_string(),
            String::new(),
            "--output".to_string(),
            "/dev/null".to_string(),
            format!("http://127.0.0.1:{guacamole_port}/guacamole/api/tokens"),
        ],
        support_root,
        command_env,
        true,
    );

    let query = format!(
        r#"PGPASSWORD="$POSTGRES_PASSWORD" psql -U "$POSTGRES_USER" -d "$POSTGRES_DB" -tAc "SELECT COUNT(*) FROM guacamole_entity e JOIN guacamole_user u ON u.entity_id = e.entity_id WHERE e.type::text = \$\$USER\$\$ AND e.name = \$\${header_user}\$\$;""#
    );
    let entity_output = run_status(
        "docker",
        &[
            "exec",
            "agent-browser-guacamole-postgres",
            "sh",
            "-c",
            &query,
        ],
        support_root,
        command_env,
        false,
    )
    .map_err(|error| format!("verify the local Guacamole header user: {error}"))?;
    if guacamole_header_user_ready(&entity_output.stdout) {
        return Ok(());
    }
    if let Err(error) = token_request {
        return Err(format!("create the local Guacamole header user: {error}"));
    }
    Err(
        "Guacamole header authentication returned without materializing its database user"
            .to_string(),
    )
}

fn guacamole_header_user_ready(stdout: &[u8]) -> bool {
    String::from_utf8_lossy(stdout).trim() == "1"
}

fn run_workstation_backup(json: bool) {
    let result = (|| {
        let root = workstation_root()?;
        let paths = install_paths(&root);
        require_installed_payload(&paths)?;
        let support_root = &paths.support_dir;
        let script = support_root.join("scripts/guacamole-postgres-durability.sh");
        let command_env = workstation_command_env(&paths);
        run_required(
            "bash",
            &[
                script
                    .to_str()
                    .ok_or_else(|| "invalid installed backup script path".to_string())?,
                "backup",
            ],
            support_root,
            &command_env,
            true,
            "back up Guacamole PostgreSQL",
        )?;
        Ok::<_, String>(serde_json::json!({
            "schemaVersion": "agent-browser.workstation-backup.v1",
            "success": true,
            "version": env!("CARGO_PKG_VERSION")
        }))
    })();
    match result {
        Ok(report) if json => println!(
            "{}",
            serde_json::to_string_pretty(&report)
                .unwrap_or_else(|_| r#"{"success":false,"error":"serialization failed"}"#.into())
        ),
        Ok(_) => println!("Guacamole PostgreSQL backup complete."),
        Err(error) => fail(&error, json),
    }
}

/// Explicit native settings select the native installation lane, including
/// partial settings, which fail validation rather than provisioning RDP.
fn native_workstation() -> bool {
    crate::native::browser_session_remote_view::remote_view_settings_present()
}

fn workstation_group_refresh_required() -> bool {
    !native_workstation()
        && (!current_process_has_group("agent-browser") || !current_process_has_group("docker"))
}

fn prepare_workstation_host(quiet: bool) -> Result<(), String> {
    if native_workstation() {
        crate::install::verify_native_workstation_prerequisites()
    } else {
        crate::install::install_remote_view_privileges(true, quiet)
    }
}

fn build_host_plan(fixture_root: bool, root: &Path) -> HostPlan {
    let effective_groups = current_process_groups();
    if fixture_root {
        return HostPlan {
            supported: true,
            fixture_root: true,
            architecture: env::consts::ARCH.to_string(),
            operating_system: "isolated-fixture".to_string(),
            missing_commands: Vec::new(),
            available_disk_bytes: None,
            minimum_disk_bytes: MIN_WORKSTATION_FREE_DISK_BYTES,
            disk_space_ready: true,
            effective_groups,
            actions: workstation_host_actions(),
        };
    }

    let operating_system = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let ubuntu_2404 = operating_system
        .lines()
        .any(|line| line.trim() == "ID=ubuntu")
        && operating_system.lines().any(|line| {
            line.trim()
                .strip_prefix("VERSION_ID=")
                .map(|value| value.trim_matches('"') == "24.04")
                .unwrap_or(false)
        });
    let required_commands: &[&str] = if native_workstation() {
        &["bash", "systemctl"]
    } else {
        &["apt-get", "apt-cache", "bash", "sudo", "systemctl"]
    };
    let missing_commands = required_commands
        .iter()
        .filter(|command| !command_exists(command))
        .map(|command| (*command).to_string())
        .collect::<Vec<_>>();
    let available_disk_bytes = available_disk_bytes(root);
    let disk_space_ready = workstation_disk_space_ready(available_disk_bytes);
    HostPlan {
        supported: env::consts::ARCH == "x86_64"
            && ubuntu_2404
            && missing_commands.is_empty()
            && disk_space_ready,
        fixture_root: false,
        architecture: env::consts::ARCH.to_string(),
        operating_system: if ubuntu_2404 {
            "ubuntu-24.04".to_string()
        } else {
            "unsupported".to_string()
        },
        missing_commands,
        available_disk_bytes,
        minimum_disk_bytes: MIN_WORKSTATION_FREE_DISK_BYTES,
        disk_space_ready,
        effective_groups,
        actions: workstation_host_actions(),
    }
}

fn workstation_host_actions() -> Vec<&'static str> {
    if native_workstation() {
        return vec![
            "require at least 6 GiB of free disk capacity before mutation",
            "verify native Remote View application inventory and admitted pool",
            "verify existing protected lease authority without host provisioning",
            "activate Agent Browser user services",
        ];
    }
    vec![
        "validate package candidates and no-removal simulation",
        "require at least 6 GiB of free disk capacity before mutation",
        "authorize sudo exactly once when host changes are required",
        "install browser and remote-view host dependencies",
        "install and verify the narrow privileged helper",
        "configure agent-browser and docker groups",
        "enable user lingering plus Docker and XRDP services",
        "stop for a fresh login when group membership is not effective",
    ]
}

fn workstation_disk_space_ready(available_disk_bytes: Option<u64>) -> bool {
    available_disk_bytes
        .map(|available| available >= MIN_WORKSTATION_FREE_DISK_BYTES)
        .unwrap_or(false)
}

#[cfg(target_family = "unix")]
fn available_disk_bytes(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::mem::MaybeUninit;
    use std::os::unix::ffi::OsStrExt;

    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats = MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return None;
    }
    let stats = unsafe { stats.assume_init() };
    Some(statvfs_available_bytes(stats.f_bavail, stats.f_frsize))
}

#[cfg(target_family = "unix")]
fn statvfs_available_bytes<Blocks, Bytes>(available_blocks: Blocks, fragment_bytes: Bytes) -> u64
where
    Blocks: Into<u64>,
    Bytes: Into<u64>,
{
    available_blocks
        .into()
        .saturating_mul(fragment_bytes.into())
}

#[cfg(not(target_family = "unix"))]
fn available_disk_bytes(_path: &Path) -> Option<u64> {
    None
}

fn command_exists(command: &str) -> bool {
    env::var_os("PATH")
        .map(|path| env::split_paths(&path).any(|directory| directory.join(command).is_file()))
        .unwrap_or(false)
}

fn current_process_groups() -> Vec<String> {
    Command::new("id")
        .arg("-nG")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .split_whitespace()
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn current_process_has_group(group: &str) -> bool {
    current_process_groups()
        .iter()
        .any(|candidate| candidate == group)
}

fn require_effective_groups() -> Result<(), String> {
    let missing = ["agent-browser", "docker"]
        .iter()
        .filter(|group| !current_process_has_group(group))
        .copied()
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "workstation reconciliation requires a fresh login with effective groups: {}",
        missing.join(", ")
    ))
}

fn require_installed_payload(paths: &InstallPaths) -> Result<(), String> {
    validate_selected_generation_if_present(paths)?;
    let required = [
        paths.binary.clone(),
        paths.support_dir.join("manifest.json"),
        paths.support_dir.join("guacamole/compose.yml"),
        paths
            .support_dir
            .join("scripts/smoke-rdp-guac-route-pool-readiness.js"),
        paths.guacamole_secret_file.clone(),
    ];
    let missing = required
        .iter()
        .filter(|path| !path.is_file())
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "workstation payload is incomplete; missing: {}",
        missing.join(", ")
    ))
}

fn validate_selected_generation_if_present(paths: &InstallPaths) -> Result<(), String> {
    match fs::symlink_metadata(&paths.current_selector) {
        Ok(_) => validate_generation_install_preconditions(paths),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "Unable to inspect current runtime generation selector {}: {error}",
            paths.current_selector.display()
        )),
    }
}

fn workstation_command_env(paths: &InstallPaths) -> Vec<(String, String)> {
    let path = format!(
        "{}:{}",
        paths
            .binary
            .parent()
            .unwrap_or(Path::new("/usr/local/bin"))
            .display(),
        env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".to_string())
    );
    vec![
        ("PATH".to_string(), path),
        (
            "AGENT_BROWSER_BIN".to_string(),
            paths.binary.display().to_string(),
        ),
        (
            "AGENT_BROWSER_ROUTE_DISPLAY_AGENT_BROWSER_CMD".to_string(),
            paths.binary.display().to_string(),
        ),
        (
            "AGENT_BROWSER_REMOTE_VIEW_SCRIPT_ROOT".to_string(),
            paths.support_dir.join("scripts").display().to_string(),
        ),
        (
            "AGENT_BROWSER_GUACAMOLE_DIR".to_string(),
            paths.support_dir.join("guacamole").display().to_string(),
        ),
        (
            "AGENT_BROWSER_GUACAMOLE_SECRET_FILE".to_string(),
            paths.guacamole_secret_file.display().to_string(),
        ),
        (
            "AGENT_BROWSER_RDP_ROUTE_POOL_JSON".to_string(),
            String::new(),
        ),
    ]
}

fn workstation_reconcile_command_env(
    paths: &InstallPaths,
    candidate_runtime_socket_dir: Option<&Path>,
) -> Vec<(String, String)> {
    let mut command_env = workstation_command_env(paths);
    if let Some(socket_dir) = candidate_runtime_socket_dir {
        command_env.push((
            "AGENT_BROWSER_SOCKET_DIR".to_string(),
            socket_dir.display().to_string(),
        ));
    }
    command_env
}

fn apply_command_environment(command: &mut Command, command_env: &[(String, String)]) {
    for (key, value) in command_env {
        command.env(key, value);
    }
}

fn run_status(
    command: &str,
    args: &[&str],
    current_dir: &Path,
    command_env: &[(String, String)],
    sensitive: bool,
) -> Result<Output, String> {
    let output = run_observed(command, args, current_dir, command_env)?;
    if output.status.success() {
        return Ok(output);
    }
    if sensitive {
        return Err(format!(
            "Sensitive workstation helper {command} failed with status {}; output was redacted",
            output.status
        ));
    }
    Err(format!(
        "Workstation command {command} failed with status {}: {}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    ))
}

fn run_observed(
    command: &str,
    args: &[&str],
    current_dir: &Path,
    command_env: &[(String, String)],
) -> Result<Output, String> {
    let mut process = Command::new(command);
    process
        .args(args)
        .current_dir(current_dir)
        .stdin(Stdio::null());
    apply_command_environment(&mut process, command_env);
    process
        .output()
        .map_err(|error| format!("Unable to run installed workstation command {command}: {error}"))
}

/// Bounds each read-only final doctor independently of the retry count.
/// The timeout runner reaps only the child command spawned for this probe.
fn run_final_doctor_observed_with_timeout(
    command: &str,
    args: &[&str],
    current_dir: &Path,
    command_env: &[(String, String)],
    timeout: std::time::Duration,
) -> Result<Output, String> {
    let mut process = Command::new(command);
    process
        .args(args)
        .current_dir(current_dir)
        .stdin(Stdio::null());
    apply_command_environment(&mut process, command_env);
    match crate::remote_view_doctor::run_command_with_timeout(process, timeout) {
        crate::remote_view_doctor::DoctorCommandResult::Output(output) => Ok(output),
        crate::remote_view_doctor::DoctorCommandResult::Timeout { .. } => Err(format!(
            "post_commit_validation_command_timeout:{}:{}ms",
            args.join(" "),
            timeout.as_millis()
        )),
        crate::remote_view_doctor::DoctorCommandResult::SpawnError(error) => Err(format!(
            "post_commit_validation_command_unavailable:{error}"
        )),
    }
}

fn run_required(
    command: &str,
    args: &[&str],
    current_dir: &Path,
    command_env: &[(String, String)],
    sensitive: bool,
    label: &str,
) -> Result<(), String> {
    run_status(command, args, current_dir, command_env, sensitive)
        .map(|_| ())
        .map_err(|error| format!("{label}: {error}"))
}

fn run_required_owned(
    command: &str,
    args: &[String],
    current_dir: &Path,
    command_env: &[(String, String)],
    sensitive: bool,
    label: &str,
) -> Result<(), String> {
    let borrowed = args.iter().map(String::as_str).collect::<Vec<_>>();
    run_required(
        command,
        &borrowed,
        current_dir,
        command_env,
        sensitive,
        label,
    )
}

fn run_status_owned(
    command: &str,
    args: &[String],
    current_dir: &Path,
    command_env: &[(String, String)],
    sensitive: bool,
) -> Result<Output, String> {
    let borrowed = args.iter().map(String::as_str).collect::<Vec<_>>();
    run_status(command, &borrowed, current_dir, command_env, sensitive)
}

fn secret_values(secret_file: &Path) -> Result<std::collections::HashMap<String, String>, String> {
    let metadata = fs::metadata(secret_file).map_err(display_io(
        "inspect protected Guacamole secrets",
        secret_file,
    ))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(format!(
                "Guacamole secret file permissions are broader than 0600: {}",
                secret_file.display()
            ));
        }
    }
    let contents = fs::read_to_string(secret_file)
        .map_err(display_io("read protected Guacamole secrets", secret_file))?;
    Ok(contents
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))
        .collect())
}

/// Keeps a retained PostgreSQL cluster and the protected Compose environment
/// on the same credential before any Guacamole container can be recreated.
/// PostgreSQL ignores `POSTGRES_PASSWORD` when its data directory already
/// exists, so the retained container value must win over a drifted file.
fn reconcile_postgres_password_from_retained_container(
    paths: &InstallPaths,
    support_root: &Path,
    command_env: &[(String, String)],
) -> Result<bool, String> {
    let container_name = "agent-browser-guacamole-postgres";
    if !retained_postgres_container_exists(support_root, command_env)? {
        return Ok(false);
    }

    let inspect = run_status(
        "docker",
        &[
            "container",
            "inspect",
            "--format",
            "{{range .Config.Env}}{{println .}}{{end}}",
            container_name,
        ],
        support_root,
        command_env,
        true,
    )?;
    let password = container_environment_value(&inspect.stdout, "POSTGRES_PASSWORD")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            "Retained Guacamole PostgreSQL container has no usable POSTGRES_PASSWORD".to_string()
        })?;
    reconcile_protected_secret_value(&paths.guacamole_secret_file, "POSTGRES_PASSWORD", &password)
}

fn retained_postgres_container_exists(
    support_root: &Path,
    command_env: &[(String, String)],
) -> Result<bool, String> {
    let container_list = run_status(
        "docker",
        &[
            "container",
            "ls",
            "--all",
            "--filter",
            "name=^/agent-browser-guacamole-postgres$",
            "--format",
            "{{.Names}}",
        ],
        support_root,
        command_env,
        false,
    )?;
    Ok(String::from_utf8_lossy(&container_list.stdout)
        .lines()
        .any(|name| name.trim() == "agent-browser-guacamole-postgres"))
}

fn retained_postgres_compose_project_name(
    support_root: &Path,
    command_env: &[(String, String)],
) -> Result<Option<String>, String> {
    if !retained_postgres_container_exists(support_root, command_env)? {
        return Ok(None);
    }
    let output = run_status(
        "docker",
        &[
            "container",
            "inspect",
            "--format",
            "{{index .Config.Labels \"com.docker.compose.project\"}}",
            "agent-browser-guacamole-postgres",
        ],
        support_root,
        command_env,
        false,
    )?;
    let project = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let valid = project
        .chars()
        .next()
        .map(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
        .unwrap_or(false)
        && project.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || character == '-'
                || character == '_'
        });
    if !valid {
        return Err(
            "Retained Guacamole PostgreSQL container has no usable Compose project label"
                .to_string(),
        );
    }
    Ok(Some(project))
}

fn guacamole_compose_args(
    environment_file: &Path,
    secret_file: &Path,
    compose_file: &Path,
    retained_project: Option<&str>,
) -> Vec<String> {
    let mut args = vec!["compose".to_string()];
    if let Some(project) = retained_project {
        args.extend(["--project-name".to_string(), project.to_string()]);
    }
    args.extend([
        "--env-file".to_string(),
        environment_file.display().to_string(),
        "--env-file".to_string(),
        secret_file.display().to_string(),
        "-f".to_string(),
        compose_file.display().to_string(),
        "up".to_string(),
        "-d".to_string(),
        "--wait".to_string(),
    ]);
    args
}

fn container_environment_value(output: &[u8], key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    String::from_utf8_lossy(output)
        .lines()
        .find_map(|line| line.strip_prefix(&prefix).map(str::to_string))
}

fn reconcile_protected_secret_value(
    secret_file: &Path,
    key: &str,
    value: &str,
) -> Result<bool, String> {
    if value.contains('\n') || value.contains('\r') {
        return Err(format!(
            "Protected Guacamole value for {key} contains a newline"
        ));
    }
    let contents = fs::read_to_string(secret_file)
        .map_err(display_io("read protected Guacamole secrets", secret_file))?;
    let mut lines = contents.lines().map(str::to_string).collect::<Vec<_>>();
    let matches = lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| {
            line.split_once('=')
                .filter(|(candidate, _)| candidate.trim() == key)
                .map(|(_, current)| (index, current.to_string()))
        })
        .collect::<Vec<_>>();
    if matches.len() != 1 {
        return Err(format!(
            "Protected Guacamole secret file must contain exactly one {key} entry: {}",
            secret_file.display()
        ));
    }
    if matches[0].1 == value {
        set_private_file(secret_file)?;
        return Ok(false);
    }
    lines[matches[0].0] = format!("{key}={value}");
    fs::write(secret_file, format!("{}\n", lines.join("\n"))).map_err(display_io(
        "reconcile protected Guacamole secrets",
        secret_file,
    ))?;
    set_private_file(secret_file)?;
    Ok(true)
}

fn ensure_route_users(
    paths: &InstallPaths,
    command_env: &[(String, String)],
) -> Result<(), String> {
    let values = secret_values(&paths.guacamole_secret_file)?;
    let helper = "/usr/local/libexec/agent-browser/agent-browser-privileged-helper";
    for (user_key, password_key, expected_user) in [
        (
            "XRDP_AGENT_BROWSER_ROUTE_A_USERNAME",
            "XRDP_AGENT_BROWSER_ROUTE_A_PASSWORD",
            "agent-browser-rdp-a",
        ),
        (
            "XRDP_AGENT_BROWSER_ROUTE_B_USERNAME",
            "XRDP_AGENT_BROWSER_ROUTE_B_PASSWORD",
            "agent-browser-rdp-b",
        ),
    ] {
        let user = values
            .get(user_key)
            .ok_or_else(|| format!("Missing required route username key {user_key}"))?;
        let password = values
            .get(password_key)
            .ok_or_else(|| format!("Missing required route password key {password_key}"))?;
        if user != expected_user || password.is_empty() {
            return Err(format!(
                "Route credential identity is invalid for {expected_user}"
            ));
        }
        let mut process = Command::new("sudo");
        process
            .args(["-n", helper, "ensure-rdp-route-user", "--user", user])
            .current_dir(&paths.support_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        apply_command_environment(&mut process, command_env);
        let mut child = process
            .spawn()
            .map_err(|error| format!("Unable to start protected route-user helper: {error}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(password.as_bytes())
                .and_then(|()| stdin.write_all(b"\n"))
                .map_err(|error| {
                    format!("Unable to provide protected route credential: {error}")
                })?;
        }
        let status = child
            .wait()
            .map_err(|error| format!("Unable to wait for protected route-user helper: {error}"))?;
        if !status.success() {
            return Err(format!(
                "Protected route-user helper failed for {expected_user}; output was redacted"
            ));
        }
    }
    // XRDP resolves PAM users and their session startup file at login time.
    // Restarting sesman here is unnecessary and makes any live route desktop
    // unreachable because the replacement sesman cannot adopt the surviving
    // Xorg session owned by its predecessor.
    Ok(())
}

fn route_readiness(
    scripts_dir: &Path,
    support_root: &Path,
    command_env: &[(String, String)],
) -> Result<Vec<Value>, String> {
    let script = scripts_dir.join("smoke-rdp-guac-route-pool-readiness.js");
    let output = run_status(
        "node",
        &[
            script
                .to_str()
                .ok_or_else(|| "invalid installed route-readiness path".to_string())?,
            "--report-only",
        ],
        support_root,
        command_env,
        false,
    )?;
    let payload: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("Route-readiness JSON parse failed: {error}"))?;
    if payload.get("success").and_then(Value::as_bool) != Some(true) {
        return Err("Route readiness did not report success".to_string());
    }
    let route_pool = payload
        .get("routePoolJson")
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| "Route readiness did not return routePoolJson".to_string())?;
    validate_canonical_route_pool(&route_pool)?;
    Ok(route_pool)
}

fn validate_canonical_route_pool(route_pool: &[Value]) -> Result<(), String> {
    if route_pool.len() < 2 {
        return Err(format!(
            "Canonical route pool must contain at least two routes, found {}",
            route_pool.len()
        ));
    }
    let mut ids = std::collections::BTreeSet::new();
    let mut route_ids = std::collections::BTreeSet::new();
    let mut displays = std::collections::BTreeSet::new();
    for (index, route) in route_pool.iter().enumerate() {
        let id = route
            .get("id")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("Canonical route at index {index} is missing an id"))?;
        let route_id = route
            .get("routeId")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("Canonical route {id} is missing a routeId"))?;
        let display = route
            .pointer("/target/displayName")
            .and_then(Value::as_str)
            .filter(|display| !display.is_empty())
            .ok_or_else(|| format!("{id} is missing a selected route display"))?;
        if !ids.insert(id) {
            return Err(format!("Canonical route pool contains duplicate id {id}"));
        }
        if !route_ids.insert(route_id) {
            return Err(format!(
                "Canonical route pool contains duplicate routeId {route_id}"
            ));
        }
        if !displays.insert(display) {
            return Err(format!(
                "Canonical route pool resolved multiple routes to display {display}"
            ));
        }
    }
    Ok(())
}

fn reconcile_authoritative_route_pool(
    binary: &Path,
    route_pool: &[Value],
    support_root: &Path,
    command_env: &[(String, String)],
) -> Result<(), String> {
    let route_json = serde_json::to_string(route_pool)
        .map_err(|error| format!("Unable to serialize authoritative route pool: {error}"))?;
    let reconcile_session = workstation_reconcile_session(command_env);
    let mut reconcile_env = command_env.to_vec();
    reconcile_env.push((
        "AGENT_BROWSER_IDLE_TIMEOUT_MS".to_string(),
        "30000".to_string(),
    ));
    let output = run_status(
        binary
            .to_str()
            .ok_or_else(|| "invalid installed agent-browser path".to_string())?,
        &[
            "--json",
            "--session",
            &reconcile_session,
            "--service-state-lock-timeout-ms",
            "30000",
            "service",
            "reconcile",
            "--authoritative-route-pool-json",
            &route_json,
        ],
        support_root,
        &reconcile_env,
        false,
    )?;
    let payload: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("Service reconcile JSON parse failed: {error}"))?;
    validate_service_reconcile_payload(&payload)
}

fn workstation_reconcile_session(command_env: &[(String, String)]) -> String {
    let transaction_id = command_env.iter().find_map(|(key, value)| {
        (key == crate::runtime_adoption::RUNTIME_ADMISSION_TRANSACTION_ID_ENV)
            .then_some(value.as_str())
    });
    transaction_id.map_or_else(
        || "workstation-reconcile".to_string(),
        |transaction_id| {
            let digest = workstation_bytes_sha256(transaction_id.as_bytes());
            format!("workstation-reconcile-{}", &digest[..12])
        },
    )
}

fn validate_service_reconcile_payload(payload: &Value) -> Result<(), String> {
    if payload.get("success").and_then(Value::as_bool) != Some(true) {
        return Err("Service reconcile rejected the authoritative route pool".to_string());
    }
    let conflicts = payload
        .pointer("/data/routePoolRefresh/skippedActiveConflictEntryIds")
        .or_else(|| payload.pointer("/routePoolRefresh/skippedActiveConflictEntryIds"))
        .and_then(Value::as_array);
    if conflicts.is_some_and(|entries| !entries.is_empty()) {
        return Err("Service reconcile preserved an active conflicting route entry".to_string());
    }
    Ok(())
}

fn update_canonical_runtime_env(root: &Path, route_pool: &[Value]) -> Result<(), String> {
    let route_environment =
        crate::native::presentation_inventory::runtime_route_environment(route_pool)?;
    let header_user = env::var("USER").unwrap_or_else(|_| "agent-browser".to_string());
    let mut values = vec![
        ("AGENT_BROWSER_REMOTE_VIEW_PROVIDER", "rdp_gateway"),
        (
            "AGENT_BROWSER_REMOTE_VIEW_URL",
            &route_environment.remote_view_url,
        ),
        ("AGENT_BROWSER_GUACAMOLE_HEADER_USER", &header_user),
        (
            "AGENT_BROWSER_RDP_ROUTE_POOL_JSON",
            &route_environment.route_pool_json,
        ),
    ];
    values.extend(route_environment.legacy_display_env_values()?);
    upsert_env_values(&root.join(".agent-browser/.env"), &values)
}

fn env_file_value(path: &Path, key: &str) -> Option<String> {
    fs::read_to_string(path)
        .ok()?
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(candidate, _)| candidate.trim() == key)
        .map(|(_, value)| value.trim().trim_matches('"').to_string())
}

fn upsert_env_values(path: &Path, values: &[(&str, &str)]) -> Result<(), String> {
    let mut lines = fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect::<Vec<_>>();
    for (key, value) in values {
        if value.contains('\n') || value.contains('\r') {
            return Err(format!("Environment value for {key} contains a newline"));
        }
        let replacement = format!("{key}={value}");
        if let Some(line) = lines.iter_mut().find(|line| {
            line.split_once('=')
                .map(|(candidate, _)| candidate.trim() == *key)
                .unwrap_or(false)
        }) {
            *line = replacement;
        } else {
            lines.push(replacement);
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(display_io("create agent environment directory", parent))?;
    }
    fs::write(path, format!("{}\n", lines.join("\n")))
        .map_err(display_io("write canonical agent environment", path))
}

fn activate_user_units(
    paths: &InstallPaths,
    support_root: &Path,
    command_env: &[(String, String)],
) -> Result<(), String> {
    run_required(
        "systemctl",
        &["--user", "daemon-reload"],
        support_root,
        command_env,
        false,
        "reload user service units",
    )?;
    reset_failed_user_unit_if_failed(
        "agent-browser-runtime-interlock.service",
        support_root,
        command_env,
    )?;
    let mut units = vec![
        "agent-browser-dashboard-backend.service",
        "agent-browser-dashboard.service",
        "agent-browser-runtime-interlock.timer",
    ];
    if !native_workstation() {
        units.push("agent-browser-guacamole-postgres-backup.timer");
    }
    let mut args = vec!["--user", "enable", "--now"];
    args.extend(units.iter().copied());
    run_required(
        "systemctl",
        &args,
        support_root,
        command_env,
        false,
        "activate workstation user services",
    )?;
    for unit in units {
        run_required(
            "systemctl",
            &["--user", "is-active", "--quiet", unit],
            &paths.support_dir,
            command_env,
            false,
            "verify workstation user service",
        )?;
    }
    Ok(())
}

/// The stable ingress is intentionally excluded from the ordinary reconcile
/// quiesce set. During an upgrade its unit link changes generations, so reload
/// and restart it only after the candidate selector and authenticated shadow
/// route are committed.
fn restart_stable_dashboard_ingress(
    paths: &InstallPaths,
    support_root: &Path,
    command_env: &[(String, String)],
) -> Result<(), String> {
    run_required(
        "systemctl",
        &["--user", "daemon-reload"],
        support_root,
        command_env,
        false,
        "reload stable dashboard ingress generation",
    )?;
    run_required(
        "systemctl",
        &[
            "--user",
            "restart",
            "agent-browser-dashboard-backend.service",
        ],
        support_root,
        command_env,
        false,
        "restart dashboard backend on selected generation",
    )?;
    run_required(
        "systemctl",
        &["--user", "restart", "agent-browser-dashboard.service"],
        support_root,
        command_env,
        false,
        "restart stable dashboard ingress on selected generation",
    )?;
    run_required(
        "systemctl",
        &[
            "--user",
            "is-active",
            "--quiet",
            "agent-browser-dashboard-backend.service",
        ],
        &paths.support_dir,
        command_env,
        false,
        "verify refreshed dashboard backend",
    )?;
    run_required(
        "systemctl",
        &[
            "--user",
            "is-active",
            "--quiet",
            "agent-browser-dashboard.service",
        ],
        &paths.support_dir,
        command_env,
        false,
        "verify refreshed stable dashboard ingress",
    )
}

fn reset_failed_user_unit_if_failed(
    unit: &str,
    support_root: &Path,
    command_env: &[(String, String)],
) -> Result<(), String> {
    let failed_state = run_observed(
        "systemctl",
        &["--user", "is-failed", unit],
        support_root,
        command_env,
    )
    .map_err(|error| format!("inspect a prior bounded interlock failure: {error}"))?;
    if !systemd_unit_is_failed(&failed_state.stdout)? {
        return Ok(());
    }
    let reset_result = run_required(
        "systemctl",
        &["--user", "reset-failed", unit],
        support_root,
        command_env,
        false,
        "clear a prior bounded interlock failure",
    );
    if reset_result.is_ok() {
        return Ok(());
    }

    let current_state = run_observed(
        "systemctl",
        &["--user", "is-failed", unit],
        support_root,
        command_env,
    )
    .map_err(|error| format!("verify a prior bounded interlock failure cleared: {error}"))?;
    if systemd_unit_is_failed(&current_state.stdout)? {
        reset_result
    } else {
        Ok(())
    }
}

fn systemd_unit_is_failed(stdout: &[u8]) -> Result<bool, String> {
    match String::from_utf8_lossy(stdout).trim() {
        "failed" => Ok(true),
        "active" | "activating" | "deactivating" | "inactive" | "maintenance" | "reloading"
        | "unknown" => Ok(false),
        state => Err(format!(
            "inspect a prior bounded interlock failure: unexpected systemd state '{state}'"
        )),
    }
}

/// Snapshots and stops installed user units that could race with workstation
/// reconciliation. Success activates the canonical unit set; failure restores
/// every pre-existing unit to its exact prior active state.
#[derive(Debug, Clone, PartialEq, Eq)]
struct QuiescedUserUnits {
    prior_states: Vec<(&'static str, bool)>,
}

impl QuiescedUserUnits {
    #[cfg(test)]
    fn from_states(states: impl IntoIterator<Item = (&'static str, bool)>) -> Self {
        Self {
            prior_states: states.into_iter().collect(),
        }
    }

    fn units_to_start(&self) -> Vec<&'static str> {
        self.prior_states
            .iter()
            .filter_map(|(unit, active)| active.then_some(*unit))
            .collect()
    }

    fn units_to_stop(&self) -> Vec<&'static str> {
        self.prior_states
            .iter()
            .filter_map(|(unit, active)| (!active).then_some(*unit))
            .collect()
    }
}

fn quiesce_existing_user_units(paths: &InstallPaths) -> Result<QuiescedUserUnits, String> {
    let existing_units = WORKSTATION_RECONCILE_QUIESCE_UNITS
        .into_iter()
        .filter(|unit| paths.unit_dir.join(unit).is_file())
        .filter(|unit| !native_workstation() || !unit.contains("guacamole"))
        .collect::<Vec<_>>();
    let mut prior_states = Vec::new();
    for unit in &existing_units {
        let status = run_observed(
            "systemctl",
            &["--user", "is-active", "--quiet", unit],
            &paths.root,
            &[],
        )
        .map_err(|error| format!("inspect workstation user unit {unit}: {error}"))?;
        prior_states.push((*unit, status.status.success()));
    }
    let quiesced = QuiescedUserUnits { prior_states };

    if existing_units.is_empty() {
        return Ok(quiesced);
    }

    run_required(
        "systemctl",
        &["--user", "daemon-reload"],
        &paths.root,
        &[],
        false,
        "reload existing workstation user units before reconciliation",
    )?;
    let mut args = vec!["--user", "stop"];
    args.extend(existing_units.iter().copied());
    let stopped = run_required(
        "systemctl",
        &args,
        &paths.root,
        &[],
        false,
        "quiesce existing workstation user units before reconciliation",
    );
    if let Err(error) = stopped {
        return match restore_previously_active_user_units(paths, &paths.root, &[], &quiesced) {
            Ok(()) => Err(format!(
                "{error}; previously active workstation user units were restored"
            )),
            Err(restore_error) => Err(format!(
                "{error}; failed to restore previously active workstation user units: {restore_error}"
            )),
        };
    }
    Ok(quiesced)
}

fn restore_previously_active_user_units(
    paths: &InstallPaths,
    support_root: &Path,
    command_env: &[(String, String)],
    quiesced: &QuiescedUserUnits,
) -> Result<(), String> {
    if quiesced.prior_states.is_empty() {
        return Ok(());
    }
    let mut errors = Vec::new();
    if let Err(error) = run_required(
        "systemctl",
        &["--user", "daemon-reload"],
        support_root,
        command_env,
        false,
        "reload workstation user units before failure restoration",
    ) {
        errors.push(error);
    }
    let units_to_stop = quiesced.units_to_stop();
    if !units_to_stop.is_empty() {
        let mut args = vec!["--user", "stop"];
        args.extend(units_to_stop.iter().copied());
        if let Err(error) = run_required(
            "systemctl",
            &args,
            support_root,
            command_env,
            false,
            "restore previously inactive workstation user units after reconciliation failure",
        ) {
            errors.push(error);
        }
    }
    let units_to_start = quiesced.units_to_start();
    if !units_to_start.is_empty() {
        let mut args = vec!["--user", "start"];
        args.extend(units_to_start.iter().copied());
        if let Err(error) = run_required(
            "systemctl",
            &args,
            support_root,
            command_env,
            false,
            "restore previously active workstation user units after reconciliation failure",
        ) {
            errors.push(error);
        }
    }
    for (unit, expected_active) in &quiesced.prior_states {
        match run_observed(
            "systemctl",
            &["--user", "is-active", "--quiet", unit],
            &paths.root,
            command_env,
        ) {
            Ok(status) if status.status.success() == *expected_active => {}
            Ok(_) => errors.push(format!(
                "restored workstation user unit {unit} did not return to its prior state"
            )),
            Err(error) => errors.push(format!(
                "verify restored workstation user unit {unit}: {error}"
            )),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn complete_reconcile_with_unit_restore<T>(
    reconcile_result: Result<T, String>,
    restore: impl FnOnce() -> Result<(), String>,
) -> Result<T, String> {
    match reconcile_result {
        Ok(value) => Ok(value),
        Err(error) => match restore() {
            Ok(()) => Err(format!(
                "{error}; previously active workstation user units were restored"
            )),
            Err(restore_error) => Err(format!(
                "{error}; failed to restore previously active workstation user units: {restore_error}"
            )),
        },
    }
}

fn fail_with_user_unit_restoration(
    error: &str,
    json: bool,
    paths: &InstallPaths,
    quiesced: Option<&QuiescedUserUnits>,
) -> ! {
    let restored_error = match quiesced {
        Some(quiesced) => {
            complete_reconcile_with_unit_restore::<()>(Err(error.to_string()), || {
                restore_previously_active_user_units(paths, &paths.root, &[], quiesced)
            })
            .unwrap_err()
        }
        None => error.to_string(),
    };
    fail(&restored_error, json)
}

fn verify_final_doctors(
    paths: &InstallPaths,
    support_root: &Path,
    command_env: &[(String, String)],
    expected_upgrade: Option<&crate::runtime_adoption::UpgradeTransaction>,
    transitional_source_sessions: &[String],
) -> Result<(), String> {
    for (label, args, readiness_pointer) in [
        (
            "install doctor",
            vec!["install", "doctor", "--json"],
            "/success",
        ),
        (
            "remote-view doctor",
            vec!["doctor", "remote-view", "--json"],
            "/data/remoteControl/ready",
        ),
    ] {
        if native_workstation() && label == "remote-view doctor" {
            // The native provider and authority have their own read-only gates;
            // this historical doctor inspects the RDP route pool.
            continue;
        }
        let attempts = if expected_upgrade.is_some() {
            POST_COMMIT_DOCTOR_ATTEMPTS
        } else {
            1
        };
        // A retained generation can be slower than the release candidate.
        let timeout = if expected_upgrade.is_some() && label == "install doctor" {
            POST_COMMIT_INSTALL_DOCTOR_TIMEOUT
        } else {
            std::time::Duration::from_secs(45)
        };
        let mut last_failure = None;
        for attempt in 0..attempts {
            let output = run_final_doctor_observed_with_timeout(
                paths
                    .binary
                    .to_str()
                    .ok_or_else(|| "invalid installed agent-browser path".to_string())?,
                &args,
                support_root,
                command_env,
                timeout,
            )?;
            let payload: Value = serde_json::from_slice(&output.stdout)
                .map_err(|error| format!("{label} JSON parse failed: {error}"))?;
            let ready = if label == "install doctor" {
                expected_upgrade.map_or_else(
                    || install_doctor_reports_workstation_ready(&payload),
                    |transaction| {
                        install_doctor_reports_expected_upgrade_ready(
                            &payload,
                            transaction,
                            transitional_source_sessions,
                        )
                    },
                )
            } else if let Some(transaction) = expected_upgrade {
                output.status.success()
                    && remote_view_doctor_reports_expected_upgrade_ready(
                        &payload,
                        transaction,
                        transitional_source_sessions,
                    )
            } else {
                final_doctor_reports_ready(
                    label,
                    &payload,
                    output.status.success(),
                    readiness_pointer,
                )
            };
            if ready {
                last_failure = None;
                break;
            }
            let evidence = expected_upgrade
                .map(|transaction| expected_upgrade_doctor_diagnostics(&payload, transaction))
                .unwrap_or_else(|| "not_applicable".to_string());
            last_failure = Some((
                output.status.to_string(),
                doctor_issue_codes(&payload),
                evidence,
            ));
            if attempt + 1 < attempts {
                std::thread::sleep(POST_COMMIT_DOCTOR_RETRY_INTERVAL);
            }
        }
        if let Some((status, issue_codes, evidence)) = last_failure {
            return Err(format!(
                "{label} did not report ready after {attempts} attempt(s) (status {status}; issueCodes={issue_codes}; transitionEvidence={evidence})"
            ));
        }
    }
    Ok(())
}

fn expected_upgrade_doctor_diagnostics(
    payload: &Value,
    expected: &crate::runtime_adoption::UpgradeTransaction,
) -> String {
    let data = payload.get("data").unwrap_or(&Value::Null);
    let upgrade = data
        .pointer("/liveDashboardRuntime/workstationUpgrade")
        .unwrap_or(&Value::Null);
    let transaction_issue_count = data
        .get("issues")
        .and_then(Value::as_array)
        .map(|issues| {
            issues
                .iter()
                .filter(|issue| {
                    issue.get("code").and_then(Value::as_str)
                        == Some("workstation_upgrade_transaction_not_terminal")
                })
                .count()
        })
        .unwrap_or(0);
    format!(
        "transactionIdMatch={},state={:?},selectedMatch={},transactionIssueCount={},dashboardTransition={},supervisorTransition={},runtimeHostTransition={}",
        upgrade
            .pointer("/latestTransaction/transactionId")
            .and_then(Value::as_str)
            == Some(expected.transaction_id.as_str()),
        upgrade
            .pointer("/latestTransaction/state")
            .and_then(Value::as_str),
        upgrade.get("selectedGenerationId").and_then(Value::as_str)
            == Some(expected.candidate_generation_id.as_str()),
        transaction_issue_count,
        expected_upgrade_shadow_dashboard_transition_ready(upgrade, expected),
        expected_upgrade_supervisor_transition_ready(data, expected),
        expected_upgrade_runtime_host_transition_ready(data, expected),
    )
}

fn doctor_issue_codes(payload: &Value) -> String {
    let issues = payload
        .pointer("/data/issues")
        .or_else(|| payload.pointer("/data/install/data/issues"))
        .and_then(Value::as_array);
    let mut codes = issues
        .into_iter()
        .flatten()
        .filter_map(|issue| issue.get("code").and_then(Value::as_str))
        .map(str::to_string)
        .collect::<Vec<_>>();
    codes.sort();
    codes.dedup();
    if codes.is_empty() {
        "none".to_string()
    } else {
        codes.join(",")
    }
}

fn final_doctor_reports_ready(
    label: &str,
    payload: &Value,
    command_succeeded: bool,
    readiness_pointer: &str,
) -> bool {
    if label == "install doctor" {
        install_doctor_reports_workstation_ready(payload)
    } else {
        command_succeeded
            && payload.pointer(readiness_pointer).and_then(Value::as_bool) == Some(true)
    }
}

/// Accepts a globally degraded install doctor only when every reported issue
/// is known not to affect workstation route readiness. Duplicate profile
/// pressure remains visible to operators, while an inactive optional session
/// supervisor may retain stale executable provenance without taking the
/// dashboard, RDP route, or Guacamole interlock down. Active supervisor drift
/// and every other doctor issue remain blocking.
fn install_doctor_reports_workstation_ready(payload: &Value) -> bool {
    if payload.get("success").and_then(Value::as_bool) == Some(true) {
        return true;
    }

    let Some(data) = payload.get("data") else {
        return false;
    };
    let Some(issues) = data.get("issues").and_then(Value::as_array) else {
        return false;
    };
    if issues.is_empty() {
        return false;
    }

    install_doctor_issues_are_advisory(data, issues)
}

fn install_doctor_issues_are_advisory(data: &Value, issues: &[Value]) -> bool {
    let session_supervisors = data.get("sessionSupervisors").unwrap_or(&Value::Null);
    let inactive_supervisors = session_supervisors
        .get("sessions")
        .and_then(Value::as_array)
        .is_some_and(|sessions| {
            sessions.iter().all(|session| {
                session.get("activeState").and_then(Value::as_str) == Some("inactive")
            })
        });
    let supervisor_issues = session_supervisors
        .get("issues")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    issues.iter().all(|issue| {
        let code = issue.get("code").and_then(Value::as_str);
        code == Some("service_duplicate_profile_pressure")
            || issue.get("code").and_then(Value::as_str)
                == Some("active_runtime_manual_preservation")
            || matches!(
                code,
                Some("profile_lease_legacy_principal_unproven")
                    | Some("profile_lease_owner_generation_or_binding_mismatch")
            )
            || (issue.get("severity").and_then(Value::as_str) == Some("warning")
                && code.is_some_and(|code| code.starts_with("profile_lease_")))
            || (inactive_supervisors && supervisor_issues.contains(issue))
    })
}

/// During the transaction's own post-commit validation, install doctor must
/// may report its active transaction as an advisory. Consume component evidence when
/// the only additional blockers are the exact expected transaction at the
/// exact `post_commit_validating` revision, the runtime monitor startup gap
/// created by this installer quiescing and reactivating its units, and
/// reviewed external process pressure when the service proves that it has no
/// GC candidates. This does not weaken ordinary doctor.
fn install_doctor_reports_expected_upgrade_ready(
    payload: &Value,
    expected: &crate::runtime_adoption::UpgradeTransaction,
    transitional_source_sessions: &[String],
) -> bool {
    let Some(data) = payload.get("data") else {
        return false;
    };
    let upgrade = data
        .pointer("/liveDashboardRuntime/workstationUpgrade")
        .unwrap_or(&Value::Null);
    let exact_upgrade_projection = upgrade
        .pointer("/latestTransaction/transactionId")
        .and_then(Value::as_str)
        == Some(expected.transaction_id.as_str())
        && upgrade
            .pointer("/latestTransaction/state")
            .and_then(Value::as_str)
            == Some("post_commit_validating")
        && upgrade.get("selectedGenerationId").and_then(Value::as_str)
            == Some(expected.candidate_generation_id.as_str());

    let Some(issues) = data.get("issues").and_then(Value::as_array) else {
        return false;
    };
    let transaction_issue_count = issues
        .iter()
        .filter(|issue| {
            issue.get("code").and_then(Value::as_str)
                == Some("workstation_upgrade_transaction_not_terminal")
        })
        .count();
    let shadow_dashboard_transition_ready =
        expected_upgrade_shadow_dashboard_transition_ready(upgrade, expected);
    let supervisor_transition_ready = expected_upgrade_supervisor_transition_ready(data, expected);
    let runtime_host_transition_ready =
        expected_upgrade_runtime_host_transition_ready(data, expected);
    let upgrade_projection_absent = upgrade
        .pointer("/latestTransaction/transactionId")
        .and_then(Value::as_str)
        .is_none()
        && upgrade
            .pointer("/latestTransaction/state")
            .and_then(Value::as_str)
            .is_none()
        && upgrade
            .get("selectedGenerationId")
            .and_then(Value::as_str)
            .is_none();
    let quiesced_projection_compatible =
        upgrade_projection_absent && transaction_issue_count == 0 && supervisor_transition_ready;
    if !exact_upgrade_projection && !quiesced_projection_compatible {
        return false;
    }
    if quiesced_projection_compatible {
        return issues.iter().all(|issue| {
            matches!(
                issue.get("code").and_then(Value::as_str),
                Some("executable_drift")
                    | Some("runtime_monitor_not_ready")
                    | Some("profile_lease_legacy_principal_unproven")
                    | Some("profile_lease_owner_generation_or_binding_mismatch")
            )
        });
    }
    let remaining_issues = issues
        .iter()
        .filter(|issue| {
            let code = issue.get("code").and_then(Value::as_str);
            if code == Some("workstation_upgrade_transaction_not_terminal") {
                return false;
            }
            if code == Some("runtime_monitor_not_ready") {
                return false;
            }
            if code == Some("dashboard_operator_journey_not_ready")
                || code == Some("workstation_upgrade_readiness_not_ready")
            {
                return false;
            }
            if code == Some("runtime_pressure_ownership_unknown")
                && expected_upgrade_runtime_pressure_is_review_only(data)
            {
                return false;
            }
            if code == Some("dashboard_runtime_stale_or_unreadable")
                && shadow_dashboard_transition_ready
            {
                return false;
            }
            if code == Some("executable_drift")
                && (supervisor_transition_ready || runtime_host_transition_ready)
            {
                return false;
            }
            if runtime_host_transition_ready
                && (code == Some("daemon_socket_multiple_listeners")
                    || code
                        == Some("runtime_multiplicity_convergence_window_multiplicity_exceeded")
                    || (code == Some("active_runtime_stale_executable")
                        && issue.get("session").and_then(Value::as_str) == Some("runtime-host")))
            {
                return false;
            }
            !(code == Some("active_runtime_stale_executable")
                && issue
                    .get("session")
                    .and_then(Value::as_str)
                    .is_some_and(|session| {
                        transitional_source_sessions
                            .iter()
                            .any(|expected| expected == session)
                    }))
        })
        .cloned()
        .collect::<Vec<_>>();
    transaction_issue_count <= 1 && install_doctor_issues_are_advisory(data, &remaining_issues)
}

fn expected_upgrade_runtime_host_transition_ready(
    data: &Value,
    expected: &crate::runtime_adoption::UpgradeTransaction,
) -> bool {
    let recorded_candidate_absent = expected
        .runtime_host_convergence
        .as_ref()
        .and_then(|convergence| convergence.candidate_host.as_ref())
        .is_some_and(|candidate| {
            matches!(
                crate::process_identity::observe_process(candidate.pid),
                crate::process_identity::ProcessObservation::Missing
            )
        });
    expected_upgrade_runtime_host_transition_ready_with(data, expected, recorded_candidate_absent)
}

fn expected_upgrade_runtime_host_transition_ready_with(
    data: &Value,
    expected: &crate::runtime_adoption::UpgradeTransaction,
    recorded_candidate_absent: bool,
) -> bool {
    let Some(convergence) = expected.runtime_host_convergence.as_ref() else {
        return false;
    };
    let (Some(old), Some(candidate)) = (
        convergence.old_host.as_ref(),
        convergence.candidate_host.as_ref(),
    ) else {
        return false;
    };
    if candidate.generation_id != expected.candidate_generation_id
        || expected.old_generation_id.as_deref() != Some(old.generation_id.as_str())
    {
        return false;
    }
    let multiplicity = data.get("runtimeMultiplicity").unwrap_or(&Value::Null);
    if multiplicity
        .get("selectedGenerationId")
        .and_then(Value::as_str)
        != Some(expected.candidate_generation_id.as_str())
        || multiplicity
            .pointer("/convergenceWindow/active")
            .and_then(Value::as_bool)
            != Some(true)
        || multiplicity
            .pointer("/convergenceWindow/transactionId")
            .and_then(Value::as_str)
            != Some(expected.transaction_id.as_str())
    {
        return false;
    }
    let Some(hosts) = multiplicity.get("runtimeHosts").and_then(Value::as_array) else {
        return false;
    };
    let exact_host =
        |host: &Value, expected_host: &crate::runtime_adoption::RuntimeHostIdentityEvidence| {
            host.get("pid").and_then(Value::as_u64) == Some(u64::from(expected_host.pid))
                && host.get("generationId").and_then(Value::as_str)
                    == Some(expected_host.generation_id.as_str())
                && host.get("processStartToken").and_then(Value::as_str)
                    == Some(expected_host.process_start_token.as_str())
                && host.get("binarySha256").and_then(Value::as_str)
                    == Some(expected_host.binary_sha256.as_str())
                && host.get("socketIdentity").and_then(Value::as_str)
                    == Some(expected_host.socket_identity.as_str())
        };
    let exact_candidate = hosts.iter().find(|host| exact_host(host, candidate));
    let replacement_candidate = if exact_candidate.is_none()
        && candidate.generation_id == expected.candidate_generation_id
        && candidate.binary_sha256 == expected.candidate_binary_sha256
        && recorded_candidate_absent
    {
        let expected_socket = candidate_runtime_host_socket_dir(&expected.transaction_id)
            .ok()
            .map(|directory| directory.join("runtime-host.sock"));
        let listeners = data
            .pointer("/daemonListenerInventory/listeners")
            .and_then(Value::as_array);
        let replacements = hosts
            .iter()
            .filter(|host| {
                let pid = host
                    .get("pid")
                    .and_then(Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok());
                pid.is_some_and(|pid| pid != candidate.pid && pid != old.pid)
                    && host.get("generationId").and_then(Value::as_str)
                        == Some(expected.candidate_generation_id.as_str())
                    && host.get("binarySha256").and_then(Value::as_str)
                        == Some(expected.candidate_binary_sha256.as_str())
                    && host
                        .get("processStartToken")
                        .and_then(Value::as_str)
                        .is_some_and(|value| !value.trim().is_empty())
                    && host
                        .get("socketIdentity")
                        .and_then(Value::as_str)
                        .is_some_and(|value| !value.trim().is_empty())
                    && listeners.is_some_and(|listeners| {
                        listeners.iter().any(|listener| {
                            listener.get("pid").and_then(Value::as_u64)
                                == host.get("pid").and_then(Value::as_u64)
                                && listener.get("binarySha256").and_then(Value::as_str)
                                    == host.get("binarySha256").and_then(Value::as_str)
                                && listener.get("processStartToken").and_then(Value::as_str)
                                    == host.get("processStartToken").and_then(Value::as_str)
                                && listener.get("socketIdentity").and_then(Value::as_str)
                                    == host.get("socketIdentity").and_then(Value::as_str)
                                && expected_socket.as_deref().is_some_and(|expected_socket| {
                                    listener
                                        .get("socketPath")
                                        .and_then(Value::as_str)
                                        .is_some_and(|path| Path::new(path) == expected_socket)
                                })
                        })
                    })
            })
            .collect::<Vec<_>>();
        (replacements.len() == 1).then(|| replacements[0])
    } else {
        None
    };
    let Some(effective_candidate) = exact_candidate.or(replacement_candidate) else {
        return false;
    };
    let Some(effective_candidate_pid) = effective_candidate
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
    else {
        return false;
    };
    let mut additional_source_hosts = Vec::new();
    for identity in expected
        .runtime_handoffs
        .iter()
        .filter(|handoff| {
            handoff.committed && !handoff.source_finalized && handoff.source_runtime_host
        })
        .filter_map(|handoff| handoff.source_process_identity.as_ref())
        .filter(|identity| identity.pid != old.pid && identity.pid != effective_candidate_pid)
    {
        if !additional_source_hosts.iter().any(
            |existing: &&crate::process_identity::RecordedProcessIdentity| {
                existing.pid == identity.pid && existing.start_token == identity.start_token
            },
        ) {
            additional_source_hosts.push(identity);
        }
    }
    let expected_host_count = 2 + additional_source_hosts.len();
    let exact_additional_host =
        |host: &Value, identity: &crate::process_identity::RecordedProcessIdentity| {
            host.get("pid").and_then(Value::as_u64) == Some(u64::from(identity.pid))
                && host.get("processStartToken").and_then(Value::as_str)
                    == Some(identity.start_token.as_str())
        };
    if hosts.len() != expected_host_count
        || !hosts.iter().any(|host| exact_host(host, old))
        || additional_source_hosts.iter().any(|identity| {
            !hosts
                .iter()
                .any(|host| exact_additional_host(host, identity))
        })
    {
        return false;
    }
    let Some(listeners) = data
        .pointer("/daemonListenerInventory/listeners")
        .and_then(Value::as_array)
    else {
        return false;
    };
    let listener_pid = |listener: &Value, pid: u32| {
        listener.get("pid").and_then(Value::as_u64) == Some(u64::from(pid))
    };
    listeners.len() == expected_host_count
        && listeners
            .iter()
            .any(|listener| listener_pid(listener, old.pid))
        && listeners
            .iter()
            .any(|listener| listener_pid(listener, effective_candidate_pid))
        && additional_source_hosts.iter().all(|identity| {
            listeners
                .iter()
                .any(|listener| listener_pid(listener, identity.pid))
        })
}

fn expected_upgrade_supervisor_transition_ready(
    data: &Value,
    expected: &crate::runtime_adoption::UpgradeTransaction,
) -> bool {
    let Some(old_generation) = expected.old_generation_id.as_deref() else {
        return false;
    };
    let expected_suffix = format!("/generations/{old_generation}/bin/agent-browser");
    let supervisors = data
        .pointer("/sessionSupervisors/sessions")
        .and_then(Value::as_array);
    let supervisor_issues = data
        .pointer("/sessionSupervisors/issues")
        .and_then(Value::as_array);
    let runtime_hosts = data
        .pointer("/runtimeMultiplicity/runtimeHosts")
        .and_then(Value::as_array);
    supervisors.is_some_and(|sessions| {
        sessions.is_empty()
            || sessions.iter().all(|session| {
                session
                    .pointer("/manifest/executablePath")
                    .and_then(Value::as_str)
                    .is_some_and(|path| path.ends_with(&expected_suffix))
            })
    }) && supervisor_issues.is_some_and(|issues| {
        issues
            .iter()
            .all(|issue| issue.get("code").and_then(Value::as_str) == Some("executable_drift"))
    }) && runtime_hosts.is_some_and(|hosts| {
        hosts.len() == 1
            && hosts[0].get("generationId").and_then(Value::as_str)
                == Some(expected.candidate_generation_id.as_str())
    }) && data
        .pointer("/runtimeMultiplicity/legacyDaemons")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
}

fn expected_upgrade_runtime_pressure_is_review_only(data: &Value) -> bool {
    let resources = data.get("serviceResources").unwrap_or(&Value::Null);
    resources.get("available").and_then(Value::as_bool) == Some(true)
        && resources.get("candidateCount").and_then(Value::as_u64) == Some(0)
        && resources
            .get("readinessImpactingCandidates")
            .and_then(Value::as_u64)
            == Some(0)
}

fn expected_upgrade_shadow_dashboard_transition_ready(
    upgrade: &Value,
    expected: &crate::runtime_adoption::UpgradeTransaction,
) -> bool {
    let Some(ingress) = upgrade.get("dashboardIngress") else {
        return false;
    };
    ingress
        .get("dashboardIngressReady")
        .and_then(Value::as_bool)
        == Some(true)
        && ingress
            .pointer("/selectedBackend/generationId")
            .and_then(Value::as_str)
            == Some(expected.candidate_generation_id.as_str())
}

/// Remote-view doctor derives `remoteControl.ready` from install-doctor
/// readiness plus its route, gateway, display, and launch axes. During the
/// reversible handoff window, accept only the exact embedded transaction-aware
/// install result while every independent remote-control axis is already true.
fn remote_view_doctor_reports_expected_upgrade_ready(
    payload: &Value,
    expected: &crate::runtime_adoption::UpgradeTransaction,
    transitional_source_sessions: &[String],
) -> bool {
    let Some(install) = payload.pointer("/data/install/data") else {
        return false;
    };
    if !install_doctor_reports_expected_upgrade_ready(
        install,
        expected,
        transitional_source_sessions,
    ) {
        return false;
    }
    let Some(remote_control) = payload.pointer("/data/remoteControl") else {
        return false;
    };
    [
        "rdpGatewayReady",
        "privateDisplayAllocatorReady",
        "routePoolReady",
        "routeUrlReady",
        "routeDisplayReady",
        "routeDisplayAccessReady",
        "browserLaunchReady",
    ]
    .iter()
    .all(|axis| remote_control.get(*axis).and_then(Value::as_bool) == Some(true))
}

fn write_private_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(display_io("create receipt directory", parent))?;
        set_private_directory(parent)?;
    }
    let body = serde_json::to_vec_pretty(value)
        .map_err(|error| format!("Unable to serialize workstation receipt: {error}"))?;
    fs::write(path, body).map_err(display_io("write workstation receipt", path))?;
    set_private_file(path)
}

const MAX_RUNTIME_CENSUS_ROUNDS: usize = 8;

fn collect_stable_runtime_census_with(
    mut collect_round: impl FnMut() -> Result<crate::runtime_adoption::RuntimeCensusRound, String>,
) -> Result<crate::runtime_adoption::StableRuntimeCensus, String> {
    use crate::runtime_adoption::build_stable_runtime_census;

    let mut previous = collect_round()?;
    let mut latest = None;
    for _ in 1..MAX_RUNTIME_CENSUS_ROUNDS {
        let current = collect_round()?;
        let census = build_stable_runtime_census(&previous, &current)?;
        let changed_during_classification = census.records.iter().any(|record| {
            record
                .reason_codes
                .iter()
                .any(|reason| reason == "census_changed_during_classification")
        });
        if !changed_during_classification {
            return Ok(census);
        }
        previous = current;
        latest = Some(census);
    }
    latest.ok_or_else(|| "runtime census did not collect two rounds".to_string())
}

pub(crate) fn collect_stable_host_runtime_census(
) -> Result<crate::runtime_adoption::StableRuntimeCensus, String> {
    collect_stable_runtime_census_with(crate::runtime_adoption::collect_host_runtime_census_round)
}

#[cfg(test)]
fn require_stable_runtime_census_with(
    root: &Path,
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    mut collect_round: impl FnMut() -> Result<crate::runtime_adoption::RuntimeCensusRound, String>,
) -> Result<PathBuf, String> {
    use crate::runtime_adoption::{
        persist_runtime_census, UpgradeCheckpoint, UpgradeTransaction, UpgradeTransactionState,
        RUNTIME_ADOPTION_SCHEMA_VERSION,
    };

    let current_exe = env::current_exe()
        .map_err(|error| format!("Unable to resolve candidate executable: {error}"))?;
    let binary_sha256 = workstation_file_sha256(&current_exe)?;
    let rendered_units = render_units(
        &paths.binary.display().to_string(),
        &paths.current_selector.join("support"),
        &paths.guacamole_secret_file,
        args.dashboard_port,
    );
    let support_manifest = render_manifest(args, &binary_sha256, &rendered_units);
    let support_manifest_sha256 = workstation_bytes_sha256(support_manifest.as_bytes());
    let candidate_generation_id = format!(
        "{}-{}-{}",
        env!("CARGO_PKG_VERSION"),
        &binary_sha256[..12],
        &support_manifest_sha256[..12]
    );
    let transaction_id = format!("upgrade-{}", uuid::Uuid::new_v4());
    let transaction_path = root
        .join(".agent-browser/runtime-adoption/transactions")
        .join(format!("{transaction_id}.json"));
    let recorded_at = runtime_adoption_timestamp();
    let mut transaction = UpgradeTransaction {
        schema_version: RUNTIME_ADOPTION_SCHEMA_VERSION.to_string(),
        transaction_id,
        requested_by: "workstation-installer".to_string(),
        old_generation_id: selected_generation_id(paths),
        candidate_generation_id,
        candidate_binary_sha256: binary_sha256,
        candidate_support_manifest_sha256: support_manifest_sha256,
        runtime_census_digest: None,
        runtime_migrations: Vec::new(),
        runtime_handoffs: Vec::new(),
        runtime_host_convergence: None,
        service_state_migration: None,
        state: UpgradeTransactionState::Planned,
        revision: 0,
        checkpoints: vec![UpgradeCheckpoint {
            name: "census_planned".to_string(),
            transaction_revision: 0,
            recorded_at: recorded_at.clone(),
        }],
        dashboard_validation_summary: None,
        presentation_validation_summary: None,
        terminal_result: None,
        stop_reason: None,
        successor_fields: std::collections::BTreeMap::new(),
    };

    let census_result = collect_stable_runtime_census_with(&mut collect_round);
    let census = match census_result {
        Ok(census) => census,
        Err(error) => unknown_runtime_census(&error),
    };
    persist_runtime_census(&mut transaction, &census, &recorded_at);
    write_private_json_atomic(&transaction_path, &transaction)?;
    Ok(transaction_path)
}

fn selected_generation_id(paths: &InstallPaths) -> Option<String> {
    fs::read_link(&paths.current_selector)
        .ok()
        .and_then(|target| {
            target
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
        })
}

fn runtime_adoption_timestamp() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "timestamp-unavailable".to_string())
}

fn write_private_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(display_io("create receipt directory", parent))?;
        set_private_directory(parent)?;
    }
    let staged = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
    let body = serde_json::to_vec_pretty(value)
        .map_err(|error| format!("Unable to serialize runtime adoption transaction: {error}"))?;
    fs::write(&staged, body).map_err(display_io("stage runtime adoption transaction", &staged))?;
    set_private_file(&staged)?;
    fs::rename(&staged, path).map_err(display_io("commit runtime adoption transaction", path))
}

fn write_private_bytes_atomic(path: &Path, body: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(display_io("create private artifact directory", parent))?;
        set_private_directory(parent)?;
    }
    let staged = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
    fs::write(&staged, body).map_err(display_io("stage private artifact", &staged))?;
    set_private_file(&staged)?;
    fs::rename(&staged, path).map_err(display_io("commit private artifact", path))
}

fn prepare_service_state_migration_transaction(
    root: &Path,
    transaction_path: &Path,
    transaction: &mut crate::runtime_adoption::UpgradeTransaction,
) -> Result<(), String> {
    use crate::native::service_state_migration::{
        stage_service_state_migration, ServiceStateMigrationStatus,
    };
    use crate::runtime_adoption::UpgradeServiceStateMigration;

    let state_path = root.join(".agent-browser/service/state.json");
    let selected = state_path.is_dir();
    let authoritative_state_existed = selected || state_path.is_file();
    let original = match crate::native::service_state_source::read_document(&state_path)
        .map(String::into_bytes)
    {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => b"{}\n".to_vec(),
        Err(error) => {
            return Err(format!(
                "service_state_migration_read_failed:{}:{error}",
                state_path.display()
            ))
        }
    };
    let raw = std::str::from_utf8(&original)
        .map_err(|error| format!("service_state_migration_utf8_invalid:{error}"))?;
    let staged = stage_service_state_migration(raw)?;
    if selected && staged.plan.status != ServiceStateMigrationStatus::NotRequired {
        return Err("sqlite_service_state_schema_upgrade_required".into());
    }
    let artifact_dir = root.join(".agent-browser/runtime-adoption/transaction-artifacts");
    let snapshot_path =
        artifact_dir.join(format!("{}.state.before.json", transaction.transaction_id));
    let staged_path = artifact_dir.join(format!(
        "{}.state.candidate.json",
        transaction.transaction_id
    ));
    let receipt_path = artifact_dir.join(format!(
        "{}.state.migration-receipt.json",
        transaction.transaction_id
    ));
    write_private_bytes_atomic(&snapshot_path, &original)?;
    write_private_bytes_atomic(&staged_path, &staged.bytes)?;
    transaction.service_state_migration = Some(UpgradeServiceStateMigration {
        schema_version: "agent-browser.upgrade-service-state-migration.v1".to_string(),
        source_state_schema: staged.plan.source_state_schema,
        target_state_schema: staged.plan.target_state_schema.to_string(),
        source_profile_lease_schema: staged.plan.source_profile_lease_schema,
        target_profile_lease_schema: staged.plan.target_profile_lease_schema.to_string(),
        status: match staged.plan.status {
            ServiceStateMigrationStatus::NotRequired => "staged_validated_no_change",
            ServiceStateMigrationStatus::Required => "staged_validated_forward",
            ServiceStateMigrationStatus::BlockedNewerSchema => "blocked_newer_schema",
            ServiceStateMigrationStatus::BlockedInvariant => "blocked_invariant",
        }
        .to_string(),
        authoritative_state_path: state_path.display().to_string(),
        authoritative_state_existed,
        snapshot_path: Some(snapshot_path.display().to_string()),
        snapshot_sha256: Some(workstation_bytes_sha256(&original)),
        staged_path: Some(staged_path.display().to_string()),
        staged_sha256: Some(workstation_bytes_sha256(&staged.bytes)),
        committed: false,
        rollback_ready: true,
        old_reader_compatible: staged.plan.old_reader_compatible,
        summary: serde_json::to_value(&staged.summary)
            .map_err(|error| format!("service_state_migration_summary_serialize_failed:{error}"))?,
        contamination_report: staged.contamination_report,
        backup_locator: Some(snapshot_path.display().to_string()),
        restore_procedure: "Inspect this exact install transaction, then invoke install transactions rollback with its current revision, candidate generation, and census digest.".to_string(),
        receipt_path: Some(receipt_path.display().to_string()),
        successor_fields: std::collections::BTreeMap::new(),
    });
    persist_upgrade_transition(
        transaction_path,
        transaction,
        crate::runtime_adoption::UpgradeTransactionState::StateSnapshotCreated,
        "state_snapshot_created",
    )?;
    inject_failure("state-migration-snapshot-created")?;
    persist_upgrade_transition(
        transaction_path,
        transaction,
        crate::runtime_adoption::UpgradeTransactionState::StateMigrationStaged,
        "state_migration_staged",
    )?;
    inject_failure("state-migration-staged")?;
    persist_upgrade_transition(
        transaction_path,
        transaction,
        crate::runtime_adoption::UpgradeTransactionState::StateMigrationValidated,
        "state_migration_validated",
    )?;
    inject_failure("state-migration-validated")?;
    Ok(())
}

#[cfg(test)]
fn refresh_service_state_migration_after_full_shutdown(
    transaction_path: &Path,
    transaction: &mut crate::runtime_adoption::UpgradeTransaction,
) -> Result<(), String> {
    let refresh = prepare_service_state_migration_after_full_shutdown(transaction)?;
    commit_service_state_migration_after_full_shutdown(transaction_path, transaction, refresh)
}

struct PreparedFullShutdownServiceStateRefresh {
    migration: crate::runtime_adoption::UpgradeServiceStateMigration,
    writes: Vec<(PathBuf, Vec<u8>)>,
}

fn prepare_service_state_migration_after_full_shutdown(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Result<PreparedFullShutdownServiceStateRefresh, String> {
    use crate::native::service_state_migration::{
        stage_service_state_migration, ServiceStateMigrationStatus,
    };

    let Some(mut migration) = transaction.service_state_migration.clone() else {
        return Err("runtime_replacement_service_state_migration_missing".to_string());
    };
    if migration.status == "staged_validated_no_change" {
        migration.successor_fields.insert(
            "runtimeReplacementBaseline".to_string(),
            Value::String("live_state_preserved_no_change".to_string()),
        );
        return Ok(PreparedFullShutdownServiceStateRefresh {
            migration,
            writes: Vec::new(),
        });
    }
    let state_path = PathBuf::from(&migration.authoritative_state_path);
    let current = match fs::read(&state_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => b"{}\n".to_vec(),
        Err(error) => {
            return Err(format!(
                "runtime_replacement_service_state_read_failed:{error}"
            ))
        }
    };
    let raw = std::str::from_utf8(&current)
        .map_err(|error| format!("runtime_replacement_service_state_utf8_invalid:{error}"))?;
    let staged = stage_service_state_migration(raw)?;
    if matches!(
        staged.plan.status,
        ServiceStateMigrationStatus::BlockedNewerSchema
            | ServiceStateMigrationStatus::BlockedInvariant
    ) {
        return Err("runtime_replacement_service_state_refresh_blocked".to_string());
    }
    let snapshot_path = PathBuf::from(
        migration
            .snapshot_path
            .as_deref()
            .ok_or_else(|| "runtime_replacement_service_state_snapshot_missing".to_string())?,
    );
    let staged_path = PathBuf::from(
        migration
            .staged_path
            .as_deref()
            .ok_or_else(|| "runtime_replacement_service_state_stage_missing".to_string())?,
    );
    let pre_shutdown_snapshot = snapshot_path.with_extension("pre-full-shutdown.audit.json");
    let mut writes = Vec::new();
    if !pre_shutdown_snapshot.exists() && snapshot_path.is_file() {
        let original = fs::read(&snapshot_path).map_err(display_io(
            "read pre-full-shutdown snapshot",
            &snapshot_path,
        ))?;
        writes.push((pre_shutdown_snapshot.clone(), original));
    }
    writes.push((snapshot_path.clone(), current.clone()));
    writes.push((staged_path.clone(), staged.bytes.clone()));
    migration.source_state_schema = staged.plan.source_state_schema;
    migration.target_state_schema = staged.plan.target_state_schema.to_string();
    migration.source_profile_lease_schema = staged.plan.source_profile_lease_schema;
    migration.target_profile_lease_schema = staged.plan.target_profile_lease_schema.to_string();
    migration.status = match staged.plan.status {
        ServiceStateMigrationStatus::NotRequired => "staged_validated_no_change",
        ServiceStateMigrationStatus::Required => "staged_validated_forward",
        ServiceStateMigrationStatus::BlockedNewerSchema
        | ServiceStateMigrationStatus::BlockedInvariant => unreachable!(),
    }
    .to_string();
    migration.snapshot_sha256 = Some(workstation_bytes_sha256(&current));
    migration.staged_sha256 = Some(workstation_bytes_sha256(&staged.bytes));
    migration.old_reader_compatible = staged.plan.old_reader_compatible;
    migration.summary = serde_json::to_value(&staged.summary).map_err(|error| {
        format!("runtime_replacement_service_state_summary_serialize_failed:{error}")
    })?;
    migration.contamination_report = staged.contamination_report;
    migration.backup_locator = Some(snapshot_path.display().to_string());
    migration.successor_fields.insert(
        "preFullShutdownAuditSnapshotPath".to_string(),
        Value::String(pre_shutdown_snapshot.display().to_string()),
    );
    migration.successor_fields.insert(
        "runtimeReplacementBaseline".to_string(),
        Value::String("post_full_shutdown".to_string()),
    );
    Ok(PreparedFullShutdownServiceStateRefresh { migration, writes })
}

fn commit_service_state_migration_after_full_shutdown(
    transaction_path: &Path,
    transaction: &mut crate::runtime_adoption::UpgradeTransaction,
    refresh: PreparedFullShutdownServiceStateRefresh,
) -> Result<(), String> {
    for (path, bytes) in refresh.writes {
        write_private_bytes_atomic(&path, &bytes)?;
    }
    transaction.service_state_migration = Some(refresh.migration);
    write_private_json_atomic(transaction_path, transaction)
}

fn commit_prepared_service_state_migration(
    transaction: &mut crate::runtime_adoption::UpgradeTransaction,
) -> Result<(), String> {
    let Some(migration) = transaction.service_state_migration.as_mut() else {
        return Err("service_state_migration_record_missing".to_string());
    };
    if migration.committed {
        return Ok(());
    }
    // A no-change plan has no Service State bytes to commit. Runtime transfer
    // and candidate runtime activity legitimately advance the live
    // state after the snapshot, so treating that evolution as migration drift
    // would make the required acceptance journey self-defeating.
    if migration.status == "staged_validated_no_change" {
        migration.committed = true;
        migration.status = "committed_no_change".to_string();
        migration.rollback_ready = false;
        write_service_state_migration_receipt(migration, "committed_no_change")?;
        return Ok(());
    }
    let state_path = PathBuf::from(&migration.authoritative_state_path);
    let snapshot_path = PathBuf::from(
        migration
            .snapshot_path
            .as_deref()
            .ok_or_else(|| "service_state_migration_snapshot_missing".to_string())?,
    );
    let staged_path = PathBuf::from(
        migration
            .staged_path
            .as_deref()
            .ok_or_else(|| "service_state_migration_stage_missing".to_string())?,
    );
    let current = match fs::read(&state_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => b"{}\n".to_vec(),
        Err(error) => return Err(format!("service_state_migration_cas_read_failed:{error}")),
    };
    if Some(workstation_bytes_sha256(&current)).as_ref() != migration.snapshot_sha256.as_ref() {
        return Err("service_state_migration_authoritative_state_changed".to_string());
    }
    let staged = fs::read(&staged_path).map_err(display_io(
        "read staged Service State migration",
        &staged_path,
    ))?;
    if Some(workstation_bytes_sha256(&staged)).as_ref() != migration.staged_sha256.as_ref() {
        return Err("service_state_migration_staged_digest_changed".to_string());
    }
    inject_failure("state-migration-before-commit")?;
    write_private_bytes_atomic(&state_path, &staged)?;
    migration.committed = true;
    migration.status = "committed".to_string();
    write_service_state_migration_receipt(migration, "committed")?;
    if let Err(error) = inject_failure("state-migration-after-commit") {
        restore_service_state_migration_record(migration)?;
        return Err(error);
    }
    migration.rollback_ready = snapshot_path.is_file();
    Ok(())
}

fn restore_service_state_migration_record(
    migration: &mut crate::runtime_adoption::UpgradeServiceStateMigration,
) -> Result<(), String> {
    if migration.status == "committed_no_change" {
        migration.committed = false;
        migration.status = "staged_validated_no_change".to_string();
        migration.rollback_ready = false;
        write_service_state_migration_receipt(migration, "no_change_restore_not_required")?;
        return Ok(());
    }
    if !migration.committed && migration.status != "committed" {
        return Ok(());
    }
    let state_path = PathBuf::from(&migration.authoritative_state_path);
    if migration.authoritative_state_existed {
        let snapshot_path = PathBuf::from(
            migration
                .snapshot_path
                .as_deref()
                .ok_or_else(|| "service_state_migration_snapshot_missing".to_string())?,
        );
        let original = fs::read(&snapshot_path).map_err(display_io(
            "read Service State migration snapshot",
            &snapshot_path,
        ))?;
        if Some(workstation_bytes_sha256(&original)).as_ref() != migration.snapshot_sha256.as_ref()
        {
            return Err("service_state_migration_snapshot_digest_changed".to_string());
        }
        write_private_bytes_atomic(&state_path, &original)?;
    } else {
        match fs::remove_file(&state_path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("service_state_migration_remove_failed:{error}")),
        }
    }
    migration.committed = false;
    migration.status = "rolled_back".to_string();
    write_service_state_migration_receipt(migration, "rolled_back")?;
    Ok(())
}

fn write_service_state_migration_receipt(
    migration: &crate::runtime_adoption::UpgradeServiceStateMigration,
    terminal_result: &str,
) -> Result<(), String> {
    let Some(path) = migration.receipt_path.as_deref() else {
        return Ok(());
    };
    write_private_json_atomic(
        Path::new(path),
        &serde_json::json!({
            "schemaVersion": "agent-browser.service-state-migration-receipt.v1",
            "terminalResult": terminal_result,
            "sourceStateSchema": migration.source_state_schema,
            "targetStateSchema": migration.target_state_schema,
            "authoritativeStatePath": migration.authoritative_state_path,
            "backupLocator": migration.backup_locator,
            "snapshotSha256": migration.snapshot_sha256,
            "stagedSha256": migration.staged_sha256,
            "summary": migration.summary,
            "contaminationReport": migration.contamination_report,
            "restoreProcedure": migration.restore_procedure,
            "recordedAt": runtime_adoption_timestamp(),
        }),
    )
}

fn candidate_generation_identity(
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
) -> Result<(String, String, String), String> {
    let source = WorkstationPayloadSource::current()?;
    candidate_generation_identity_from_source(paths, args, &source)
}

fn candidate_generation_identity_from_source(
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    source: &WorkstationPayloadSource,
) -> Result<(String, String, String), String> {
    let binary_sha256 = source.verify()?;
    let rendered_units = render_units(
        &paths.binary.display().to_string(),
        &paths.current_selector.join("support"),
        &paths.guacamole_secret_file,
        args.dashboard_port,
    );
    let support_manifest = render_manifest(args, &binary_sha256, &rendered_units);
    let support_manifest_sha256 = workstation_bytes_sha256(support_manifest.as_bytes());
    let generation_id = format!(
        "{}-{}-{}",
        env!("CARGO_PKG_VERSION"),
        &binary_sha256[..12],
        &support_manifest_sha256[..12]
    );
    Ok((generation_id, binary_sha256, support_manifest_sha256))
}

fn new_upgrade_transaction(
    paths: &InstallPaths,
    candidate_generation_id: String,
    candidate_binary_sha256: String,
    candidate_support_manifest_sha256: String,
) -> crate::runtime_adoption::UpgradeTransaction {
    use crate::runtime_adoption::{
        RuntimeHostConvergenceRecord, UpgradeCheckpoint, UpgradeTransaction,
        UpgradeTransactionState, RUNTIME_ADOPTION_SCHEMA_VERSION,
    };

    let recorded_at = runtime_adoption_timestamp();
    let deadline = time::OffsetDateTime::now_utc() + time::Duration::minutes(10);
    let deadline_at = deadline
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "timestamp-unavailable".to_string());
    UpgradeTransaction {
        schema_version: RUNTIME_ADOPTION_SCHEMA_VERSION.to_string(),
        transaction_id: format!("upgrade-{}", uuid::Uuid::new_v4()),
        requested_by: "workstation-installer".to_string(),
        old_generation_id: selected_generation_id(paths),
        candidate_generation_id,
        candidate_binary_sha256,
        candidate_support_manifest_sha256,
        runtime_census_digest: None,
        runtime_migrations: Vec::new(),
        runtime_handoffs: Vec::new(),
        runtime_host_convergence: Some(RuntimeHostConvergenceRecord {
            schema_version: "agent-browser.runtime-host-convergence.v1".to_string(),
            deadline_at,
            deadline_unix_seconds: deadline.unix_timestamp(),
            queue_transfer_policy: "drain_then_commit".to_string(),
            old_host: None,
            candidate_host: None,
            lanes: Vec::new(),
        }),
        service_state_migration: None,
        state: UpgradeTransactionState::Planned,
        revision: 0,
        checkpoints: vec![UpgradeCheckpoint {
            name: "transaction_planned".to_string(),
            transaction_revision: 0,
            recorded_at,
        }],
        dashboard_validation_summary: None,
        presentation_validation_summary: None,
        terminal_result: None,
        stop_reason: None,
        successor_fields: std::collections::BTreeMap::new(),
    }
}

fn record_blocked_upgrade_transaction(
    root: &Path,
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    state: crate::runtime_adoption::UpgradeTransactionState,
    stop_reason: &str,
) -> Result<PathBuf, String> {
    let (generation_id, binary_sha256, support_manifest_sha256) =
        candidate_generation_identity(paths, args)?;
    let mut transaction =
        new_upgrade_transaction(paths, generation_id, binary_sha256, support_manifest_sha256);
    transaction.stop_reason = Some(stop_reason.to_string());
    let path = transaction_path(root, &transaction.transaction_id);
    write_private_json_atomic(&path, &transaction)?;
    persist_upgrade_transition(&path, &mut transaction, state, stop_reason)?;
    Ok(path)
}

#[cfg(test)]
fn record_terminal_zero_effect_upgrade_transaction(
    root: &Path,
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    blocked_state: crate::runtime_adoption::UpgradeTransactionState,
    stop_reason: &str,
) -> Result<PathBuf, String> {
    let path = record_blocked_upgrade_transaction(root, paths, args, blocked_state, stop_reason)?;
    let mut transaction: crate::runtime_adoption::UpgradeTransaction = serde_json::from_slice(
        &fs::read(&path).map_err(display_io("read zero-effect upgrade transaction", &path))?,
    )
    .map_err(|error| format!("Unable to parse zero-effect upgrade transaction: {error}"))?;
    transaction.terminal_result = Some("old_generation_preserved".to_string());
    persist_upgrade_transition(
        &path,
        &mut transaction,
        crate::runtime_adoption::UpgradeTransactionState::FailedPreservedOldGeneration,
        "preflight_rejection_preserved_old_generation",
    )?;
    Ok(path)
}

fn transaction_path(root: &Path, transaction_id: &str) -> PathBuf {
    root.join(".agent-browser/runtime-adoption/transactions")
        .join(format!("{transaction_id}.json"))
}

fn persist_upgrade_transition(
    path: &Path,
    transaction: &mut crate::runtime_adoption::UpgradeTransaction,
    next_state: crate::runtime_adoption::UpgradeTransactionState,
    checkpoint_name: &str,
) -> Result<(), String> {
    let revision = transaction.revision;
    let previous_state = transaction.state;
    let recorded_at = runtime_adoption_timestamp();
    crate::runtime_adoption::transition_upgrade_transaction(
        transaction,
        revision,
        next_state,
        checkpoint_name,
        &recorded_at,
    )?;
    let phase = serde_json::to_value(next_state).unwrap_or(Value::Null);
    let previous_progress = transaction.successor_fields.get("installProgress");
    let phase_start = if previous_state == next_state {
        previous_progress
            .filter(|value| value["phase"] == phase)
            .and_then(|value| value["phaseStartedAt"].as_str())
            .map(str::to_string)
    } else {
        Some(recorded_at.clone())
    };
    transaction.successor_fields.insert(
        "installProgress".into(),
        serde_json::json!({
            "phase": phase, "phaseStartedAt": phase_start,
        }),
    );
    if next_state == crate::runtime_adoption::UpgradeTransactionState::FailedPreservedOldGeneration
        && terminal_transaction_requires_old_reader_projection(transaction)
    {
        persist_full_terminal_transaction_detail(path, transaction)?;
        make_terminal_transaction_old_reader_compatible(transaction);
    }
    write_private_json_atomic(path, transaction)?;
    progress::transaction(transaction);
    Ok(())
}

fn persist_full_terminal_transaction_detail(
    transaction_path: &Path,
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Result<(), String> {
    let artifacts_dir = transaction_path
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| "install_transaction_artifacts_directory_unavailable".to_string())?
        .join("transaction-artifacts");
    write_private_json_atomic(
        &artifacts_dir.join(format!(
            "{}.terminal-detail.json",
            transaction.transaction_id
        )),
        transaction,
    )
}

fn terminal_transaction_requires_old_reader_projection(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> bool {
    !transaction.runtime_handoffs.is_empty()
        || transaction.service_state_migration.is_some()
        || transaction.terminal_result.as_deref() == Some("closed_zero_effect")
}

/// Reduces a successfully rolled-back transaction to the field vocabulary
/// understood by the restored generation. The full candidate record is kept
/// in the private terminal-detail artifact before this projection is written.
fn make_terminal_transaction_old_reader_compatible(
    transaction: &mut crate::runtime_adoption::UpgradeTransaction,
) {
    transaction.runtime_handoffs.clear();
    transaction.service_state_migration = None;
    if transaction.terminal_result.as_deref() == Some("closed_zero_effect") {
        transaction.terminal_result = Some("old_generation_preserved".to_string());
    }
}

/// Repairs terminal records produced before terminal projection was enforced.
/// Active or operator-recovery transactions are never rewritten.
fn normalize_terminal_install_transactions_for_old_reader(
    root: &Path,
) -> Result<Vec<String>, String> {
    use crate::runtime_adoption::{UpgradeCheckpoint, UpgradeTransaction, UpgradeTransactionState};

    let transaction_dir = root.join(".agent-browser/runtime-adoption/transactions");
    let entries = match fs::read_dir(&transaction_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(display_io(
                "read install transaction directory",
                &transaction_dir,
            )(error))
        }
    };
    let mut paths = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("json"))
        .collect::<Vec<_>>();
    paths.sort();
    let mut normalized = Vec::new();
    for path in paths {
        let mut transaction: UpgradeTransaction = serde_json::from_slice(
            &fs::read(&path).map_err(display_io("read install transaction", &path))?,
        )
        .map_err(|error| format!("install_transaction_invalid:{}:{error}", path.display()))?;
        if transaction.state != UpgradeTransactionState::FailedPreservedOldGeneration
            || !terminal_transaction_requires_old_reader_projection(&transaction)
        {
            continue;
        }
        persist_full_terminal_transaction_detail(&path, &transaction)?;
        transaction.revision = transaction
            .revision
            .checked_add(1)
            .ok_or_else(|| "upgrade_transaction_revision_exhausted".to_string())?;
        transaction.checkpoints.push(UpgradeCheckpoint {
            name: "terminal_ledger_old_reader_compatible".to_string(),
            transaction_revision: transaction.revision,
            recorded_at: runtime_adoption_timestamp(),
        });
        make_terminal_transaction_old_reader_compatible(&mut transaction);
        write_private_json_atomic(&path, &transaction)?;
        normalized.push(transaction.transaction_id);
    }
    Ok(normalized)
}

fn begin_runtime_transfer_after_quiescence_with<Quiesce>(
    transaction_path: &Path,
    transaction: &mut crate::runtime_adoption::UpgradeTransaction,
    pre_transfer_quiescence_required: bool,
    quiesce: Quiesce,
) -> Result<(), String>
where
    Quiesce: FnOnce(&crate::runtime_adoption::UpgradeTransaction) -> Result<(), String>,
{
    if pre_transfer_quiescence_required {
        quiesce(transaction)?;
    }
    // Keep the old serialized state readable without reintroducing a global drain.
    persist_upgrade_transition(
        transaction_path,
        transaction,
        crate::runtime_adoption::UpgradeTransactionState::AdmissionDraining,
        "runtime_transfer_preparing",
    )
}

fn pre_drain_quiescence_required(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
    isolated_root: bool,
    full_shutdown: bool,
) -> bool {
    !isolated_root
        && !full_shutdown
        && transaction.runtime_migrations.iter().any(|migration| {
            migration.disposition
                == crate::runtime_adoption::RuntimeDisposition::CooperativeTransfer
        })
}

fn isolated_runtime_census() -> Result<crate::runtime_adoption::StableRuntimeCensus, String> {
    let round = crate::runtime_adoption::collect_runtime_census_round(
        0,
        crate::runtime_adoption::runtime_census_sources()
            .into_iter()
            .map(
                |source| crate::runtime_adoption::RuntimeCensusSourceSnapshot {
                    source,
                    source_revision: "isolated-fixture".to_string(),
                    logical_browser_ids: Vec::new(),
                },
            )
            .collect(),
        Vec::new(),
    )?;
    crate::runtime_adoption::build_stable_runtime_census(&round, &round)
}

#[cfg(test)]
fn prepare_payload_transaction(
    root: &Path,
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    isolated_root: bool,
) -> Result<PreparedPayloadTransaction, String> {
    prepare_payload_transaction_with_replacement(root, paths, args, isolated_root, None)
}

fn prepare_payload_transaction_with_replacement(
    root: &Path,
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    isolated_root: bool,
    runtime_replacement_plan: Option<&RuntimeReplacementPlan>,
) -> Result<PreparedPayloadTransaction, String> {
    let source = WorkstationPayloadSource::current()?;
    prepare_payload_transaction_from_source(
        root,
        paths,
        args,
        isolated_root,
        runtime_replacement_plan,
        &source,
    )
}

fn prepare_payload_transaction_from_source(
    root: &Path,
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    isolated_root: bool,
    runtime_replacement_plan: Option<&RuntimeReplacementPlan>,
    source: &WorkstationPayloadSource,
) -> Result<PreparedPayloadTransaction, String> {
    prepare_payload_transaction_from_source_with_candidate_binding(
        root,
        paths,
        args,
        isolated_root,
        runtime_replacement_plan,
        source,
        None,
    )
}

struct ReviewedCandidateTransactionBindings<'a> {
    artifact: &'a CandidateArtifactTransactionBinding,
    custody: &'a crate::candidate_coordination::CandidateInstallCustody,
}

fn prepare_coordinated_reviewed_candidate_payload_transaction(
    root: &Path,
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    isolated_root: bool,
    runtime_replacement_plan: Option<&RuntimeReplacementPlan>,
    candidate: &ReviewedCandidatePayload,
) -> Result<PreparedPayloadTransaction, String> {
    let coordination = crate::candidate_coordination::CandidateCoordinationStore::production(root);
    let request_id = format!("candidate-install-{}", uuid::Uuid::new_v4());
    let custody = coordination.start_or_join_install(
        &request_id,
        &candidate.binding.candidate_id,
        &candidate.binding.artifact_seal_sha256,
    )?;
    if custody.acquisition_outcome == agent_browser_candidate::CoordinationOutcome::JoinedExisting {
        return Err(format!(
            "candidate_install_joined_existing:{}",
            custody.operation_id
        ));
    }
    prepare_reviewed_candidate_payload_transaction(
        root,
        paths,
        args,
        isolated_root,
        runtime_replacement_plan,
        candidate,
        &custody,
    )
}

#[cfg_attr(not(test), allow(dead_code))]
fn prepare_reviewed_candidate_payload_transaction(
    root: &Path,
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    isolated_root: bool,
    runtime_replacement_plan: Option<&RuntimeReplacementPlan>,
    candidate: &ReviewedCandidatePayload,
    custody: &crate::candidate_coordination::CandidateInstallCustody,
) -> Result<PreparedPayloadTransaction, String> {
    if custody.candidate_id != candidate.binding.candidate_id
        || custody.artifact_id != candidate.binding.artifact_seal_sha256
    {
        return Err("candidate_install_custody_artifact_mismatch".to_string());
    }
    prepare_payload_transaction_from_source_with_candidate_binding(
        root,
        paths,
        args,
        isolated_root,
        runtime_replacement_plan,
        &candidate.source,
        Some(ReviewedCandidateTransactionBindings {
            artifact: &candidate.binding,
            custody,
        }),
    )
}

fn prepare_payload_transaction_from_source_with_candidate_binding(
    root: &Path,
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    isolated_root: bool,
    runtime_replacement_plan: Option<&RuntimeReplacementPlan>,
    source: &WorkstationPayloadSource,
    candidate_bindings: Option<ReviewedCandidateTransactionBindings<'_>>,
) -> Result<PreparedPayloadTransaction, String> {
    use crate::runtime_adoption::{persist_runtime_census, UpgradeTransactionState};

    let (generation_id, binary_sha256, support_manifest_sha256) =
        candidate_generation_identity_from_source(paths, args, source)?;
    let mut transaction =
        new_upgrade_transaction(paths, generation_id, binary_sha256, support_manifest_sha256);
    if let Some(bindings) = candidate_bindings {
        transaction.successor_fields.insert(
            "candidateArtifact".to_string(),
            serde_json::to_value(bindings.artifact)
                .map_err(|error| format!("candidate_artifact_binding_serialize_failed:{error}"))?,
        );
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(bindings.custody)
                .map_err(|error| format!("candidate_install_custody_serialize_failed:{error}"))?,
        );
    }
    match (args.runtime_replacement_policy, runtime_replacement_plan) {
        (RuntimeReplacementPolicy::Preserve, None) => {}
        (RuntimeReplacementPolicy::FullShutdown, Some(plan)) => {
            if plan.policy != RuntimeReplacementPolicy::FullShutdown
                || args
                    .expected_runtime_replacement_plan_digest
                    .as_deref()
                    .is_some_and(|expected| expected != plan.plan_digest)
            {
                return Err("runtime_replacement_prepare_authority_mismatch".to_string());
            }
            crate::runtime_replacement::bind_upgrade_transaction(&mut transaction, plan)?;
            let authorization = crate::runtime_replacement::authorize_reviewed_full_shutdown(
                plan,
                &plan.plan_digest,
                "operator:workstation-install",
                crate::native::service_profile_access_policy::ProfileIdentityAssurance::Operator,
                &[
                    crate::native::service_profile_access_policy::ProfilePermission::LifecycleManage,
                    crate::native::service_profile_access_policy::ProfilePermission::FullShutdown,
                ],
                &runtime_adoption_timestamp(),
            )?;
            crate::runtime_replacement::bind_full_shutdown_authorization(
                &mut transaction,
                plan,
                &authorization,
            )?;
        }
        _ => return Err("runtime_replacement_prepare_plan_missing_or_unexpected".to_string()),
    }
    let transaction_path = transaction_path(root, &transaction.transaction_id);
    write_private_json_atomic(&transaction_path, &transaction)?;

    let staged = match stage_payload_generation_from_source(paths, args, source) {
        Ok(staged) => staged,
        Err(error) => {
            transaction.stop_reason = Some("candidate_staging_failed".to_string());
            let _ = persist_upgrade_transition(
                &transaction_path,
                &mut transaction,
                UpgradeTransactionState::RollbackBeforeCommit,
                "rollback_before_commit",
            );
            transaction.terminal_result = Some("old_generation_preserved".to_string());
            let _ = persist_upgrade_transition(
                &transaction_path,
                &mut transaction,
                UpgradeTransactionState::FailedPreservedOldGeneration,
                "failed_preserved_old_generation",
            );
            return Err(format!(
                "{error}; transaction: {}",
                transaction_path.display()
            ));
        }
    };
    if staged.generation_id != transaction.candidate_generation_id
        || staged.binary_sha256 != transaction.candidate_binary_sha256
        || staged.support_manifest_sha256 != transaction.candidate_support_manifest_sha256
    {
        return Err("candidate_generation_identity_changed_during_staging".to_string());
    }
    persist_upgrade_transition(
        &transaction_path,
        &mut transaction,
        UpgradeTransactionState::CandidateStaged,
        "candidate_staged",
    )?;
    persist_upgrade_transition(
        &transaction_path,
        &mut transaction,
        UpgradeTransactionState::CandidatePreflightReady,
        "candidate_preflight_ready",
    )?;

    if !isolated_root {
        if let Err(error) = reconcile_selected_legacy_daemon_identities(paths) {
            transaction.successor_fields.insert("legacyIdentityObservationWarning".into(), serde_json::json!({
                "advisory": true, "code": "legacy_identity_observation_incomplete", "message": error,
                "remedy": "Inspect current processes and retained profile identities; unproved targets remain untouched.",
            }));
        }
    }

    let census = if isolated_root {
        isolated_runtime_census()
    } else {
        collect_stable_runtime_census_with(
            crate::runtime_adoption::collect_host_runtime_census_round,
        )
    };
    let census = match census {
        Ok(census) => census,
        Err(error) => unknown_runtime_census(&error),
    };
    persist_runtime_census(&mut transaction, &census, &runtime_adoption_timestamp());
    write_private_json_atomic(&transaction_path, &transaction)?;

    if let Err(error) =
        prepare_service_state_migration_transaction(root, &transaction_path, &mut transaction)
    {
        transaction.stop_reason = Some(error.clone());
        if matches!(
            transaction.state,
            UpgradeTransactionState::CensusStable
                | UpgradeTransactionState::StateSnapshotCreated
                | UpgradeTransactionState::StateMigrationStaged
                | UpgradeTransactionState::StateMigrationValidated
        ) {
            let _ = persist_upgrade_transition(
                &transaction_path,
                &mut transaction,
                UpgradeTransactionState::BlockedMigration,
                "blocked_migration",
            );
        }
        write_private_json_atomic(&transaction_path, &transaction)?;
        return Err(format!(
            "service state migration blocked before payload mutation; transaction {}: {error}",
            transaction_path.display()
        ));
    }

    if transaction.old_generation_id.is_none() && legacy_mutable_payload_present(paths) {
        let legacy_generation_id = match migrate_legacy_payload_to_generation(paths) {
            Ok(generation_id) => generation_id,
            Err(error) => {
                transaction.stop_reason = Some("legacy_generation_migration_failed".to_string());
                let _ = persist_upgrade_transition(
                    &transaction_path,
                    &mut transaction,
                    UpgradeTransactionState::RollbackBeforeCommit,
                    "rollback_before_commit",
                );
                transaction.terminal_result = Some("legacy_payload_preserved".to_string());
                let _ = persist_upgrade_transition(
                    &transaction_path,
                    &mut transaction,
                    UpgradeTransactionState::FailedPreservedOldGeneration,
                    "failed_preserved_old_generation",
                );
                return Err(format!(
                    "{error}; transaction: {}",
                    transaction_path.display()
                ));
            }
        };
        transaction.old_generation_id = Some(legacy_generation_id);
        write_private_json_atomic(&transaction_path, &transaction)?;
    }

    Ok(PreparedPayloadTransaction {
        staged,
        transaction_path,
        transaction,
        previous_selector: fs::read_link(&paths.current_selector).ok(),
        runtime_handoffs: Vec::new(),
        dashboard_candidate: None,
    })
}

fn activate_prepared_payload_transaction(
    prepared: &mut PreparedPayloadTransaction,
    paths: &InstallPaths,
    isolated_root: bool,
) -> Result<(), String> {
    crate::runtime_adoption::require_runtime_host_convergence_deadline(&prepared.transaction)?;
    let full_shutdown =
        crate::runtime_replacement::plan_from_upgrade_transaction(&prepared.transaction)?.is_some();
    let pre_drain_quiescence_required =
        pre_drain_quiescence_required(&prepared.transaction, isolated_root, full_shutdown);
    if pre_drain_quiescence_required {
        with_candidate_install_custody(paths, prepared, |_| Ok(()))?;
        quiesce_browserless_shared_runtime_lanes_before_transfer(
            &prepared.transaction,
            paths,
            isolated_root,
        )?;
    }
    publish_runtime_transfer_start(paths, prepared)?;
    complete_runtime_transfer_phase(prepared, paths, isolated_root)?;
    complete_presentation_rebind_phase(paths, prepared)
}

fn publish_runtime_transfer_start(
    paths: &InstallPaths,
    prepared: &mut PreparedPayloadTransaction,
) -> Result<(), String> {
    use crate::runtime_adoption::UpgradeTransactionState;

    with_candidate_install_custody(paths, prepared, |prepared| {
        let resumed = match prepared.transaction.state {
            UpgradeTransactionState::StateMigrationValidated => {
                begin_runtime_transfer_after_quiescence_with(
                    &prepared.transaction_path,
                    &mut prepared.transaction,
                    false,
                    |_| Ok(()),
                )?;
                false
            }
            UpgradeTransactionState::AdmissionDraining => true,
            ref state => {
                return Err(format!(
                    "install_transaction_runtime_transfer_start_invalid:{state:?}"
                ));
            }
        };
        persist_upgrade_transition(
            &prepared.transaction_path,
            &mut prepared.transaction,
            UpgradeTransactionState::RuntimesTransferring,
            if resumed {
                "runtimes_transferring_on_resume"
            } else {
                "runtimes_transferring"
            },
        )?;
        Ok(())
    })
}

fn complete_runtime_transfer_phase(
    prepared: &mut PreparedPayloadTransaction,
    paths: &InstallPaths,
    isolated_root: bool,
) -> Result<(), String> {
    if candidate_runtime_host_stage_required(isolated_root, 0) {
        with_candidate_install_custody(paths, prepared, |_| Ok(()))?;
        capture_selected_runtime_host_before_transfer(&mut prepared.transaction)?;
        if let Some(plan) =
            crate::runtime_replacement::plan_from_upgrade_transaction(&prepared.transaction)?
        {
            if prepared
                .transaction
                .runtime_host_convergence
                .as_ref()
                .and_then(|convergence| convergence.candidate_host.as_ref())
                .is_some()
            {
                return Ok(());
            }
            let mut fence = |transaction_path: &Path,
                             transaction: &mut crate::runtime_adoption::UpgradeTransaction,
                             receipt: Option<
                &crate::runtime_replacement::RuntimeReplacementEffectReceipt,
            >| {
                with_transaction_candidate_install_custody(paths, transaction, |transaction| {
                    if let Some(receipt) = receipt {
                        crate::runtime_replacement::persist_full_shutdown_checkpoint(
                            transaction_path,
                            transaction,
                            receipt,
                        )
                    } else {
                        Ok(())
                    }
                })
            };
            crate::runtime_replacement::execute_full_shutdown_fenced(
                &prepared.transaction_path,
                &mut prepared.transaction,
                &plan,
                &mut fence,
            )?;
            refresh_full_shutdown_service_state_with_custody(paths, prepared)?;
            with_candidate_install_custody(paths, prepared, |_| Ok(()))?;
            let candidate_socket_dir =
                candidate_runtime_host_socket_dir(&prepared.transaction.transaction_id)?;
            let candidate_binary = prepared.staged.generation_path.join("bin/agent-browser");
            start_candidate_runtime_host_after_source_prepares(
                &candidate_binary,
                &prepared.transaction.transaction_id,
                prepared.transaction.revision,
                &candidate_socket_dir,
                false,
            )?;
            let (host_identity, candidate_backend) = capture_runtime_host_identity(
                &candidate_socket_dir,
                &prepared.transaction.candidate_generation_id,
                &prepared.transaction.candidate_binary_sha256,
                true,
            )?;
            commit_full_shutdown_runtime_transfer_evidence(
                paths,
                prepared,
                host_identity,
                candidate_backend,
            )?;
            return Ok(());
        }
        with_candidate_install_custody(paths, prepared, |_| Ok(()))?;
        let mut runtime_migrations = prepared.transaction.runtime_migrations.clone();
        let mut runtime_handoffs = prepared.runtime_handoffs.clone();
        let transfer_outcome = transfer_discovered_runtimes(
            paths,
            &prepared.staged,
            &prepared.transaction.transaction_id,
            prepared.transaction.revision,
            &mut runtime_migrations,
            &mut runtime_handoffs,
        )?;
        let candidate_socket_dir =
            candidate_runtime_host_socket_dir(&prepared.transaction.transaction_id)?;
        let (host_identity, candidate_backend) = capture_runtime_host_identity(
            &candidate_socket_dir,
            &prepared.transaction.candidate_generation_id,
            &prepared.transaction.candidate_binary_sha256,
            true,
        )?;
        commit_cooperative_runtime_transfer_evidence(
            paths,
            prepared,
            runtime_migrations,
            runtime_handoffs,
            transfer_outcome,
            host_identity,
            candidate_backend,
        )?;
    }
    Ok(())
}

fn refresh_full_shutdown_service_state_with_custody(
    paths: &InstallPaths,
    prepared: &mut PreparedPayloadTransaction,
) -> Result<(), String> {
    with_candidate_install_custody(paths, prepared, |_| Ok(()))?;
    let refresh = prepare_service_state_migration_after_full_shutdown(&prepared.transaction)?;
    let transaction_path = prepared.transaction_path.clone();
    with_transaction_candidate_install_custody(
        paths,
        &mut prepared.transaction,
        move |transaction| {
            commit_service_state_migration_after_full_shutdown(
                &transaction_path,
                transaction,
                refresh,
            )?;
            Ok(())
        },
    )
}

fn commit_full_shutdown_runtime_transfer_evidence(
    paths: &InstallPaths,
    prepared: &mut PreparedPayloadTransaction,
    host_identity: crate::runtime_adoption::RuntimeHostIdentityEvidence,
    candidate_backend: crate::runtime_host_ingress::RuntimeHostBackend,
) -> Result<(), String> {
    with_candidate_install_custody(paths, prepared, move |prepared| {
        for migration in &mut prepared.transaction.runtime_migrations {
            if migration.disposition
                == crate::runtime_adoption::RuntimeDisposition::CooperativeTransfer
            {
                migration.disposition = crate::runtime_adoption::RuntimeDisposition::RetiredIdle;
                let reason = "closed_by_reviewed_full_shutdown";
                if !migration.reason_codes.iter().any(|value| value == reason) {
                    migration.reason_codes.push(reason.to_string());
                }
            }
        }
        crate::runtime_adoption::record_runtime_host_identity(
            &mut prepared.transaction,
            true,
            host_identity,
        )?;
        stage_candidate_runtime_host_ingress(paths, &mut prepared.transaction, candidate_backend)?;
        write_private_json_atomic(&prepared.transaction_path, &prepared.transaction)
    })
}

fn commit_cooperative_runtime_transfer_evidence(
    paths: &InstallPaths,
    prepared: &mut PreparedPayloadTransaction,
    runtime_migrations: Vec<crate::runtime_adoption::RuntimeMigrationRecord>,
    runtime_handoffs: Vec<crate::runtime_adoption::UpgradeRuntimeHandoff>,
    transfer_outcome: RuntimeTransferOutcome,
    host_identity: crate::runtime_adoption::RuntimeHostIdentityEvidence,
    candidate_backend: crate::runtime_host_ingress::RuntimeHostBackend,
) -> Result<(), String> {
    with_candidate_install_custody(paths, prepared, move |prepared| {
        prepared.transaction.runtime_migrations = runtime_migrations;
        prepared.runtime_handoffs = runtime_handoffs;
        retire_preserved_runtime_convergence_lanes(
            prepared.transaction.runtime_host_convergence.as_mut(),
            &transfer_outcome.preserved_lane_sessions,
        )?;
        crate::runtime_adoption::record_runtime_host_identity(
            &mut prepared.transaction,
            true,
            host_identity,
        )?;
        for evidence in transfer_outcome.evidence {
            let session_names = prepared
                .transaction
                .runtime_migrations
                .iter()
                .find(|migration| migration.logical_browser_id == evidence.logical_browser_id)
                .map(|migration| migration.session_names.clone())
                .ok_or_else(|| {
                    format!(
                        "runtime_transfer_migration_disappeared:{}",
                        evidence.logical_browser_id
                    )
                })?;
            for session_name in session_names {
                crate::runtime_adoption::record_runtime_lane_observation(
                    &mut prepared.transaction,
                    &session_name,
                    &evidence.candidate_session,
                    evidence.receipt.previous_owner_generation,
                    &evidence.receipt.receipt_id,
                )?;
                crate::runtime_adoption::commit_runtime_lane_transfer(
                    &mut prepared.transaction,
                    &session_name,
                    evidence.receipt.candidate_owner_generation,
                    0,
                    &evidence.receipt.receipt_id,
                )?;
            }
        }
        stage_candidate_runtime_host_ingress(paths, &mut prepared.transaction, candidate_backend)?;
        prepared.transaction.runtime_handoffs = prepared.runtime_handoffs.clone();
        write_private_json_atomic(&prepared.transaction_path, &prepared.transaction)
    })
}

fn complete_presentation_rebind_phase(
    paths: &InstallPaths,
    prepared: &mut PreparedPayloadTransaction,
) -> Result<(), String> {
    with_candidate_install_custody(paths, prepared, |prepared| {
        complete_presentation_rebind_phase_unfenced(prepared)
    })
}

fn complete_presentation_rebind_phase_unfenced(
    prepared: &mut PreparedPayloadTransaction,
) -> Result<(), String> {
    use crate::runtime_adoption::UpgradeTransactionState;

    crate::runtime_adoption::require_runtime_host_convergence_deadline(&prepared.transaction)?;
    if prepared.transaction.state == UpgradeTransactionState::RuntimesTransferring {
        persist_upgrade_transition(
            &prepared.transaction_path,
            &mut prepared.transaction,
            UpgradeTransactionState::PresentationsRebinding,
            "presentations_rebinding",
        )?;
    } else if prepared.transaction.state != UpgradeTransactionState::PresentationsRebinding {
        return Err(format!(
            "install_transaction_presentation_rebind_phase_invalid:{:?}",
            prepared.transaction.state
        ));
    }
    prepared.transaction.presentation_validation_summary = Some(
        if crate::runtime_replacement::plan_from_upgrade_transaction(&prepared.transaction)?
            .is_some()
        {
            "runtime_presentations_terminated_by_reviewed_full_shutdown".to_string()
        } else if prepared.transaction.runtime_migrations.is_empty() {
            "no_live_presentations".to_string()
        } else {
            "runtime_presentations_preserved_for_candidate".to_string()
        },
    );
    write_private_json_atomic(&prepared.transaction_path, &prepared.transaction)?;
    persist_upgrade_transition(
        &prepared.transaction_path,
        &mut prepared.transaction,
        UpgradeTransactionState::CandidateReady,
        "candidate_ready",
    )?;
    Ok(())
}

fn resume_activation_from_durable_phase(
    prepared: &mut PreparedPayloadTransaction,
    paths: &InstallPaths,
    isolated_root: bool,
) -> Result<(), String> {
    use crate::runtime_adoption::UpgradeTransactionState;

    if prepared.transaction.state == UpgradeTransactionState::AdmissionDraining {
        publish_runtime_transfer_start(paths, prepared)?;
        complete_runtime_transfer_phase(prepared, paths, isolated_root)?;
    } else if prepared.transaction.state == UpgradeTransactionState::RuntimesTransferring
        && !isolated_root
    {
        if crate::runtime_replacement::plan_from_upgrade_transaction(&prepared.transaction)?
            .is_some()
            || runtime_transfer_phase_is_effect_free(&prepared.transaction)
        {
            complete_runtime_transfer_phase(prepared, paths, isolated_root)?;
        } else {
            validate_durable_runtime_handoff_replay(&prepared.transaction)?;
            if prepared
                .transaction
                .runtime_host_convergence
                .as_ref()
                .and_then(|convergence| convergence.candidate_host.as_ref())
                .is_none()
            {
                return Err("install_transaction_runtime_transfer_host_receipt_missing".to_string());
            }
        }
    }
    if matches!(
        prepared.transaction.state,
        UpgradeTransactionState::RuntimesTransferring
            | UpgradeTransactionState::PresentationsRebinding
    ) {
        complete_presentation_rebind_phase(paths, prepared)?;
    }
    Ok(())
}

fn candidate_runtime_host_stage_required(
    isolated_root: bool,
    _transferable_lane_count: usize,
) -> bool {
    !isolated_root
}

enum PreparedCooperativeRuntimeTransfer {
    Handoff {
        source_session: String,
        source_socket_dir: PathBuf,
        source_is_runtime_host: bool,
        source_process_identity: Option<crate::process_identity::RecordedProcessIdentity>,
        prepared: Value,
        retired_aliases: Vec<String>,
    },
    CandidateFallback {
        failed_session: String,
        source_socket_dir: PathBuf,
        source_is_runtime_host: bool,
        source_process_identity: Option<crate::process_identity::RecordedProcessIdentity>,
        error: RuntimeTransactionCommandFailure,
    },
}

#[derive(Debug, Clone)]
struct RuntimeHandoffSource {
    socket_dir: PathBuf,
    is_runtime_host: bool,
    process_identity: Option<crate::process_identity::RecordedProcessIdentity>,
}

fn candidate_runtime_host_bootstrap_session(transaction_id: &str) -> String {
    format!(
        "install-bootstrap-{}",
        &workstation_bytes_sha256(transaction_id.as_bytes())[..16]
    )
}

/// Starts the candidate single runtime host without launching a browser.
///
/// This must run only after every cooperative old-generation source has
/// completed its handoff prepare. Starting the candidate earlier reintroduces
/// cross-generation contention for the Service State process mutation lock.
fn start_candidate_runtime_host_after_source_prepares(
    candidate_binary: &Path,
    transaction_id: &str,
    transaction_revision: u64,
    socket_dir: &Path,
    verify_source_writers: bool,
) -> Result<(), String> {
    // A retained source can still write until its handoff prepare completes.
    // Keep the global stability barrier here, before any candidate host starts.
    if verify_source_writers {
        require_stable_service_state_revision()?;
    }
    let bootstrap_session = candidate_runtime_host_bootstrap_session(transaction_id);
    run_candidate_agent_json_in_socket_dir(
        candidate_binary,
        &bootstrap_session,
        transaction_id,
        transaction_revision,
        socket_dir,
        &["stream", "status"],
    )?;
    Ok(())
}

fn transfer_discovered_runtimes(
    paths: &InstallPaths,
    staged: &StagedWorkstationGeneration,
    transaction_id: &str,
    transaction_revision: u64,
    migrations: &mut [crate::runtime_adoption::RuntimeMigrationRecord],
    handoffs: &mut Vec<PreparedRuntimeHandoff>,
) -> Result<RuntimeTransferOutcome, String> {
    use crate::native::service_store::JsonServiceStateStore;
    use crate::runtime_adoption::{BrowserAdoptionMode, RuntimeClassification, RuntimeDisposition};

    let service_state = crate::native::service_state_source::load_existing(
        &JsonServiceStateStore::default_path()?,
    )?;
    let old_binary = paths.current_selector.join("bin/agent-browser");
    let candidate_binary = staged.generation_path.join("bin/agent-browser");
    let source_registry = crate::runtime_host_ingress::RuntimeHostIngressRepository::new(
        crate::runtime_host_ingress::RuntimeHostIngressRepository::default_path(),
    )
    .load()
    .ok();
    let source_backend = source_registry
        .as_ref()
        .map(crate::runtime_host_ingress::RuntimeHostIngressRegistry::selected_backend);
    let source_socket_dir = source_backend
        .map(|backend| backend.socket_dir.clone())
        .unwrap_or_else(crate::connection::get_socket_dir);
    let source_is_runtime_host = source_backend.is_some_and(|backend| {
        backend.topology == crate::runtime_host_ingress::RuntimeHostTopology::SingleHost
    });
    let mut transfer_evidence = Vec::new();
    let mut preserved_lane_sessions = std::collections::BTreeSet::new();
    let mut cooperative_preparations = std::iter::repeat_with(|| None)
        .take(migrations.len())
        .collect::<Vec<Option<PreparedCooperativeRuntimeTransfer>>>();

    // Complete every old-generation prepare before the first candidate resume
    // starts the transaction runtime host. Interleaving these phases lets the
    // candidate contend with a legacy source for the process mutation lock.
    for (index, migration) in migrations.iter_mut().enumerate() {
        if migration.disposition != RuntimeDisposition::CooperativeTransfer {
            continue;
        }
        let source_session = resolve_runtime_source_session(&service_state, migration)?;
        let Some(source_session) = source_session else {
            record_preserved_runtime_lane_sessions(migration, None, &mut preserved_lane_sessions);
            preserve_runtime_without_live_source(migration);
            continue;
        };
        let source = runtime_handoff_source_for_migration(
            &service_state,
            migration,
            &source_socket_dir,
            source_is_runtime_host,
        )?;
        if !runtime_transfer_source_ready_at(&source, &source_session) {
            record_preserved_runtime_lane_sessions(
                migration,
                Some(&source_session),
                &mut preserved_lane_sessions,
            );
            preserve_runtime_without_live_source(migration);
            continue;
        }
        match prepare_runtime_handoff_with_alias_fallback(
            &old_binary,
            &service_state,
            migration,
            &source_session,
            &source.socket_dir,
            source.is_runtime_host,
        ) {
            Ok((source_session, prepared, retired_aliases)) => {
                let source_process_identity = if source.is_runtime_host {
                    source.process_identity
                } else {
                    crate::connection::load_daemon_process_identity(&source_session).ok()
                };
                cooperative_preparations[index] =
                    Some(PreparedCooperativeRuntimeTransfer::Handoff {
                        source_session,
                        source_socket_dir: source.socket_dir,
                        source_is_runtime_host: source.is_runtime_host,
                        source_process_identity,
                        prepared,
                        retired_aliases,
                    });
            }
            Err((failed_session, error))
                if matches!(
                    error.kind,
                    RuntimeTransactionCommandFailureKind::ProtocolUnavailable
                        | RuntimeTransactionCommandFailureKind::LegacyTransferredOwnerRejected
                ) =>
            {
                cooperative_preparations[index] =
                    Some(PreparedCooperativeRuntimeTransfer::CandidateFallback {
                        failed_session,
                        source_socket_dir: source.socket_dir,
                        source_is_runtime_host: source.is_runtime_host,
                        source_process_identity: source.process_identity,
                        error,
                    });
            }
            Err((failed_session, error)) => {
                if runtime_handoff_source_disappeared(&error) {
                    record_preserved_runtime_lane_sessions(
                        migration,
                        Some(&failed_session),
                        &mut preserved_lane_sessions,
                    );
                    preserve_runtime_without_live_source(migration);
                    let reason = "handoff_source_disappeared_after_census";
                    if !migration.reason_codes.iter().any(|value| value == reason) {
                        migration.reason_codes.push(reason.to_string());
                    }
                    continue;
                }
                return Err(error.message);
            }
        }
    }

    // `stream status` is a no-browser command that starts the candidate
    // single host even when there are no resumable lanes. Its placement is the
    // activation barrier: no candidate process can enter Service State while
    // an old-generation prepare command is still running.
    let candidate_socket_dir = candidate_runtime_host_socket_dir(transaction_id)?;
    let verify_source_writers =
        cooperative_preparations
            .iter()
            .flatten()
            .any(|source| match source {
                PreparedCooperativeRuntimeTransfer::Handoff {
                    source_is_runtime_host,
                    ..
                }
                | PreparedCooperativeRuntimeTransfer::CandidateFallback {
                    source_is_runtime_host,
                    ..
                } => *source_is_runtime_host,
            });
    if let Err(start_error) = start_candidate_runtime_host_after_source_prepares(
        &candidate_binary,
        transaction_id,
        transaction_revision,
        &candidate_socket_dir,
        verify_source_writers,
    ) {
        let cleanup_errors =
            abort_prepared_runtime_handoffs(&old_binary, &cooperative_preparations);
        if cleanup_errors.is_empty() {
            return Err(start_error);
        }
        return Err(format!(
            "{start_error}; runtime_source_prepare_cleanup_failed:{}",
            cleanup_errors.join("|")
        ));
    }

    for (index, migration) in migrations.iter_mut().enumerate() {
        let source_session = if migration.disposition == RuntimeDisposition::CooperativeTransfer {
            None
        } else {
            resolve_runtime_source_session(&service_state, migration)?
        };
        match migration.disposition {
            RuntimeDisposition::CooperativeTransfer => {
                let preparation = cooperative_preparations[index].take().ok_or_else(|| {
                    format!(
                        "runtime_cooperative_preparation_missing:{}",
                        migration.logical_browser_id
                    )
                })?;
                let (
                    source_session,
                    source_socket_dir,
                    source_is_runtime_host,
                    source_process_identity,
                    prepared,
                    retired_aliases,
                ) = match preparation {
                    PreparedCooperativeRuntimeTransfer::Handoff {
                        source_session,
                        source_socket_dir,
                        source_is_runtime_host,
                        source_process_identity,
                        prepared,
                        retired_aliases,
                    } => (
                        source_session,
                        source_socket_dir,
                        source_is_runtime_host,
                        source_process_identity,
                        prepared,
                        retired_aliases,
                    ),
                    PreparedCooperativeRuntimeTransfer::CandidateFallback {
                        failed_session,
                        source_socket_dir,
                        source_is_runtime_host,
                        source_process_identity,
                        error,
                    } => {
                        let legacy_transferred_owner_rejected = error.kind
                            == RuntimeTransactionCommandFailureKind::LegacyTransferredOwnerRejected;
                        let evidence = adopt_runtime_via_verified_orphan_fallback(
                            paths,
                            &candidate_binary,
                            transaction_id,
                            transaction_revision,
                            &service_state,
                            migration,
                            handoffs,
                            &failed_session,
                            legacy_transferred_owner_rejected,
                            false,
                            Some(&source_socket_dir),
                            source_is_runtime_host,
                            source_process_identity,
                        )?;
                        transfer_evidence.push(evidence);
                        continue;
                    }
                };
                if !retired_aliases.is_empty() {
                    let reason = "browserless_source_alias_daemon_retired";
                    if !migration.reason_codes.iter().any(|value| value == reason) {
                        migration.reason_codes.push(reason.to_string());
                    }
                }
                if runtime_handoff_prepare_response_kind(&prepared)
                    == RuntimeHandoffPrepareResponseKind::LegacyBrowser
                {
                    let evidence = adopt_runtime_via_verified_orphan_fallback(
                        paths,
                        &candidate_binary,
                        transaction_id,
                        transaction_revision,
                        &service_state,
                        migration,
                        handoffs,
                        &source_session,
                        false,
                        true,
                        Some(&source_socket_dir),
                        source_is_runtime_host,
                        source_process_identity,
                    )?;
                    transfer_evidence.push(evidence);
                    continue;
                }
                let candidate_session = prepared
                    .pointer("/data/candidateSessionName")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| {
                        format!("runtime_transfer_candidate_session_missing:{source_session}")
                    })?
                    .to_string();
                let candidate_socket_dir = candidate_runtime_host_socket_dir(transaction_id)?;
                stage_candidate_runtime_handoff_descriptor(
                    &source_socket_dir,
                    &candidate_socket_dir,
                    &source_session,
                    &prepared,
                )?;
                handoffs.push(PreparedRuntimeHandoff {
                    source_session: source_session.clone(),
                    candidate_session: candidate_session.clone(),
                    source_socket_dir: Some(source_socket_dir.display().to_string()),
                    source_runtime_host: source_is_runtime_host,
                    source_process_identity,
                    mode: BrowserAdoptionMode::CooperativeTransfer,
                    committed: false,
                    source_finalized: false,
                    irreversible_source_revocation: false,
                });
                let handoff_index = handoffs.len() - 1;
                let resumed = match run_candidate_agent_json(
                    &candidate_binary,
                    &candidate_session,
                    transaction_id,
                    transaction_revision,
                    &["handoff", "resume", "--source-session", &source_session],
                ) {
                    Ok(resumed) => resumed,
                    Err(error) => {
                        let _ = run_agent_json_detailed_in_socket_dir(
                            &old_binary,
                            &source_session,
                            &["handoff", "abort"],
                            source_is_runtime_host.then_some((source_socket_dir.as_path(), true)),
                        );
                        return Err(error);
                    }
                };
                handoffs[handoff_index].committed = true;
                let receipt = owner_transfer_receipt(&resumed)?;
                migration.adoption_receipt_id = Some(receipt.receipt_id.clone());
                transfer_evidence.push(RuntimeTransferEvidence {
                    logical_browser_id: migration.logical_browser_id.clone(),
                    candidate_session,
                    receipt,
                });
            }
            RuntimeDisposition::OrphanAdoption => {
                let source_session = source_session.ok_or_else(|| {
                    format!(
                        "runtime_orphan_source_session_missing:{}",
                        migration.logical_browser_id
                    )
                })?;
                if !runtime_source_session_is_bound(
                    &service_state,
                    &migration.logical_browser_id,
                    &source_session,
                ) {
                    return Err(format!(
                        "runtime_orphan_logical_browser_not_session_bound:{}",
                        migration.logical_browser_id
                    ));
                }
                if migration.logical_browser_id != format!("session:{source_session}") {
                    migration
                        .reason_codes
                        .push("prior_transaction_session_alias_rebound".to_string());
                }
                if runtime_orphan_owner_requires_fencing(&service_state, migration) {
                    let evidence = adopt_runtime_via_verified_orphan_fallback(
                        paths,
                        &candidate_binary,
                        transaction_id,
                        transaction_revision,
                        &service_state,
                        migration,
                        handoffs,
                        &source_session,
                        false,
                        false,
                        None,
                        false,
                        crate::connection::load_daemon_process_identity(&source_session).ok(),
                    )?;
                    transfer_evidence.push(evidence);
                    continue;
                }
                let candidate_session = orphan_candidate_session(migration, transaction_id);
                handoffs.push(PreparedRuntimeHandoff {
                    source_session: source_session.clone(),
                    candidate_session: candidate_session.clone(),
                    source_socket_dir: None,
                    source_runtime_host: false,
                    source_process_identity: crate::connection::load_daemon_process_identity(
                        &source_session,
                    )
                    .ok(),
                    mode: BrowserAdoptionMode::OrphanAdoption,
                    committed: false,
                    source_finalized: false,
                    irreversible_source_revocation: false,
                });
                let handoff_index = handoffs.len() - 1;
                let resumed = run_candidate_agent_json(
                    &candidate_binary,
                    &candidate_session,
                    transaction_id,
                    transaction_revision,
                    &[
                        "handoff",
                        "resume",
                        "--source-session",
                        &source_session,
                        "--logical-browser-id",
                        &migration.logical_browser_id,
                    ],
                )?;
                handoffs[handoff_index].committed = true;
                let receipt = owner_transfer_receipt(&resumed)?;
                migration.adoption_receipt_id = Some(receipt.receipt_id.clone());
                transfer_evidence.push(RuntimeTransferEvidence {
                    logical_browser_id: migration.logical_browser_id.clone(),
                    candidate_session,
                    receipt,
                });
            }
            RuntimeDisposition::ManualPreservation => {}
            RuntimeDisposition::RetiredIdle => {
                if migration.classification == RuntimeClassification::IdleDaemon {
                    let source_session = source_session.ok_or_else(|| {
                        format!(
                            "idle_daemon_source_session_missing:{}",
                            migration.logical_browser_id
                        )
                    })?;
                    let reason = match retire_idle_runtime(&source_session)? {
                        IdleRuntimeRetirement::SharedLaneDeferred => {
                            "idle_shared_lane_deferred_to_host_cutover"
                        }
                        IdleRuntimeRetirement::StandaloneDaemonRetired => "idle_daemon_retired",
                    };
                    migration.reason_codes.push(reason.to_string());
                }
            }
            RuntimeDisposition::RejectedAmbiguity => {
                return Err(format!(
                    "runtime_transfer_rejected_ambiguity:{}",
                    migration.logical_browser_id
                ));
            }
        }
    }
    Ok(RuntimeTransferOutcome {
        evidence: transfer_evidence,
        preserved_lane_sessions,
    })
}

fn abort_prepared_runtime_handoffs(
    old_binary: &Path,
    preparations: &[Option<PreparedCooperativeRuntimeTransfer>],
) -> Vec<String> {
    preparations
        .iter()
        .filter_map(|preparation| match preparation {
            Some(PreparedCooperativeRuntimeTransfer::Handoff {
                source_session,
                source_socket_dir,
                source_is_runtime_host,
                ..
            }) => abort_one_prepared_runtime_handoff(
                old_binary,
                source_socket_dir,
                *source_is_runtime_host,
                source_session,
            )
            .err()
            .map(|error| format!("{source_session}:{error}")),
            _ => None,
        })
        .collect()
}

fn abort_one_prepared_runtime_handoff(
    old_binary: &Path,
    source_socket_dir: &Path,
    source_is_runtime_host: bool,
    source_session: &str,
) -> Result<(), String> {
    if run_agent_json_detailed_in_socket_dir(
        old_binary,
        source_session,
        &["handoff", "abort"],
        source_is_runtime_host.then_some((source_socket_dir, true)),
    )
    .is_ok()
    {
        return Ok(());
    }

    if !crate::validation::is_valid_session_name(source_session) {
        return Err(crate::validation::session_name_error(source_session));
    }
    let descriptor_path = source_socket_dir.join(format!("{source_session}.handoff.json"));
    let descriptor: crate::native::action_runtime::runtime::RuntimeHandoffDescriptor =
        serde_json::from_slice(&fs::read(&descriptor_path).map_err(display_io(
            "read prepared runtime handoff for installer cleanup",
            &descriptor_path,
        ))?)
        .map_err(|error| format!("runtime_source_prepare_descriptor_invalid:{error}"))?;
    if descriptor.schema_version != 2 || descriptor.session_name != source_session {
        return Err("runtime_source_prepare_descriptor_mismatch".to_string());
    }
    let proposal = descriptor
        .owner_transfer
        .ok_or_else(|| "runtime_source_prepare_owner_proposal_missing".to_string())?;
    let expected_owner_id = proposal
        .request
        .expected_owner_id
        .as_deref()
        .ok_or_else(|| "runtime_source_prepare_expected_owner_missing".to_string())?;
    let repository = crate::native::service_store::LockedServiceStateRepository::default_json()?;
    crate::native::runtime_lifecycle::RuntimeLifecycleAuthority::new(&repository).abort_transfer(
        &proposal.request.profile_identity_digest,
        expected_owner_id,
        proposal.request.expected_owner_generation,
        &proposal.request.transfer_nonce_digest,
    )?;
    match fs::remove_file(&descriptor_path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "runtime_source_prepare_descriptor_remove_failed:{error}"
        )),
    }
}

fn record_preserved_runtime_lane_sessions(
    migration: &crate::runtime_adoption::RuntimeMigrationRecord,
    observed_session: Option<&str>,
    sessions: &mut std::collections::BTreeSet<String>,
) {
    sessions.extend(migration.session_names.iter().cloned());
    if let Some(session) = migration.logical_browser_id.strip_prefix("session:") {
        sessions.insert(session.to_string());
    }
    if let Some(session) = observed_session.filter(|value| !value.trim().is_empty()) {
        sessions.insert(session.to_string());
    }
}

fn retire_preserved_runtime_convergence_lanes(
    convergence: Option<&mut crate::runtime_adoption::RuntimeHostConvergenceRecord>,
    preserved_sessions: &std::collections::BTreeSet<String>,
) -> Result<(), String> {
    let Some(convergence) = convergence else {
        return Ok(());
    };
    if let Some(lane) = convergence.lanes.iter().find(|lane| {
        preserved_sessions.contains(&lane.session_name)
            && lane.state != crate::runtime_adoption::RuntimeLaneTransferState::CensusStable
    }) {
        return Err(format!(
            "runtime_convergence_preservation_lane_state_invalid:{}:{:?}",
            lane.session_name, lane.state
        ));
    }
    convergence
        .lanes
        .retain(|lane| !preserved_sessions.contains(&lane.session_name));
    Ok(())
}

fn runtime_orphan_owner_requires_fencing(
    service_state: &crate::native::service_model::ServiceState,
    migration: &crate::runtime_adoption::RuntimeMigrationRecord,
) -> bool {
    service_state
        .runtime_owner_registry
        .owner(&migration.profile_identity_digest)
        .is_some_and(|owner| {
            owner.state != crate::runtime_owner_transfer::ProfileOwnerState::Orphaned
        })
}

fn preserve_runtime_without_live_source(
    migration: &mut crate::runtime_adoption::RuntimeMigrationRecord,
) {
    migration.classification = crate::runtime_adoption::RuntimeClassification::ManualPreserveOnly;
    migration.disposition = crate::runtime_adoption::RuntimeDisposition::ManualPreservation;
    let reason = "verified_browser_without_live_source_session_preserved";
    if !migration.reason_codes.iter().any(|value| value == reason) {
        migration.reason_codes.push(reason.to_string());
    }
}

/// Stops a census-proven browserless daemon while the admission drain prevents
/// new effect work. The recorded process identity prevents PID-reuse signals.
/// A Linux daemon whose executable was replaced after launch is reconciled
/// only when its PID, start token, original path, and recorded digest match the
/// live deleted proc inode exactly.
/// A daemon that does not complete graceful shutdown within the bounded grace
/// period is force-stopped through the same verified process handle. No browser
/// process is signaled or closed.
fn retire_idle_daemon(session: &str) -> Result<(), String> {
    retire_idle_runtime(session).map(|_| ())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdleRuntimeRetirement {
    SharedLaneDeferred,
    StandaloneDaemonRetired,
}

/// An idle lane on the selected shared host does not own the host process.
/// Leave it in the old host until generation cutover retires that host once.
/// Only a standalone daemon has process-level retirement authority here.
fn retire_idle_runtime(session: &str) -> Result<IdleRuntimeRetirement, String> {
    if crate::runtime_host::endpoint_key(session) == crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY
    {
        return Ok(IdleRuntimeRetirement::SharedLaneDeferred);
    }

    let mut identity = crate::connection::load_daemon_process_identity(session)?;
    let process = match crate::process_identity::VerifiedProcessTermination::open(&identity) {
        Ok(process) => process,
        Err(original_error) => {
            let Some(reconciled) = reconcile_deleted_idle_daemon_identity(session, &identity)?
            else {
                return Err(original_error);
            };
            identity = reconciled;
            crate::process_identity::VerifiedProcessTermination::open(&identity)?
        }
    };
    let Some(process) = process else {
        if crate::connection::daemon_ready(session) {
            return Err(format!("idle_daemon_identity_changed:{session}"));
        }
        return Ok(IdleRuntimeRetirement::StandaloneDaemonRetired);
    };
    retire_verified_idle_daemon_process(
        &process,
        LEGACY_DAEMON_EXIT_TIMEOUT,
        LEGACY_DAEMON_EXIT_TIMEOUT,
    )?;
    if crate::connection::daemon_ready(session) {
        return Err(format!("idle_daemon_session_rebound:{session}"));
    }
    Ok(IdleRuntimeRetirement::StandaloneDaemonRetired)
}

#[cfg(target_os = "linux")]
fn reconcile_deleted_idle_daemon_identity(
    session: &str,
    recorded: &crate::process_identity::RecordedProcessIdentity,
) -> Result<Option<crate::process_identity::RecordedProcessIdentity>, String> {
    use crate::process_identity::ProcessObservation;

    let observed = match crate::process_identity::observe_process(recorded.pid) {
        ProcessObservation::Observed(observed) => observed,
        ProcessObservation::Missing | ProcessObservation::Failed { .. } => return Ok(None),
    };
    let recorded_sha_path = crate::connection::get_socket_dir().join(format!("{session}.sha256"));
    let recorded_sha256 = fs::read_to_string(&recorded_sha_path).map_err(display_io(
        "read idle daemon executable digest",
        &recorded_sha_path,
    ))?;
    let proc_executable = PathBuf::from(format!("/proc/{}/exe", recorded.pid));
    let observed_sha256 = workstation_file_sha256(&proc_executable)?;
    let Some(reconciled) = reconciled_deleted_idle_daemon_identity(
        recorded,
        &observed,
        recorded_sha256.trim(),
        &observed_sha256,
    ) else {
        return Ok(None);
    };
    crate::connection::write_daemon_process_identity(session, &reconciled)?;
    Ok(Some(reconciled))
}

#[cfg(not(target_os = "linux"))]
fn reconcile_deleted_idle_daemon_identity(
    _session: &str,
    _recorded: &crate::process_identity::RecordedProcessIdentity,
) -> Result<Option<crate::process_identity::RecordedProcessIdentity>, String> {
    Ok(None)
}

fn reconciled_deleted_idle_daemon_identity(
    recorded: &crate::process_identity::RecordedProcessIdentity,
    observed: &crate::process_identity::ObservedProcessIdentity,
    recorded_sha256: &str,
    observed_sha256: &str,
) -> Option<crate::process_identity::RecordedProcessIdentity> {
    let recorded_executable = recorded.executable_path.as_deref()?;
    let observed_executable = observed.executable_path.as_deref()?;
    let relocated = observed_executable.strip_suffix(" (deleted)")?;
    if recorded.pid != observed.pid
        || observed.start_token.as_deref() != Some(recorded.start_token.as_str())
        || relocated != recorded_executable
        || recorded_sha256.len() != 64
        || recorded_sha256 != observed_sha256
        || recorded.browser_family != observed.browser_family
    {
        return None;
    }
    let mut reconciled = recorded.clone();
    reconciled.executable_path = Some(observed_executable.to_string());
    Some(reconciled)
}

fn retire_verified_idle_daemon_process(
    process: &crate::process_identity::VerifiedProcessTermination,
    graceful_timeout: std::time::Duration,
    forced_timeout: std::time::Duration,
) -> Result<(), String> {
    process.signal(crate::process_identity::VerifiedProcessSignal::Terminate)?;
    let deadline = std::time::Instant::now() + graceful_timeout;
    while process.is_running()? {
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(LEGACY_DAEMON_EXIT_POLL_INTERVAL);
    }
    if !process.is_running()? {
        return Ok(());
    }
    process.signal(crate::process_identity::VerifiedProcessSignal::Kill)?;
    let deadline = std::time::Instant::now() + forced_timeout;
    while process.is_running()? {
        if std::time::Instant::now() >= deadline {
            return Err("idle_daemon_forced_exit_timeout".to_string());
        }
        std::thread::sleep(LEGACY_DAEMON_EXIT_POLL_INTERVAL);
    }
    Ok(())
}

/// Derive a stable session within one transaction without allowing a failed
/// transaction's temporary candidate daemon to become the next transaction's owner.
fn orphan_candidate_session(
    migration: &crate::runtime_adoption::RuntimeMigrationRecord,
    transaction_id: &str,
) -> String {
    let identity = format!("{}\0{transaction_id}", migration.logical_browser_id);
    format!(
        "orphan-{}",
        &workstation_bytes_sha256(identity.as_bytes())[..16]
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeHandoffPrepareResponseKind {
    NoBrowser,
    LegacyBrowser,
    Cooperative,
    Invalid,
}

fn runtime_handoff_prepare_response_kind(payload: &Value) -> RuntimeHandoffPrepareResponseKind {
    let data = payload.get("data").unwrap_or(payload);
    let prepared = data.get("prepared").and_then(Value::as_bool);
    let browser_present = data.get("browserPresent").and_then(Value::as_bool);
    let candidate_session = data
        .get("candidateSessionName")
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty());
    if prepared == Some(false) || browser_present == Some(false) {
        RuntimeHandoffPrepareResponseKind::NoBrowser
    } else if prepared == Some(true) && browser_present == Some(true) && candidate_session {
        RuntimeHandoffPrepareResponseKind::Cooperative
    } else if prepared == Some(true) && browser_present == Some(true) {
        RuntimeHandoffPrepareResponseKind::LegacyBrowser
    } else {
        RuntimeHandoffPrepareResponseKind::Invalid
    }
}

fn alternate_runtime_source_sessions(
    service_state: &crate::native::service_model::ServiceState,
    logical_browser_id: &str,
    primary_session: &str,
) -> Vec<String> {
    service_state
        .sessions
        .values()
        .filter(|session| {
            session.id != primary_session
                && session
                    .browser_ids
                    .iter()
                    .any(|browser_id| browser_id == logical_browser_id)
        })
        .map(|session| session.id.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Admission is drained during transfer, so a selected single host must be
/// probed through ingress instead of the legacy per-session socket path.
fn runtime_transfer_source_ready(source_is_runtime_host: bool, session: &str) -> bool {
    if source_is_runtime_host {
        crate::connection::daemon_ready_through_selected_ingress(session)
    } else {
        crate::connection::daemon_ready(session)
    }
}

fn runtime_transfer_source_ready_at(source: &RuntimeHandoffSource, session: &str) -> bool {
    if source.is_runtime_host {
        #[cfg(unix)]
        {
            return std::os::unix::net::UnixStream::connect(
                source.socket_dir.join("runtime-host.sock"),
            )
            .is_ok();
        }
        #[cfg(windows)]
        {
            let _ = session;
            return source.socket_dir.join("runtime-host.port").is_file();
        }
    }
    runtime_transfer_source_ready(false, session)
}

fn runtime_handoff_source_for_migration(
    service_state: &crate::native::service_model::ServiceState,
    migration: &crate::runtime_adoption::RuntimeMigrationRecord,
    fallback_socket_dir: &Path,
    fallback_is_runtime_host: bool,
) -> Result<RuntimeHandoffSource, String> {
    if !fallback_is_runtime_host {
        return Ok(RuntimeHandoffSource {
            socket_dir: fallback_socket_dir.to_path_buf(),
            is_runtime_host: false,
            process_identity: None,
        });
    }

    let inventory = crate::install::daemon_listener_inventory(None);
    if inventory.get("available").and_then(Value::as_bool) != Some(true) {
        return Err("runtime_handoff_source_listener_inventory_unavailable".to_string());
    }
    let mut hosts = inventory
        .get("listeners")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|listener| {
            let pid = listener
                .get("pid")
                .and_then(Value::as_u64)
                .and_then(|pid| u32::try_from(pid).ok())?;
            let socket_path = PathBuf::from(listener.get("socketPath")?.as_str()?);
            if socket_path.file_name().and_then(|value| value.to_str()) != Some("runtime-host.sock")
            {
                return None;
            }
            let socket_dir = socket_path.parent()?.to_path_buf();
            let identity_path = socket_dir.join("runtime-host.identity.json");
            let identity: crate::process_identity::RecordedProcessIdentity =
                serde_json::from_slice(&fs::read(identity_path).ok()?).ok()?;
            (identity.pid == pid
                && crate::process_identity::recorded_process_is_running(&identity).ok()?)
            .then_some(RuntimeHandoffSource {
                socket_dir,
                is_runtime_host: true,
                process_identity: Some(identity),
            })
        })
        .collect::<Vec<_>>();
    hosts.sort_by(|left, right| left.socket_dir.cmp(&right.socket_dir));
    hosts.dedup_by(|left, right| left.socket_dir == right.socket_dir);
    if hosts.is_empty() {
        return Err("runtime_handoff_source_runtime_host_missing".to_string());
    }

    let browser_pid = service_state
        .browsers
        .get(&migration.logical_browser_id)
        .and_then(|browser| browser.pid)
        .or_else(|| {
            let mut matches = service_state
                .browsers
                .values()
                .filter(|browser| {
                    browser.active_session_ids.iter().any(|session| {
                        migration
                            .session_names
                            .iter()
                            .any(|candidate| candidate == session)
                    })
                })
                .filter_map(|browser| browser.pid)
                .collect::<std::collections::BTreeSet<_>>();
            (matches.len() == 1).then(|| matches.pop_first()).flatten()
        });
    select_runtime_handoff_source(hosts, migration, browser_pid.and_then(process_parent_pid))
}

fn select_runtime_handoff_source(
    hosts: Vec<RuntimeHandoffSource>,
    migration: &crate::runtime_adoption::RuntimeMigrationRecord,
    browser_parent_pid: Option<u32>,
) -> Result<RuntimeHandoffSource, String> {
    if let Some(parent_pid) = browser_parent_pid {
        let mut matching = hosts.iter().filter(|host| {
            host.process_identity
                .as_ref()
                .is_some_and(|identity| identity.pid == parent_pid)
        });
        if let Some(host) = matching.next() {
            if matching.next().is_none() {
                return Ok(host.clone());
            }
        }
    }

    let marker_matches = hosts
        .iter()
        .filter(|host| {
            migration.session_names.iter().any(|session| {
                host.socket_dir.join(format!("{session}.stream")).is_file()
                    || host.socket_dir.join(format!("{session}.engine")).is_file()
            })
        })
        .cloned()
        .collect::<Vec<_>>();
    if let [host] = marker_matches.as_slice() {
        return Ok(host.clone());
    }
    if let [host] = hosts.as_slice() {
        return Ok(host.clone());
    }
    Err(format!(
        "runtime_handoff_source_host_ambiguous:{}",
        migration.logical_browser_id
    ))
}

#[cfg(target_os = "linux")]
fn process_parent_pid(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(") ")?
        .1
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

#[cfg(not(target_os = "linux"))]
fn process_parent_pid(_pid: u32) -> Option<u32> {
    None
}

fn prepare_runtime_handoff_with_alias_fallback(
    old_binary: &Path,
    service_state: &crate::native::service_model::ServiceState,
    migration: &crate::runtime_adoption::RuntimeMigrationRecord,
    primary_session: &str,
    source_socket_dir: &Path,
    source_is_runtime_host: bool,
) -> Result<(String, Value, Vec<String>), (String, RuntimeTransactionCommandFailure)> {
    let mut candidates = vec![primary_session.to_string()];
    candidates.extend(
        alternate_runtime_source_sessions(
            service_state,
            &migration.logical_browser_id,
            primary_session,
        )
        .into_iter()
        .filter(|session| runtime_transfer_source_ready(source_is_runtime_host, session)),
    );
    prepare_runtime_handoff_candidates(
        &migration.logical_browser_id,
        primary_session,
        candidates,
        |session| {
            clear_exact_reversed_source_handoff_retry(service_state, session, source_socket_dir)
                .map_err(|message| RuntimeTransactionCommandFailure {
                    kind: RuntimeTransactionCommandFailureKind::CommandFailed,
                    message,
                })?;
            let prepared = run_agent_json_detailed_in_socket_dir(
                old_binary,
                session,
                &["handoff", "prepare"],
                source_is_runtime_host.then_some((source_socket_dir, true)),
            );
            let Err(error) = prepared else {
                return prepared;
            };
            if error.kind != RuntimeTransactionCommandFailureKind::LegacyTransferredOwnerRejected {
                return Err(error);
            }

            // A failed installer transaction can stop after the source daemon
            // durably prepared its owner transfer but before the handoff was
            // added to the transaction ledger. The daemon then rejects the
            // next prepare because its cached owner binding is stale. Reuse
            // the exact descriptor-backed CAS abort before retrying once.
            if abort_one_prepared_runtime_handoff(
                old_binary,
                source_socket_dir,
                source_is_runtime_host,
                session,
            )
            .is_err()
            {
                return Err(error);
            }
            run_agent_json_detailed_in_socket_dir(
                old_binary,
                session,
                &["handoff", "prepare"],
                source_is_runtime_host.then_some((source_socket_dir, true)),
            )
        },
        retire_idle_daemon,
    )
}

fn quiesce_browserless_shared_runtime_lanes_before_transfer(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
    paths: &InstallPaths,
    isolated_root: bool,
) -> Result<Vec<String>, String> {
    use crate::native::service_store::JsonServiceStateStore;
    use crate::runtime_adoption::RuntimeDisposition;

    if isolated_root {
        return Ok(Vec::new());
    }
    let service_state = crate::native::service_state_source::load_existing(
        &JsonServiceStateStore::default_path()?,
    )?;
    let source_registry = crate::runtime_host_ingress::RuntimeHostIngressRepository::new(
        crate::runtime_host_ingress::RuntimeHostIngressRepository::default_path(),
    )
    .load()
    .ok();
    let source_backend = source_registry
        .as_ref()
        .map(crate::runtime_host_ingress::RuntimeHostIngressRegistry::selected_backend);
    let source_socket_dir = source_backend
        .map(|backend| backend.socket_dir.clone())
        .unwrap_or_else(crate::connection::get_socket_dir);
    let source_is_runtime_host = source_backend.is_some_and(|backend| {
        backend.topology == crate::runtime_host_ingress::RuntimeHostTopology::SingleHost
    });
    if !source_is_runtime_host {
        return Ok(Vec::new());
    }

    let mut primary_sessions = std::collections::BTreeSet::new();
    for migration in &transaction.runtime_migrations {
        if migration.disposition != RuntimeDisposition::CooperativeTransfer {
            continue;
        }
        let Some(source_session) = resolve_runtime_source_session(&service_state, migration)?
        else {
            continue;
        };
        let source = runtime_handoff_source_for_migration(
            &service_state,
            migration,
            &source_socket_dir,
            source_is_runtime_host,
        )?;
        if source.is_runtime_host && runtime_transfer_source_ready_at(&source, &source_session) {
            require_runtime_host_quiesce_source_socket(&source_socket_dir, &source.socket_dir)?;
            primary_sessions.insert(source_session);
        }
    }
    if primary_sessions.is_empty() {
        return Ok(Vec::new());
    }

    quiesce_browserless_shared_runtime_lanes(
        &paths.current_selector.join("bin/agent-browser"),
        &primary_sessions,
        &source_socket_dir,
    )
}

fn require_runtime_host_quiesce_source_socket(
    selected_socket_dir: &Path,
    source_socket_dir: &Path,
) -> Result<(), String> {
    if source_socket_dir != selected_socket_dir {
        return Err("runtime_host_quiesce_source_socket_changed".to_string());
    }
    Ok(())
}

fn quiesce_browserless_shared_runtime_lanes_with<Observe, Close>(
    primary_sessions: &std::collections::BTreeSet<String>,
    lanes: Vec<String>,
    mut observe: Observe,
    mut close: Close,
) -> Result<Vec<String>, String>
where
    Observe: FnMut(&str) -> Result<Value, String>,
    Close: FnMut(&str) -> Result<Value, String>,
{
    let mut closed = Vec::new();
    let lanes = lanes
        .into_iter()
        .filter(|session| !primary_sessions.contains(session))
        .collect::<std::collections::BTreeSet<_>>();
    for session in lanes {
        let status = observe(&session)?;
        let health = status
            .pointer("/data/control_plane/browser_health")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                format!("runtime_host_competing_lane_browser_health_unavailable:{session}")
            })?;
        if health != "NotStarted" {
            return Err(format!(
                "runtime_host_competing_lane_not_browserless:{session}:{health}"
            ));
        }
        let response = close(&session)?;
        if response.get("success").and_then(Value::as_bool) != Some(true) {
            return Err(format!(
                "runtime_host_browserless_lane_close_unconfirmed:{session}"
            ));
        }
        closed.push(session);
    }
    Ok(closed)
}

fn quiesce_browserless_shared_runtime_lanes(
    old_binary: &Path,
    primary_sessions: &std::collections::BTreeSet<String>,
    source_socket_dir: &Path,
) -> Result<Vec<String>, String> {
    let lanes = crate::session_supervisor::runtime_host_supervised_lane_configs()?
        .into_iter()
        .map(|(session, _)| session)
        .collect();
    let closed = quiesce_browserless_shared_runtime_lanes_with(
        primary_sessions,
        lanes,
        |session| {
            run_agent_json_detailed_in_socket_dir(
                old_binary,
                session,
                &["service", "status"],
                Some((source_socket_dir, true)),
            )
            .map_err(|error| error.message)
        },
        |session| {
            run_agent_json_detailed_in_socket_dir(
                old_binary,
                session,
                &["close"],
                Some((source_socket_dir, true)),
            )
            .map_err(|error| error.message)
        },
    )?;
    Ok(closed)
}

fn require_stable_service_state_revision_with<Observe, Wait>(
    mut observe: Observe,
    wait: Wait,
) -> Result<u64, String>
where
    Observe: FnMut() -> Result<u64, String>,
    Wait: FnOnce(),
{
    let before = observe()?;
    wait();
    let after = observe()?;
    if before != after {
        return Err(format!(
            "runtime_host_service_state_writer_not_quiesced:before={before}:after={after}"
        ));
    }
    Ok(after)
}

fn require_stable_service_state_revision() -> Result<u64, String> {
    let path = crate::native::service_store::JsonServiceStateStore::default_path()?;
    require_stable_service_state_revision_with(
        || {
            let bytes = crate::native::service_state_source::read_document(&path)
                .map(String::into_bytes)
                .map_err(|error| {
                    format!(
                        "runtime_host_service_state_revision_read_failed:{}:{error}",
                        path.display()
                    )
                })?;
            serde_json::from_slice::<Value>(&bytes)
                .map_err(|error| {
                    format!(
                        "runtime_host_service_state_revision_invalid:{}:{error}",
                        path.display()
                    )
                })?
                .get("stateRevision")
                .and_then(Value::as_u64)
                .ok_or_else(|| "runtime_host_service_state_revision_unavailable".to_string())
        },
        || std::thread::sleep(std::time::Duration::from_millis(1_250)),
    )
}

fn clear_exact_reversed_source_handoff_retry(
    service_state: &crate::native::service_model::ServiceState,
    source_session: &str,
    source_socket_dir: &Path,
) -> Result<bool, String> {
    if !crate::validation::is_valid_session_name(source_session) {
        return Err(crate::validation::session_name_error(source_session));
    }
    let path = source_socket_dir.join(format!("{source_session}.handoff.json"));
    let descriptor_bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "runtime_handoff_prepare_retry_read_failed:{source_session}:{error}"
            ));
        }
    };
    let descriptor: crate::native::action_runtime::runtime::RuntimeHandoffDescriptor =
        serde_json::from_slice(&descriptor_bytes).map_err(|error| {
            format!("runtime_handoff_prepare_retry_invalid:{source_session}:{error}")
        })?;
    let Some(proposal) = descriptor.owner_transfer.as_ref() else {
        return Ok(false);
    };
    let Some(current_owner) = service_state
        .runtime_owner_registry
        .owner(&proposal.request.profile_identity_digest)
    else {
        return Ok(false);
    };
    if current_owner.pending_transfer.as_ref() == Some(proposal)
        || !crate::native::action_runtime::runtime::reversed_handoff_retry_matches_current_owner(
            &descriptor.session_name,
            proposal,
            current_owner,
        )
    {
        return Ok(false);
    }
    fs::remove_file(&path).map_err(|error| {
        format!("runtime_handoff_prepare_stale_retry_cleanup_failed:{source_session}:{error}")
    })?;
    Ok(true)
}

fn prepare_runtime_handoff_candidates<Prepare, Retire>(
    logical_browser_id: &str,
    primary_session: &str,
    candidates: Vec<String>,
    mut prepare: Prepare,
    mut retire: Retire,
) -> Result<(String, Value, Vec<String>), (String, RuntimeTransactionCommandFailure)>
where
    Prepare: FnMut(&str) -> Result<Value, RuntimeTransactionCommandFailure>,
    Retire: FnMut(&str) -> Result<(), String>,
{
    let mut retired_aliases = Vec::new();
    let mut selected: Option<(String, Value)> = None;
    for session in candidates {
        match prepare(&session) {
            Ok(payload) => match runtime_handoff_prepare_response_kind(&payload) {
                RuntimeHandoffPrepareResponseKind::NoBrowser => {
                    if let Err(message) = retire(&session) {
                        return Err((
                            session,
                            RuntimeTransactionCommandFailure {
                                kind: RuntimeTransactionCommandFailureKind::CommandFailed,
                                message,
                            },
                        ));
                    }
                    retired_aliases.push(session);
                }
                RuntimeHandoffPrepareResponseKind::LegacyBrowser
                | RuntimeHandoffPrepareResponseKind::Cooperative => {
                    if let Some((selected_session, _)) = &selected {
                        return Err((
                            session.clone(),
                            RuntimeTransactionCommandFailure {
                                kind: RuntimeTransactionCommandFailureKind::CommandFailed,
                                message: format!(
                                    "runtime_handoff_alternate_browser_conflict:{logical_browser_id}:{selected_session}:{session}"
                                ),
                            },
                        ));
                    }
                    selected = Some((session, payload));
                }
                RuntimeHandoffPrepareResponseKind::Invalid => {
                    return Err((
                        session.clone(),
                        RuntimeTransactionCommandFailure {
                            kind: RuntimeTransactionCommandFailureKind::CommandFailed,
                            message: format!("runtime_handoff_prepare_response_invalid:{session}"),
                        },
                    ));
                }
            },
            Err(error)
                if matches!(
                    error.kind,
                    RuntimeTransactionCommandFailureKind::ObservationOnlyAlias
                        | RuntimeTransactionCommandFailureKind::LegacyTransferredOwnerRejected
                        | RuntimeTransactionCommandFailureKind::BrowserUnavailableAlias
                ) && selected.is_some()
                    && session != primary_session =>
            {
                if let Err(message) = retire(&session) {
                    return Err((
                        session,
                        RuntimeTransactionCommandFailure {
                            kind: RuntimeTransactionCommandFailureKind::CommandFailed,
                            message,
                        },
                    ));
                }
                retired_aliases.push(session);
            }
            Err(error) => return Err((session, error)),
        }
    }
    if let Some((session, payload)) = selected {
        return Ok((session, payload, retired_aliases));
    }
    Err((
        primary_session.to_string(),
        RuntimeTransactionCommandFailure {
            kind: RuntimeTransactionCommandFailureKind::BrowserUnavailableAlias,
            message: format!(
                "runtime_transfer_source_browser_missing:{}",
                logical_browser_id
            ),
        },
    ))
}

fn runtime_handoff_source_disappeared(error: &RuntimeTransactionCommandFailure) -> bool {
    error.kind == RuntimeTransactionCommandFailureKind::BrowserUnavailableAlias
        || error
            .message
            .starts_with("runtime_transfer_source_browser_missing:")
}

#[allow(clippy::too_many_arguments)]
fn adopt_runtime_via_verified_orphan_fallback(
    paths: &InstallPaths,
    candidate_binary: &Path,
    transaction_id: &str,
    transaction_revision: u64,
    service_state: &crate::native::service_model::ServiceState,
    migration: &mut crate::runtime_adoption::RuntimeMigrationRecord,
    handoffs: &mut Vec<PreparedRuntimeHandoff>,
    source_session: &str,
    legacy_transferred_owner_rejected: bool,
    legacy_prepare_v1: bool,
    source_socket_dir: Option<&Path>,
    source_is_runtime_host: bool,
    source_process_identity: Option<crate::process_identity::RecordedProcessIdentity>,
) -> Result<RuntimeTransferEvidence, String> {
    use crate::runtime_adoption::{BrowserAdoptionMode, RuntimeDisposition};

    if legacy_transferred_owner_rejected {
        if !legacy_transferred_owner_prepare_rejection_can_fallback(
            service_state,
            migration,
            source_session,
            source_is_runtime_host,
        ) {
            return Err("runtime_owner_current_evidence_mismatch: transferred owner fallback evidence is incomplete".to_string());
        }
    } else if !runtime_source_session_is_bound(
        service_state,
        &migration.logical_browser_id,
        source_session,
    ) {
        return Err(format!(
            "runtime_orphan_logical_browser_not_session_bound:{}",
            migration.logical_browser_id
        ));
    }
    let candidate_session = orphan_candidate_session(migration, transaction_id);
    let expected_owner = service_state
        .runtime_owner_registry
        .owner(&migration.profile_identity_digest)
        .cloned();
    if expected_owner.is_none()
        && !legacy_ownerless_orphan_bootstrap_allowed(
            migration,
            legacy_transferred_owner_rejected,
            legacy_prepare_v1,
        )
    {
        return Err(format!(
            "legacy_daemon_owner_missing:{}",
            migration.logical_browser_id
        ));
    }
    handoffs.push(PreparedRuntimeHandoff {
        source_session: source_session.to_string(),
        candidate_session: candidate_session.clone(),
        source_socket_dir: source_socket_dir.map(|path| path.display().to_string()),
        source_runtime_host: source_is_runtime_host,
        source_process_identity,
        mode: BrowserAdoptionMode::OrphanAdoption,
        committed: false,
        source_finalized: false,
        irreversible_source_revocation: false,
    });
    let handoff_index = handoffs.len() - 1;
    let revocation = if source_is_runtime_host {
        revoke_runtime_host_lane_effect_authority(
            expected_owner.as_ref(),
            &mut handoffs[handoff_index].irreversible_source_revocation,
        )
    } else {
        revoke_legacy_daemon_effect_authority(
            paths,
            source_session,
            expected_owner.as_ref(),
            &mut handoffs[handoff_index].irreversible_source_revocation,
        )
    };
    if let Err(error) = revocation {
        if handoffs[handoff_index].irreversible_source_revocation {
            migration.disposition = RuntimeDisposition::OrphanAdoption;
            let reason = "legacy_daemon_effect_authority_revocation_incomplete";
            if !migration.reason_codes.iter().any(|value| value == reason) {
                migration.reason_codes.push(reason.to_string());
            }
        }
        return Err(error);
    }
    migration.disposition = RuntimeDisposition::OrphanAdoption;
    let reason = if legacy_transferred_owner_rejected {
        "legacy_transferred_owner_prepare_rejected_effect_authority_revoked"
    } else if legacy_prepare_v1 {
        "legacy_daemon_protocol_v1_effect_authority_revoked"
    } else {
        "legacy_daemon_protocol_unavailable_effect_authority_revoked"
    };
    if !migration.reason_codes.iter().any(|value| value == reason) {
        migration.reason_codes.push(reason.to_string());
    }
    let resumed = run_candidate_agent_json(
        candidate_binary,
        &candidate_session,
        transaction_id,
        transaction_revision,
        &[
            "handoff",
            "resume",
            "--source-session",
            source_session,
            "--logical-browser-id",
            &migration.logical_browser_id,
        ],
    )?;
    handoffs[handoff_index].committed = true;
    let receipt = owner_transfer_receipt(&resumed)?;
    migration.adoption_receipt_id = Some(receipt.receipt_id.clone());
    Ok(RuntimeTransferEvidence {
        logical_browser_id: migration.logical_browser_id.clone(),
        candidate_session,
        receipt,
    })
}

fn legacy_ownerless_orphan_bootstrap_allowed(
    migration: &crate::runtime_adoption::RuntimeMigrationRecord,
    legacy_transferred_owner_rejected: bool,
    legacy_prepare_v1: bool,
) -> bool {
    !legacy_transferred_owner_rejected
        && legacy_prepare_v1
        && migration
            .reason_codes
            .iter()
            .any(|reason| reason == "cooperative_owner_registration_required")
}

fn runtime_source_session_is_bound(
    service_state: &crate::native::service_model::ServiceState,
    logical_browser_id: &str,
    source_session: &str,
) -> bool {
    // A failed transaction may leave its transaction-scoped candidate session
    // as the retained browser alias after the owner registry has rolled back.
    // The service session's exact browser binding authorizes a new candidate
    // to re-adopt that browser without reusing the prior candidate daemon.
    logical_browser_id == format!("session:{source_session}")
        || service_state
            .sessions
            .get(source_session)
            .is_some_and(|session| {
                session
                    .browser_ids
                    .iter()
                    .any(|browser_id| browser_id == logical_browser_id)
            })
        || service_state.remote_view_handoffs.values().any(|handoff| {
            handoff.state == "ready"
                && handoff.browser_id.as_deref() == Some(logical_browser_id)
                && handoff.session_name.as_deref() == Some(source_session)
                && handoff
                    .presentation_receipt
                    .as_ref()
                    .is_some_and(|receipt| {
                        receipt.state == "ready"
                            && receipt.logical_browser_id == logical_browser_id
                            && service_state
                                .runtime_owner_registry
                                .owners()
                                .values()
                                .any(|owner| {
                                    owner.state
                                        == crate::runtime_owner_transfer::ProfileOwnerState::Ready
                                        && owner.browser_id == logical_browser_id
                                        && owner.daemon_session_route == source_session
                                        && Some(owner.owner_generation)
                                            == receipt.daemon_owner_generation
                                        && receipt.process_instance_digest.as_deref()
                                            == Some(owner.process_instance_digest.as_str())
                                })
                    })
        })
}

/// Revokes one legacy daemon only after its recorded process identity proves it
/// matches a binary hash from a sealed retained generation. The browser
/// process is not signaled; the candidate must independently prove and adopt
/// that orphan.
fn revoke_legacy_daemon_effect_authority(
    paths: &InstallPaths,
    source_session: &str,
    expected_owner: Option<&crate::runtime_owner_transfer::ProfileOwner>,
    source_authority_unavailable: &mut bool,
) -> Result<(), String> {
    let identity = legacy_daemon_identity_for_revocation(
        source_session,
        crate::connection::load_daemon_process_identity,
        crate::connection::daemon_ready,
    )?;
    if let Some(identity) = identity {
        let authorized_binary_hashes =
            authorized_runtime_generation_binary_hashes(&paths.generations_dir)?;
        revoke_verified_legacy_daemon_process(
            &identity,
            &authorized_binary_hashes,
            LEGACY_DAEMON_EXIT_TIMEOUT,
            source_authority_unavailable,
        )?;
    } else {
        // No route can accept effects and no process identity exists to signal.
        // The owner-generation transition below is the effect-authority fence;
        // any stale in-memory binding will fail its next registry check.
        *source_authority_unavailable = true;
    }

    let deadline = std::time::Instant::now() + LEGACY_DAEMON_EXIT_TIMEOUT;
    while crate::connection::daemon_ready(source_session) {
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "legacy_daemon_effect_authority_still_reachable:{source_session}"
            ));
        }
        std::thread::sleep(LEGACY_DAEMON_EXIT_POLL_INTERVAL);
    }
    std::thread::sleep(std::time::Duration::from_millis(150));
    if crate::connection::daemon_ready(source_session) {
        return Err(format!(
            "legacy_daemon_effect_authority_reappeared:{source_session}"
        ));
    }
    if let Some(expected_owner) = expected_owner {
        let repository =
            crate::native::service_store::LockedServiceStateRepository::default_json()?;
        crate::native::runtime_lifecycle::RuntimeLifecycleAuthority::new(&repository)
            .revoke_legacy_owner(
                &expected_owner.profile_identity_digest,
                &expected_owner.browser_id,
                &expected_owner.daemon_session_route,
                &expected_owner.owner_id,
                expected_owner.owner_generation,
            )?;
    }
    Ok(())
}

fn legacy_daemon_identity_for_revocation(
    session: &str,
    load_identity: impl FnOnce(&str) -> Result<crate::process_identity::RecordedProcessIdentity, String>,
    route_ready: impl FnOnce(&str) -> bool,
) -> Result<Option<crate::process_identity::RecordedProcessIdentity>, String> {
    match load_identity(session) {
        Ok(identity) => Ok(Some(identity)),
        Err(_error) if !route_ready(session) => Ok(None),
        Err(error) => Err(format!(
            "legacy_daemon_identity_unavailable_while_reachable:{session}:{error}"
        )),
    }
}

fn revoke_verified_legacy_daemon_process(
    identity: &crate::process_identity::RecordedProcessIdentity,
    authorized_binary_hashes: &std::collections::BTreeSet<String>,
    exit_timeout: std::time::Duration,
    source_authority_unavailable: &mut bool,
) -> Result<(), String> {
    let recorded_executable = identity
        .executable_path
        .as_deref()
        .ok_or_else(|| "legacy_daemon_executable_identity_unavailable".to_string())?;
    let recorded = Path::new(recorded_executable)
        .canonicalize()
        .map_err(|error| format!("legacy_daemon_recorded_binary_unavailable:{error}"))?;
    let recorded_hash = workstation_file_sha256(&recorded)?;
    if !authorized_binary_hashes.contains(&recorded_hash) {
        return Err("legacy_daemon_executable_provenance_mismatch".to_string());
    }

    let Some(process) = crate::process_identity::VerifiedProcessTermination::open(identity)? else {
        *source_authority_unavailable = true;
        return Ok(());
    };
    process.signal(crate::process_identity::VerifiedProcessSignal::Kill)?;
    *source_authority_unavailable = true;
    let deadline = std::time::Instant::now() + exit_timeout;
    while process.is_running()? {
        if std::time::Instant::now() >= deadline {
            return Err("legacy_daemon_exact_process_exit_timeout".to_string());
        }
        std::thread::sleep(LEGACY_DAEMON_EXIT_POLL_INTERVAL);
    }
    Ok(())
}

fn authorized_runtime_generation_binary_hashes(
    generations_dir: &Path,
) -> Result<std::collections::BTreeSet<String>, String> {
    let mut hashes = std::collections::BTreeSet::new();
    for entry in fs::read_dir(generations_dir).map_err(display_io(
        "read installed runtime generations",
        generations_dir,
    ))? {
        let entry = entry.map_err(|error| {
            format!("Unable to read installed runtime generation entry: {error}")
        })?;
        let generation_path = entry.path();
        if !generation_path.is_dir() {
            continue;
        }
        let generation_id = entry.file_name().to_string_lossy().into_owned();
        let manifest_path = generation_path.join("generation.json");
        let manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).map_err(
            display_io("read installed runtime generation manifest", &manifest_path),
        )?)
        .map_err(|error| {
            format!(
                "Installed runtime generation manifest is invalid for '{generation_id}': {error}"
            )
        })?;
        let declared_generation = manifest
            .get("generationId")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("installed runtime generation id is missing:{generation_id}"))?;
        let declared_hash = manifest
            .get("binarySha256")
            .and_then(Value::as_str)
            .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| {
                format!("installed runtime generation binary hash is invalid:{generation_id}")
            })?;
        if declared_generation != generation_id {
            return Err(format!(
                "installed runtime generation manifest identity mismatch:{generation_id}"
            ));
        }
        validate_sealed_generation_tree(&generation_path)?;
        let actual_hash = workstation_file_sha256(&generation_path.join("bin/agent-browser"))?;
        if actual_hash != declared_hash {
            return Err(format!(
                "installed runtime generation binary hash mismatch:{generation_id}"
            ));
        }
        hashes.insert(actual_hash);
    }
    if hashes.is_empty() {
        return Err("installed runtime generation provenance is unavailable".to_string());
    }
    Ok(hashes)
}

fn resolve_runtime_source_session(
    service_state: &crate::native::service_model::ServiceState,
    migration: &crate::runtime_adoption::RuntimeMigrationRecord,
) -> Result<Option<String>, String> {
    resolve_runtime_source_session_with_probe(service_state, migration, |session| {
        crate::connection::daemon_ready(session)
    })
}

fn resolve_runtime_source_session_with_probe(
    service_state: &crate::native::service_model::ServiceState,
    migration: &crate::runtime_adoption::RuntimeMigrationRecord,
    session_ready: impl Fn(&str) -> bool,
) -> Result<Option<String>, String> {
    let mut candidates = std::collections::BTreeSet::new();
    if let Some(owner) = service_state
        .runtime_owner_registry
        .owner(&migration.profile_identity_digest)
    {
        if owner.state != crate::runtime_owner_transfer::ProfileOwnerState::Orphaned {
            candidates.insert(owner.daemon_session_route.clone());
        }
    }
    if let Some(browser) = service_state.browsers.get(&migration.logical_browser_id) {
        candidates.extend(browser.active_session_ids.iter().cloned());
    }
    candidates.retain(|value| !value.trim().is_empty());
    if candidates.is_empty() {
        candidates.extend(
            migration
                .session_names
                .iter()
                .filter(|session| !session.trim().is_empty())
                .cloned(),
        );
    }
    if candidates.is_empty() {
        if let Some(session) = migration.logical_browser_id.strip_prefix("session:") {
            let session_is_unbound_or_matches =
                service_state.sessions.get(session).is_none_or(|record| {
                    record
                        .browser_ids
                        .iter()
                        .any(|browser_id| browser_id == &migration.logical_browser_id)
                });
            if session_is_unbound_or_matches {
                candidates.insert(session.to_string());
            }
        }
    }
    let live_candidates = candidates
        .iter()
        .filter(|session| session_ready(session))
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    if !live_candidates.is_empty() {
        candidates = live_candidates;
    }
    if candidates.len() > 1 {
        return Err(format!(
            "runtime_transfer_source_session_ambiguous:{}",
            migration.logical_browser_id
        ));
    }
    Ok(candidates.into_iter().next())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeTransactionCommandFailureKind {
    ProtocolUnavailable,
    LegacyTransferredOwnerRejected,
    ObservationOnlyAlias,
    BrowserUnavailableAlias,
    CommandFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RuntimeTransactionCommandFailure {
    kind: RuntimeTransactionCommandFailureKind,
    message: String,
}

fn runtime_transaction_failure_kind(
    payload: Option<&Value>,
    diagnostic: &str,
    command_args: &[&str],
) -> RuntimeTransactionCommandFailureKind {
    let handoff_command = command_args.first().copied() == Some("handoff");
    let typed_unknown = payload
        .and_then(|value| value.get("type"))
        .and_then(Value::as_str)
        .is_some_and(|value| matches!(value, "unknown_command" | "unknown_subcommand"));
    let normalized = diagnostic.to_ascii_lowercase();
    let textual_unknown = handoff_command
        && (normalized.contains("unknown command") || normalized.contains("unknown subcommand"))
        && normalized.contains("handoff");
    let legacy_transferred_owner_rejected = command_args == ["handoff", "prepare"]
        && (normalized.contains("runtime_owner_current_evidence_mismatch:")
            || normalized.contains("runtime_owner_generation_stale:"));
    let observation_only_alias = command_args == ["handoff", "prepare"]
        && normalized.contains("runtime_owner_observation_only:");
    let browser_unavailable_alias =
        command_args == ["handoff", "prepare"] && normalized.contains("browser pid is unavailable");
    if handoff_command && (typed_unknown || textual_unknown) {
        RuntimeTransactionCommandFailureKind::ProtocolUnavailable
    } else if legacy_transferred_owner_rejected {
        RuntimeTransactionCommandFailureKind::LegacyTransferredOwnerRejected
    } else if observation_only_alias {
        RuntimeTransactionCommandFailureKind::ObservationOnlyAlias
    } else if browser_unavailable_alias {
        RuntimeTransactionCommandFailureKind::BrowserUnavailableAlias
    } else {
        RuntimeTransactionCommandFailureKind::CommandFailed
    }
}

fn legacy_transferred_owner_prepare_rejection_can_fallback(
    service_state: &crate::native::service_model::ServiceState,
    migration: &crate::runtime_adoption::RuntimeMigrationRecord,
    source_session: &str,
    source_is_runtime_host: bool,
) -> bool {
    service_state
        .runtime_owner_registry
        .owner(&migration.profile_identity_digest)
        .is_some_and(|owner| {
            owner.state == crate::runtime_owner_transfer::ProfileOwnerState::Ready
                && owner.pending_transfer.is_none()
                && owner.browser_id == migration.logical_browser_id
                && owner.daemon_session_route == source_session
                && (owner.owner_generation > 1
                    || (source_is_runtime_host
                        && !service_state
                            .runtime_owner_registry
                            .lifecycle_records()
                            .contains_key(&owner.browser_id)))
        })
}

/// Fence one legacy lane on a shared runtime host without stopping that host.
///
/// Older installed hosts can have an exact ready owner without the lifecycle
/// record required by current handoff admission. All source prepares finish
/// before this fallback runs. Advancing only that exact owner generation makes
/// the stale in-memory lane observation-only, while the host remains available
/// to surrender its other browsers before supervisor takeover retires it.
fn revoke_runtime_host_lane_effect_authority(
    expected_owner: Option<&crate::runtime_owner_transfer::ProfileOwner>,
    source_authority_unavailable: &mut bool,
) -> Result<(), String> {
    let expected_owner =
        expected_owner.ok_or_else(|| "runtime_host_lane_owner_missing".to_string())?;
    let repository = crate::native::service_store::LockedServiceStateRepository::default_json()?;
    crate::native::runtime_lifecycle::RuntimeLifecycleAuthority::new(&repository)
        .revoke_legacy_owner(
            &expected_owner.profile_identity_digest,
            &expected_owner.browser_id,
            &expected_owner.daemon_session_route,
            &expected_owner.owner_id,
            expected_owner.owner_generation,
        )?;
    *source_authority_unavailable = true;
    Ok(())
}

fn run_agent_json_detailed_in_socket_dir(
    binary: &Path,
    session: &str,
    command_args: &[&str],
    runtime: Option<(&Path, bool)>,
) -> Result<Value, RuntimeTransactionCommandFailure> {
    retry_no_effect_runtime_handoff_prepare(command_args, || {
        run_agent_json_detailed_in_socket_dir_with(binary, session, command_args, runtime, |_| {})
    })
}

fn retry_no_effect_runtime_handoff_prepare<Run>(
    command_args: &[&str],
    mut run: Run,
) -> Result<Value, RuntimeTransactionCommandFailure>
where
    Run: FnMut() -> Result<Value, RuntimeTransactionCommandFailure>,
{
    const MAX_ATTEMPTS: u8 = 3;
    let retry_stale_revision = command_args == ["handoff", "prepare"];
    let mut attempts = 0_u8;
    loop {
        attempts = attempts.saturating_add(1);
        match run() {
            Err(error)
                if retry_stale_revision
                    && attempts < MAX_ATTEMPTS
                    && error.kind == RuntimeTransactionCommandFailureKind::CommandFailed
                    && error.message.contains("service_state_stale_revision:") =>
            {
                continue;
            }
            result => return result,
        }
    }
}

fn run_agent_json_detailed_in_socket_dir_with(
    binary: &Path,
    session: &str,
    command_args: &[&str],
    runtime: Option<(&Path, bool)>,
    configure: impl FnOnce(&mut Command),
) -> Result<Value, RuntimeTransactionCommandFailure> {
    let mut command = Command::new(binary);
    command.args(["--json", "--session", session]);
    if !command_args.contains(&"--service-state-lock-timeout-ms") {
        command.args(["--service-state-lock-timeout-ms", "30000"]);
    }
    command
        .args(command_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some((socket_dir, runtime_host)) = runtime {
        command
            .env(
                crate::runtime_host::RUNTIME_HOST_ENV,
                if runtime_host { "1" } else { "0" },
            )
            .env("AGENT_BROWSER_SOCKET_DIR", socket_dir);
    }
    configure(&mut command);
    let output = command
        .output()
        .map_err(|error| RuntimeTransactionCommandFailure {
            kind: RuntimeTransactionCommandFailureKind::CommandFailed,
            message: format!(
                "Unable to run runtime transaction client {} for session '{session}': {error}",
                binary.display()
            ),
        })?;
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let payload: Value = serde_json::from_slice(&output.stdout).map_err(|error| {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let diagnostic = format!("{stdout}\n{stderr}");
        RuntimeTransactionCommandFailure {
            kind: runtime_transaction_failure_kind(None, &diagnostic, command_args),
            message: format!(
                "Runtime transaction client returned invalid JSON for session '{session}': {error}; {stderr}"
            ),
        }
    })?;
    if !output.status.success() || payload.get("success").and_then(Value::as_bool) != Some(true) {
        let message = payload
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or(stderr);
        return Err(RuntimeTransactionCommandFailure {
            kind: runtime_transaction_failure_kind(Some(&payload), &message, command_args),
            message: format!(
                "Runtime transaction command failed for session '{session}': {message}"
            ),
        });
    }
    Ok(payload)
}

fn candidate_runtime_host_socket_dir(transaction_id: &str) -> Result<PathBuf, String> {
    if transaction_id.trim().is_empty()
        || !transaction_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err("candidate_runtime_host_transaction_id_invalid".to_string());
    }
    let runtime_root = if let Some(root) = env::var_os("AGENT_BROWSER_WORKSTATION_ROOT") {
        PathBuf::from(root).join(".agent-browser/runtime-hosts")
    } else if let Some(runtime_dir) = env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        runtime_dir.join("agent-browser/runtime-hosts")
    } else {
        dirs::home_dir()
            .ok_or_else(|| "Unable to determine home directory".to_string())?
            .join(".agent-browser/runtime-hosts")
    };
    Ok(candidate_runtime_host_socket_dir_in(
        &runtime_root,
        transaction_id,
    ))
}

fn candidate_runtime_host_socket_dir_in(runtime_root: &Path, transaction_id: &str) -> PathBuf {
    let digest = workstation_bytes_sha256(transaction_id.as_bytes());
    runtime_root.join(&digest[..16])
}

fn capture_runtime_host_identity(
    socket_dir: &Path,
    generation_id: &str,
    binary_sha256: &str,
    observation_only: bool,
) -> Result<
    (
        crate::runtime_adoption::RuntimeHostIdentityEvidence,
        crate::runtime_host_ingress::RuntimeHostBackend,
    ),
    String,
> {
    let manifest_path = socket_dir.join("runtime-host.json");
    let identity_path = socket_dir.join("runtime-host.identity.json");
    let sha_path = socket_dir.join("runtime-host.sha256");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let (manifest, identity) = loop {
        let manifest = fs::read(&manifest_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let identity = fs::read(&identity_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        if let (Some(manifest), Some(identity)) = (manifest, identity) {
            break (manifest, identity);
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "runtime_host_executable_identity_not_ready: socketDir={} manifestReady={} identityReady={}",
                socket_dir.display()
                , manifest_path.is_file()
                , identity_path.is_file()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    let manifest: crate::runtime_host::RuntimeHostManifest = manifest;
    let identity: crate::process_identity::RecordedProcessIdentity = identity;
    let executable_sha256 = manifest.executable_generation.clone();
    if executable_sha256 != binary_sha256 {
        return Err("runtime_host_executable_identity_mismatch".to_string());
    }
    if let Ok(sidecar_sha256) = fs::read_to_string(&sha_path) {
        let sidecar_sha256 = sidecar_sha256.trim();
        if sidecar_sha256 != "pending" && sidecar_sha256 != executable_sha256 {
            return Err("runtime_host_executable_identity_sidecar_mismatch".to_string());
        }
    }
    if manifest.schema_version != "agent-browser.runtime-host.v1"
        || manifest.pid != identity.pid
        || manifest.executable_generation != executable_sha256
        || manifest.socket_identity.trim().is_empty()
        || identity.start_token.trim().is_empty()
    {
        return Err("runtime_host_identity_inconsistent".to_string());
    }
    let evidence = crate::runtime_adoption::RuntimeHostIdentityEvidence {
        endpoint_key: crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY.to_string(),
        generation_id: generation_id.to_string(),
        binary_sha256: executable_sha256.clone(),
        pid: identity.pid,
        process_start_token: identity.start_token,
        socket_identity: manifest.socket_identity.clone(),
        observation_only,
    };
    let backend = crate::runtime_host_ingress::RuntimeHostBackend {
        topology: crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
        generation_id: generation_id.to_string(),
        socket_dir: socket_dir.to_path_buf(),
        binary_sha256: executable_sha256,
        host_id: manifest.host_id,
        pid: manifest.pid,
        socket_identity: manifest.socket_identity,
    };
    Ok((evidence, backend))
}

/// Find one exact live replacement beside a dead selected runtime-host socket.
/// Partial directories are ignored as retained evidence. More than one exact
/// same-generation process is ambiguous and remains an operator-visible stop.
fn discover_same_generation_runtime_host_replacement(
    selected: &crate::runtime_host_ingress::RuntimeHostBackend,
) -> Result<
    Option<(
        crate::runtime_adoption::RuntimeHostIdentityEvidence,
        crate::runtime_host_ingress::RuntimeHostBackend,
    )>,
    String,
> {
    let root = selected
        .socket_dir
        .parent()
        .ok_or_else(|| "runtime_host_ingress_selected_socket_root_missing".to_string())?;
    let entries = fs::read_dir(root).map_err(display_io("read runtime host socket root", root))?;
    let mut replacements = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let socket_dir = entry.path();
        if socket_dir == selected.socket_dir || !socket_dir.is_dir() {
            continue;
        }
        if !socket_dir.join("runtime-host.json").is_file()
            || !socket_dir.join("runtime-host.identity.json").is_file()
            || !socket_dir.join("runtime-host.sha256").is_file()
        {
            continue;
        }
        let Ok((evidence, backend)) = capture_runtime_host_identity(
            &socket_dir,
            &selected.generation_id,
            &selected.binary_sha256,
            false,
        ) else {
            continue;
        };
        let exact_process = matches!(
            crate::process_identity::observe_process(backend.pid),
            crate::process_identity::ProcessObservation::Observed(observed)
                if observed.start_token.as_deref() == Some(evidence.process_start_token.as_str())
        );
        if exact_process {
            replacements.push((evidence, backend));
        }
    }
    if replacements.len() > 1 {
        return Err(format!(
            "runtime_host_ingress_same_generation_replacement_ambiguous:{}",
            replacements.len()
        ));
    }
    Ok(replacements.pop())
}

fn stage_candidate_runtime_host_ingress(
    paths: &InstallPaths,
    transaction: &mut crate::runtime_adoption::UpgradeTransaction,
    candidate: crate::runtime_host_ingress::RuntimeHostBackend,
) -> Result<(), String> {
    let repository = crate::runtime_host_ingress::RuntimeHostIngressRepository::new(
        crate::runtime_host_ingress::RuntimeHostIngressRepository::default_path(),
    );
    let registry = match repository.load() {
        Ok(registry) => registry,
        Err(error) if error.contains("Unable to read runtime host ingress state") => {
            let old_generation = transaction
                .old_generation_id
                .as_deref()
                .ok_or_else(|| "runtime_host_ingress_old_generation_missing".to_string())?;
            let old_socket_dir = crate::connection::get_socket_dir();
            let old_sha_path = old_socket_dir.join("runtime-host.sha256");
            if old_sha_path.is_file() {
                let old_sha = fs::read_to_string(&old_sha_path)
                    .map_err(display_io("read old runtime host hash", &old_sha_path))?;
                let (old_identity, old_backend) = capture_runtime_host_identity(
                    &old_socket_dir,
                    old_generation,
                    old_sha.trim(),
                    false,
                )?;
                crate::runtime_adoption::record_runtime_host_identity(
                    transaction,
                    false,
                    old_identity,
                )?;
                repository.initialize(old_backend)?
            } else {
                let old_binary = paths.current_selector.join("bin/agent-browser");
                let legacy_backend = crate::runtime_host_ingress::RuntimeHostBackend {
                    topology: crate::runtime_host_ingress::RuntimeHostTopology::LegacyPerSession,
                    generation_id: old_generation.to_string(),
                    socket_dir: old_socket_dir,
                    binary_sha256: workstation_file_sha256(&old_binary)?,
                    host_id: format!(
                        "legacy-runtime-set:{}",
                        transaction
                            .runtime_census_digest
                            .as_deref()
                            .unwrap_or("unknown")
                    ),
                    pid: 0,
                    socket_identity: "legacy-per-session-endpoints".to_string(),
                };
                repository.initialize(legacy_backend)?
            }
        }
        Err(error) => return Err(error),
    };
    let old_generation = transaction
        .old_generation_id
        .as_deref()
        .ok_or_else(|| "runtime_host_ingress_old_generation_missing".to_string())?;
    let registry = if registry.selected_backend().generation_id != old_generation {
        let selected = registry.selected_backend();
        let fallback_matches = registry
            .fallback_backend()
            .is_some_and(|fallback| fallback.generation_id == old_generation);
        let selected_is_missing = matches!(
            crate::process_identity::observe_process(selected.pid),
            crate::process_identity::ProcessObservation::Missing
        );
        if registry.active_transaction_id.is_none()
            && registry.candidate_backend().is_none()
            && fallback_matches
            && selected_is_missing
        {
            repository.recover_dead_selected_backend(
                registry.revision,
                &selected.generation_id,
                selected.pid,
                old_generation,
            )?
        } else {
            return Err("runtime_host_ingress_selected_generation_drift".to_string());
        }
    } else {
        registry
    };
    if selected_runtime_host_capture_required(
        registry.selected_backend().topology,
        matches!(
            crate::process_identity::observe_process(registry.selected_backend().pid),
            crate::process_identity::ProcessObservation::Missing
        ),
        transaction
            .runtime_host_convergence
            .as_ref()
            .is_some_and(|convergence| convergence.old_host.is_some()),
    ) {
        return Err(
            "runtime_host_ingress_selected_identity_not_captured_before_transfer".to_string(),
        );
    }
    repository.stage_candidate(registry.revision, &transaction.transaction_id, candidate)?;
    Ok(())
}

fn selected_runtime_host_capture_required(
    topology: crate::runtime_host_ingress::RuntimeHostTopology,
    selected_host_absent: bool,
    old_host_present: bool,
) -> bool {
    topology == crate::runtime_host_ingress::RuntimeHostTopology::SingleHost
        && !selected_host_absent
        && !old_host_present
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectedRuntimeHostCaptureAction {
    Skip,
    CaptureExact,
    RefreshIdentity,
}

fn selected_runtime_host_capture_action(
    topology: crate::runtime_host_ingress::RuntimeHostTopology,
    selected_host_absent: bool,
    old_host_present: bool,
    boot_epoch_status: crate::process_identity::BootEpochStatus,
) -> SelectedRuntimeHostCaptureAction {
    if old_host_present || topology != crate::runtime_host_ingress::RuntimeHostTopology::SingleHost
    {
        SelectedRuntimeHostCaptureAction::Skip
    } else if selected_host_absent
        || matches!(
            boot_epoch_status,
            crate::process_identity::BootEpochStatus::Missing
                | crate::process_identity::BootEpochStatus::Prior
        )
    {
        SelectedRuntimeHostCaptureAction::RefreshIdentity
    } else {
        SelectedRuntimeHostCaptureAction::CaptureExact
    }
}

/// Re-observe a live selected host when its persisted boot epoch is missing or
/// prior, then CAS-refresh only the same generation, socket, and binary scope.
/// When the selected process is positively absent, an exact candidate binary
/// already serving that socket may be used as the transfer source without
/// changing selected ingress authority. The transaction-specific candidate
/// remains the only backend eligible for the later ingress commit.
fn capture_selected_runtime_host_before_transfer(
    transaction: &mut crate::runtime_adoption::UpgradeTransaction,
) -> Result<(), String> {
    let repository = crate::runtime_host_ingress::RuntimeHostIngressRepository::new(
        crate::runtime_host_ingress::RuntimeHostIngressRepository::default_path(),
    );
    capture_selected_runtime_host_in(
        transaction,
        &repository,
        &crate::native::browser_session_store::BrowserSessionSqliteStore::default_sqlite_path()?,
    )
}

/// A graceful host exit removes the socket and ownership files. During a
/// record migration the old executable must stay stopped, so asking it to
/// republish those files would prevent the new host from starting.
fn stopped_record_migration_source(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
    registry: &crate::runtime_host_ingress::RuntimeHostIngressRegistry,
    database: &Path,
) -> Result<bool, String> {
    use crate::native::browser_session_store::BROWSER_RUNTIME_DATABASE_RECORD_SCHEMA;
    use crate::process_identity::{observe_process, BootEpochStatus, ProcessObservation};
    use rusqlite::{Connection, OpenFlags};

    let selected = registry.selected_backend();
    if registry.boot_epoch_status() != BootEpochStatus::Current
        || registry.active_transaction_id.is_some()
        || registry.candidate_backend().is_some()
        || registry.fallback_backend().is_some()
        || transaction.old_generation_id.as_ref() != Some(&selected.generation_id)
        || !matches!(observe_process(selected.pid), ProcessObservation::Missing)
    {
        return Ok(false);
    }
    // A replacement can use a different socket in this namespace. Leave
    // discovery and identity qualification to the normal refresh path.
    let root = selected
        .socket_dir
        .parent()
        .ok_or("runtime_host_ingress_selected_socket_root_missing")?;
    let entries = fs::read_dir(root).map_err(display_io("read runtime host socket root", root))?;
    for entry in entries {
        let entry = entry.map_err(display_io("read runtime host entry", root))?;
        let kind = entry
            .file_type()
            .map_err(display_io("inspect runtime host entry", root))?;
        if kind.is_symlink() {
            return Ok(false);
        }
        if !kind.is_dir() {
            continue;
        }
        for name in [
            "runtime-host.sock",
            "runtime-host.pid",
            "runtime-host.identity.json",
            "runtime-host.json",
        ] {
            match fs::symlink_metadata(entry.path().join(name)) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Ok(false),
            }
        }
    }
    if !database
        .try_exists()
        .map_err(display_io("inspect browser runtime database", database))?
    {
        return Ok(false);
    }
    let db = Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|error| format!("runtime_host_store_inspection_failed:{error}"))?;
    let version: i64 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|error| format!("runtime_host_store_version_failed:{error}"))?;
    Ok((1..BROWSER_RUNTIME_DATABASE_RECORD_SCHEMA).contains(&version))
}

fn capture_selected_runtime_host_in(
    transaction: &mut crate::runtime_adoption::UpgradeTransaction,
    repository: &crate::runtime_host_ingress::RuntimeHostIngressRepository,
    database: &Path,
) -> Result<(), String> {
    let registry = match repository.load() {
        Ok(registry) => registry,
        Err(error) if error.contains("Unable to read runtime host ingress state") => return Ok(()),
        Err(error) => return Err(error),
    };
    let selected = registry.selected_backend();
    let old_host_present = transaction
        .runtime_host_convergence
        .as_ref()
        .is_some_and(|convergence| convergence.old_host.is_some());
    let selected_host_absent = match crate::process_identity::observe_process(selected.pid) {
        crate::process_identity::ProcessObservation::Missing => true,
        crate::process_identity::ProcessObservation::Observed(_) => false,
        crate::process_identity::ProcessObservation::Failed { reason } => {
            return Err(format!(
                "runtime_host_ingress_selected_process_observation_failed: {reason}"
            ))
        }
    };
    let capture_action = selected_runtime_host_capture_action(
        selected.topology,
        selected_host_absent,
        old_host_present,
        registry.boot_epoch_status(),
    );
    if capture_action == SelectedRuntimeHostCaptureAction::Skip {
        return Ok(());
    }
    if capture_action == SelectedRuntimeHostCaptureAction::RefreshIdentity {
        if selected_host_absent
            && stopped_record_migration_source(transaction, &registry, database)?
        {
            // No live owner to retire. Keep ingress unchanged. Candidate
            // startup independently checks all host PIDs before migrating.
            if repository.load()? != registry {
                return Err("runtime_host_ingress_selected_identity_changed".into());
            }
            return Ok(());
        }
        let expected_selected = selected.clone();
        let selected_capture = capture_runtime_host_identity(
            &selected.socket_dir,
            &selected.generation_id,
            &selected.binary_sha256,
            false,
        );
        let (old_identity, observed_backend) = match selected_capture {
            Ok(capture) => capture,
            Err(error)
                if selected_host_absent && error == "runtime_host_executable_identity_mismatch" =>
            {
                capture_runtime_host_identity(
                    &selected.socket_dir,
                    &transaction.candidate_generation_id,
                    &transaction.candidate_binary_sha256,
                    true,
                )?;
                return Ok(());
            }
            Err(error) if selected_host_absent => {
                let Some((replacement_identity, replacement_backend)) =
                    discover_same_generation_runtime_host_replacement(&expected_selected)?
                else {
                    return Err(error);
                };
                repository.adopt_observed_process_replacement(
                    registry.revision,
                    &expected_selected,
                    replacement_backend,
                    &replacement_identity.process_start_token,
                )?;
                return crate::runtime_adoption::record_runtime_host_identity(
                    transaction,
                    false,
                    replacement_identity,
                );
            }
            Err(error) => return Err(error),
        };
        repository.refresh_selected_backend_identity(
            registry.revision,
            &expected_selected,
            observed_backend,
        )?;
        return crate::runtime_adoption::record_runtime_host_identity(
            transaction,
            false,
            old_identity,
        );
    }
    let (old_identity, observed_backend) = capture_runtime_host_identity(
        &selected.socket_dir,
        &selected.generation_id,
        &selected.binary_sha256,
        false,
    )?;
    if &observed_backend != selected {
        return Err("runtime_host_ingress_selected_identity_changed".to_string());
    }
    crate::runtime_adoption::record_runtime_host_identity(transaction, false, old_identity)
}

fn run_candidate_agent_json(
    binary: &Path,
    session: &str,
    transaction_id: &str,
    transaction_revision: u64,
    command_args: &[&str],
) -> Result<Value, String> {
    let socket_dir = candidate_runtime_host_socket_dir(transaction_id)?;
    run_candidate_agent_json_in_socket_dir(
        binary,
        session,
        transaction_id,
        transaction_revision,
        &socket_dir,
        command_args,
    )
}

fn configure_candidate_runtime_admission(
    command: &mut Command,
    transaction_id: &str,
    transaction_revision: u64,
) {
    // Candidate clients and the runtime host they start must inherit the exact
    // drain owner. This lets installer-owned Service reconciliation proceed
    // without reopening admission for unrelated browser mutations.
    command
        .env(
            crate::runtime_adoption::RUNTIME_ADMISSION_TRANSACTION_ID_ENV,
            transaction_id,
        )
        .env(
            crate::runtime_adoption::RUNTIME_ADMISSION_TRANSACTION_REVISION_ENV,
            transaction_revision.to_string(),
        );
}

fn candidate_transaction_command_args<'a>(command_args: &[&'a str]) -> Vec<&'a str> {
    let mut args = command_args.to_vec();
    args.extend([
        "--service-state-lock-timeout-ms",
        CANDIDATE_HANDOFF_STATE_LOCK_TIMEOUT_MS,
    ]);
    args
}

fn run_candidate_agent_json_in_socket_dir(
    binary: &Path,
    session: &str,
    transaction_id: &str,
    transaction_revision: u64,
    socket_dir: &Path,
    command_args: &[&str],
) -> Result<Value, String> {
    fs::create_dir_all(socket_dir).map_err(display_io(
        "create candidate runtime host socket directory",
        socket_dir,
    ))?;
    let transaction_command_args = candidate_transaction_command_args(command_args);
    run_agent_json_detailed_in_socket_dir_with(
        binary,
        session,
        &transaction_command_args,
        Some((socket_dir, true)),
        |command| {
            configure_candidate_runtime_admission(command, transaction_id, transaction_revision);
        },
    )
    .map_err(|error| error.message)
}

fn stage_candidate_runtime_handoff_descriptor(
    source_socket_dir: &Path,
    candidate_socket_dir: &Path,
    source_session: &str,
    prepared: &Value,
) -> Result<PathBuf, String> {
    if !crate::validation::is_valid_session_name(source_session) {
        return Err(crate::validation::session_name_error(source_session));
    }
    let expected_name = format!("{source_session}.handoff.json");
    let expected_source = source_socket_dir.join(&expected_name);
    let reported_source = prepared
        .pointer("/data/handoffPath")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| format!("runtime_handoff_prepare_path_missing:{source_session}"))?;
    let expected_source = fs::canonicalize(&expected_source).map_err(display_io(
        "resolve prepared runtime handoff descriptor",
        &expected_source,
    ))?;
    let reported_source = fs::canonicalize(&reported_source).map_err(display_io(
        "resolve reported runtime handoff descriptor",
        &reported_source,
    ))?;
    if reported_source != expected_source {
        return Err(format!(
            "runtime_handoff_prepare_path_mismatch:{source_session}"
        ));
    }
    let descriptor_bytes = fs::read(&reported_source).map_err(display_io(
        "read prepared runtime handoff descriptor",
        &reported_source,
    ))?;
    let descriptor: Value = serde_json::from_slice(&descriptor_bytes).map_err(|error| {
        format!("runtime_handoff_prepare_descriptor_invalid:{source_session}:{error}")
    })?;
    if descriptor.get("schemaVersion").and_then(Value::as_u64) != Some(2)
        || descriptor.get("sessionName").and_then(Value::as_str) != Some(source_session)
    {
        return Err(format!(
            "runtime_handoff_prepare_descriptor_identity_mismatch:{source_session}"
        ));
    }
    let candidate_session = prepared
        .pointer("/data/candidateSessionName")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("runtime_transfer_candidate_session_missing:{source_session}"))?;
    if descriptor
        .pointer("/ownerTransfer/request/candidateDaemonSessionRoute")
        .and_then(Value::as_str)
        != Some(candidate_session)
    {
        return Err(format!(
            "runtime_handoff_prepare_candidate_identity_mismatch:{source_session}"
        ));
    }
    fs::create_dir_all(candidate_socket_dir).map_err(display_io(
        "create candidate runtime host socket directory",
        candidate_socket_dir,
    ))?;
    let candidate_path = candidate_socket_dir.join(expected_name);
    write_private_json_atomic(&candidate_path, &descriptor)?;
    Ok(candidate_path)
}

fn clear_candidate_runtime_handoff_descriptor(
    transaction_id: &str,
    source_session: &str,
) -> Result<(), String> {
    let path = candidate_runtime_host_socket_dir(transaction_id)?
        .join(format!("{source_session}.handoff.json"));
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "Unable to remove candidate runtime handoff descriptor {}: {error}",
            path.display()
        )),
    }
}

#[derive(Debug)]
struct RuntimeTransferEvidence {
    logical_browser_id: String,
    candidate_session: String,
    receipt: crate::runtime_owner_transfer::OwnerTransferReceipt,
}

#[derive(Debug)]
struct RuntimeTransferOutcome {
    evidence: Vec<RuntimeTransferEvidence>,
    preserved_lane_sessions: std::collections::BTreeSet<String>,
}

fn owner_transfer_receipt(
    payload: &Value,
) -> Result<crate::runtime_owner_transfer::OwnerTransferReceipt, String> {
    let receipt = payload
        .pointer("/data/ownerTransferReceipt")
        .cloned()
        .ok_or_else(|| "runtime_transfer_receipt_missing".to_string())?;
    serde_json::from_value(receipt)
        .map_err(|error| format!("runtime_transfer_receipt_invalid: {error}"))
}

fn commit_prepared_payload_transaction(
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    prepared: &mut PreparedPayloadTransaction,
) -> Result<(), String> {
    mcp_clients::record_population_before(&paths.root, &mut prepared.transaction);
    with_candidate_install_custody(paths, prepared, |prepared| {
        commit_prepared_payload_transaction_unfenced(paths, args, prepared)
    })
}

fn with_candidate_install_custody<T>(
    paths: &InstallPaths,
    prepared: &mut PreparedPayloadTransaction,
    mutation: impl FnOnce(&mut PreparedPayloadTransaction) -> Result<T, String>,
) -> Result<T, String> {
    let custody = candidate_install_custody_from_transaction(&prepared.transaction)?;
    let Some(custody) = custody else {
        return mutation(prepared);
    };
    let coordination =
        crate::candidate_coordination::CandidateCoordinationStore::production(&paths.root);
    coordination.with_active_install(&custody, |proof| {
        prepared.transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(proof)
                .map_err(|error| format!("candidate_install_custody_serialize_failed:{error}"))?,
        );
        mutation(prepared)
    })
}

fn complete_candidate_install_custody<T>(
    paths: &InstallPaths,
    prepared: &mut PreparedPayloadTransaction,
    mutation: impl FnOnce(&mut PreparedPayloadTransaction) -> Result<T, String>,
) -> Result<T, String> {
    let custody = candidate_install_custody_from_transaction(&prepared.transaction)?;
    let Some(custody) = custody else {
        return mutation(prepared);
    };
    let coordination =
        crate::candidate_coordination::CandidateCoordinationStore::production(&paths.root);
    let request_id = format!("complete-{}", prepared.transaction.transaction_id);
    coordination
        .complete_active_install(&custody, &request_id, |proof| {
            prepared.transaction.successor_fields.insert(
                "candidateInstallCustody".to_string(),
                serde_json::to_value(proof).map_err(|error| {
                    format!("candidate_install_custody_serialize_failed:{error}")
                })?,
            );
            mutation(prepared)
        })
        .map(|(result, _)| result)
}

fn ensure_transaction_candidate_install_completed(
    paths: &InstallPaths,
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Result<(), String> {
    let Some(custody) = candidate_install_custody_from_transaction(transaction)? else {
        return Ok(());
    };
    let coordination =
        crate::candidate_coordination::CandidateCoordinationStore::production(&paths.root);
    let request_id = format!("complete-{}", transaction.transaction_id);
    coordination
        .ensure_install_completed(&custody, &request_id)
        .map(|_| ())
}

fn with_transaction_candidate_install_custody<T>(
    paths: &InstallPaths,
    transaction: &mut crate::runtime_adoption::UpgradeTransaction,
    mutation: impl FnOnce(&mut crate::runtime_adoption::UpgradeTransaction) -> Result<T, String>,
) -> Result<T, String> {
    let custody = candidate_install_custody_from_transaction(transaction)?;
    let Some(custody) = custody else {
        return mutation(transaction);
    };
    let coordination =
        crate::candidate_coordination::CandidateCoordinationStore::production(&paths.root);
    coordination.with_active_install(&custody, |proof| {
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(proof)
                .map_err(|error| format!("candidate_install_custody_serialize_failed:{error}"))?,
        );
        mutation(transaction)
    })
}

fn candidate_install_custody_from_transaction(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Result<Option<crate::candidate_coordination::CandidateInstallCustody>, String> {
    let Some(value) = transaction.successor_fields.get("candidateInstallCustody") else {
        return Ok(None);
    };
    let custody: crate::candidate_coordination::CandidateInstallCustody =
        serde_json::from_value(value.clone())
            .map_err(|error| format!("candidate_install_custody_invalid:{error}"))?;
    if custody.schema_version != "agent-browser.candidate-install-custody.v1" {
        return Err("candidate_install_custody_schema_unsupported".to_string());
    }
    Ok(Some(custody))
}

fn commit_prepared_payload_transaction_unfenced(
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    prepared: &mut PreparedPayloadTransaction,
) -> Result<(), String> {
    crate::runtime_adoption::require_runtime_host_convergence_deadline(&prepared.transaction)?;
    commit_candidate_runtime_host_ingress(&prepared.transaction)?;
    if let Err(error) = commit_staged_payload_generation(paths, args, &prepared.staged) {
        let rollback = rollback_runtime_host_ingress(&prepared.transaction);
        return Err(rollback.err().map_or(error.clone(), |rollback| {
            format!("{error}; runtime host ingress rollback failed: {rollback}")
        }));
    }
    if let Err(error) = commit_prepared_service_state_migration(&mut prepared.transaction) {
        let selector = restore_generation_selector(paths, prepared.previous_selector.as_deref());
        let ingress = rollback_runtime_host_ingress(&prepared.transaction);
        return Err(format!(
            "{error}; generation selector rollback={}; runtime host ingress rollback={}",
            selector.err().unwrap_or_else(|| "restored".to_string()),
            ingress.err().unwrap_or_else(|| "restored".to_string())
        ));
    }
    persist_upgrade_transition(
        &prepared.transaction_path,
        &mut prepared.transaction,
        crate::runtime_adoption::UpgradeTransactionState::GenerationCommitted,
        "generation_and_state_committed",
    )?;
    Ok(())
}

fn commit_candidate_runtime_host_ingress(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Result<(), String> {
    let expected_candidate = transaction
        .runtime_host_convergence
        .as_ref()
        .and_then(|convergence| convergence.candidate_host.as_ref())
        .cloned();
    let Some(expected_candidate) = expected_candidate else {
        return Ok(());
    };
    let repository = crate::runtime_host_ingress::RuntimeHostIngressRepository::new(
        crate::runtime_host_ingress::RuntimeHostIngressRepository::default_path(),
    );
    let mut registry = repository.load()?;
    if registry.selected_backend().generation_id == transaction.candidate_generation_id {
        return Ok(());
    }
    if registry.candidate_backend().is_none()
        && install_transaction_requires_forward_completion(transaction)?
    {
        let socket_dir = candidate_runtime_host_socket_dir(&transaction.transaction_id)?;
        let (observed_candidate, backend) = capture_runtime_host_identity(
            &socket_dir,
            &transaction.candidate_generation_id,
            &transaction.candidate_binary_sha256,
            expected_candidate.observation_only,
        )?;
        if observed_candidate != expected_candidate {
            return Err(
                "runtime host ingress candidate identity changed before restage".to_string(),
            );
        }
        registry =
            repository.stage_candidate(registry.revision, &transaction.transaction_id, backend)?;
    }
    if registry.candidate_backend().is_none_or(|candidate| {
        candidate.generation_id != transaction.candidate_generation_id
            || candidate.pid != expected_candidate.pid
            || candidate.binary_sha256 != expected_candidate.binary_sha256
            || candidate.socket_identity != expected_candidate.socket_identity
    }) {
        return Err("runtime host ingress candidate changed before commit".to_string());
    }
    repository.commit_candidate(
        registry.revision,
        &transaction.transaction_id,
        &transaction.candidate_generation_id,
    )?;
    Ok(())
}

fn rollback_runtime_host_ingress(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Result<(), String> {
    if transaction
        .runtime_host_convergence
        .as_ref()
        .and_then(|convergence| convergence.candidate_host.as_ref())
        .is_none()
    {
        return Ok(());
    }
    let path = crate::runtime_host_ingress::RuntimeHostIngressRepository::default_path();
    if !path.is_file() {
        return Ok(());
    }
    let repository = crate::runtime_host_ingress::RuntimeHostIngressRepository::new(path);
    let registry = repository.load()?;
    if registry.selected_backend().generation_id == transaction.candidate_generation_id
        && registry.fallback_backend().is_none()
    {
        return Err("runtime host ingress rollback backend is missing".to_string());
    }
    if registry.active_transaction_id.as_deref() == Some(&transaction.transaction_id)
        || registry.selected_backend().generation_id == transaction.candidate_generation_id
    {
        repository.rollback(
            registry.revision,
            &transaction.transaction_id,
            &transaction.candidate_generation_id,
        )?;
    }
    Ok(())
}

fn begin_post_commit_validation(
    paths: &InstallPaths,
    prepared: &mut PreparedPayloadTransaction,
) -> Result<(), String> {
    mcp_clients::record_population_before(&paths.root, &mut prepared.transaction);
    with_candidate_install_custody(paths, prepared, |prepared| {
        persist_upgrade_transition(
            &prepared.transaction_path,
            &mut prepared.transaction,
            crate::runtime_adoption::UpgradeTransactionState::PostCommitValidating,
            "post_commit_validating",
        )?;
        Ok(())
    })?;
    converge_installed_mcp_clients(paths, prepared)
}

/// Retire persistent clients only after the complete candidate payload is selected.
/// Receipts and custody use short transactions; process waits remain outside locks.
fn converge_installed_mcp_clients(
    paths: &InstallPaths,
    prepared: &mut PreparedPayloadTransaction,
) -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        return Ok(());
    }
    with_candidate_install_custody(paths, prepared, |_| Ok(()))?;
    if selected_generation_id(paths).as_deref()
        != Some(prepared.transaction.candidate_generation_id.as_str())
    {
        return Err("mcp_retirement_selected_generation_changed".to_string());
    }
    mcp_clients::record_population_before(&paths.root, &mut prepared.transaction);
    mcp_clients::retire(&paths.root, |receipt| {
        // Forward-only recovery already recorded its terminal outcome. Attach
        // the observation to the final retirement write that follows it.
        if prepared.transaction.state
            == crate::runtime_adoption::UpgradeTransactionState::OperatorRecoveryRequired
            && matches!(
                receipt["state"].as_str(),
                Some("ready" | "retired" | "stale_clients_remain" | "exit_unproven")
            )
        {
            mcp_clients::record_population_after(&paths.root, &mut prepared.transaction);
        }
        with_candidate_install_custody(paths, prepared, |prepared| {
            record_mcp_client_retirement(
                &mut prepared.transaction,
                "mcpClientRetirement",
                receipt,
            )?;
            write_private_json_atomic(&prepared.transaction_path, &prepared.transaction)
        })
    })
}

/// Keep interrupted attempts attributable when a resume finds no clients left.
fn record_mcp_client_retirement(
    transaction: &mut crate::runtime_adoption::UpgradeTransaction,
    key: &str,
    receipt: &Value,
) -> Result<(), String> {
    let mut receipt = receipt.clone();
    if let Some(previous) = transaction.successor_fields.get(key).cloned() {
        if previous["reconnectRequired"] == true {
            receipt["reconnectRequired"] = true.into();
        }
        if previous["attemptId"] != receipt["attemptId"] {
            let history = transaction
                .successor_fields
                .entry(format!("{key}History"))
                .or_insert_with(|| serde_json::json!([]));
            history
                .as_array_mut()
                .ok_or_else(|| "mcp_retirement_history_invalid".to_string())?
                .push(previous);
        }
    }
    transaction
        .successor_fields
        .insert(key.to_string(), receipt);
    Ok(())
}

/// Starts and stages the generation-specific shadow dashboard before payload
/// selection. The stable ingress remains bound to its prior selected backend.
fn prepare_dashboard_candidate_for_transaction(
    root: &Path,
    args: &WorkstationInstallArgs,
    prepared: &mut PreparedPayloadTransaction,
) -> Result<(), String> {
    let paths = install_paths(root);
    with_candidate_install_custody(&paths, prepared, |_| Ok(()))?;
    let shadow_port = args
        .dashboard_port
        .checked_add(2)
        .ok_or_else(|| "dashboard candidate shadow port is unavailable".to_string())?;
    let candidate_binary = prepared.staged.generation_path.join("bin/agent-browser");
    let candidate_generation_id = prepared.transaction.candidate_generation_id.clone();
    let candidate_binary_sha256 = prepared.transaction.candidate_binary_sha256.clone();
    let pending_backend = crate::dashboard_ingress::DashboardBackend::new(
        candidate_generation_id.clone(),
        shadow_port,
        "pending-candidate-manifest",
    );
    let runtime_socket_dir =
        candidate_runtime_host_socket_dir(&prepared.transaction.transaction_id)?;
    let child = candidate_dashboard_command(
        &candidate_binary,
        shadow_port,
        &prepared.transaction.candidate_generation_id,
        &runtime_socket_dir,
    )
        .spawn()
        .map_err(|error| {
            format!(
                "Unable to start candidate dashboard generation {} on shadow port {shadow_port}: {error}",
                prepared.transaction.candidate_generation_id
            )
        })?;
    let ingress_path = env::var_os("AGENT_BROWSER_DASHBOARD_INGRESS_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".agent-browser/dashboard-ingress.json"));
    prepared.dashboard_candidate = Some(PreparedDashboardCandidate {
        child: Some(child),
        backend: pending_backend,
        ingress_path: ingress_path.clone(),
        staged_revision: 0,
    });

    let backend = wait_for_dashboard_candidate_identity(
        &candidate_binary,
        &candidate_binary_sha256,
        shadow_port,
        &candidate_generation_id,
        prepared,
        DASHBOARD_CANDIDATE_START_TIMEOUT,
    )?;
    prepared
        .dashboard_candidate
        .as_mut()
        .ok_or_else(|| "candidate dashboard process custody is missing".to_string())?
        .backend = backend.clone();
    with_candidate_install_custody(&paths, prepared, |prepared| {
        let repository = crate::dashboard_ingress::DashboardIngressRepository::new(&ingress_path);
        let registry = if ingress_path.is_file() {
            repository.load()?
        } else {
            repository.initialize(crate::dashboard_ingress::DashboardBackend::new(
                "bootstrap-unselected",
                args.dashboard_port.saturating_add(1),
                "unselected",
            ))?
        };
        let staged = repository.stage_candidate(registry.revision, backend)?;
        prepared
            .dashboard_candidate
            .as_mut()
            .ok_or_else(|| "candidate dashboard process custody is missing".to_string())?
            .staged_revision = staged.revision;
        Ok(())
    })
}

fn wait_for_dashboard_candidate_identity(
    candidate_binary: &Path,
    candidate_binary_sha256: &str,
    shadow_port: u16,
    generation_id: &str,
    prepared: &mut PreparedPayloadTransaction,
    timeout: std::time::Duration,
) -> Result<crate::dashboard_ingress::DashboardBackend, String> {
    let started = std::time::Instant::now();
    loop {
        let last_error = match crate::dashboard_ingress::observe_dashboard_backend(
            shadow_port,
            generation_id,
            candidate_binary,
            candidate_binary_sha256,
        ) {
            Ok(backend) => return Ok(backend),
            Err(error) => error,
        };
        if let Some(status) = prepared
            .dashboard_candidate
            .as_mut()
            .and_then(|candidate| candidate.child.as_mut())
            .and_then(|child| child.try_wait().ok().flatten())
        {
            return Err(format!(
                "candidate dashboard generation {generation_id} exited before manifest identity was proven with {status}: {last_error}"
            ));
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "candidate dashboard generation {generation_id} did not prove its sealed executable manifest on port {shadow_port}: {last_error}"
            ));
        }
        std::thread::sleep(DASHBOARD_CANDIDATE_POLL_INTERVAL);
    }
}

fn candidate_dashboard_command(
    candidate_binary: &Path,
    shadow_port: u16,
    generation_id: &str,
    runtime_socket_dir: &Path,
) -> Command {
    let mut command = Command::new(candidate_binary);
    // Keep the shadow backend read-only while every old-generation lane is
    // prepared. A later no-browser bootstrap starts the transaction runtime
    // host only after all source prepares have completed, preventing
    // cross-generation Service State lock contention.
    command
        .env("AGENT_BROWSER_DASHBOARD", "1")
        .env("AGENT_BROWSER_DASHBOARD_BACKEND_ONLY", "1")
        .env("AGENT_BROWSER_DASHBOARD_PORT", shadow_port.to_string())
        .env("AGENT_BROWSER_DASHBOARD_GENERATION", generation_id)
        .env("AGENT_BROWSER_SOCKET_DIR", runtime_socket_dir)
        .env(crate::runtime_host::RUNTIME_HOST_ENV, "1")
        .env_remove("AGENT_BROWSER_DASHBOARD_INGRESS")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn wait_for_dashboard_backend(
    backend: &crate::dashboard_ingress::DashboardBackend,
    prepared: &mut PreparedPayloadTransaction,
    timeout: std::time::Duration,
) -> Result<(), String> {
    let started = std::time::Instant::now();
    loop {
        if crate::dashboard_ingress::validate_dashboard_backend(backend).is_ok() {
            return Ok(());
        }
        let candidate = prepared
            .dashboard_candidate
            .as_mut()
            .ok_or_else(|| "candidate dashboard process custody is missing".to_string())?;
        if let Some(status) = candidate
            .child
            .as_mut()
            .and_then(|child| child.try_wait().ok().flatten())
        {
            return Err(format!(
                "candidate dashboard generation {} exited before validation with {status}",
                candidate.backend.generation_id
            ));
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "candidate dashboard generation {} did not become ready on port {}",
                backend.generation_id, backend.port
            ));
        }
        std::thread::sleep(DASHBOARD_CANDIDATE_POLL_INTERVAL);
    }
}

/// Waits after runtime transfer for an independently authenticated journey to
/// commit the staged shadow backend. The installer never fabricates evidence.
#[cfg(test)]
fn wait_for_dashboard_candidate_commit(
    prepared: &mut PreparedPayloadTransaction,
    timeout: std::time::Duration,
) -> Result<(), String> {
    let candidate = prepared
        .dashboard_candidate
        .as_ref()
        .ok_or_else(|| "candidate dashboard process custody is missing".to_string())?;
    let repository =
        crate::dashboard_ingress::DashboardIngressRepository::new(&candidate.ingress_path);
    let generation_id = candidate.backend.generation_id.clone();
    let port = candidate.backend.port;
    let manifest_sha256 = candidate.backend.runtime_manifest_sha256.clone();
    let staged_revision = candidate.staged_revision;
    let started = std::time::Instant::now();
    loop {
        let registry = repository.load()?;
        let committed = registry.selected_backend().generation_id == generation_id
            && registry.last_presentation_receipt().is_some_and(|receipt| {
                receipt.state == crate::runtime_adoption::PresentationState::Ready
                    && receipt.dashboard_deployment_generation == generation_id
            });
        if committed {
            return Ok(());
        }
        if registry
            .candidate_backend()
            .is_none_or(|candidate| candidate.generation_id != generation_id)
        {
            return Err("dashboard candidate selection changed before proof commit".to_string());
        }
        if let Some(status) = prepared
            .dashboard_candidate
            .as_mut()
            .and_then(|candidate| candidate.child.as_mut())
            .and_then(|child| child.try_wait().ok().flatten())
        {
            return Err(format!(
                "candidate dashboard generation {generation_id} exited before presentation commit with {status}"
            ));
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "candidate dashboard presentation was not committed within {} seconds; resolve one durable /remote-view/<handoff-id> through the authenticated candidate on 127.0.0.1:{port}; a ready response commits automatically, while `agent-browser dashboard ingress commit --expected-revision {staged_revision} --handoff-id <id>` is the recovery path for an already-ready receipt; generation={generation_id}; manifestSha256={manifest_sha256}",
                timeout.as_secs()
            ));
        }
        std::thread::sleep(DASHBOARD_CANDIDATE_POLL_INTERVAL);
    }
}

/// Moves ingress from the proven shadow process to the managed candidate unit
/// after the latter serves the identical runtime manifest. A presentation
/// receipt is preserved when available, but is not an installation commit gate.
fn promote_dashboard_candidate_to_managed_backend(
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    prepared: &mut PreparedPayloadTransaction,
) -> Result<(), String> {
    with_candidate_install_custody(paths, prepared, |_| Ok(()))?;
    let managed_port = args
        .dashboard_port
        .checked_add(1)
        .ok_or_else(|| "managed dashboard backend port is unavailable".to_string())?;
    let candidate = prepared
        .dashboard_candidate
        .as_ref()
        .ok_or_else(|| "candidate dashboard process custody is missing".to_string())?;
    let managed_backend = crate::dashboard_ingress::DashboardBackend::new(
        candidate.backend.generation_id.clone(),
        managed_port,
        candidate.backend.runtime_manifest_sha256.clone(),
    );
    wait_for_dashboard_backend(
        &managed_backend,
        prepared,
        DASHBOARD_CANDIDATE_START_TIMEOUT,
    )?;

    with_candidate_install_custody(paths, prepared, |prepared| {
        let candidate = prepared
            .dashboard_candidate
            .as_mut()
            .ok_or_else(|| "candidate dashboard process custody is missing".to_string())?;
        let repository =
            crate::dashboard_ingress::DashboardIngressRepository::new(&candidate.ingress_path);
        let registry = repository.load()?;
        if registry.selected_backend() == &managed_backend {
            if let Some(staged) = registry.candidate_backend() {
                return Err(format!(
                    "dashboard managed backend is already selected while conflicting candidate generation {} remains staged",
                    staged.generation_id
                ));
            }
            return Ok(());
        }
        let receipt = registry
            .last_presentation_receipt()
            .filter(|receipt| {
                receipt.dashboard_deployment_generation == candidate.backend.generation_id
                    && receipt.state == crate::runtime_adoption::PresentationState::Ready
            })
            .cloned();
        let staged = repository.stage_candidate(registry.revision, managed_backend)?;
        if let Some(receipt) = receipt {
            repository.commit_candidate(
                staged.revision,
                crate::dashboard_ingress::CandidateOperatorJourney::ready(
                    crate::dashboard_ingress::PresentationEvidence::from_ready_receipt(&receipt)?,
                ),
            )?;
        } else {
            repository.commit_candidate_deployment(staged.revision)?;
        }
        Ok(())
    })?;
    with_candidate_install_custody(paths, prepared, |_| Ok(()))?;
    stop_prepared_dashboard_candidate(prepared)
}

fn isolated_post_commit_validation(
    paths: &InstallPaths,
    prepared: &PreparedPayloadTransaction,
) -> Result<PostCommitValidationReceipt, String> {
    use crate::runtime_adoption::UpgradeTransactionState;

    if prepared.transaction.state != UpgradeTransactionState::PostCommitValidating
        || selected_generation_id(paths).as_deref()
            != Some(prepared.transaction.candidate_generation_id.as_str())
        || validate_sealed_generation_tree(&prepared.staged.generation_path).is_err()
        || !crate::runtime_adoption::upgrade_runtime_preservation_proven(&prepared.transaction)
    {
        return Err("isolated_post_commit_validation_unproven".to_string());
    }
    Ok(PostCommitValidationReceipt {
        dashboard_summary: "isolated_source_fixture_payload_validated".to_string(),
        presentation_summary: "isolated_source_fixture_has_no_live_presentations".to_string(),
    })
}

fn validate_post_commit_transaction(
    root: &Path,
    paths: &InstallPaths,
    prepared: &PreparedPayloadTransaction,
) -> Result<PostCommitValidationReceipt, String> {
    use crate::runtime_adoption::UpgradeTransactionState;

    if prepared.transaction.state != UpgradeTransactionState::PostCommitValidating {
        return Err("post_commit_transaction_not_validating".to_string());
    }
    let status = workstation_upgrade_status_for_root(root)?;
    if status
        .pointer("/latestTransaction/transactionId")
        .and_then(Value::as_str)
        != Some(prepared.transaction.transaction_id.as_str())
        || status.get("selectedGenerationId").and_then(Value::as_str)
            != Some(prepared.transaction.candidate_generation_id.as_str())
        || selected_generation_id(paths).as_deref()
            != Some(prepared.transaction.candidate_generation_id.as_str())
    {
        return Err("post_commit_selected_generation_unproven".to_string());
    }
    for axis in [
        "payloadReady",
        "selectedGenerationReady",
        "runtimeConvergenceReady",
        "dashboardIngressReady",
        "rollbackReady",
    ] {
        if status
            .pointer(&format!("/readiness/{axis}"))
            .and_then(Value::as_bool)
            != Some(true)
        {
            return Err(format!("post_commit_readiness_axis_not_ready:{axis}"));
        }
    }
    let dashboard_generation = status
        .pointer("/dashboardIngress/selectedBackend/generationId")
        .and_then(Value::as_str);
    let receipt_generation = status
        .pointer("/dashboardIngress/presentationReceipt/dashboardDeploymentGeneration")
        .and_then(Value::as_str);
    let receipt_state = status
        .pointer("/dashboardIngress/presentationReceipt/state")
        .and_then(Value::as_str);
    let receipt_id = status
        .pointer("/dashboardIngress/presentationReceipt/receiptId")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty());
    if dashboard_generation != Some(prepared.transaction.candidate_generation_id.as_str()) {
        return Err("post_commit_candidate_dashboard_generation_unproven".to_string());
    }
    match (receipt_generation, receipt_state, receipt_id) {
        (None, None, None) => Ok(PostCommitValidationReceipt {
            dashboard_summary: "candidate_dashboard_generation_health_validated".to_string(),
            presentation_summary: "operator_journey_deferred_nonblocking".to_string(),
        }),
        (Some(generation), Some("ready"), Some(receipt_id))
            if generation == prepared.transaction.candidate_generation_id =>
        {
            Ok(PostCommitValidationReceipt {
                dashboard_summary: format!("candidate_dashboard_generation_receipted:{receipt_id}"),
                presentation_summary: format!(
                    "authenticated_operator_journey_receipted:{receipt_id}"
                ),
            })
        }
        _ => Err("post_commit_candidate_operator_journey_receipt_invalid".to_string()),
    }
}

fn accept_prepared_payload_transaction(
    paths: &InstallPaths,
    prepared: &mut PreparedPayloadTransaction,
    validation: PostCommitValidationReceipt,
    supervisor_executable: Option<&Path>,
) -> Result<(), String> {
    use crate::runtime_adoption::UpgradeTransactionState;

    if prepared.transaction.state != UpgradeTransactionState::PostCommitValidating {
        return Err("transaction_acceptance_without_post_commit_validation".to_string());
    }
    with_candidate_install_custody(paths, prepared, |_| Ok(()))?;
    finalize_runtime_handoffs(prepared)?;
    prepared.transaction.runtime_handoffs = prepared.runtime_handoffs.clone();
    if let Some(executable) = supervisor_executable {
        with_candidate_install_custody(paths, prepared, |_| Ok(()))?;
        let transaction_id = prepared.transaction.transaction_id.clone();
        if let Err(error) =
            complete_accepted_upgrade_supervisor_transition(executable, &transaction_id)
        {
            with_candidate_install_custody(paths, prepared, |prepared| {
                prepared.transaction.stop_reason =
                    Some("accepted_supervisor_transition_failed".to_string());
                persist_upgrade_transition(
                    &prepared.transaction_path,
                    &mut prepared.transaction,
                    UpgradeTransactionState::RollbackAfterCommit,
                    "accepted_supervisor_transition_failed",
                )?;
                persist_upgrade_transition(
                    &prepared.transaction_path,
                    &mut prepared.transaction,
                    UpgradeTransactionState::OperatorRecoveryRequired,
                    "accepted_supervisor_transition_recovery_required",
                )
            })?;
            return Err(format!(
                "workstation_upgrade_supervisor_transition_failed:{}:{error}",
                prepared.transaction.transaction_id
            ));
        }
    }
    converge_installed_mcp_clients(paths, prepared)?;
    mcp_clients::record_population_after(&paths.root, &mut prepared.transaction);
    complete_candidate_install_custody(paths, prepared, |prepared| {
        prepared.transaction.dashboard_validation_summary = Some(validation.dashboard_summary);
        prepared.transaction.presentation_validation_summary =
            Some(validation.presentation_summary);
        prepared.transaction.terminal_result = Some("accepted".to_string());
        write_private_json_atomic(&prepared.transaction_path, &prepared.transaction)?;
        persist_upgrade_transition(
            &prepared.transaction_path,
            &mut prepared.transaction,
            UpgradeTransactionState::Accepted,
            "accepted",
        )
    })?;
    Ok(())
}

fn finalize_runtime_handoffs(prepared: &mut PreparedPayloadTransaction) -> Result<(), String> {
    if !runtime_finalization_required(&prepared.transaction, &prepared.runtime_handoffs) {
        return Ok(());
    }
    let transaction_client = prepared.staged.generation_path.join("bin/agent-browser");
    let repository = crate::runtime_host_ingress::RuntimeHostIngressRepository::new(
        crate::runtime_host_ingress::RuntimeHostIngressRepository::default_path(),
    );
    let registry = repository.load()?;
    let source_host_retirement_recorded =
        source_runtime_host_retirement_is_recorded(&prepared.transaction);
    let source_backend = match registry.fallback_backend() {
        Some(source) => source.clone(),
        None => {
            return finalize_without_source_backend(
                &prepared.transaction,
                &prepared.runtime_handoffs,
                || {
                    let supervisor =
                        crate::session_supervisor::runtime_host_supervisor_observation()?;
                    Ok((
                        supervisor.main_pid,
                        supervisor.manifests.len(),
                        supervisor.active_state == "active" && supervisor.sub_state == "running",
                    ))
                },
            );
        }
    };
    let source_is_runtime_host =
        source_backend.topology == crate::runtime_host_ingress::RuntimeHostTopology::SingleHost;
    let preserve_source_runtime_host = source_is_runtime_host && !source_host_retirement_recorded;
    for handoff in &mut prepared.runtime_handoffs {
        if handoff.should_finalize_source() {
            let handoff_socket_dir = handoff
                .source_socket_dir
                .as_deref()
                .map(Path::new)
                .unwrap_or(source_backend.socket_dir.as_path());
            let handoff_is_runtime_host = handoff.source_runtime_host
                || (handoff.source_socket_dir.is_none() && source_is_runtime_host);
            run_agent_json_detailed_in_socket_dir(
                &transaction_client,
                &handoff.source_session,
                &["handoff", "finalize"],
                Some((handoff_socket_dir, handoff_is_runtime_host)),
            )
            .map_err(|error| error.message)?;
            handoff.source_finalized = true;
        }
    }
    if source_is_runtime_host && source_host_retirement_recorded {
        retire_finalized_source_runtime_host(&prepared.transaction, &source_backend)?;
    }
    retire_additional_finalized_source_runtime_hosts(
        &prepared.runtime_handoffs,
        source_backend.socket_dir.as_path(),
    )?;
    prove_finalized_source_exit(
        &prepared.transaction,
        &prepared.runtime_handoffs,
        preserve_source_runtime_host,
    )?;
    for handoff in prepared
        .runtime_handoffs
        .iter()
        .filter(|handoff| handoff.source_finalized)
    {
        crate::runtime_adoption::finalize_runtime_lane_transfer(
            &mut prepared.transaction,
            &handoff.candidate_session,
        )?;
        clear_candidate_runtime_handoff_descriptor(
            &prepared.transaction.transaction_id,
            &handoff.source_session,
        )?;
    }
    Ok(())
}

fn retire_additional_finalized_source_runtime_hosts(
    handoffs: &[PreparedRuntimeHandoff],
    ingress_source_socket_dir: &Path,
) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for handoff in handoffs
        .iter()
        .filter(|handoff| handoff.source_finalized && handoff.source_runtime_host)
    {
        let Some(socket_dir) = handoff.source_socket_dir.as_deref().map(Path::new) else {
            continue;
        };
        if socket_dir == ingress_source_socket_dir {
            continue;
        }
        let identity = handoff.source_process_identity.as_ref().ok_or_else(|| {
            format!(
                "runtime_source_process_identity_missing:{}",
                handoff.source_session
            )
        })?;
        if !seen.insert((identity.pid, identity.start_token.clone())) {
            continue;
        }
        retire_exact_finalized_runtime_host(socket_dir, identity)?;
    }
    Ok(())
}

fn retire_exact_finalized_runtime_host(
    socket_dir: &Path,
    expected: &crate::process_identity::RecordedProcessIdentity,
) -> Result<(), String> {
    let identity_path = socket_dir.join("runtime-host.identity.json");
    let recorded: crate::process_identity::RecordedProcessIdentity =
        serde_json::from_slice(&fs::read(&identity_path).map_err(display_io(
            "read additional source runtime host identity",
            &identity_path,
        ))?)
        .map_err(|error| format!("runtime_additional_source_host_identity_invalid:{error}"))?;
    if &recorded != expected {
        return Err("runtime_additional_source_host_identity_changed_before_stop".to_string());
    }
    if wait_for_recorded_process_exit(expected, std::time::Duration::from_millis(100))? {
        return Ok(());
    }
    let Some(process) = crate::process_identity::VerifiedProcessTermination::open(expected)? else {
        return Ok(());
    };
    process.signal(crate::process_identity::VerifiedProcessSignal::Terminate)?;
    if !wait_for_recorded_process_exit(expected, std::time::Duration::from_secs(5))? {
        process.signal(crate::process_identity::VerifiedProcessSignal::Kill)?;
    }
    if !wait_for_recorded_process_exit(expected, std::time::Duration::from_secs(5))? {
        return Err(format!(
            "runtime_additional_source_host_exit_timeout:{}",
            expected.pid
        ));
    }
    Ok(())
}

/// Browserless upgrades still create a two-host convergence window. Retire the
/// exact recorded old host even when no browser lane produced a handoff.
fn runtime_finalization_required(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
    handoffs: &[PreparedRuntimeHandoff],
) -> bool {
    if crate::runtime_replacement::effect_receipt_from_upgrade_transaction(transaction)
        .ok()
        .flatten()
        .is_some_and(|receipt| {
            receipt.state == crate::runtime_replacement::RuntimeReplacementEffectState::SourceAbsent
                && receipt.source_exit_proven
        })
    {
        return false;
    }
    source_runtime_host_retirement_is_recorded(transaction)
        || handoffs
            .iter()
            .any(PreparedRuntimeHandoff::should_finalize_source)
}

fn source_runtime_host_retirement_is_recorded(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> bool {
    transaction
        .runtime_host_convergence
        .as_ref()
        .and_then(|convergence| convergence.old_host.as_ref())
        .is_some()
}

fn finalize_without_source_backend(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
    handoffs: &[PreparedRuntimeHandoff],
    observe_supervisor: impl FnOnce() -> Result<(Option<u32>, usize, bool), String>,
) -> Result<(), String> {
    let browserless_source = transaction
        .runtime_host_convergence
        .as_ref()
        .filter(|convergence| handoffs.is_empty() && convergence.lanes.is_empty())
        .and_then(|convergence| convergence.old_host.as_ref());
    if browserless_source
        .map(recorded_runtime_host_is_absent)
        .transpose()?
        == Some(true)
    {
        // A prior resume can retire the source before acceptance is persisted.
        // The removed route is expected once the exact source has exited.
        return Ok(());
    }

    let (pid, manifests, running) = observe_supervisor()?;
    if source_retirement_can_defer_to_supervisor(transaction, handoffs, pid, manifests, running) {
        return Ok(());
    }
    Err("runtime source ingress backend is missing before finalize".to_string())
}

fn source_retirement_can_defer_to_supervisor(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
    handoffs: &[PreparedRuntimeHandoff],
    supervisor_main_pid: Option<u32>,
    supervisor_manifest_count: usize,
    supervisor_running: bool,
) -> bool {
    let old_host = transaction
        .runtime_host_convergence
        .as_ref()
        .and_then(|convergence| convergence.old_host.as_ref());
    old_host.is_some_and(|old| supervisor_main_pid == Some(old.pid))
        && supervisor_manifest_count > 0
        && supervisor_running
        && handoffs
            .iter()
            .all(|handoff| !handoff.should_finalize_source())
}

/// A shared runtime host owns several lanes, so finalizing one lane must not
/// stop its process. Once every transferred browser lane has been finalized,
/// generation cutover retires the old host exactly once. Idle lanes are host
/// bookkeeping and do not retain process-level authority.
fn retire_finalized_source_runtime_host(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
    source_backend: &crate::runtime_host_ingress::RuntimeHostBackend,
) -> Result<(), String> {
    let convergence = transaction
        .runtime_host_convergence
        .as_ref()
        .ok_or_else(|| "runtime_host_convergence_missing".to_string())?;
    let evidence = convergence
        .old_host
        .as_ref()
        .ok_or_else(|| "runtime_source_host_identity_missing".to_string())?;
    if source_backend.generation_id != evidence.generation_id
        || source_backend.binary_sha256 != evidence.binary_sha256
        || source_backend.pid != evidence.pid
        || source_backend.socket_identity != evidence.socket_identity
    {
        return Err("runtime_source_host_backend_identity_changed_before_stop".to_string());
    }
    let identity_path = source_backend.socket_dir.join("runtime-host.identity.json");
    if !identity_path.is_file() {
        if recorded_runtime_host_is_absent(evidence)? {
            return Ok(());
        }
        return Err("runtime_source_host_identity_missing_while_process_is_live".to_string());
    }
    let identity: crate::process_identity::RecordedProcessIdentity =
        serde_json::from_slice(&fs::read(&identity_path).map_err(display_io(
            "read source runtime host identity",
            &identity_path,
        ))?)
        .map_err(|error| format!("runtime_source_host_identity_invalid: {error}"))?;
    if identity.pid != evidence.pid || identity.start_token != evidence.process_start_token {
        return Err("runtime_source_host_process_identity_changed_before_stop".to_string());
    }
    if wait_for_recorded_process_exit(&identity, std::time::Duration::from_secs(5))? {
        return Ok(());
    }
    let Some(process) = crate::process_identity::VerifiedProcessTermination::open(&identity)?
    else {
        return Ok(());
    };
    process.signal(crate::process_identity::VerifiedProcessSignal::Terminate)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while process.is_running()? && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    if process.is_running()? {
        process.signal(crate::process_identity::VerifiedProcessSignal::Kill)?;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while process.is_running()? && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    if process.is_running()? {
        return Err("runtime_source_host_exit_timeout".to_string());
    }
    Ok(())
}

fn recorded_runtime_host_is_absent(
    evidence: &crate::runtime_adoption::RuntimeHostIdentityEvidence,
) -> Result<bool, String> {
    let expected = crate::process_identity::RecordedProcessIdentity {
        pid: evidence.pid,
        start_token: evidence.process_start_token.clone(),
        executable_path: None,
        browser_family: None,
    };
    crate::process_identity::recorded_process_is_running(&expected).map(|running| !running)
}

fn wait_for_recorded_process_exit(
    identity: &crate::process_identity::RecordedProcessIdentity,
    timeout: std::time::Duration,
) -> Result<bool, String> {
    wait_for_recorded_process_exit_with(timeout, || {
        crate::process_identity::recorded_process_is_running(identity)
    })
}

fn wait_for_recorded_process_exit_with(
    timeout: std::time::Duration,
    mut process_is_running: impl FnMut() -> Result<bool, String>,
) -> Result<bool, String> {
    let deadline = std::time::Instant::now() + timeout;
    let mut last_ambiguous_observation;
    loop {
        match process_is_running() {
            Ok(false) => return Ok(true),
            Ok(true) => last_ambiguous_observation = None,
            Err(error)
                if error.contains(
                    "recorded process identity is ambiguous (process_observation_failed)",
                ) =>
            {
                last_ambiguous_observation = Some(error);
            }
            Err(error) => return Err(error),
        }
        if std::time::Instant::now() >= deadline {
            return last_ambiguous_observation.map_or(Ok(false), Err);
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

fn prove_finalized_source_exit(
    transaction: &crate::runtime_adoption::UpgradeTransaction,
    handoffs: &[PreparedRuntimeHandoff],
    preserve_source_runtime_host: bool,
) -> Result<(), String> {
    crate::runtime_adoption::require_runtime_host_convergence_deadline(transaction)?;
    let deadline_unix_seconds = transaction
        .runtime_host_convergence
        .as_ref()
        .map(|convergence| convergence.deadline_unix_seconds)
        .ok_or_else(|| "runtime_host_convergence_missing".to_string())?;
    let mut seen = std::collections::BTreeSet::new();
    for handoff in handoffs.iter().filter(|handoff| handoff.source_finalized) {
        let identity = handoff.source_process_identity.as_ref().ok_or_else(|| {
            format!(
                "runtime_source_process_identity_missing:{}",
                handoff.source_session
            )
        })?;
        if preserve_source_runtime_host {
            continue;
        }
        if !seen.insert((identity.pid, identity.start_token.clone())) {
            continue;
        }
        let local_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while crate::process_identity::recorded_process_is_running(identity)? {
            if time::OffsetDateTime::now_utc().unix_timestamp() >= deadline_unix_seconds {
                return Err(format!(
                    "runtime_source_exit_deadline_expired:{}",
                    handoff.source_session
                ));
            }
            if std::time::Instant::now() >= local_deadline {
                return Err(format!(
                    "runtime_source_exit_not_observed:{}",
                    handoff.source_session
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
    Ok(())
}

fn rollback_prepared_payload_transaction(
    paths: &InstallPaths,
    prepared: &mut PreparedPayloadTransaction,
    after_generation_commit: bool,
    stop_reason: &str,
) -> Result<(), String> {
    use crate::runtime_adoption::UpgradeTransactionState;

    prepared.transaction.runtime_handoffs = prepared.runtime_handoffs.clone();
    if install_transaction_requires_forward_completion(&prepared.transaction)? {
        prepared.transaction.stop_reason = Some(stop_reason.to_string());
        prepared.transaction.terminal_result = Some("forward_completion_required".to_string());
        persist_upgrade_transition(
            &prepared.transaction_path,
            &mut prepared.transaction,
            UpgradeTransactionState::OperatorRecoveryRequired,
            "forward_completion_required",
        )?;
        // Forward recovery keeps the candidate selected. End old MCP clients so
        // inspection and recovery can reconnect using that selected generation.
        if selected_generation_id(paths).as_deref()
            == Some(prepared.transaction.candidate_generation_id.as_str())
        {
            converge_installed_mcp_clients(paths, prepared)?;
        }
        return Err(format!(
            "install_transaction_forward_only:{}:{stop_reason}",
            prepared.transaction.transaction_id
        ));
    }
    prepared.transaction.stop_reason = Some(stop_reason.to_string());
    let rollback_state = if after_generation_commit {
        UpgradeTransactionState::RollbackAfterCommit
    } else {
        UpgradeTransactionState::RollbackBeforeCommit
    };
    persist_upgrade_transition(
        &prepared.transaction_path,
        &mut prepared.transaction,
        rollback_state,
        if after_generation_commit {
            "rollback_after_commit"
        } else {
            "rollback_before_commit"
        },
    )?;

    let selector_result = if after_generation_commit {
        restore_generation_selector(paths, prepared.previous_selector.as_deref())
    } else {
        Ok(())
    };
    let state_migration_result = if after_generation_commit {
        prepared
            .transaction
            .service_state_migration
            .as_mut()
            .map(restore_service_state_migration_record)
            .unwrap_or(Ok(()))
    } else {
        Ok(())
    };
    let dashboard_result = rollback_dashboard_candidate_for_transaction(
        &paths.root,
        &prepared.transaction.candidate_generation_id,
    );
    let dashboard_process_result = stop_prepared_dashboard_candidate(prepared);
    let handoff_result = rollback_runtime_handoffs(prepared);
    prepared.transaction.runtime_handoffs = prepared.runtime_handoffs.clone();
    let candidate_host_result = if handoff_result.is_ok() {
        stop_candidate_runtime_host(paths, &prepared.transaction)
    } else {
        Err("candidate runtime host retained because handoff rollback failed".to_string())
    };
    let runtime_host_ingress_result = rollback_runtime_host_ingress(&prepared.transaction);
    let dashboard_ingress_result = if after_generation_commit
        && selector_result.is_ok()
        && dashboard_result.is_ok()
        && state_migration_result.is_ok()
        && dirs::home_dir().as_deref() == Some(paths.root.as_path())
    {
        let command_env = workstation_command_env(paths);
        restart_stable_dashboard_ingress(paths, &paths.support_dir, &command_env)
    } else {
        Ok(())
    };
    mcp_clients::record_population_after(&paths.root, &mut prepared.transaction);
    if selector_result.is_ok()
        && dashboard_result.is_ok()
        && dashboard_process_result.is_ok()
        && handoff_result.is_ok()
        && candidate_host_result.is_ok()
        && runtime_host_ingress_result.is_ok()
        && dashboard_ingress_result.is_ok()
    {
        prepared.transaction.terminal_result = Some("old_generation_preserved".to_string());
        persist_upgrade_transition(
            &prepared.transaction_path,
            &mut prepared.transaction,
            UpgradeTransactionState::FailedPreservedOldGeneration,
            "failed_preserved_old_generation",
        )
    } else {
        prepared.transaction.terminal_result = Some("operator_recovery_required".to_string());
        persist_upgrade_transition(
            &prepared.transaction_path,
            &mut prepared.transaction,
            UpgradeTransactionState::OperatorRecoveryRequired,
            "operator_recovery_required",
        )?;
        Err(format!(
            "runtime transaction rollback requires operator recovery: selector={}, stateMigration={}, dashboard={}, dashboardProcess={}, handoffs={}, candidateHost={}, runtimeHostIngress={}, dashboardIngress={}",
            selector_result
                .err()
                .unwrap_or_else(|| "restored".to_string()),
            state_migration_result
                .err()
                .unwrap_or_else(|| "restored".to_string()),
            dashboard_result
                .err()
                .unwrap_or_else(|| "restored".to_string()),
            dashboard_process_result
                .err()
                .unwrap_or_else(|| "stopped".to_string()),
            handoff_result
                .err()
                .unwrap_or_else(|| "restored".to_string()),
            candidate_host_result
                .err()
                .unwrap_or_else(|| "stopped".to_string()),
            runtime_host_ingress_result
                .err()
                .unwrap_or_else(|| "restored".to_string()),
            dashboard_ingress_result
                .err()
                .unwrap_or_else(|| "refreshed".to_string())
        ))
    }
}

fn stop_candidate_runtime_host(
    paths: &InstallPaths,
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Result<(), String> {
    let evidence = transaction
        .runtime_host_convergence
        .as_ref()
        .and_then(|convergence| convergence.candidate_host.as_ref());
    let socket_dir = candidate_runtime_host_socket_dir(&transaction.transaction_id)?;
    stop_candidate_runtime_host_in(paths, transaction, evidence, &socket_dir)
}

fn stop_candidate_runtime_host_in(
    paths: &InstallPaths,
    transaction: &crate::runtime_adoption::UpgradeTransaction,
    evidence: Option<&crate::runtime_adoption::RuntimeHostIdentityEvidence>,
    socket_dir: &Path,
) -> Result<(), String> {
    let identity_path = socket_dir.join("runtime-host.identity.json");
    if !identity_path.is_file() {
        return Ok(());
    }
    let identity: crate::process_identity::RecordedProcessIdentity =
        serde_json::from_slice(&fs::read(&identity_path).map_err(display_io(
            "read candidate runtime host identity",
            &identity_path,
        ))?)
        .map_err(|error| format!("candidate_runtime_host_identity_invalid: {error}"))?;
    let expected_executable = paths
        .generations_dir
        .join(&transaction.candidate_generation_id)
        .join("bin/agent-browser");
    if identity.executable_path.as_deref() != expected_executable.to_str() {
        return Err("candidate_runtime_host_executable_changed_before_stop".to_string());
    }
    if evidence.is_some_and(|evidence| {
        identity.pid != evidence.pid || identity.start_token != evidence.process_start_token
    }) {
        return Err("candidate_runtime_host_identity_changed_before_stop".to_string());
    }
    let Some(process) = crate::process_identity::VerifiedProcessTermination::open(&identity)?
    else {
        fs::remove_dir_all(socket_dir).map_err(display_io(
            "remove stopped candidate runtime host directory",
            socket_dir,
        ))?;
        return Ok(());
    };
    process.signal(crate::process_identity::VerifiedProcessSignal::Terminate)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while process.is_running()? && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    if process.is_running()? {
        process.signal(crate::process_identity::VerifiedProcessSignal::Kill)?;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while process.is_running()? && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    if process.is_running()? {
        return Err("candidate_runtime_host_exit_timeout".to_string());
    }
    fs::remove_dir_all(socket_dir).map_err(display_io(
        "remove stopped candidate runtime host directory",
        socket_dir,
    ))?;
    Ok(())
}

fn stop_prepared_dashboard_candidate(
    prepared: &mut PreparedPayloadTransaction,
) -> Result<(), String> {
    let Some(candidate) = prepared.dashboard_candidate.as_mut() else {
        return Ok(());
    };
    let Some(mut child) = candidate.child.take() else {
        return Ok(());
    };
    match child.kill() {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => {}
        Err(error) => {
            return Err(format!(
                "Unable to stop candidate dashboard shadow backend: {error}"
            ))
        }
    }
    child
        .wait()
        .map(|_| ())
        .map_err(|error| format!("Unable to reap candidate dashboard shadow backend: {error}"))
}

fn rollback_dashboard_candidate_for_transaction(
    root: &Path,
    candidate_generation_id: &str,
) -> Result<(), String> {
    let state_path = env::var_os("AGENT_BROWSER_DASHBOARD_INGRESS_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".agent-browser/dashboard-ingress.json"));
    if !state_path.is_file() {
        return Ok(());
    }
    let repository = crate::dashboard_ingress::DashboardIngressRepository::new(&state_path);
    let registry = repository.load()?;
    if registry.selected_backend().generation_id == candidate_generation_id {
        let rolled_back =
            repository.rollback_selected_candidate(registry.revision, candidate_generation_id)?;
        if rolled_back
            .fallback_backend()
            .is_some_and(|fallback| fallback.generation_id == candidate_generation_id)
        {
            repository.retire_fallback(rolled_back.revision, candidate_generation_id)?;
        }
        Ok(())
    } else if registry
        .candidate_backend()
        .is_some_and(|candidate| candidate.generation_id == candidate_generation_id)
    {
        repository
            .rollback_candidate(registry.revision, candidate_generation_id)
            .map(|_| ())
    } else {
        Ok(())
    }
}

fn rollback_runtime_handoffs(prepared: &mut PreparedPayloadTransaction) -> Result<(), String> {
    let candidate_binary = prepared.staged.generation_path.join("bin/agent-browser");
    let mut failures = Vec::new();
    for index in (0..prepared.runtime_handoffs.len()).rev() {
        let handoff = &prepared.runtime_handoffs[index];
        let source_session = handoff.source_session.clone();
        let candidate_session = handoff.candidate_session.clone();
        let committed = handoff.committed;
        let requires_recovery = handoff.rollback_requires_operator_recovery();
        let source_finalized = handoff.source_finalized;
        let irreversible_source_revocation = handoff.irreversible_source_revocation;
        if committed {
            match run_candidate_agent_json(
                &candidate_binary,
                &candidate_session,
                &prepared.transaction.transaction_id,
                prepared.transaction.revision,
                &["handoff", "rollback", "--source-session", &source_session],
            ) {
                Ok(payload) => match owner_transfer_receipt(&payload).and_then(|receipt| {
                    crate::runtime_adoption::rollback_runtime_lane_transfer(
                        &mut prepared.transaction,
                        &source_session,
                        &candidate_session,
                        receipt.previous_owner_generation,
                        receipt.candidate_owner_generation,
                        &receipt.receipt_id,
                    )
                }) {
                    Ok(()) => {}
                    Err(error) => failures.push(error),
                },
                Err(error) => failures.push(error),
            }
        }
        if let Err(error) = clear_candidate_runtime_handoff_descriptor(
            &prepared.transaction.transaction_id,
            &source_session,
        ) {
            failures.push(error);
        }
        if requires_recovery {
            if source_finalized {
                failures.push(format!(
                    "runtime_handoff_source_already_finalized:{}",
                    source_session
                ));
            }
            if irreversible_source_revocation {
                failures.push(format!(
                    "legacy_daemon_effect_authority_was_revoked:{}",
                    source_session
                ));
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

fn parse_workstation_install_args(args: &[String]) -> Result<WorkstationInstallArgs, String> {
    let mut mode = None;
    let mut json = false;
    let mut force_browserless_upgrade = false;
    let mut runtime_replacement_policy = RuntimeReplacementPolicy::Preserve;
    let mut runtime_replacement_policy_seen = false;
    let mut expected_runtime_replacement_plan_digest = None;
    let mut dashboard_port = DEFAULT_DASHBOARD_PORT;
    let mut guacamole_port = DEFAULT_GUACAMOLE_PORT;
    let mut index = 0;

    while index < args.len() {
        match args[index].as_str() {
            "install" | "workstation" => {}
            "--dry-run" => set_mode(&mut mode, InstallMode::DryRun)?,
            "--apply" => set_mode(&mut mode, InstallMode::Apply)?,
            "--json" => json = true,
            "--progress-json" => {}
            "--force-browserless-upgrade" => force_browserless_upgrade = true,
            "--runtime-replacement-policy" => {
                if runtime_replacement_policy_seen {
                    return Err(
                        "--runtime-replacement-policy may be specified only once".to_string()
                    );
                }
                runtime_replacement_policy_seen = true;
                index += 1;
                runtime_replacement_policy = match args.get(index).map(String::as_str) {
                    Some("preserve") => RuntimeReplacementPolicy::Preserve,
                    Some("full-shutdown") => RuntimeReplacementPolicy::FullShutdown,
                    Some(value) => {
                        return Err(format!(
                            "Unknown runtime replacement policy: {value}; expected preserve or full-shutdown"
                        ));
                    }
                    None => {
                        return Err(
                            "--runtime-replacement-policy requires preserve or full-shutdown"
                                .to_string(),
                        );
                    }
                };
            }
            "--expected-runtime-replacement-plan-digest" => {
                if expected_runtime_replacement_plan_digest.is_some() {
                    return Err(
                        "--expected-runtime-replacement-plan-digest may be specified only once"
                            .to_string(),
                    );
                }
                index += 1;
                let digest = args
                    .get(index)
                    .ok_or_else(|| {
                        "--expected-runtime-replacement-plan-digest requires a SHA-256 digest"
                            .to_string()
                    })?
                    .to_ascii_lowercase();
                if digest.len() != 64
                    || !digest
                        .chars()
                        .all(|character| character.is_ascii_hexdigit())
                {
                    return Err(
                        "--expected-runtime-replacement-plan-digest must be a 64-character SHA-256 digest"
                            .to_string(),
                    );
                }
                expected_runtime_replacement_plan_digest = Some(digest);
            }
            "--dashboard-port" => {
                index += 1;
                dashboard_port = parse_port(args.get(index), "--dashboard-port")?;
            }
            "--guacamole-port" => {
                index += 1;
                guacamole_port = parse_port(args.get(index), "--guacamole-port")?;
            }
            "--help" | "-h" => {
                return Err(workstation_usage().to_string());
            }
            unknown => return Err(format!("Unknown workstation install argument: {unknown}")),
        }
        index += 1;
    }

    let mode = mode.ok_or_else(|| {
        "Choose exactly one of --dry-run or --apply for workstation installation".to_string()
    })?;
    if args.iter().any(|arg| arg == "--progress-json") && (mode != InstallMode::Apply || !json) {
        return Err("--progress-json requires --apply and --json".to_string());
    }
    if runtime_replacement_policy == RuntimeReplacementPolicy::Preserve
        && expected_runtime_replacement_plan_digest.is_some()
    {
        return Err(
            "--expected-runtime-replacement-plan-digest is valid only with --runtime-replacement-policy full-shutdown"
                .to_string(),
        );
    }
    if force_browserless_upgrade
        && runtime_replacement_policy == RuntimeReplacementPolicy::FullShutdown
    {
        return Err(
            "--force-browserless-upgrade and --runtime-replacement-policy full-shutdown are mutually exclusive"
                .to_string(),
        );
    }
    let dashboard_backend_port = dashboard_port.checked_add(1).ok_or_else(|| {
        "--dashboard-port must leave the next TCP port available for the dashboard backend"
            .to_string()
    })?;
    let dashboard_shadow_port = dashboard_port.checked_add(2).ok_or_else(|| {
        "--dashboard-port must leave the next two TCP ports available for dashboard backends"
            .to_string()
    })?;
    if dashboard_port == guacamole_port || dashboard_backend_port == guacamole_port {
        return Err(
            "dashboard ingress, dashboard backend, and Guacamole ports must be distinct"
                .to_string(),
        );
    }
    if dashboard_shadow_port == guacamole_port {
        return Err(
            "dashboard ingress, dashboard backends, and Guacamole ports must be distinct"
                .to_string(),
        );
    }
    Ok(WorkstationInstallArgs {
        mode,
        json,
        force_browserless_upgrade,
        runtime_replacement_policy,
        expected_runtime_replacement_plan_digest,
        dashboard_port,
        guacamole_port,
    })
}

fn set_mode(mode: &mut Option<InstallMode>, requested: InstallMode) -> Result<(), String> {
    if let Some(current) = mode {
        if *current != requested {
            return Err("--dry-run and --apply are mutually exclusive".to_string());
        }
        return Err("The workstation install mode may be specified only once".to_string());
    }
    *mode = Some(requested);
    Ok(())
}

fn parse_port(value: Option<&String>, flag: &str) -> Result<u16, String> {
    value
        .ok_or_else(|| format!("{flag} requires a port"))?
        .parse::<u16>()
        .ok()
        .filter(|port| *port > 0)
        .ok_or_else(|| format!("{flag} must be an integer from 1 through 65535"))
}

fn workstation_usage() -> &'static str {
    "Usage: agent-browser install workstation <--dry-run|--apply> [--json] [--progress-json] [--force-browserless-upgrade] [--runtime-replacement-policy <preserve|full-shutdown>] [--expected-runtime-replacement-plan-digest <sha256>] [--dashboard-port <port>] [--guacamole-port <port>]\n       agent-browser install workstation shutdown plan [--preserve <browser-id>] [--close <browser-id>] [--json]\n       agent-browser install workstation shutdown apply --plan <path> --expected-digest <sha256> [--json]\n       agent-browser install workstation status [--json]\n       agent-browser install workstation live [--json]\n       agent-browser install workstation recover --transaction-id <id> [--json]\n       agent-browser install workstation finalize [--json]\n       agent-browser install workstation gc <--dry-run|--apply> [--json]\n       agent-browser install transactions list [--json]\n       agent-browser install transactions inspect --transaction-id <id> [--json]\n       agent-browser install transactions <resume|rollback|close> --transaction-id <id> --expected-revision <revision> --candidate-generation <generation> --census-digest <sha256|none> [--json]"
}

#[derive(Debug)]
struct InstallPaths {
    root: PathBuf,
    binary: PathBuf,
    generations_dir: PathBuf,
    current_selector: PathBuf,
    legacy_support_dir: PathBuf,
    support_dir: PathBuf,
    unit_dir: PathBuf,
    guacamole_state_dir: PathBuf,
    guacamole_secret_file: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkstationPayloadSource {
    binary_path: PathBuf,
    expected_binary_sha256: Option<String>,
}

impl WorkstationPayloadSource {
    fn current() -> Result<Self, String> {
        Ok(Self {
            binary_path: env::current_exe()
                .map_err(|error| format!("Unable to resolve candidate executable: {error}"))?,
            expected_binary_sha256: None,
        })
    }

    /// Bind candidate bytes that were sealed before workstation staging.
    #[cfg_attr(not(test), allow(dead_code))]
    fn reviewed(binary_path: PathBuf, expected_binary_sha256: String) -> Result<Self, String> {
        if expected_binary_sha256.len() != 64
            || !expected_binary_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err("workstation_payload_source_digest_invalid".to_string());
        }
        Ok(Self {
            binary_path,
            expected_binary_sha256: Some(expected_binary_sha256),
        })
    }

    fn verify(&self) -> Result<String, String> {
        let observed = workstation_file_sha256(&self.binary_path)?;
        if self
            .expected_binary_sha256
            .as_ref()
            .is_some_and(|expected| expected != &observed)
        {
            return Err(format!(
                "workstation_payload_source_digest_mismatch:{}",
                self.binary_path.display()
            ));
        }
        Ok(observed)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CandidateArtifactTransactionBinding {
    schema_version: &'static str,
    candidate_id: String,
    artifact_class: agent_browser_candidate::ArtifactClass,
    source_commit: String,
    source_tree: String,
    build_operation_id: String,
    artifact_seal_sha256: String,
    candidate_manifest_sha256: String,
    executable_input_sha256: String,
    binary_sha256: String,
    build_support_manifest_sha256: String,
    validation_receipts: Vec<String>,
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone)]
struct ReviewedCandidatePayload {
    source: WorkstationPayloadSource,
    binding: CandidateArtifactTransactionBinding,
}

impl ReviewedCandidatePayload {
    #[cfg_attr(not(test), allow(dead_code))]
    fn from_documents(
        binary_path: PathBuf,
        manifest_bytes: &[u8],
        closure_bytes: &[u8],
        sealed_artifact_bytes: &[u8],
    ) -> Result<Self, String> {
        use agent_browser_candidate::{
            ArtifactClass, CandidateManifest, ExecutableInputClosure, SealedArtifact,
        };

        let manifest: CandidateManifest = serde_json::from_slice(manifest_bytes)
            .map_err(|error| format!("candidate_manifest_invalid_json:{error}"))?;
        let closure: ExecutableInputClosure = serde_json::from_slice(closure_bytes)
            .map_err(|error| format!("candidate_input_closure_invalid_json:{error}"))?;
        let sealed: SealedArtifact = serde_json::from_slice(sealed_artifact_bytes)
            .map_err(|error| format!("candidate_sealed_artifact_invalid_json:{error}"))?;
        let candidate_manifest_sha256 = workstation_bytes_sha256(manifest_bytes);
        sealed
            .validate_candidate_manifest(&manifest, &closure, &candidate_manifest_sha256)
            .map_err(|error| error.to_string())?;
        if manifest.artifact_class != ArtifactClass::ProductionShaped {
            return Err("workstation_candidate_not_production_shaped".to_string());
        }

        let source =
            WorkstationPayloadSource::reviewed(binary_path, manifest.binary_sha256.clone())?;
        Ok(Self {
            source,
            binding: CandidateArtifactTransactionBinding {
                schema_version: "agent-browser.candidate-artifact-binding.v1",
                candidate_id: manifest.candidate_id,
                artifact_class: manifest.artifact_class,
                source_commit: manifest.source.commit,
                source_tree: manifest.source.tree,
                build_operation_id: sealed.operation_id,
                artifact_seal_sha256: sealed.seal_sha256,
                candidate_manifest_sha256,
                executable_input_sha256: manifest.executable_input_sha256,
                binary_sha256: manifest.binary_sha256,
                build_support_manifest_sha256: manifest.support_manifest_sha256,
                validation_receipts: manifest.validation_receipts,
            },
        })
    }
}

/// Validate an immutable candidate document set and its exact binary without
/// creating workstation state. Effect-capable callers reuse the same private
/// payload type when they later enter transaction preparation.
pub(crate) fn review_candidate_payload_documents(
    binary_path: &Path,
    manifest_bytes: &[u8],
    closure_bytes: &[u8],
    sealed_artifact_bytes: &[u8],
) -> Result<Value, String> {
    let candidate = ReviewedCandidatePayload::from_documents(
        binary_path.to_path_buf(),
        manifest_bytes,
        closure_bytes,
        sealed_artifact_bytes,
    )?;
    candidate.source.verify()?;
    serde_json::to_value(&candidate.binding)
        .map_err(|error| format!("candidate_artifact_binding_serialize_failed:{error}"))
}

#[derive(Debug)]
struct StagedWorkstationGeneration {
    generation_id: String,
    generation_path: PathBuf,
    binary_sha256: String,
    support_manifest_sha256: String,
    rendered_units: Vec<(&'static str, String)>,
}

#[derive(Debug)]
struct PreparedPayloadTransaction {
    staged: StagedWorkstationGeneration,
    transaction_path: PathBuf,
    transaction: crate::runtime_adoption::UpgradeTransaction,
    previous_selector: Option<PathBuf>,
    runtime_handoffs: Vec<PreparedRuntimeHandoff>,
    dashboard_candidate: Option<PreparedDashboardCandidate>,
}

#[derive(Debug)]
struct PreparedDashboardCandidate {
    child: Option<Child>,
    backend: crate::dashboard_ingress::DashboardBackend,
    ingress_path: PathBuf,
    staged_revision: u64,
}

impl Drop for PreparedDashboardCandidate {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

type PreparedRuntimeHandoff = crate::runtime_adoption::UpgradeRuntimeHandoff;

impl PreparedRuntimeHandoff {
    fn should_finalize_source(&self) -> bool {
        self.committed
            && !self.source_finalized
            && self.mode == crate::runtime_adoption::BrowserAdoptionMode::CooperativeTransfer
    }

    fn rollback_requires_operator_recovery(&self) -> bool {
        self.source_finalized || self.irreversible_source_revocation
    }
}

fn permitted_stale_source_sessions(
    runtime_handoffs: &[PreparedRuntimeHandoff],
    runtime_migrations: &[crate::runtime_adoption::RuntimeMigrationRecord],
) -> Vec<String> {
    let mut sessions = runtime_handoffs
        .iter()
        .filter(|handoff| handoff.committed && !handoff.source_finalized)
        .map(|handoff| handoff.source_session.clone())
        .chain(
            runtime_migrations
                .iter()
                .filter(|migration| {
                    migration.disposition
                        == crate::runtime_adoption::RuntimeDisposition::ManualPreservation
                })
                .filter_map(|migration| {
                    migration
                        .logical_browser_id
                        .strip_prefix("session:")
                        .map(str::to_string)
                }),
        )
        .collect::<Vec<_>>();
    sessions.sort();
    sessions.dedup();
    sessions
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PostCommitValidationReceipt {
    dashboard_summary: String,
    presentation_summary: String,
}

pub(crate) fn workstation_root() -> Result<PathBuf, String> {
    if let Some(root) = env::var_os("AGENT_BROWSER_WORKSTATION_ROOT") {
        let path = PathBuf::from(root);
        if !path.is_absolute() {
            return Err("AGENT_BROWSER_WORKSTATION_ROOT must be an absolute path".to_string());
        }
        return Ok(path);
    }
    dirs::home_dir().ok_or_else(|| "Unable to resolve the current home directory".to_string())
}

fn install_paths(root: &Path) -> InstallPaths {
    let store_dir = root.join(".local/lib/agent-browser");
    let generations_dir = store_dir.join("generations");
    let current_selector = store_dir.join("current");
    let legacy_support_dir = store_dir.join(env!("CARGO_PKG_VERSION"));
    let support_dir = if fs::symlink_metadata(&current_selector).is_ok() {
        current_selector.join("support")
    } else {
        legacy_support_dir.clone()
    };
    InstallPaths {
        root: root.to_path_buf(),
        binary: root.join(".local/bin/agent-browser"),
        generations_dir,
        current_selector,
        legacy_support_dir,
        support_dir,
        unit_dir: root.join(".config/systemd/user"),
        guacamole_state_dir: root.join(".agent-browser/guacamole"),
        guacamole_secret_file: root.join(".agent-browser/guacamole/secrets/guacamole.env"),
    }
}

fn stage_payload_generation_from_source(
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    source: &WorkstationPayloadSource,
) -> Result<StagedWorkstationGeneration, String> {
    validate_generation_install_preconditions(paths)?;
    let source_binary_sha256 = source.verify()?;
    let staging = paths
        .root
        .join(".agent-browser/install-staging")
        .join(format!(
            "{}-{}",
            env!("CARGO_PKG_VERSION"),
            uuid::Uuid::new_v4()
        ));
    if staging.exists() {
        fs::remove_dir_all(&staging).map_err(display_io("clear install staging", &staging))?;
    }

    let result = (|| {
        let staged_binary = staging.join("bin/agent-browser");
        let staged_support = staging.join("support");
        let staged_units = staging.join("units");
        fs::create_dir_all(&staged_support)
            .map_err(display_io("create support staging", &staged_support))?;
        fs::create_dir_all(&staged_units)
            .map_err(display_io("create unit staging", &staged_units))?;
        if let Some(parent) = staged_binary.parent() {
            fs::create_dir_all(parent).map_err(display_io("create binary staging", parent))?;
        }

        fs::copy(&source.binary_path, &staged_binary)
            .map_err(display_io("stage agent-browser executable", &staged_binary))?;
        set_executable(&staged_binary)?;
        inject_failure("binary-staged")?;

        let final_binary = paths.binary.display().to_string();
        let selected_support_dir = paths.current_selector.join("support");
        let rendered_units = render_units(
            &final_binary,
            &selected_support_dir,
            &paths.guacamole_secret_file,
            args.dashboard_port,
        );
        let binary_sha256 = workstation_file_sha256(&staged_binary)?;
        if binary_sha256 != source_binary_sha256 {
            return Err("workstation_payload_source_changed_during_staging".to_string());
        }
        let manifest = render_manifest(args, &binary_sha256, &rendered_units);
        fs::write(staged_support.join("manifest.json"), manifest)
            .map_err(display_io("stage workstation manifest", &staged_support))?;
        fs::write(
            staged_support.join("README.txt"),
            "Versioned agent-browser workstation support assets.\n",
        )
        .map_err(display_io("stage support readme", &staged_support))?;
        materialize_guacamole_assets(&staged_support)?;
        materialize_controller_assets(&staged_support)?;
        inject_failure("support-staged")?;

        for (name, content) in &rendered_units {
            fs::write(staged_units.join(name), content)
                .map_err(display_io("stage systemd user unit", &staged_units))?;
        }

        inject_failure("units-staged")?;

        let support_manifest_sha256 =
            workstation_file_sha256(&staged_support.join("manifest.json"))?;
        let generation_id = format!(
            "{}-{}-{}",
            env!("CARGO_PKG_VERSION"),
            &binary_sha256[..12],
            &support_manifest_sha256[..12]
        );
        let generation_path = paths.generations_dir.join(&generation_id);
        let generation_manifest = serde_json::to_string_pretty(&serde_json::json!({
            "schemaVersion": "agent-browser.runtime-generation.v1",
            "environment": "production",
            "generationId": generation_id,
            "packageVersion": env!("CARGO_PKG_VERSION"),
            "binarySha256": binary_sha256.clone(),
            "supportManifestSha256": support_manifest_sha256.clone(),
            "controllerCompatibilityVersion": 1,
            "schemaCompatibilityVersion": 1,
            "immutableInstallationPath": generation_path,
            "desktopInputProvider": {
                "enabled": true,
                "providerId": "controlled-x11-xtest",
                "capability": "guarded_pointer_keyboard_v1",
                "recipeId": "p131-controlled-x11-v1",
                "recipeIds": ["p131-controlled-x11-v1", "cloudflare-turnstile-v1", "hcaptcha-checkbox-v1"],
            },
        }))
        .expect("runtime generation manifest must serialize");
        fs::write(staging.join("generation.json"), generation_manifest)
            .map_err(display_io("stage runtime generation manifest", &staging))?;
        preflight_staged_generation(
            &staging,
            &binary_sha256,
            &support_manifest_sha256,
            &rendered_units,
        )?;
        inject_failure("generation-preflight-ready")?;

        commit_immutable_generation(&staging, &generation_path)?;
        inject_failure("generation-staged")?;
        Ok(StagedWorkstationGeneration {
            generation_id,
            generation_path,
            binary_sha256,
            support_manifest_sha256,
            rendered_units,
        })
    })();
    let _ = remove_generation_tree(&staging);
    result
}

fn commit_staged_payload_generation(
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
    staged: &StagedWorkstationGeneration,
) -> Result<(), String> {
    validate_sealed_generation_tree(&staged.generation_path)?;
    ensure_workstation_state(paths, args)?;
    let created_links = prepare_stable_generation_links(paths, &staged.rendered_units)?;
    if let Err(error) = select_generation(paths, &staged.generation_id) {
        remove_created_links(&created_links);
        return Err(error);
    }
    Ok(())
}

fn legacy_mutable_payload_present(paths: &InstallPaths) -> bool {
    let legacy_units = WORKSTATION_RECONCILE_QUIESCE_UNITS
        .iter()
        .any(|unit| paths.unit_dir.join(unit).exists());
    paths.binary.exists() || paths.legacy_support_dir.exists() || legacy_units
}

fn migrate_legacy_payload_to_generation(paths: &InstallPaths) -> Result<String, String> {
    if fs::symlink_metadata(&paths.current_selector).is_ok() {
        return selected_generation_id(paths)
            .ok_or_else(|| "current runtime generation selector is invalid".to_string());
    }
    let required = [
        paths.binary.clone(),
        paths.legacy_support_dir.join("manifest.json"),
    ];
    let missing = required
        .iter()
        .filter(|path| !path.is_file())
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(format!(
            "legacy workstation payload is incomplete; missing: {}",
            missing.join(", ")
        ));
    }

    let staging = paths
        .root
        .join(".agent-browser/install-staging")
        .join(format!("legacy-{}", uuid::Uuid::new_v4()));
    let result = (|| {
        let staged_binary = staging.join("bin/agent-browser");
        let staged_support = staging.join("support");
        let staged_units = staging.join("units");
        fs::create_dir_all(staged_binary.parent().expect("staged binary parent"))
            .map_err(display_io("create legacy binary staging", &staging))?;
        fs::create_dir_all(&staged_units)
            .map_err(display_io("create legacy unit staging", &staged_units))?;
        fs::copy(&paths.binary, &staged_binary).map_err(display_io(
            "stage legacy agent-browser executable",
            &staged_binary,
        ))?;
        set_executable(&staged_binary)?;
        copy_legacy_generation_tree(&paths.legacy_support_dir, &staged_support)?;

        let mut units = Vec::with_capacity(WORKSTATION_GENERATION_UNITS.len());
        for unit in WORKSTATION_GENERATION_UNITS {
            let source = paths.unit_dir.join(unit);
            let content = match fs::read_to_string(&source) {
                Ok(content) => content,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    inactive_legacy_generation_unit(unit)
                }
                Err(error) => {
                    return Err(format!(
                        "Unable to read legacy systemd user unit {}: {error}",
                        source.display()
                    ));
                }
            };
            fs::write(staged_units.join(unit), &content)
                .map_err(display_io("stage legacy systemd user unit", &staged_units))?;
            units.push((unit, content));
        }

        let binary_sha256 = workstation_file_sha256(&staged_binary)?;
        let support_manifest_sha256 =
            workstation_file_sha256(&staged_support.join("manifest.json"))?;
        let generation_id = format!(
            "{}-{}-{}",
            env!("CARGO_PKG_VERSION"),
            &binary_sha256[..12],
            &support_manifest_sha256[..12]
        );
        let generation_path = paths.generations_dir.join(&generation_id);
        let generation_manifest = serde_json::to_string_pretty(&serde_json::json!({
            "schemaVersion": "agent-browser.runtime-generation.v1",
            "environment": "production",
            "generationId": generation_id,
            "packageVersion": env!("CARGO_PKG_VERSION"),
            "binarySha256": binary_sha256,
            "supportManifestSha256": support_manifest_sha256,
            "controllerCompatibilityVersion": 1,
            "schemaCompatibilityVersion": 1,
            "immutableInstallationPath": generation_path,
            "importedFromLegacyPayload": true,
            "desktopInputProvider": {
                "enabled": false,
                "providerId": "controlled-x11-xtest",
                "capability": "guarded_pointer_keyboard_v1",
                "recipeId": "p131-controlled-x11-v1",
                "recipeIds": ["p131-controlled-x11-v1", "cloudflare-turnstile-v1", "hcaptcha-checkbox-v1"],
            },
        }))
        .expect("legacy runtime generation manifest must serialize");
        fs::write(staging.join("generation.json"), generation_manifest).map_err(display_io(
            "stage legacy runtime generation manifest",
            &staging,
        ))?;
        preflight_staged_generation(&staging, &binary_sha256, &support_manifest_sha256, &units)?;
        commit_immutable_generation(&staging, &generation_path)?;
        select_generation(paths, &generation_id)?;
        replace_legacy_payload_with_stable_links(paths, &units)?;
        reconcile_relocated_legacy_daemon_identities(paths, &binary_sha256)?;
        Ok(generation_id)
    })();
    let _ = remove_generation_tree(&staging);
    result
}

fn reconcile_selected_legacy_daemon_identities(paths: &InstallPaths) -> Result<(), String> {
    let Some(generation_id) = selected_generation_id(paths) else {
        return Ok(());
    };
    let generation = paths.generations_dir.join(generation_id);
    let manifest_path = generation.join("generation.json");
    let manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).map_err(display_io(
        "read selected runtime generation manifest",
        &manifest_path,
    ))?)
    .map_err(|error| {
        format!(
            "Unable to parse selected runtime generation manifest {}: {error}",
            manifest_path.display()
        )
    })?;
    if manifest
        .get("importedFromLegacyPayload")
        .and_then(Value::as_bool)
        != Some(true)
    {
        return Ok(());
    }
    let binary_sha256 = manifest
        .get("binarySha256")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            format!(
                "selected imported legacy generation manifest lacks binarySha256: {}",
                manifest_path.display()
            )
        })?;
    reconcile_relocated_legacy_daemon_identities(paths, binary_sha256)
}

#[cfg(target_os = "linux")]
fn reconcile_relocated_legacy_daemon_identities(
    paths: &InstallPaths,
    imported_binary_sha256: &str,
) -> Result<(), String> {
    use crate::process_identity::ProcessObservation;

    let socket_dir = crate::connection::get_socket_dir();
    let entries = match fs::read_dir(&socket_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "Unable to read daemon identity directory {}: {error}",
                socket_dir.display()
            ));
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| {
            format!(
                "Unable to read daemon identity entry in {}: {error}",
                socket_dir.display()
            )
        })?;
        let file_name = entry.file_name().to_string_lossy().to_string();
        let Some(session) = file_name.strip_suffix(".identity.json") else {
            continue;
        };
        let recorded = match crate::connection::load_daemon_process_identity(session) {
            Ok(recorded) => recorded,
            Err(_) => continue,
        };
        if recorded.executable_path.as_deref() != paths.binary.to_str() {
            continue;
        }
        let observed = match crate::process_identity::observe_process(recorded.pid) {
            ProcessObservation::Observed(observed) => observed,
            ProcessObservation::Missing | ProcessObservation::Failed { .. } => continue,
        };
        if !relocated_legacy_daemon_observation_matches(paths, &recorded, &observed) {
            continue;
        }
        let proc_executable = PathBuf::from(format!("/proc/{}/exe", recorded.pid));
        let observed_binary_sha256 = workstation_file_sha256(&proc_executable)?;
        let Some(reconciled) = reconciled_legacy_daemon_identity(
            paths,
            &recorded,
            &observed,
            imported_binary_sha256,
            &observed_binary_sha256,
        ) else {
            continue;
        };
        let verified = crate::process_identity::VerifiedProcessTermination::open(&reconciled)?;
        if verified.is_none() {
            continue;
        }
        crate::connection::write_daemon_process_identity(session, &reconciled)?;
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn reconcile_relocated_legacy_daemon_identities(
    _paths: &InstallPaths,
    _imported_binary_sha256: &str,
) -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "linux")]
fn reconciled_legacy_daemon_identity(
    paths: &InstallPaths,
    recorded: &crate::process_identity::RecordedProcessIdentity,
    observed: &crate::process_identity::ObservedProcessIdentity,
    imported_binary_sha256: &str,
    observed_binary_sha256: &str,
) -> Option<crate::process_identity::RecordedProcessIdentity> {
    if !relocated_legacy_daemon_observation_matches(paths, recorded, observed)
        || imported_binary_sha256 != observed_binary_sha256
    {
        return None;
    }
    let mut reconciled = recorded.clone();
    reconciled.executable_path = observed.executable_path.clone();
    Some(reconciled)
}

#[cfg(target_os = "linux")]
fn relocated_legacy_daemon_observation_matches(
    paths: &InstallPaths,
    recorded: &crate::process_identity::RecordedProcessIdentity,
    observed: &crate::process_identity::ObservedProcessIdentity,
) -> bool {
    let Some(observed_executable) = observed.executable_path.as_deref() else {
        return false;
    };
    let Some(legacy_parent) = paths.binary.parent() else {
        return false;
    };
    let Some(binary_name) = paths.binary.file_name() else {
        return false;
    };
    let legacy_prefix = format!(".{}.legacy-", binary_name.to_string_lossy());
    let relocated = observed_executable
        .strip_suffix(" (deleted)")
        .unwrap_or(observed_executable);
    let relocated = Path::new(relocated);
    recorded.pid == observed.pid
        && observed.start_token.as_deref() == Some(recorded.start_token.as_str())
        && recorded.executable_path.as_deref() == paths.binary.to_str()
        && relocated.parent() == Some(legacy_parent)
        && relocated
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(&legacy_prefix))
}

fn inactive_legacy_generation_unit(unit: &str) -> String {
    format!(
        "[Unit]\nDescription=Inactive placeholder for {unit} in imported legacy generation\nConditionPathExists=/dev/null/agent-browser-legacy-unit-unavailable\n\n[Service]\nType=oneshot\nExecStart=/usr/bin/false\n"
    )
}

fn copy_legacy_generation_tree(source: &Path, destination: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(source)
        .map_err(display_io("inspect legacy workstation payload", source))?;
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "legacy workstation payload contains an unsupported symlink: {}",
            source.display()
        ));
    }
    if metadata.is_dir() {
        fs::create_dir_all(destination).map_err(display_io(
            "create legacy generation directory",
            destination,
        ))?;
        for entry in
            fs::read_dir(source).map_err(display_io("read legacy workstation payload", source))?
        {
            let entry =
                entry.map_err(|error| format!("Unable to read legacy payload entry: {error}"))?;
            copy_legacy_generation_tree(&entry.path(), &destination.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if metadata.is_file() {
        fs::copy(source, destination)
            .map_err(display_io("copy legacy workstation payload", destination))?;
        return Ok(());
    }
    Err(format!(
        "legacy workstation payload contains an unsupported entry: {}",
        source.display()
    ))
}

fn replace_legacy_payload_with_stable_links(
    paths: &InstallPaths,
    units: &[(&'static str, String)],
) -> Result<(), String> {
    let mut replacements = vec![(
        paths.binary.clone(),
        PathBuf::from("../lib/agent-browser/current/bin/agent-browser"),
    )];
    replacements.extend(units.iter().map(|(name, _)| {
        (
            paths.unit_dir.join(name),
            PathBuf::from("../../../.local/lib/agent-browser/current/units").join(name),
        )
    }));
    let mut backups = Vec::<(PathBuf, Option<PathBuf>)>::new();
    for (path, target) in replacements {
        let backup = path.with_file_name(format!(
            ".{}.legacy-{}",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("payload"),
            uuid::Uuid::new_v4()
        ));
        let backup = match fs::rename(&path, &backup) {
            Ok(()) => Some(backup),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                rollback_legacy_link_replacements(paths, &backups);
                return Err(format!(
                    "Unable to preserve legacy payload entry {}: {error}",
                    path.display()
                ));
            }
        };
        if let Err(error) = atomic_symlink(&target, &path) {
            if let Some(backup) = backup.as_ref() {
                let _ = fs::rename(backup, &path);
            }
            rollback_legacy_link_replacements(paths, &backups);
            return Err(error);
        }
        backups.push((path, backup));
    }
    for (_, backup) in backups {
        if let Some(backup) = backup {
            let _ = fs::remove_file(backup);
        }
    }
    Ok(())
}

fn rollback_legacy_link_replacements(paths: &InstallPaths, backups: &[(PathBuf, Option<PathBuf>)]) {
    for (path, backup) in backups.iter().rev() {
        let _ = fs::remove_file(path);
        if let Some(backup) = backup {
            let _ = fs::rename(backup, path);
        }
    }
    let _ = restore_generation_selector(paths, None);
}

fn validate_generation_install_preconditions(paths: &InstallPaths) -> Result<(), String> {
    match fs::symlink_metadata(&paths.current_selector) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let selected_target = fs::read_link(&paths.current_selector).map_err(display_io(
                "read current runtime generation selector",
                &paths.current_selector,
            ))?;
            let generation_id = selected_target
                .strip_prefix("generations")
                .ok()
                .filter(|relative| relative.components().count() == 1)
                .ok_or_else(|| {
                    format!(
                        "current runtime generation selector has an invalid target: {}",
                        selected_target.display()
                    )
                })?;
            let selected = paths.generations_dir.join(generation_id);
            for required in [
                selected.join("generation.json"),
                selected.join("bin/agent-browser"),
                selected.join("support/manifest.json"),
            ] {
                if !required.is_file() {
                    return Err(format!(
                        "current runtime generation is incomplete; missing {}",
                        required.display()
                    ));
                }
            }
            for unit in WORKSTATION_GENERATION_UNITS {
                let required = selected.join("units").join(unit);
                if !required.is_file() {
                    return Err(format!(
                        "current runtime generation is incomplete; missing {}",
                        required.display()
                    ));
                }
            }
            validate_sealed_generation_tree(&selected)?;
        }
        Ok(_) => {
            return Err(format!(
                "current runtime generation selector is not a symlink: {}",
                paths.current_selector.display()
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if legacy_mutable_payload_present(paths) {
                return Err(
                    "legacy mutable workstation payload requires transactional generation migration before apply"
                        .to_string(),
                );
            }
        }
        Err(error) => {
            return Err(format!(
                "Unable to inspect current runtime generation selector {}: {error}",
                paths.current_selector.display()
            ));
        }
    }
    Ok(())
}

fn preflight_staged_generation(
    staging: &Path,
    expected_binary_sha256: &str,
    expected_support_manifest_sha256: &str,
    units: &[(&'static str, String)],
) -> Result<(), String> {
    let binary = staging.join("bin/agent-browser");
    let support_manifest = staging.join("support/manifest.json");
    if workstation_file_sha256(&binary)? != expected_binary_sha256 {
        return Err("staged runtime generation binary hash mismatch".to_string());
    }
    if workstation_file_sha256(&support_manifest)? != expected_support_manifest_sha256 {
        return Err("staged runtime generation support manifest hash mismatch".to_string());
    }
    for (name, expected) in units {
        let path = staging.join("units").join(name);
        let actual = fs::read_to_string(&path)
            .map_err(display_io("read staged runtime generation unit", &path))?;
        if actual != *expected {
            return Err(format!(
                "staged runtime generation unit does not match rendered content: {name}"
            ));
        }
    }
    if !staging.join("generation.json").is_file() {
        return Err("staged runtime generation manifest is missing".to_string());
    }
    Ok(())
}

fn commit_immutable_generation(staging: &Path, destination: &Path) -> Result<(), String> {
    if destination.exists() {
        validate_sealed_generation_tree(destination)?;
        if !directory_tree_contents_match(staging, destination)? {
            return Err(format!(
                "immutable runtime generation already exists with different content: {}",
                destination.display()
            ));
        }
        remove_generation_tree(staging)?;
        return Ok(());
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .map_err(display_io("create runtime generation store", parent))?;
    }
    fs::rename(staging, destination).map_err(display_io(
        "commit immutable runtime generation",
        destination,
    ))?;
    if let Err(error) = seal_generation_tree(destination) {
        let cleanup = remove_generation_tree(destination);
        return match cleanup {
            Ok(()) => Err(error),
            Err(cleanup_error) => Err(format!(
                "{error}; additionally failed to remove the unsealed runtime generation: {cleanup_error}"
            )),
        };
    }
    Ok(())
}

fn seal_generation_tree(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(display_io("inspect staged runtime generation entry", path))?;
    if metadata.is_dir() {
        for entry in fs::read_dir(path)
            .map_err(display_io("read staged runtime generation directory", path))?
        {
            let entry = entry
                .map_err(|error| format!("Unable to read staged generation entry: {error}"))?;
            seal_generation_tree(&entry.path())?;
        }
    }
    if !metadata.file_type().is_symlink() {
        let mut permissions = metadata.permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(permissions.mode() & !0o222);
        }
        #[cfg(not(unix))]
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions)
            .map_err(display_io("seal immutable runtime generation entry", path))?;
    }
    Ok(())
}

fn validate_sealed_generation_tree(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(display_io(
        "inspect immutable runtime generation entry",
        path,
    ))?;
    #[cfg(unix)]
    let writable = {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o222 != 0
    };
    #[cfg(not(unix))]
    let writable = !metadata.permissions().readonly();
    if !metadata.file_type().is_symlink() && writable {
        return Err(format!(
            "immutable runtime generation entry is writable: {}",
            path.display()
        ));
    }
    if metadata.is_dir() {
        for entry in fs::read_dir(path).map_err(display_io(
            "read immutable runtime generation directory",
            path,
        ))? {
            let entry = entry
                .map_err(|error| format!("Unable to read runtime generation entry: {error}"))?;
            validate_sealed_generation_tree(&entry.path())?;
        }
    }
    Ok(())
}

fn remove_generation_tree(path: &Path) -> Result<(), String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "Unable to inspect staged runtime generation {}: {error}",
                path.display()
            ));
        }
    };
    if metadata.is_dir() {
        let mut permissions = metadata.permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(permissions.mode() | 0o700);
        }
        #[cfg(not(unix))]
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions).map_err(display_io(
            "unseal staged runtime generation directory",
            path,
        ))?;
        for entry in fs::read_dir(path).map_err(display_io(
            "read staged runtime generation for cleanup",
            path,
        ))? {
            let entry = entry
                .map_err(|error| format!("Unable to read staged generation entry: {error}"))?;
            if entry
                .file_type()
                .map_err(|error| format!("Unable to inspect staged generation entry: {error}"))?
                .is_dir()
            {
                remove_generation_tree(&entry.path())?;
            }
        }
        fs::remove_dir_all(path).map_err(display_io("remove staged runtime generation", path))
    } else {
        fs::remove_file(path).map_err(display_io("remove staged runtime generation file", path))
    }
}

fn prepare_stable_generation_links(
    paths: &InstallPaths,
    units: &[(&'static str, String)],
) -> Result<Vec<PathBuf>, String> {
    let mut created = Vec::new();
    let binary_target = PathBuf::from("../lib/agent-browser/current/bin/agent-browser");
    match ensure_stable_symlink(&paths.binary, &binary_target) {
        Ok(true) => created.push(paths.binary.clone()),
        Ok(false) => {}
        Err(error) => return Err(error),
    }
    for (name, _) in units {
        let link = paths.unit_dir.join(name);
        let target = PathBuf::from("../../../.local/lib/agent-browser/current/units").join(name);
        match ensure_stable_symlink(&link, &target) {
            Ok(true) => created.push(link),
            Ok(false) => {}
            Err(error) => {
                remove_created_links(&created);
                return Err(error);
            }
        }
    }
    Ok(created)
}

fn ensure_stable_symlink(link: &Path, target: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(link) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let existing = fs::read_link(link)
                .map_err(display_io("read stable runtime generation link", link))?;
            if existing == target || stable_symlink_targets_equivalent(link, &existing, target) {
                return Ok(false);
            }
            Err(format!(
                "stable runtime generation link has unexpected target {}: {}",
                link.display(),
                existing.display()
            ))
        }
        Ok(_) => Err(format!(
            "stable runtime generation link is occupied by mutable payload: {}",
            link.display()
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            atomic_symlink(target, link)?;
            Ok(true)
        }
        Err(error) => Err(format!(
            "Unable to inspect stable runtime generation link {}: {error}",
            link.display()
        )),
    }
}

fn stable_symlink_targets_equivalent(link: &Path, left: &Path, right: &Path) -> bool {
    let Some(parent) = link.parent() else {
        return false;
    };
    let resolve = |target: &Path| {
        let path = if target.is_absolute() {
            target.to_path_buf()
        } else {
            parent.join(target)
        };
        lexically_normalized_absolute_path(&path)
    };
    resolve(left).is_some_and(|left| resolve(right).as_ref() == Some(&left))
}

fn lexically_normalized_absolute_path(path: &Path) -> Option<PathBuf> {
    use std::path::Component;

    if !path.is_absolute() {
        return None;
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return None;
                }
            }
            Component::Normal(value) => normalized.push(value),
        }
    }
    Some(normalized)
}

fn atomic_symlink(target: &Path, destination: &Path) -> Result<(), String> {
    let parent = destination.parent().ok_or_else(|| {
        format!(
            "runtime generation link has no parent: {}",
            destination.display()
        )
    })?;
    fs::create_dir_all(parent).map_err(display_io(
        "create runtime generation link directory",
        parent,
    ))?;
    let temporary = parent.join(format!(
        ".{}.{}-tmp",
        destination
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("generation-link"),
        uuid::Uuid::new_v4()
    ));
    create_generation_symlink(target, &temporary).map_err(display_io(
        "stage atomic runtime generation link",
        &temporary,
    ))?;
    if let Err(error) = fs::rename(&temporary, destination) {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "Unable to commit atomic runtime generation link {}: {error}",
            destination.display()
        ));
    }
    Ok(())
}

fn select_generation(paths: &InstallPaths, generation_id: &str) -> Result<(), String> {
    let destination = paths.generations_dir.join(generation_id);
    if !destination.is_dir() {
        return Err(format!(
            "cannot select missing runtime generation: {}",
            destination.display()
        ));
    }
    let previous = match fs::symlink_metadata(&paths.current_selector) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Some(fs::read_link(&paths.current_selector).map_err(display_io(
                "read previous runtime generation selector",
                &paths.current_selector,
            ))?)
        }
        Ok(_) => {
            return Err(format!(
                "current runtime generation selector is not a symlink: {}",
                paths.current_selector.display()
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(format!(
                "Unable to inspect previous runtime generation selector {}: {error}",
                paths.current_selector.display()
            ));
        }
    };
    let selected_target = PathBuf::from("generations").join(generation_id);
    let parent = paths
        .current_selector
        .parent()
        .expect("current generation selector always has a parent");
    fs::create_dir_all(parent).map_err(display_io(
        "create runtime generation selector directory",
        parent,
    ))?;
    let temporary = parent.join(format!(".current.{}-tmp", uuid::Uuid::new_v4()));
    create_generation_symlink(&selected_target, &temporary).map_err(display_io(
        "stage current runtime generation selector",
        &temporary,
    ))?;
    if let Err(error) = inject_failure("selector-staged") {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    fs::rename(&temporary, &paths.current_selector).map_err(display_io(
        "commit current runtime generation selector",
        &paths.current_selector,
    ))?;
    if let Err(error) = inject_failure("selector-committed") {
        restore_generation_selector(paths, previous.as_deref())?;
        return Err(error);
    }
    Ok(())
}

#[cfg(unix)]
fn create_generation_symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn create_generation_symlink(_target: &Path, _link: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "workstation runtime generation links are only supported on Unix",
    ))
}

fn restore_generation_selector(
    paths: &InstallPaths,
    previous: Option<&Path>,
) -> Result<(), String> {
    if let Some(previous) = previous {
        atomic_symlink(previous, &paths.current_selector)
    } else {
        match fs::remove_file(&paths.current_selector) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!(
                "Unable to roll back current runtime generation selector {}: {error}",
                paths.current_selector.display()
            )),
        }
    }
}

fn remove_created_links(paths: &[PathBuf]) {
    for path in paths.iter().rev() {
        let _ = fs::remove_file(path);
    }
}

fn materialize_guacamole_assets(staged_support: &Path) -> Result<(), String> {
    let guacamole_dir = staged_support.join("guacamole");
    let init_dir = guacamole_dir.join("init");
    fs::create_dir_all(&init_dir)
        .map_err(display_io("create Guacamole asset staging", &init_dir))?;
    let assets = [
        ("compose.yml", GUACAMOLE_COMPOSE, false),
        ("environment.example", GUACAMOLE_ENVIRONMENT_EXAMPLE, false),
        ("generate-initdb.sh", GUACAMOLE_SCHEMA_GENERATOR, true),
        ("start-guacamole.sh", GUACAMOLE_START_WRAPPER, true),
        ("manifest.json", GUACAMOLE_BUNDLE_MANIFEST, false),
        ("init/001-initdb.sql", GUACAMOLE_INITDB, false),
        (
            "extensions/guac-manifest.json",
            GUACAMOLE_DEFAULTS_EXTENSION_MANIFEST,
            false,
        ),
        (
            "extensions/agent-browser-defaults.js",
            GUACAMOLE_DEFAULTS_EXTENSION_SCRIPT,
            false,
        ),
    ];
    for (relative, content, executable) in assets {
        let destination = guacamole_dir.join(relative);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .map_err(display_io("create Guacamole asset staging", parent))?;
        }
        fs::write(&destination, content)
            .map_err(display_io("stage Guacamole support asset", &destination))?;
        if executable {
            set_executable(&destination)?;
        }
    }
    materialize_guacamole_defaults_extension(&guacamole_dir)?;
    let extension_dir = guacamole_dir.join("extensions");
    set_public_directory(&extension_dir)?;
    for entry in fs::read_dir(&extension_dir).map_err(display_io(
        "read Guacamole extension staging",
        &extension_dir,
    ))? {
        let path = entry
            .map_err(|error| format!("Unable to read Guacamole extension entry: {error}"))?
            .path();
        if path.is_file() {
            set_public_file(&path)?;
        }
    }
    Ok(())
}

/// Packages the browser-local Guacamole defaults migration as a standard
/// extension JAR. Guacamole loads the JavaScript before Angular bootstraps,
/// allowing the migration to set text input without modifying the pinned
/// upstream image.
fn materialize_guacamole_defaults_extension(guacamole_dir: &Path) -> Result<(), String> {
    let extension_dir = guacamole_dir.join("extensions");
    fs::create_dir_all(&extension_dir).map_err(display_io(
        "create Guacamole extension staging",
        &extension_dir,
    ))?;

    let cursor = io::Cursor::new(Vec::new());
    let mut writer = zip::ZipWriter::new(cursor);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, content) in [
        ("guac-manifest.json", GUACAMOLE_DEFAULTS_EXTENSION_MANIFEST),
        (
            "agent-browser-defaults.js",
            GUACAMOLE_DEFAULTS_EXTENSION_SCRIPT,
        ),
    ] {
        writer.start_file(name, options).map_err(|error| {
            format!("Unable to start Guacamole extension entry {name}: {error}")
        })?;
        writer.write_all(content.as_bytes()).map_err(|error| {
            format!("Unable to write Guacamole extension entry {name}: {error}")
        })?;
    }
    let archive = writer
        .finish()
        .map_err(|error| format!("Unable to finish Guacamole defaults extension: {error}"))?
        .into_inner();
    let destination = extension_dir.join("agent-browser-defaults.jar");
    fs::write(&destination, archive).map_err(display_io(
        "stage Guacamole defaults extension",
        &destination,
    ))
}

fn materialize_controller_assets(staged_support: &Path) -> Result<(), String> {
    for (relative, content, executable) in CONTROLLER_ASSETS {
        let destination = staged_support.join(relative);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .map_err(display_io("create controller asset staging", parent))?;
        }
        fs::write(&destination, content).map_err(display_io(
            "stage workstation controller asset",
            &destination,
        ))?;
        if executable {
            set_executable(&destination)?;
        }
    }
    Ok(())
}

fn ensure_workstation_state(
    paths: &InstallPaths,
    args: &WorkstationInstallArgs,
) -> Result<(), String> {
    let secrets_dir = paths.guacamole_state_dir.join("secrets");
    for directory in [
        &paths.guacamole_state_dir,
        &secrets_dir,
        &paths.guacamole_state_dir.join("state"),
        &paths.guacamole_state_dir.join("backups"),
    ] {
        fs::create_dir_all(directory)
            .map_err(display_io("create Guacamole state directory", directory))?;
        set_private_directory(directory)?;
    }

    let environment_file = paths.guacamole_state_dir.join(".env");
    fs::write(
        &environment_file,
        format!(
            "AGENT_BROWSER_GUACAMOLE_HTTP_PORT={}\n",
            args.guacamole_port
        ),
    )
    .map_err(display_io(
        "write Guacamole listener environment",
        &environment_file,
    ))?;

    ensure_secret_values(&paths.guacamole_secret_file)?;
    set_private_file(&paths.guacamole_secret_file)?;
    Ok(())
}

fn ensure_secret_values(secret_file: &Path) -> Result<(), String> {
    let mut contents = fs::read_to_string(secret_file).unwrap_or_default();
    let required = [
        (
            "POSTGRES_PASSWORD",
            format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            ),
        ),
        (
            "XRDP_AGENT_BROWSER_ROUTE_A_USERNAME",
            "agent-browser-rdp-a".to_string(),
        ),
        (
            "XRDP_AGENT_BROWSER_ROUTE_A_PASSWORD",
            format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            ),
        ),
        (
            "XRDP_AGENT_BROWSER_ROUTE_B_USERNAME",
            "agent-browser-rdp-b".to_string(),
        ),
        (
            "XRDP_AGENT_BROWSER_ROUTE_B_PASSWORD",
            format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            ),
        ),
    ];
    for (key, value) in required {
        let present = contents.lines().any(|line| {
            line.split_once('=')
                .map(|(candidate, _)| candidate.trim() == key)
                .unwrap_or(false)
        });
        if !present {
            if !contents.is_empty() && !contents.ends_with('\n') {
                contents.push('\n');
            }
            contents.push_str(&format!("{key}={value}\n"));
        }
    }
    fs::write(secret_file, contents)
        .map_err(display_io("write protected Guacamole secrets", secret_file))
}

fn render_manifest(
    args: &WorkstationInstallArgs,
    binary_sha256: &str,
    units: &[(&'static str, String)],
) -> String {
    let guacamole_bundle: serde_json::Value = serde_json::from_str(GUACAMOLE_BUNDLE_MANIFEST)
        .expect("embedded Guacamole bundle manifest must be valid JSON");
    let controller_assets = CONTROLLER_ASSETS
        .iter()
        .map(|(path, content, _)| {
            serde_json::json!({
                "path": path,
                "sha256": workstation_bytes_sha256(content.as_bytes()),
            })
        })
        .collect::<Vec<_>>();
    let unit_assets = units
        .iter()
        .map(|(name, content)| {
            serde_json::json!({
                "name": name,
                "sha256": workstation_bytes_sha256(content.as_bytes()),
            })
        })
        .collect::<Vec<_>>();
    serde_json::to_string_pretty(&serde_json::json!({
        "schemaVersion": "agent-browser.workstation-payload.v1",
        "version": env!("CARGO_PKG_VERSION"),
        "dashboardPort": args.dashboard_port,
        "guacamolePort": args.guacamole_port,
        "runtimeController": "installed-binary",
        "sourceCheckoutRequired": false,
        "binary": {
            "sha256": binary_sha256,
        },
        "controllerAssets": {
            "files": controller_assets,
        },
        "units": unit_assets,
        "guacamoleBundleManifestSha256": workstation_bytes_sha256(
            GUACAMOLE_BUNDLE_MANIFEST.as_bytes()
        ),
        "guacamoleBundle": guacamole_bundle,
    }))
    .expect("static workstation manifest must serialize")
}

fn workstation_bytes_sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};

    hex::encode(Sha256::digest(bytes))
}

fn workstation_file_sha256(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};

    let mut file = fs::File::open(path).map_err(display_io("open file for hashing", path))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(display_io("read file for hashing", path))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn render_units(
    binary: &str,
    support_dir: &Path,
    guacamole_secret_file: &Path,
    dashboard_port: u16,
) -> Vec<(&'static str, String)> {
    let script_root = support_dir.join("scripts");
    let guacamole_dir = support_dir.join("guacamole");
    let dashboard_backend_port = dashboard_port
        .checked_add(1)
        .expect("validated workstation dashboard port must reserve a backend port");
    let runtime_environment = format!(
        "EnvironmentFile=-%h/.agent-browser/.env\nEnvironment=AGENT_BROWSER_BIN={binary}\nEnvironment=AGENT_BROWSER_REMOTE_VIEW_SCRIPT_ROOT={}\nEnvironment=AGENT_BROWSER_GUACAMOLE_DIR={}\nEnvironment=AGENT_BROWSER_GUACAMOLE_SECRET_FILE={}\n",
        script_root.display(),
        guacamole_dir.display(),
        guacamole_secret_file.display()
    );
    vec![
        (
            "agent-browser-dashboard-backend.service",
            format!(
                "[Unit]\nDescription=agent-browser dashboard generation backend\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nType=simple\nEnvironmentFile=-%h/.agent-browser/.env\nEnvironment=AGENT_BROWSER_DASHBOARD=1\nEnvironment=AGENT_BROWSER_DASHBOARD_BACKEND_ONLY=1\nEnvironment=AGENT_BROWSER_DASHBOARD_PORT={dashboard_backend_port}\nExecStart={binary}\nRestart=on-failure\nRestartSec=3\n\n[Install]\nWantedBy=default.target\n"
            ),
        ),
        (
            "agent-browser-dashboard.service",
            format!(
                "[Unit]\nDescription=agent-browser stable dashboard ingress\nAfter=agent-browser-dashboard-backend.service network-online.target\nWants=agent-browser-dashboard-backend.service network-online.target\n\n[Service]\nType=simple\nEnvironmentFile=-%h/.agent-browser/.env\nEnvironment=AGENT_BROWSER_DASHBOARD_INGRESS=1\nEnvironment=AGENT_BROWSER_DASHBOARD_PORT={dashboard_port}\nEnvironment=AGENT_BROWSER_DASHBOARD_BACKEND_PORT={dashboard_backend_port}\nExecStart={binary}\nRestart=on-failure\nRestartSec=3\n\n[Install]\nWantedBy=default.target\n"
            ),
        ),
        (
            "agent-browser-runtime-interlock.service",
            format!(
                "[Unit]\nDescription=agent-browser runtime health interlock\nAfter=agent-browser-dashboard.service network-online.target\nWants=agent-browser-dashboard.service network-online.target\n\n[Service]\nType=oneshot\n{runtime_environment}ExecStart={binary} install workstation reconcile\nTimeoutStartSec=15min\n"
            ),
        ),
        (
            "agent-browser-runtime-interlock.timer",
            "[Unit]\nDescription=Periodically reconcile agent-browser runtime health\n\n[Timer]\nOnActiveSec=5min\nOnUnitInactiveSec=5min\nAccuracySec=5s\nPersistent=true\nUnit=agent-browser-runtime-interlock.service\n\n[Install]\nWantedBy=timers.target\n".to_string(),
        ),
        (
            "agent-browser-guacamole-postgres-backup.service",
            format!(
                "[Unit]\nDescription=Back up agent-browser Guacamole PostgreSQL\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nType=oneshot\n{runtime_environment}ExecStart={binary} install workstation backup --json\nTimeoutStartSec=10min\n"
            ),
        ),
        (
            "agent-browser-guacamole-postgres-backup.timer",
            "[Unit]\nDescription=Daily agent-browser Guacamole PostgreSQL backup\n\n[Timer]\nOnCalendar=daily\nRandomizedDelaySec=15min\nPersistent=true\nUnit=agent-browser-guacamole-postgres-backup.service\n\n[Install]\nWantedBy=timers.target\n".to_string(),
        ),
    ]
}

fn inject_failure(phase: &str) -> Result<(), String> {
    if env::var("AGENT_BROWSER_WORKSTATION_FAIL_AFTER").as_deref() == Ok(phase) {
        return Err(format!(
            "Injected workstation install failure after {phase}"
        ));
    }
    Ok(())
}

fn directory_tree_contents_match(left: &Path, right: &Path) -> Result<bool, String> {
    let left_metadata =
        fs::symlink_metadata(left).map_err(display_io("inspect staged directory", left))?;
    let right_metadata =
        fs::symlink_metadata(right).map_err(display_io("inspect installed directory", right))?;
    if !left_metadata.is_dir() || !right_metadata.is_dir() {
        return Ok(false);
    }

    let mut left_entries = directory_entry_names(left)?;
    let mut right_entries = directory_entry_names(right)?;
    left_entries.sort();
    right_entries.sort();
    if left_entries != right_entries {
        return Ok(false);
    }

    for name in left_entries {
        let left_entry = left.join(&name);
        let right_entry = right.join(&name);
        let left_type = fs::symlink_metadata(&left_entry)
            .map_err(display_io("inspect staged support entry", &left_entry))?
            .file_type();
        let right_type = fs::symlink_metadata(&right_entry)
            .map_err(display_io("inspect installed support entry", &right_entry))?
            .file_type();
        if left_type.is_dir() && right_type.is_dir() {
            if !directory_tree_contents_match(&left_entry, &right_entry)? {
                return Ok(false);
            }
        } else if left_type.is_file() && right_type.is_file() {
            if !file_contents_match(&left_entry, &right_entry)? {
                return Ok(false);
            }
        } else {
            return Ok(false);
        }
    }
    Ok(true)
}

fn directory_entry_names(path: &Path) -> Result<Vec<std::ffi::OsString>, String> {
    fs::read_dir(path)
        .map_err(display_io("read workstation directory", path))?
        .map(|entry| {
            entry
                .map(|entry| entry.file_name())
                .map_err(|error| format!("Unable to read entry in {}: {error}", path.display()))
        })
        .collect()
}

fn file_contents_match(left: &Path, right: &Path) -> Result<bool, String> {
    let left_metadata =
        fs::symlink_metadata(left).map_err(display_io("inspect staged file", left))?;
    let right_metadata =
        fs::symlink_metadata(right).map_err(display_io("inspect installed file", right))?;
    if !left_metadata.is_file()
        || !right_metadata.is_file()
        || left_metadata.len() != right_metadata.len()
    {
        return Ok(false);
    }

    let mut left_file = fs::File::open(left).map_err(display_io("open staged file", left))?;
    let mut right_file = fs::File::open(right).map_err(display_io("open installed file", right))?;
    let mut left_buffer = [0_u8; 64 * 1024];
    let mut right_buffer = [0_u8; 64 * 1024];
    loop {
        let left_count = left_file
            .read(&mut left_buffer)
            .map_err(display_io("read staged file", left))?;
        let right_count = right_file
            .read(&mut right_buffer)
            .map_err(display_io("read installed file", right))?;
        if left_count != right_count || left_buffer[..left_count] != right_buffer[..right_count] {
            return Ok(false);
        }
        if left_count == 0 {
            return Ok(true);
        }
    }
}

fn display_io<'a>(action: &'static str, path: &'a Path) -> impl FnOnce(io::Error) -> String + 'a {
    move |error| format!("Unable to {action} {}: {error}", path.display())
}

fn set_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
            .map_err(display_io("set executable permissions on", path))?;
    }
    Ok(())
}

fn set_public_directory(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
            .map_err(display_io("set public directory permissions on", path))?;
    }
    Ok(())
}

fn set_public_file(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o644))
            .map_err(display_io("set public file permissions on", path))?;
    }
    Ok(())
}

fn set_private_directory(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(display_io("set private directory permissions on", path))?;
    }
    Ok(())
}

fn set_private_file(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(display_io("set private file permissions on", path))?;
    }
    Ok(())
}

fn fail(message: &str, json: bool) -> ! {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "success": false,
                "error": message,
            }))
            .unwrap_or_else(|_| r#"{"success":false,"error":"serialization failed"}"#.into())
        );
    } else {
        eprintln!("{message}");
    }
    exit(1);
}

#[cfg(test)]
fn seed_legacy_upgrade_marker(
    path: &Path,
    transaction: &crate::runtime_adoption::UpgradeTransaction,
) -> Result<(), String> {
    write_private_json_atomic(
        path,
        &serde_json::json!({
            "schemaVersion": crate::runtime_adoption::RUNTIME_ADOPTION_SCHEMA_VERSION,
            "transactionId": transaction.transaction_id,
            "candidateGenerationId": transaction.candidate_generation_id,
            "transactionRevision": transaction.revision,
            "recordedAt": runtime_adoption_timestamp(),
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::EnvGuard;

    #[test]
    fn terminal_shutdown_has_a_distinct_workstation_surface() {
        let usage = workstation_usage();
        assert!(
            usage.contains("workstation shutdown plan")
                && usage.contains("workstation shutdown apply"),
            "workstation help must expose a distinct review-and-apply shutdown operation"
        );
    }

    #[test]
    fn candidate_handoff_commands_wait_through_maintenance_state_contention() {
        assert_eq!(
            candidate_transaction_command_args(&[
                "handoff",
                "resume",
                "--source-session",
                "source-lane",
            ]),
            [
                "handoff",
                "resume",
                "--source-session",
                "source-lane",
                "--service-state-lock-timeout-ms",
                "30000",
            ]
        );
    }

    #[test]
    fn runtime_cleanup_obligation_counts_use_projected_lane_keys() {
        use crate::native::service_model::{
            BrowserProcess, ServiceBrowserProcessIdentity, ServiceState,
        };
        use crate::process_identity::RecordedProcessIdentity;
        use crate::runtime_owner_transfer::{edit_registry_fixture, RuntimeLifecycleRecord};

        let mut state = ServiceState::default();
        for browser_id in [
            "browser-no-process-identity",
            "browser-missing-lifecycle",
            "browser-tracked",
            "lane-key-differs-from-embedded",
        ] {
            state.browsers.insert(
                browser_id.to_string(),
                BrowserProcess {
                    id: browser_id.to_string(),
                    ..BrowserProcess::default()
                },
            );
        }
        for (browser_id, pid) in [
            ("browser-missing-lifecycle", 4101),
            ("browser-tracked", 4102),
            ("lane-key-differs-from-embedded", 4103),
        ] {
            state.browser_process_identities.insert(
                browser_id.to_string(),
                ServiceBrowserProcessIdentity {
                    process_identity: RecordedProcessIdentity {
                        pid,
                        start_token: format!("linux:fixture:{pid}"),
                        executable_path: None,
                        browser_family: None,
                    },
                    user_data_dir: None,
                    runtime_profile: None,
                },
            );
        }
        edit_registry_fixture(&mut state.runtime_owner_registry)
            .lifecycle_rows
            .extend([
                (
                    "lifecycle-only".to_string(),
                    RuntimeLifecycleRecord {
                        logical_browser_id: "embedded-lifecycle-only".to_string(),
                        ..RuntimeLifecycleRecord::default()
                    },
                ),
                (
                    "browser-tracked".to_string(),
                    RuntimeLifecycleRecord::default(),
                ),
                (
                    "lane-key-differs-from-embedded".to_string(),
                    RuntimeLifecycleRecord {
                        logical_browser_id: "embedded-logical-browser".to_string(),
                        ..RuntimeLifecycleRecord::default()
                    },
                ),
            ]);

        assert_eq!(runtime_cleanup_obligation_counts(&state), (3, 1));
    }

    #[cfg(unix)]
    #[test]
    fn workstation_upgrade_preflight_reports_missing_presentation_without_blocking() {
        use std::os::unix::fs::symlink;

        let root = env::temp_dir().join(format!(
            "agent-browser-candidate-presentation-prerequisite-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        fs::create_dir_all(&paths.generations_dir).unwrap();
        symlink("generation-old", &paths.current_selector).unwrap();

        let prerequisite = workstation_candidate_presentation_prerequisite(&root, &paths, false);

        assert_eq!(prerequisite["required"], false);
        assert_eq!(prerequisite["installationBlocking"], false);
        assert_eq!(prerequisite["ready"], false);
        assert_eq!(prerequisite["eligibleHandoffCount"], 0);
        assert_eq!(
            prerequisite["nextAction"],
            "reconcile_one_adoptable_current_handoff_before_candidate_staging"
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn workstation_upgrade_preflight_accepts_adoptable_handoff_without_old_presentation() {
        use crate::native::service_model::{
            BrowserHealth, BrowserProcess, BrowserTab, RemoteViewHandoff,
            ServiceBrowserProcessIdentity, ServiceState, TabLifecycle,
        };
        use crate::native::service_store::{JsonServiceStateStore, ServiceStateStore};
        use crate::process_identity::RecordedProcessIdentity;
        use crate::runtime_owner_transfer::{
            ProfileOwner, ProfileOwnerState, RuntimeOwnerRegistry,
        };
        use std::os::unix::fs::symlink;

        let root = env::temp_dir().join(format!(
            "agent-browser-candidate-bootstrap-prerequisite-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        fs::create_dir_all(&paths.generations_dir).unwrap();
        symlink("generation-old", &paths.current_selector).unwrap();
        let process_identity = RecordedProcessIdentity {
            pid: 4242,
            start_token: "linux:boot:4242".to_string(),
            executable_path: Some("/opt/chrome".to_string()),
            browser_family: Some("chrome".to_string()),
        };
        let process_digest =
            workstation_bytes_sha256(&serde_json::to_vec(&process_identity).unwrap());
        let state = ServiceState {
            remote_view_handoffs: std::collections::BTreeMap::from([(
                "r1".to_string(),
                RemoteViewHandoff {
                    id: "r1".to_string(),
                    state: "ready".to_string(),
                    browser_id: Some("browser-1".to_string()),
                    session_name: Some("owner-session".to_string()),
                    target_id: Some("target-1".to_string()),
                    presentation_receipt: None,
                    ..RemoteViewHandoff::default()
                },
            )]),
            browsers: std::collections::BTreeMap::from([(
                "browser-1".to_string(),
                BrowserProcess {
                    id: "browser-1".to_string(),
                    health: BrowserHealth::Ready,
                    pid: Some(4242),
                    active_session_ids: vec!["owner-session".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            tabs: std::collections::BTreeMap::from([(
                "tab-1".to_string(),
                BrowserTab {
                    id: "tab-1".to_string(),
                    browser_id: "browser-1".to_string(),
                    target_id: Some("target-1".to_string()),
                    session_id: Some("owner-session".to_string()),
                    owner_session_id: Some("owner-session".to_string()),
                    lifecycle: TabLifecycle::Ready,
                    ..BrowserTab::default()
                },
            )]),
            browser_process_identities: std::collections::BTreeMap::from([(
                "browser-1".to_string(),
                ServiceBrowserProcessIdentity {
                    process_identity,
                    user_data_dir: None,
                    runtime_profile: Some("profile-1".to_string()),
                },
            )]),
            runtime_owner_registry: RuntimeOwnerRegistry::from_owner(ProfileOwner {
                owner_id: "owner-1".to_string(),
                profile_identity_digest: "profile-digest".to_string(),
                state: ProfileOwnerState::Ready,
                owner_generation: 4,
                browser_id: "browser-1".to_string(),
                daemon_session_route: "owner-session".to_string(),
                process_instance_digest: process_digest,
                browser_family: "chrome".to_string(),
                cdp_endpoint_identity_digest: "cdp-digest".to_string(),
                target_set_digest: "target-digest".to_string(),
                pending_transfer: None,
                last_transition: None,
            }),
            ..ServiceState::default()
        };
        JsonServiceStateStore::new(root.join(".agent-browser/service/state.json"))
            .save(&state)
            .unwrap();

        let prerequisite = workstation_candidate_presentation_prerequisite(&root, &paths, false);

        assert_eq!(prerequisite["proofPhase"], "bootstrap");
        assert_eq!(prerequisite["required"], false);
        assert_eq!(prerequisite["installationBlocking"], false);
        assert_eq!(prerequisite["ready"], true);
        assert_eq!(
            prerequisite["eligibleHandoffIds"],
            serde_json::json!(["r1"])
        );
        assert_eq!(prerequisite["candidateProofRequiredAfterStaging"], true);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workstation_fresh_and_isolated_installs_do_not_require_presentation_handoff() {
        let root = env::temp_dir().join(format!(
            "agent-browser-fresh-presentation-prerequisite-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);

        for prerequisite in [
            workstation_candidate_presentation_prerequisite(&root, &paths, false),
            workstation_candidate_presentation_prerequisite(&root, &paths, true),
        ] {
            assert_eq!(prerequisite["required"], false);
            assert_eq!(prerequisite["ready"], true);
            assert_eq!(
                prerequisite["nextAction"],
                "not_required_for_fresh_or_isolated_install"
            );
        }
    }

    #[test]
    fn workstation_legacy_mutable_install_reports_presentation_without_blocking() {
        let root = env::temp_dir().join(format!(
            "agent-browser-legacy-presentation-prerequisite-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        fs::create_dir_all(paths.binary.parent().unwrap()).unwrap();
        fs::write(&paths.binary, b"legacy installed binary").unwrap();

        let prerequisite = workstation_candidate_presentation_prerequisite(&root, &paths, false);

        assert_eq!(prerequisite["required"], false);
        assert_eq!(prerequisite["installationBlocking"], false);
        assert_eq!(prerequisite["ready"], false);
        assert_eq!(prerequisite["eligibleHandoffCount"], 0);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shared_runtime_host_idle_lanes_do_not_retire_the_host_process() {
        let root = env::temp_dir().join(format!(
            "agent-browser-shared-idle-lane-retirement-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        let guard = EnvGuard::new(&[
            crate::runtime_host::RUNTIME_HOST_ENV,
            "AGENT_BROWSER_SOCKET_DIR",
        ]);
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "1");
        guard.set("AGENT_BROWSER_SOCKET_DIR", root.to_str().unwrap());

        assert_eq!(
            retire_idle_runtime("shared-idle-alpha").unwrap(),
            IdleRuntimeRetirement::SharedLaneDeferred
        );
        assert_eq!(
            retire_idle_runtime("shared-idle-beta").unwrap(),
            IdleRuntimeRetirement::SharedLaneDeferred
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finalized_shared_runtime_host_is_retired_once_by_exact_identity() {
        let root = env::temp_dir().join(format!(
            "agent-browser-finalized-shared-host-retirement-{}",
            uuid::Uuid::new_v4()
        ));
        let socket_dir = root.join("runtime-host");
        fs::create_dir_all(&socket_dir).unwrap();
        let fixture_executable = root.join("runtime-host-fixture");
        fs::copy("/bin/sleep", &fixture_executable).unwrap();
        let mut child = Command::new(&fixture_executable).arg("60").spawn().unwrap();
        let identity_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let identity = loop {
            if let Some(identity) = crate::process_identity::capture_process_identity(
                child.id(),
                Some(&fixture_executable),
                None,
            ) {
                break identity;
            }
            assert!(
                std::time::Instant::now() < identity_deadline,
                "fixture process did not publish its final executable identity"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        write_private_json_atomic(&socket_dir.join("runtime-host.identity.json"), &identity)
            .unwrap();

        let generation_id = "generation-old";
        let binary_sha256 = "a".repeat(64);
        let socket_identity = "unix:fixture:old-host";
        let backend = crate::runtime_host_ingress::RuntimeHostBackend {
            topology: crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
            generation_id: generation_id.to_string(),
            socket_dir: socket_dir.clone(),
            binary_sha256: binary_sha256.clone(),
            host_id: "runtime-host:fixture".to_string(),
            pid: identity.pid,
            socket_identity: socket_identity.to_string(),
        };
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "b".repeat(64),
            "c".repeat(64),
        );
        transaction.runtime_host_convergence =
            Some(crate::runtime_adoption::RuntimeHostConvergenceRecord {
                schema_version: "agent-browser.runtime-host-convergence.v1".to_string(),
                deadline_at: runtime_adoption_timestamp(),
                deadline_unix_seconds: time::OffsetDateTime::now_utc().unix_timestamp() + 30,
                queue_transfer_policy: "drain_then_commit".to_string(),
                old_host: Some(crate::runtime_adoption::RuntimeHostIdentityEvidence {
                    endpoint_key: crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY.to_string(),
                    generation_id: generation_id.to_string(),
                    binary_sha256,
                    pid: identity.pid,
                    process_start_token: identity.start_token.clone(),
                    socket_identity: socket_identity.to_string(),
                    observation_only: false,
                }),
                candidate_host: None,
                lanes: Vec::new(),
            });

        retire_finalized_source_runtime_host(&transaction, &backend).unwrap();
        assert!(child.wait().unwrap().code().is_none());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn isolated_source_host_without_old_host_evidence_is_not_a_retirement_target() {
        let root = env::temp_dir().join(format!(
            "agent-browser-unrecorded-source-host-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );

        assert!(!source_runtime_host_retirement_is_recorded(&transaction));
        assert!(!runtime_finalization_required(&transaction, &[]));
    }

    #[test]
    fn browserless_upgrade_still_requires_recorded_source_host_retirement() {
        let root = env::temp_dir().join(format!(
            "agent-browser-browserless-source-host-retirement-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction
            .runtime_host_convergence
            .as_mut()
            .expect("new upgrade transaction has convergence")
            .old_host = Some(crate::runtime_adoption::RuntimeHostIdentityEvidence {
            endpoint_key: crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY.to_string(),
            generation_id: "generation-old".to_string(),
            binary_sha256: "c".repeat(64),
            pid: 42,
            process_start_token: "fixture-start-token".to_string(),
            socket_identity: "unix:fixture:browserless-old-host".to_string(),
            observation_only: false,
        });

        assert!(runtime_finalization_required(&transaction, &[]));
    }

    #[test]
    fn completed_full_shutdown_does_not_finalize_the_absent_source_twice() {
        let root = env::temp_dir().join(format!(
            "agent-browser-complete-full-shutdown-finalization-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.successor_fields.insert(
            "runtimeReplacementEffectReceipt".to_string(),
            serde_json::json!({
                "schemaVersion": "agent-browser.runtime-replacement-effect-receipt.v1",
                "state": "source_absent",
                "planDigest": "c".repeat(64),
                "closedSessions": ["reviewed-session"],
                "forcedBrowserIds": [],
                "finalCensusDigest": "d".repeat(64),
                "sourceExitProven": true,
                "profilesPreserved": true
            }),
        );

        assert!(!runtime_finalization_required(&transaction, &[]));
    }

    #[test]
    fn runtime_monitor_treats_upgrade_owned_lock_contention_as_a_skip() {
        let root = env::temp_dir().join(format!(
            "agent-browser-runtime-monitor-upgrade-lock-{}",
            uuid::Uuid::new_v4()
        ));
        let drain = root.join(".agent-browser/runtime-adoption/admission-drain.json");
        fs::create_dir_all(drain.parent().unwrap()).unwrap();
        fs::write(&drain, b"{}").unwrap();

        assert!(runtime_monitor_blocked_by_active_upgrade(
            &root,
            "workstation reconciliation is already active: fixture"
        ));
        assert!(!runtime_monitor_blocked_by_active_upgrade(
            &root,
            "unattended_process_gc_failed:fixture"
        ));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn runtime_monitor_backoff_is_bounded_and_exponential() {
        assert_eq!(runtime_monitor_backoff_seconds(1), 300);
        assert_eq!(runtime_monitor_backoff_seconds(2), 600);
        assert_eq!(runtime_monitor_backoff_seconds(3), 1200);
        assert_eq!(runtime_monitor_backoff_seconds(4), 2400);
        assert_eq!(runtime_monitor_backoff_seconds(99), 2400);
    }

    #[test]
    fn runtime_monitor_backoff_is_scoped_to_the_executing_binary() {
        let receipt = serde_json::json!({
            "executorBinarySha256": "older-binary",
            "nextEligibleAtEpochSeconds": 200,
        });

        assert!(runtime_monitor_backoff_applies(
            Some(&receipt),
            "older-binary",
            100
        ));
        assert!(!runtime_monitor_backoff_applies(
            Some(&receipt),
            "replacement-binary",
            100
        ));
        assert!(!runtime_monitor_backoff_applies(
            Some(&serde_json::json!({"nextEligibleAtEpochSeconds": 200})),
            "replacement-binary",
            100
        ));
    }

    #[test]
    fn latest_transaction_uses_planned_time_instead_of_mutable_file_time() {
        let root = env::temp_dir().join(format!(
            "agent-browser-transaction-ordering-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let transaction_dir = root.join(".agent-browser/runtime-adoption/transactions");
        fs::create_dir_all(&transaction_dir).unwrap();

        let mut newer = new_upgrade_transaction(
            &paths,
            "candidate-new".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        newer.transaction_id = "upgrade-new".to_string();
        newer.checkpoints[0].recorded_at = "2026-08-21T16:00:00Z".to_string();
        fs::write(
            transaction_dir.join("upgrade-new.json"),
            serde_json::to_vec_pretty(&newer).unwrap(),
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));

        let mut older = new_upgrade_transaction(
            &paths,
            "candidate-old".to_string(),
            "c".repeat(64),
            "d".repeat(64),
        );
        older.transaction_id = "upgrade-old".to_string();
        older.checkpoints[0].recorded_at = "2026-08-17T16:00:00Z".to_string();
        fs::write(
            transaction_dir.join("upgrade-old.json"),
            serde_json::to_vec_pretty(&older).unwrap(),
        )
        .unwrap();

        let latest = latest_upgrade_transaction(&transaction_dir)
            .unwrap()
            .unwrap();
        assert_eq!(latest.transaction_id, "upgrade-new");

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_marker_does_not_choose_the_observed_upgrade_transaction() {
        let root = env::temp_dir().join(format!(
            "agent-browser-transaction-drain-owner-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let transaction_dir = root.join(".agent-browser/runtime-adoption/transactions");
        fs::create_dir_all(&transaction_dir).unwrap();

        let mut owner = new_upgrade_transaction(
            &paths,
            "candidate-owner".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        owner.transaction_id = "upgrade-owner".to_string();
        owner.checkpoints[0].recorded_at = "2026-08-21T16:00:00Z".to_string();
        fs::write(
            transaction_dir.join("upgrade-owner.json"),
            serde_json::to_vec_pretty(&owner).unwrap(),
        )
        .unwrap();

        let mut newer = new_upgrade_transaction(
            &paths,
            "candidate-newer".to_string(),
            "c".repeat(64),
            "d".repeat(64),
        );
        newer.transaction_id = "upgrade-newer".to_string();
        newer.checkpoints[0].recorded_at = "2026-08-22T16:00:00Z".to_string();
        fs::write(
            transaction_dir.join("upgrade-newer.json"),
            serde_json::to_vec_pretty(&newer).unwrap(),
        )
        .unwrap();

        let drain_path = root.join(".agent-browser/runtime-adoption/admission-drain.json");
        fs::write(
            &drain_path,
            serde_json::to_vec_pretty(&serde_json::json!({
                "schemaVersion": "agent-browser.runtime-adoption.v1",
                "transactionId": owner.transaction_id,
                "candidateGenerationId": owner.candidate_generation_id,
                "transactionRevision": owner.revision,
                "recordedAt": "2026-08-21T16:00:01Z"
            }))
            .unwrap(),
        )
        .unwrap();

        let governing = latest_upgrade_transaction(&transaction_dir)
            .unwrap()
            .unwrap();
        assert_eq!(governing.transaction_id, "upgrade-newer");

        fs::remove_dir_all(root).unwrap();
    }

    fn runtime_migration(
        logical_browser_id: &str,
    ) -> crate::runtime_adoption::RuntimeMigrationRecord {
        crate::runtime_adoption::RuntimeMigrationRecord {
            logical_browser_id: logical_browser_id.to_string(),
            session_names: Vec::new(),
            profile_identity_digest: "profile-digest".to_string(),
            classification: crate::runtime_adoption::RuntimeClassification::ExternalObserved,
            disposition: crate::runtime_adoption::RuntimeDisposition::ManualPreservation,
            adoption_receipt_id: None,
            reason_codes: vec!["external_owner_preserved".to_string()],
        }
    }

    #[test]
    fn orphan_adoption_fences_a_non_orphaned_registry_owner_first() {
        use crate::runtime_owner_transfer::{ProfileOwner, ProfileOwnerState};

        let mut migration = runtime_migration("session:browser-a");
        migration.profile_identity_digest = "profile-a".to_string();
        let mut state = crate::native::service_model::ServiceState::default();
        let mut owner = ProfileOwner {
            owner_id: "owner-a".to_string(),
            profile_identity_digest: migration.profile_identity_digest.clone(),
            state: ProfileOwnerState::Ready,
            owner_generation: 4,
            browser_id: migration.logical_browser_id.clone(),
            daemon_session_route: "session-a".to_string(),
            process_instance_digest: "process-a".to_string(),
            browser_family: "chrome".to_string(),
            cdp_endpoint_identity_digest: "cdp-a".to_string(),
            target_set_digest: "targets-a".to_string(),
            pending_transfer: None,
            last_transition: None,
        };
        crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
            .owner_records
            .insert(migration.profile_identity_digest.clone(), owner.clone());

        assert!(runtime_orphan_owner_requires_fencing(&state, &migration));
        owner.state = ProfileOwnerState::Orphaned;
        crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
            .owner_records
            .insert(migration.profile_identity_digest.clone(), owner);
        assert!(!runtime_orphan_owner_requires_fencing(&state, &migration));
        crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
            .owner_records
            .clear();
        assert!(!runtime_orphan_owner_requires_fencing(&state, &migration));
    }

    #[test]
    fn transferred_owner_route_supersedes_legacy_logical_session_alias() {
        let logical_browser_id = "session:p116-alpha";
        let candidate_session = "handoff-candidate";
        let mut service_state = crate::native::service_model::ServiceState::default();
        service_state.runtime_owner_registry =
            crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
                crate::runtime_owner_transfer::ProfileOwner {
                    owner_id: "owner-candidate".to_string(),
                    profile_identity_digest: "profile-digest".to_string(),
                    state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
                    owner_generation: 2,
                    browser_id: logical_browser_id.to_string(),
                    daemon_session_route: candidate_session.to_string(),
                    process_instance_digest: "process-digest".to_string(),
                    browser_family: "chrome".to_string(),
                    cdp_endpoint_identity_digest: "cdp-digest".to_string(),
                    target_set_digest: "target-digest".to_string(),
                    pending_transfer: None,
                    last_transition: None,
                },
            );
        service_state.browsers.insert(
            logical_browser_id.to_string(),
            crate::native::service_model::BrowserProcess {
                active_session_ids: vec![candidate_session.to_string()],
                ..Default::default()
            },
        );

        let source =
            resolve_runtime_source_session(&service_state, &runtime_migration(logical_browser_id))
                .unwrap();

        assert_eq!(source.as_deref(), Some(candidate_session));
    }

    #[test]
    fn transferred_owner_route_still_rejects_conflicting_active_session() {
        let logical_browser_id = "session:p116-alpha";
        let mut service_state = crate::native::service_model::ServiceState::default();
        service_state.runtime_owner_registry =
            crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
                crate::runtime_owner_transfer::ProfileOwner {
                    owner_id: "owner-candidate".to_string(),
                    profile_identity_digest: "profile-digest".to_string(),
                    state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
                    owner_generation: 2,
                    browser_id: logical_browser_id.to_string(),
                    daemon_session_route: "handoff-candidate".to_string(),
                    process_instance_digest: "process-digest".to_string(),
                    browser_family: "chrome".to_string(),
                    cdp_endpoint_identity_digest: "cdp-digest".to_string(),
                    target_set_digest: "target-digest".to_string(),
                    pending_transfer: None,
                    last_transition: None,
                },
            );
        service_state.browsers.insert(
            logical_browser_id.to_string(),
            crate::native::service_model::BrowserProcess {
                active_session_ids: vec!["different-session".to_string()],
                ..Default::default()
            },
        );

        let error =
            resolve_runtime_source_session(&service_state, &runtime_migration(logical_browser_id))
                .unwrap_err();

        assert_eq!(
            error,
            "runtime_transfer_source_session_ambiguous:session:p116-alpha"
        );
    }

    #[test]
    fn orphan_owner_placeholder_route_defers_to_the_bound_browser_session() {
        let logical_browser_id = "session:p116-alpha";
        let mut service_state = crate::native::service_model::ServiceState::default();
        service_state.runtime_owner_registry =
            crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
                crate::runtime_owner_transfer::ProfileOwner {
                    owner_id: "owner-orphan".to_string(),
                    profile_identity_digest: "profile-digest".to_string(),
                    state: crate::runtime_owner_transfer::ProfileOwnerState::Orphaned,
                    owner_generation: 2,
                    browser_id: logical_browser_id.to_string(),
                    daemon_session_route: "orphan-observation".to_string(),
                    process_instance_digest: "process-digest".to_string(),
                    browser_family: "chrome".to_string(),
                    cdp_endpoint_identity_digest: "cdp-digest".to_string(),
                    target_set_digest: "target-digest".to_string(),
                    pending_transfer: None,
                    last_transition: None,
                },
            );
        service_state.browsers.insert(
            logical_browser_id.to_string(),
            crate::native::service_model::BrowserProcess {
                active_session_ids: vec!["orphan-verified".to_string()],
                ..Default::default()
            },
        );

        let source = resolve_runtime_source_session_with_probe(
            &service_state,
            &runtime_migration(logical_browser_id),
            |_| false,
        )
        .unwrap();

        assert_eq!(source.as_deref(), Some("orphan-verified"));
    }

    #[test]
    fn rebound_logical_session_is_not_selected_as_an_orphan_source() {
        let logical_browser_id = "session:p116-alpha";
        let mut service_state = crate::native::service_model::ServiceState::default();
        service_state.sessions.insert(
            "p116-alpha".to_string(),
            crate::native::service_model::BrowserSession {
                id: "p116-alpha".to_string(),
                browser_ids: vec!["browser-current".to_string()],
                ..Default::default()
            },
        );

        let source = resolve_runtime_source_session_with_probe(
            &service_state,
            &runtime_migration(logical_browser_id),
            |_| true,
        )
        .unwrap();

        assert_eq!(source, None);
    }

    #[test]
    fn observed_idle_daemon_uses_its_census_bound_session() {
        let service_state = crate::native::service_model::ServiceState::default();
        let mut migration = runtime_migration("observed-idle-daemon");
        migration.session_names = vec!["idle-source".to_string()];

        let source =
            resolve_runtime_source_session_with_probe(&service_state, &migration, |_| true)
                .unwrap();

        assert_eq!(source.as_deref(), Some("idle-source"));
    }

    #[test]
    fn browser_without_a_live_cooperative_source_is_preserved() {
        let mut migration = runtime_migration("session:preserved-browser");
        migration.classification =
            crate::runtime_adoption::RuntimeClassification::CooperativeLiveOwner;
        migration.disposition = crate::runtime_adoption::RuntimeDisposition::CooperativeTransfer;

        preserve_runtime_without_live_source(&mut migration);

        assert_eq!(
            migration.classification,
            crate::runtime_adoption::RuntimeClassification::ManualPreserveOnly
        );
        assert_eq!(
            migration.disposition,
            crate::runtime_adoption::RuntimeDisposition::ManualPreservation
        );
        assert!(migration
            .reason_codes
            .contains(&"verified_browser_without_live_source_session_preserved".to_string()));
    }

    #[test]
    fn interrupted_transfer_restarts_only_before_any_effect_is_recorded() {
        let paths = install_paths(Path::new("/tmp/agent-browser-transfer-restart-fixture"));
        let mut transaction = new_upgrade_transaction(
            &paths,
            "candidate-generation".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::RuntimesTransferring;
        transaction.runtime_host_convergence =
            Some(crate::runtime_adoption::RuntimeHostConvergenceRecord {
                schema_version: "agent-browser.runtime-host-convergence.v1".to_string(),
                deadline_at: "2026-09-10T09:00:00Z".to_string(),
                deadline_unix_seconds: 1,
                queue_transfer_policy: "drain_then_commit".to_string(),
                old_host: None,
                candidate_host: None,
                lanes: vec![crate::runtime_adoption::RuntimeLaneTransferRecord {
                    session_name: "source".to_string(),
                    candidate_session_name: None,
                    source_generation_id: Some("old-generation".to_string()),
                    candidate_generation_id: "candidate-generation".to_string(),
                    state: crate::runtime_adoption::RuntimeLaneTransferState::CensusStable,
                    owner_generation_before: None,
                    owner_generation_after: None,
                    rollback_owner_generation: None,
                    observation_receipt_id: None,
                    commit_receipt_id: None,
                    rollback_receipt_id: None,
                    queued_work_count: 0,
                }],
            });

        assert!(runtime_transfer_phase_is_effect_free(&transaction));

        transaction.runtime_host_convergence.as_mut().unwrap().lanes[0].candidate_session_name =
            Some("candidate".to_string());
        assert!(!runtime_transfer_phase_is_effect_free(&transaction));
    }

    #[test]
    fn manual_preservation_retires_only_census_stable_convergence_lanes() {
        let lane = |session_name: &str, state| crate::runtime_adoption::RuntimeLaneTransferRecord {
            session_name: session_name.to_string(),
            candidate_session_name: None,
            source_generation_id: Some("old-generation".to_string()),
            candidate_generation_id: "candidate-generation".to_string(),
            state,
            owner_generation_before: None,
            owner_generation_after: None,
            rollback_owner_generation: None,
            observation_receipt_id: None,
            commit_receipt_id: None,
            rollback_receipt_id: None,
            queued_work_count: 0,
        };
        let mut convergence = crate::runtime_adoption::RuntimeHostConvergenceRecord {
            schema_version: "agent-browser.runtime-host-convergence.v1".to_string(),
            deadline_at: "2026-08-28T14:00:00Z".to_string(),
            deadline_unix_seconds: 1,
            queue_transfer_policy: "drain_then_commit".to_string(),
            old_host: None,
            candidate_host: None,
            lanes: vec![
                lane(
                    "preserved",
                    crate::runtime_adoption::RuntimeLaneTransferState::CensusStable,
                ),
                lane(
                    "transferred",
                    crate::runtime_adoption::RuntimeLaneTransferState::Committed,
                ),
            ],
        };

        retire_preserved_runtime_convergence_lanes(
            Some(&mut convergence),
            &std::collections::BTreeSet::from(["preserved".to_string()]),
        )
        .unwrap();

        assert_eq!(convergence.lanes.len(), 1);
        assert_eq!(convergence.lanes[0].session_name, "transferred");
    }

    #[test]
    fn manual_preservation_rejects_a_lane_after_transfer_observation() {
        let mut convergence = crate::runtime_adoption::RuntimeHostConvergenceRecord {
            schema_version: "agent-browser.runtime-host-convergence.v1".to_string(),
            deadline_at: "2026-08-28T14:00:00Z".to_string(),
            deadline_unix_seconds: 1,
            queue_transfer_policy: "drain_then_commit".to_string(),
            old_host: None,
            candidate_host: None,
            lanes: vec![crate::runtime_adoption::RuntimeLaneTransferRecord {
                session_name: "preserved".to_string(),
                candidate_session_name: Some("candidate".to_string()),
                source_generation_id: Some("old-generation".to_string()),
                candidate_generation_id: "candidate-generation".to_string(),
                state: crate::runtime_adoption::RuntimeLaneTransferState::ObservationAttached,
                owner_generation_before: Some(1),
                owner_generation_after: None,
                rollback_owner_generation: None,
                observation_receipt_id: Some("observation".to_string()),
                commit_receipt_id: None,
                rollback_receipt_id: None,
                queued_work_count: 0,
            }],
        };

        let error = retire_preserved_runtime_convergence_lanes(
            Some(&mut convergence),
            &std::collections::BTreeSet::from(["preserved".to_string()]),
        )
        .unwrap_err();

        assert!(error.starts_with("runtime_convergence_preservation_lane_state_invalid:preserved"));
        assert_eq!(convergence.lanes.len(), 1);
    }

    #[test]
    fn live_owner_route_supersedes_a_retained_inactive_browser_alias() {
        let logical_browser_id = "session:p116-alpha";
        let mut service_state = crate::native::service_model::ServiceState::default();
        service_state.runtime_owner_registry =
            crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
                crate::runtime_owner_transfer::ProfileOwner {
                    owner_id: "owner-current".to_string(),
                    profile_identity_digest: "profile-digest".to_string(),
                    state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
                    owner_generation: 8,
                    browser_id: logical_browser_id.to_string(),
                    daemon_session_route: "p116-alpha-recovery".to_string(),
                    process_instance_digest: "process-digest".to_string(),
                    browser_family: "chrome".to_string(),
                    cdp_endpoint_identity_digest: "cdp-digest".to_string(),
                    target_set_digest: "target-digest".to_string(),
                    pending_transfer: None,
                    last_transition: None,
                },
            );
        service_state.browsers.insert(
            logical_browser_id.to_string(),
            crate::native::service_model::BrowserProcess {
                active_session_ids: vec!["retained-candidate-alias".to_string()],
                ..Default::default()
            },
        );

        let source = resolve_runtime_source_session_with_probe(
            &service_state,
            &runtime_migration(logical_browser_id),
            |session| session == "p116-alpha-recovery",
        )
        .unwrap();

        assert_eq!(source.as_deref(), Some("p116-alpha-recovery"));
    }

    #[test]
    fn orphan_candidate_sessions_are_scoped_to_the_upgrade_transaction() {
        let migration = runtime_migration("session:p116-alpha");
        let first = orphan_candidate_session(&migration, "upgrade-first");

        assert_eq!(first, orphan_candidate_session(&migration, "upgrade-first"));
        assert_ne!(first, orphan_candidate_session(&migration, "upgrade-retry"));
        assert_ne!(
            first,
            orphan_candidate_session(&runtime_migration("session:p116-beta"), "upgrade-first")
        );
        assert!(first.starts_with("orphan-"));
        assert_eq!(first.len(), "orphan-".len() + 16);
    }

    #[test]
    fn candidate_runtime_host_socket_path_is_bounded_for_orphan_adoption() {
        let runtime_root = Path::new("/run/user/1000/agent-browser/runtime-hosts");
        let transaction_id = "upgrade-719d8fd6-057f-4526-a7c7-1031b36ac46b";
        let socket_dir = candidate_runtime_host_socket_dir_in(runtime_root, transaction_id);
        let orphan_session = orphan_candidate_session(
            &runtime_migration("session:last30days-x-upgrade-live-20260820"),
            transaction_id,
        );
        let socket_path = socket_dir.join(format!("{orphan_session}.sock"));

        assert_eq!(
            socket_dir,
            candidate_runtime_host_socket_dir_in(runtime_root, transaction_id)
        );
        assert_ne!(
            socket_dir,
            candidate_runtime_host_socket_dir_in(runtime_root, "upgrade-retry")
        );
        assert!(socket_path.as_os_str().len() <= 103, "{socket_path:?}");
    }

    #[test]
    fn missing_finalized_runtime_host_identity_accepts_only_absent_recorded_process() {
        let evidence = crate::runtime_adoption::RuntimeHostIdentityEvidence {
            endpoint_key: "runtime-host".to_string(),
            generation_id: "generation-old".to_string(),
            binary_sha256: "a".repeat(64),
            pid: u32::MAX,
            process_start_token: "missing-process".to_string(),
            socket_identity: "unix:missing-runtime-host".to_string(),
            observation_only: false,
        };

        assert!(recorded_runtime_host_is_absent(&evidence).unwrap());
    }

    #[test]
    fn candidate_identity_uses_the_synchronous_manifest_while_sha_sidecar_is_pending() {
        let fixture = env::temp_dir().join(format!(
            "agent-browser-candidate-identity-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&fixture).unwrap();
        let binary_sha256 = workstation_bytes_sha256(b"candidate-binary");
        fs::write(
            fixture.join("runtime-host.json"),
            serde_json::to_vec(&crate::runtime_host::RuntimeHostManifest {
                schema_version: "agent-browser.runtime-host.v1".to_string(),
                host_id: "runtime-host:4100".to_string(),
                pid: 4100,
                executable_generation: binary_sha256.clone(),
                socket_identity: "unix:fixture-runtime-host".to_string(),
                authentication_record: "runtime-host.token".to_string(),
                max_lanes: crate::runtime_host::DEFAULT_MAX_RUNTIME_LANES,
                max_lanes_scope: "startup_snapshot".into(),
            })
            .unwrap(),
        )
        .unwrap();
        fs::write(
            fixture.join("runtime-host.identity.json"),
            serde_json::to_vec(&crate::process_identity::RecordedProcessIdentity {
                pid: 4100,
                start_token: "linux:boot:4100".to_string(),
                executable_path: Some("/opt/agent-browser".to_string()),
                browser_family: None,
            })
            .unwrap(),
        )
        .unwrap();
        fs::write(fixture.join("runtime-host.sha256"), "pending").unwrap();

        let (identity, backend) =
            capture_runtime_host_identity(&fixture, "candidate-generation", &binary_sha256, true)
                .expect("the synchronous manifest is the executable identity authority");

        assert_eq!(identity.binary_sha256, binary_sha256);
        assert_eq!(backend.pid, 4100);
        fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn dead_selected_socket_discovers_one_exact_live_same_generation_replacement() {
        let fixture = env::temp_dir().join(format!(
            "agent-browser-runtime-host-replacement-discovery-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let selected_dir = fixture.join("selected-dead");
        let replacement_dir = fixture.join("replacement-live");
        fs::create_dir_all(&replacement_dir).unwrap();
        let executable = env::current_exe().unwrap();
        let binary_sha256 = workstation_bytes_sha256(&fs::read(&executable).unwrap());
        let identity = crate::process_identity::capture_process_identity(
            std::process::id(),
            Some(&executable),
            None,
        )
        .unwrap();
        fs::write(
            replacement_dir.join("runtime-host.json"),
            serde_json::to_vec(&crate::runtime_host::RuntimeHostManifest {
                schema_version: "agent-browser.runtime-host.v1".to_string(),
                host_id: format!("runtime-host:{}", identity.pid),
                pid: identity.pid,
                executable_generation: binary_sha256.clone(),
                socket_identity: "unix:fixture-live-replacement".to_string(),
                authentication_record: "runtime-host.token".to_string(),
                max_lanes: crate::runtime_host::DEFAULT_MAX_RUNTIME_LANES,
                max_lanes_scope: "startup_snapshot".into(),
            })
            .unwrap(),
        )
        .unwrap();
        fs::write(
            replacement_dir.join("runtime-host.identity.json"),
            serde_json::to_vec(&identity).unwrap(),
        )
        .unwrap();
        fs::write(replacement_dir.join("runtime-host.sha256"), &binary_sha256).unwrap();
        let selected = crate::runtime_host_ingress::RuntimeHostBackend {
            topology: crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
            generation_id: "same-generation".to_string(),
            socket_dir: selected_dir,
            binary_sha256,
            host_id: "runtime-host:dead".to_string(),
            pid: u32::MAX,
            socket_identity: "unix:fixture-dead-selected".to_string(),
        };

        let (observed_identity, observed_backend) =
            discover_same_generation_runtime_host_replacement(&selected)
                .unwrap()
                .expect("one exact replacement should be discoverable");

        assert_eq!(observed_identity.process_start_token, identity.start_token);
        assert_eq!(observed_backend.socket_dir, replacement_dir);
        assert_eq!(observed_backend.pid, std::process::id());
        fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn cooperative_handoff_descriptor_is_staged_for_the_candidate_host() {
        let fixture = env::temp_dir().join(format!(
            "agent-browser-candidate-handoff-stage-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let source_dir = fixture.join("selected-host");
        let candidate_dir = fixture.join("candidate-host");
        fs::create_dir_all(&source_dir).unwrap();
        let source_session = "source-owner";
        let candidate_session = "handoff-candidate";
        let source_path = source_dir.join(format!("{source_session}.handoff.json"));
        fs::write(
            &source_path,
            serde_json::to_vec_pretty(&serde_json::json!({
                "schemaVersion": 2,
                "sessionName": source_session,
                "ownerTransfer": {
                    "request": {
                        "candidateDaemonSessionRoute": candidate_session
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let prepared = serde_json::json!({
            "data": {
                "handoffPath": source_path,
                "candidateSessionName": candidate_session
            }
        });

        let staged = stage_candidate_runtime_handoff_descriptor(
            &source_dir,
            &candidate_dir,
            source_session,
            &prepared,
        )
        .expect("candidate host must receive the exact prepared descriptor");

        assert_eq!(
            staged,
            candidate_dir.join(format!("{source_session}.handoff.json"))
        );
        let staged_descriptor: Value = serde_json::from_slice(&fs::read(staged).unwrap()).unwrap();
        assert_eq!(
            staged_descriptor.get("sessionName").and_then(Value::as_str),
            Some(source_session)
        );
        let mismatched_candidate = serde_json::json!({
            "data": {
                "handoffPath": source_path,
                "candidateSessionName": "different-candidate"
            }
        });
        assert!(stage_candidate_runtime_handoff_descriptor(
            &source_dir,
            &candidate_dir,
            source_session,
            &mismatched_candidate,
        )
        .is_err());
        fs::remove_dir_all(fixture).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stopped_schema_nine_host_can_transfer_without_recapturing_a_dead_endpoint() {
        use crate::runtime_host_ingress::{
            RuntimeHostBackend, RuntimeHostIngressRepository, RuntimeHostTopology,
        };
        let root = env::temp_dir().join(format!("ab-stopped-host-{}", uuid::Uuid::new_v4()));
        let socket_dir = root.join("hosts/selected");
        fs::create_dir_all(&socket_dir).unwrap();
        let mut child = std::process::Command::new("/bin/true").spawn().unwrap();
        let pid = child.id();
        assert!(child.wait().unwrap().success());
        let repository = RuntimeHostIngressRepository::new(root.join("ingress.json"));
        let backend = RuntimeHostBackend {
            generation_id: "previous".into(),
            topology: RuntimeHostTopology::SingleHost,
            socket_dir: socket_dir.clone(),
            binary_sha256: "c".repeat(64),
            pid,
            host_id: "selected".into(),
            socket_identity: "original".into(),
        };
        let registry = repository.initialize(backend.clone()).unwrap();
        let path = root.join("runtime.sqlite3");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.pragma_update(None, "user_version", 9).unwrap();
        drop(db);
        let mut tx = new_upgrade_transaction(
            &install_paths(&root),
            "next".into(),
            "a".repeat(64),
            "b".repeat(64),
        );
        tx.old_generation_id = Some("previous".into());
        capture_selected_runtime_host_in(&mut tx, &repository, &path).unwrap();
        assert!(!source_runtime_host_retirement_is_recorded(&tx));
        assert_eq!(repository.load().unwrap(), registry);
        let db = rusqlite::Connection::open(&path).unwrap();
        assert_eq!(
            db.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            9
        );
        let peer = root.join("hosts/replacement");
        fs::create_dir(&peer).unwrap();
        fs::write(
            peer.join("runtime-host.pid"),
            std::process::id().to_string(),
        )
        .unwrap();
        assert!(!stopped_record_migration_source(&tx, &registry, &path).unwrap());
        fs::remove_file(peer.join("runtime-host.pid")).unwrap();
        tx.old_generation_id = Some("different".into());
        assert!(!stopped_record_migration_source(&tx, &registry, &path).unwrap());
        tx.old_generation_id = Some("previous".into());
        let mut live = backend;
        live.pid = std::process::id();
        let live_registry =
            crate::runtime_host_ingress::RuntimeHostIngressRegistry::new(live).unwrap();
        assert!(!stopped_record_migration_source(&tx, &live_registry, &path).unwrap());
        db.pragma_update(None, "user_version", 10).unwrap();
        assert!(!stopped_record_migration_source(&tx, &registry, &path).unwrap());
        drop(db);
        crate::test_utils::remove_owned_fixture_dir(&root).unwrap();
    }

    #[test]
    fn selected_single_host_is_captured_before_runtime_transfer() {
        assert!(selected_runtime_host_capture_required(
            crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
            false,
            false,
        ));
        assert!(!selected_runtime_host_capture_required(
            crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
            false,
            true,
        ));
        assert!(!selected_runtime_host_capture_required(
            crate::runtime_host_ingress::RuntimeHostTopology::LegacyPerSession,
            false,
            false,
        ));
        assert!(!selected_runtime_host_capture_required(
            crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
            true,
            false,
        ));
        assert_eq!(
            selected_runtime_host_capture_action(
                crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
                false,
                false,
                crate::process_identity::BootEpochStatus::Current,
            ),
            SelectedRuntimeHostCaptureAction::CaptureExact,
        );
        assert_eq!(
            selected_runtime_host_capture_action(
                crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
                true,
                false,
                crate::process_identity::BootEpochStatus::Current,
            ),
            SelectedRuntimeHostCaptureAction::RefreshIdentity,
        );
        assert_eq!(
            selected_runtime_host_capture_action(
                crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
                true,
                true,
                crate::process_identity::BootEpochStatus::Missing,
            ),
            SelectedRuntimeHostCaptureAction::Skip,
        );
        assert_eq!(
            selected_runtime_host_capture_action(
                crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
                false,
                false,
                crate::process_identity::BootEpochStatus::Missing,
            ),
            SelectedRuntimeHostCaptureAction::RefreshIdentity,
        );
        assert_eq!(
            selected_runtime_host_capture_action(
                crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
                false,
                false,
                crate::process_identity::BootEpochStatus::Prior,
            ),
            SelectedRuntimeHostCaptureAction::RefreshIdentity,
        );
    }

    #[test]
    fn real_host_stages_candidate_runtime_host_even_without_transferable_lanes() {
        assert!(candidate_runtime_host_stage_required(false, 0));
        assert!(candidate_runtime_host_stage_required(false, 3));
        assert!(!candidate_runtime_host_stage_required(true, 0));
        let first = candidate_runtime_host_bootstrap_session("upgrade-one");
        let second = candidate_runtime_host_bootstrap_session("upgrade-two");
        assert!(first.starts_with("install-bootstrap-"));
        assert_ne!(first, second);
        assert!(crate::validation::is_valid_session_name(&first));
    }

    #[cfg(unix)]
    #[test]
    fn candidate_runtime_host_waits_for_prepared_source_writers_before_launch() {
        use std::os::unix::fs::PermissionsExt;
        let root = env::temp_dir().join(format!(
            "agent-browser-source-writer-barrier-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        let binary = root.join("candidate");
        let launched = root.join("launched");
        fs::write(&binary, format!("#!/bin/sh\ntouch '{}'\nprintf '%s\\n' '{{\"success\":true,\"data\":{{\"port\":null}}}}'\n", launched.display())).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        let state_path =
            crate::native::service_store::JsonServiceStateStore::default_path().unwrap();
        fs::create_dir_all(state_path.parent().unwrap()).unwrap();
        let previous = fs::read(&state_path).ok();
        fs::write(&state_path, r#"{"stateRevision":11}"#).unwrap();
        let writer_path = state_path.clone();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            fs::write(writer_path, r#"{"stateRevision":12}"#).unwrap();
        });
        let result = start_candidate_runtime_host_after_source_prepares(
            &binary,
            "upgrade-writer-test",
            9,
            &root.join("socket"),
            true,
        );
        writer.join().unwrap();
        let launched_while_writing = launched.exists();
        let stabilized = start_candidate_runtime_host_after_source_prepares(
            &binary,
            "upgrade-writer-test",
            9,
            &root.join("socket"),
            true,
        );
        if let Some(previous) = previous {
            fs::write(&state_path, previous).unwrap();
        } else {
            fs::remove_file(&state_path).unwrap();
        }
        assert!(result
            .unwrap_err()
            .contains("runtime_host_service_state_writer_not_quiesced"));
        assert!(
            !launched_while_writing,
            "candidate must not launch while a prepared source still writes"
        );
        stabilized.unwrap();
        assert!(
            launched.exists(),
            "a stable prepared source must allow candidate startup"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn candidate_runtime_host_bootstrap_is_claimed_no_browser_stream_status() {
        use std::os::unix::fs::PermissionsExt;

        let root = env::temp_dir().join(format!(
            "agent-browser-candidate-host-bootstrap-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        let binary = root.join("candidate-agent-browser");
        let args_path = root.join("args.txt");
        let claim_path = root.join("claim.txt");
        fs::write(
            &binary,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf '%s\\n%s\\n' \"$AGENT_BROWSER_RUNTIME_ADMISSION_TRANSACTION_ID\" \"$AGENT_BROWSER_RUNTIME_ADMISSION_TRANSACTION_REVISION\" > '{}'\nprintf '%s\\n' '{{\"success\":true,\"data\":{{\"port\":null}}}}'\n",
                args_path.display(),
                claim_path.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        let socket_dir = root.join("socket");

        start_candidate_runtime_host_after_source_prepares(
            &binary,
            "upgrade-test",
            9,
            &socket_dir,
            false,
        )
        .unwrap();

        assert_eq!(
            fs::read_to_string(&args_path).unwrap(),
            format!(
                "--json\n--session\n{}\nstream\nstatus\n--service-state-lock-timeout-ms\n30000\n",
                candidate_runtime_host_bootstrap_session("upgrade-test")
            )
        );
        assert_eq!(
            fs::read_to_string(&claim_path).unwrap(),
            "upgrade-test\n9\n"
        );
        assert!(socket_dir.is_dir());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rollback_stops_candidate_host_started_before_identity_capture() {
        let root = env::temp_dir().join(format!(
            "agent-browser-candidate-host-rollback-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let candidate_generation_id = "generation-candidate";
        let executable = paths
            .generations_dir
            .join(candidate_generation_id)
            .join("bin/agent-browser");
        fs::create_dir_all(executable.parent().unwrap()).unwrap();
        fs::copy("/bin/sleep", &executable).unwrap();
        let mut child = Command::new(&executable).arg("30").spawn().unwrap();
        let identity_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let identity = loop {
            if let Some(identity) = crate::process_identity::capture_process_identity(
                child.id(),
                Some(&executable),
                None,
            ) {
                break identity;
            }
            assert!(
                std::time::Instant::now() < identity_deadline,
                "candidate host fixture did not publish its final executable identity"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        let transaction = new_upgrade_transaction(
            &paths,
            candidate_generation_id.to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        assert!(transaction
            .runtime_host_convergence
            .as_ref()
            .unwrap()
            .candidate_host
            .is_none());
        let socket_dir = root.join("candidate-host-socket");
        fs::create_dir_all(&socket_dir).unwrap();
        fs::write(
            socket_dir.join("runtime-host.identity.json"),
            serde_json::to_vec(&identity).unwrap(),
        )
        .unwrap();

        stop_candidate_runtime_host_in(&paths, &transaction, None, &socket_dir).unwrap();

        assert!(!socket_dir.exists());
        assert!(!crate::process_identity::process_exists(child.id()));
        let _ = child.wait();
        remove_generation_tree(
            &paths
                .generations_dir
                .join(transaction.candidate_generation_id),
        )
        .unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn prior_transaction_orphan_alias_remains_bound_to_its_exact_browser() {
        let logical_browser_id = "session:p116-alpha";
        let prior_candidate = "orphan-prior-transaction";
        let mut service_state = crate::native::service_model::ServiceState::default();
        service_state.sessions.insert(
            prior_candidate.to_string(),
            crate::native::service_model::BrowserSession {
                id: prior_candidate.to_string(),
                browser_ids: vec![logical_browser_id.to_string()],
                ..Default::default()
            },
        );

        assert!(runtime_source_session_is_bound(
            &service_state,
            logical_browser_id,
            prior_candidate
        ));
        assert!(!runtime_source_session_is_bound(
            &service_state,
            "session:p116-beta",
            prior_candidate
        ));
    }

    #[test]
    fn ready_durable_handoff_binds_a_recovered_orphan_session() {
        use crate::native::service_model::{
            DurableHandoffPresentationReceipt, RemoteViewHandoff, ViewStreamProvider,
        };
        use crate::runtime_owner_transfer::{ProfileOwner, ProfileOwnerState};

        let logical_browser_id = "session:p117-recovered";
        let source_session = "orphan-recovered-session";
        let process_digest = "2".repeat(64);
        let profile_digest = "1".repeat(64);
        let mut service_state = crate::native::service_model::ServiceState::default();
        crate::runtime_owner_transfer::edit_registry_fixture(
            &mut service_state.runtime_owner_registry,
        )
        .owner_records
        .insert(
            profile_digest.clone(),
            ProfileOwner {
                owner_id: "owner-recovered".to_string(),
                profile_identity_digest: profile_digest,
                state: ProfileOwnerState::Ready,
                owner_generation: 9,
                browser_id: logical_browser_id.to_string(),
                daemon_session_route: source_session.to_string(),
                process_instance_digest: process_digest.clone(),
                browser_family: "chrome".to_string(),
                cdp_endpoint_identity_digest: "3".repeat(64),
                target_set_digest: "4".repeat(64),
                pending_transfer: None,
                last_transition: None,
            },
        );
        service_state.remote_view_handoffs.insert(
            "r-recovered".to_string(),
            RemoteViewHandoff {
                id: "r-recovered".to_string(),
                state: "ready".to_string(),
                browser_id: Some(logical_browser_id.to_string()),
                session_name: Some(source_session.to_string()),
                presentation_receipt: Some(DurableHandoffPresentationReceipt {
                    schema_version: "agent-browser.durable-handoff-presentation.v1".to_string(),
                    generation: 3,
                    dashboard_deployment_generation: "generation-a".to_string(),
                    logical_browser_id: logical_browser_id.to_string(),
                    daemon_owner_generation: Some(9),
                    process_instance_digest: Some(process_digest),
                    target_id: "target-a".to_string(),
                    required_stream_provider: ViewStreamProvider::RdpGateway,
                    observed_stream_provider: ViewStreamProvider::RdpGateway,
                    route_id: "route-a".to_string(),
                    display_allocation_id: "display-a".to_string(),
                    observed_at: "2026-08-21T00:00:00Z".to_string(),
                    state: "ready".to_string(),
                }),
                ..Default::default()
            },
        );

        assert!(runtime_source_session_is_bound(
            &service_state,
            logical_browser_id,
            source_session
        ));
        service_state
            .remote_view_handoffs
            .get_mut("r-recovered")
            .unwrap()
            .presentation_receipt
            .as_mut()
            .unwrap()
            .daemon_owner_generation = Some(10);
        assert!(!runtime_source_session_is_bound(
            &service_state,
            logical_browser_id,
            source_session
        ));
    }

    #[test]
    fn parses_incremental_json_progress_only_for_json_apply() {
        let args = [
            "install",
            "workstation",
            "--apply",
            "--json",
            "--progress-json",
        ]
        .map(str::to_string);
        let parsed = parse_workstation_install_args(&args)
            .expect("an operator can request progress without changing terminal JSON");
        assert_eq!(parsed.mode, InstallMode::Apply);
        assert!(parsed.json);
        for flags in [
            vec!["install", "workstation", "--apply", "--progress-json"],
            vec![
                "install",
                "workstation",
                "--dry-run",
                "--json",
                "--progress-json",
            ],
        ] {
            let args = flags.into_iter().map(str::to_string).collect::<Vec<_>>();
            assert!(parse_workstation_install_args(&args)
                .unwrap_err()
                .contains("--progress-json requires --apply and --json"));
        }
    }

    #[test]
    fn parses_explicit_dry_run() {
        let args = vec![
            "install".to_string(),
            "workstation".to_string(),
            "--dry-run".to_string(),
            "--json".to_string(),
            "--dashboard-port".to_string(),
            "4949".to_string(),
        ];
        let parsed = parse_workstation_install_args(&args).unwrap();
        assert_eq!(parsed.mode, InstallMode::DryRun);
        assert!(parsed.json);
        assert_eq!(parsed.dashboard_port, 4949);
        assert_eq!(parsed.guacamole_port, DEFAULT_GUACAMOLE_PORT);
    }

    #[test]
    fn parses_force_browserless_upgrade_for_apply() {
        let args = vec![
            "install".to_string(),
            "workstation".to_string(),
            "--apply".to_string(),
            "--force-browserless-upgrade".to_string(),
            "--json".to_string(),
        ];
        let parsed = parse_workstation_install_args(&args).unwrap();
        assert_eq!(parsed.mode, InstallMode::Apply);
        assert!(parsed.json);
        assert!(parsed.force_browserless_upgrade);
    }

    #[test]
    fn parses_explicit_full_shutdown_runtime_replacement_authority() {
        let args = vec![
            "install".to_string(),
            "workstation".to_string(),
            "--apply".to_string(),
            "--runtime-replacement-policy".to_string(),
            "full-shutdown".to_string(),
            "--expected-runtime-replacement-plan-digest".to_string(),
            "a".repeat(64),
        ];
        let parsed = parse_workstation_install_args(&args).unwrap();
        assert_eq!(
            parsed.runtime_replacement_policy,
            RuntimeReplacementPolicy::FullShutdown
        );
        assert_eq!(
            parsed.expected_runtime_replacement_plan_digest.as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
    }

    #[test]
    fn explicit_full_shutdown_apply_does_not_require_prior_observation() {
        let args = vec![
            "install".to_string(),
            "workstation".to_string(),
            "--apply".to_string(),
            "--runtime-replacement-policy".to_string(),
            "full-shutdown".to_string(),
        ];
        let parsed = parse_workstation_install_args(&args).unwrap();
        assert_eq!(
            parsed.runtime_replacement_policy,
            RuntimeReplacementPolicy::FullShutdown
        );
        assert!(parsed.expected_runtime_replacement_plan_digest.is_none());
    }

    #[test]
    fn preserve_is_the_default_runtime_replacement_policy() {
        let args = vec![
            "install".to_string(),
            "workstation".to_string(),
            "--dry-run".to_string(),
        ];
        let parsed = parse_workstation_install_args(&args).unwrap();
        assert_eq!(
            parsed.runtime_replacement_policy,
            RuntimeReplacementPolicy::Preserve
        );
        assert!(parsed.expected_runtime_replacement_plan_digest.is_none());
    }

    #[test]
    fn recovery_requires_one_exact_transaction_id() {
        let args = vec![
            "install".to_string(),
            "workstation".to_string(),
            "recover".to_string(),
            "--transaction-id".to_string(),
            "upgrade-fixture-42".to_string(),
            "--json".to_string(),
        ];
        assert_eq!(
            parse_recovery_transaction_id(&args).unwrap(),
            "upgrade-fixture-42"
        );
        assert!(parse_recovery_transaction_id(&args[..3])
            .unwrap_err()
            .contains("requires --transaction-id"));

        let mut traversal = args;
        traversal[4] = "upgrade-../../state".to_string();
        assert!(parse_recovery_transaction_id(&traversal).is_err());
    }

    #[test]
    fn requires_exactly_one_mode() {
        let missing = vec!["install".to_string(), "workstation".to_string()];
        assert!(parse_workstation_install_args(&missing)
            .unwrap_err()
            .contains("Choose exactly one"));

        let conflicting = vec![
            "install".to_string(),
            "workstation".to_string(),
            "--dry-run".to_string(),
            "--apply".to_string(),
        ];
        assert!(parse_workstation_install_args(&conflicting)
            .unwrap_err()
            .contains("mutually exclusive"));
    }

    #[test]
    fn candidate_dashboard_timeout_covers_service_lane_recovery() {
        assert!(DASHBOARD_CANDIDATE_START_TIMEOUT >= std::time::Duration::from_secs(30));
    }

    #[test]
    fn dashboard_port_must_reserve_a_distinct_backend_port() {
        let exhausted = vec![
            "install".to_string(),
            "workstation".to_string(),
            "--dry-run".to_string(),
            "--dashboard-port".to_string(),
            u16::MAX.to_string(),
        ];
        assert!(parse_workstation_install_args(&exhausted)
            .unwrap_err()
            .contains("next TCP port"));

        let shadow_exhausted = vec![
            "install".to_string(),
            "workstation".to_string(),
            "--dry-run".to_string(),
            "--dashboard-port".to_string(),
            (u16::MAX - 1).to_string(),
        ];
        assert!(parse_workstation_install_args(&shadow_exhausted)
            .unwrap_err()
            .contains("next two TCP ports"));

        let collision = vec![
            "install".to_string(),
            "workstation".to_string(),
            "--dry-run".to_string(),
            "--dashboard-port".to_string(),
            (DEFAULT_GUACAMOLE_PORT - 1).to_string(),
        ];
        assert!(parse_workstation_install_args(&collision)
            .unwrap_err()
            .contains("must be distinct"));

        let shadow_collision = vec![
            "install".to_string(),
            "workstation".to_string(),
            "--dry-run".to_string(),
            "--dashboard-port".to_string(),
            (DEFAULT_GUACAMOLE_PORT - 2).to_string(),
        ];
        assert!(parse_workstation_install_args(&shadow_collision)
            .unwrap_err()
            .contains("must be distinct"));
    }

    #[test]
    fn runtime_interlock_large_census_output_is_bounded_and_json_remains_complete() {
        let report = serde_json::json!({
            "state": "healthy",
            "summary": "unattended reconciliation and retention completed",
            "effects": {"processes": (0..10_000).map(|pid| serde_json::json!({"pid":pid,"decision":"private-census-marker"})).collect::<Vec<_>>()}
        });
        let routine = runtime_reconcile_output(&report, false);
        assert_eq!(routine.lines().count(), 1);
        assert!(routine.len() < 1024);
        assert!(!routine.contains("private-census-marker"));
        assert!(routine.contains("agent-browser install doctor --json"));
        let detailed = runtime_reconcile_output(&report, true);
        assert_eq!(serde_json::from_str::<Value>(&detailed).unwrap(), report);
        assert!(detailed.lines().count() > 10_000);
        eprintln!("interlock_output_receipt routine_bytes={} routine_lines={} detailed_bytes={} detailed_lines={}", routine.len(), routine.lines().count(), detailed.len(), detailed.lines().count());
        let hostile =
            serde_json::json!({"state":"é\n\u{1b}".repeat(2000),"summary":"x\n".repeat(2000)});
        let bounded = runtime_reconcile_output(&hostile, false);
        assert!(bounded.len() < 1024);
        assert_eq!(bounded.lines().count(), 1);
        assert!(!bounded.chars().any(char::is_control));
        let shell_template = include_str!("../../scripts/install-dashboard-user-service.sh");
        assert!(shell_template.contains("install workstation reconcile\n"));
        assert!(!shell_template.contains("install workstation reconcile --json"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn runtime_interlock_failure_helper() {
        let Some(root) = env::var_os("AGENT_BROWSER_TEST_INTERLOCK_FAILURE_ROOT") else {
            return;
        };
        env::set_var("AGENT_BROWSER_WORKSTATION_ROOT", root);
        let mut args = vec!["install".into(), "workstation".into(), "reconcile".into()];
        if env::var_os("AGENT_BROWSER_TEST_INTERLOCK_JSON").is_some() {
            args.push("--json".into());
        }
        run_workstation_command(&args);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn runtime_interlock_failure_remains_nonzero_and_actionable() {
        let root = env::temp_dir().join(format!("interlock-failure-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let missing = (0..8).fold(root.clone(), |path, _| {
            path.join("long-missing-path".repeat(12))
        });
        for json in [false, true] {
            let mut command = std::process::Command::new(env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "workstation_install::tests::runtime_interlock_failure_helper",
                    "--nocapture",
                ])
                .env("AGENT_BROWSER_JSON", "1")
                .env("AGENT_BROWSER_TEST_INTERLOCK_FAILURE_ROOT", &missing)
                .env_remove("AGENT_BROWSER_TEST_INTERLOCK_JSON");
            if json {
                command.env("AGENT_BROWSER_TEST_INTERLOCK_JSON", "1");
            }
            let output = command.output().unwrap();
            assert_eq!(output.status.code(), Some(1));
            if json {
                let stdout = String::from_utf8(output.stdout).unwrap();
                let start = stdout.find('{').unwrap();
                let report: Value = serde_json::from_str(&stdout[start..]).unwrap();
                assert_eq!(report["success"], false);
                assert!(report["error"]
                    .as_str()
                    .unwrap()
                    .contains(missing.to_str().unwrap()));
            } else {
                let stderr = String::from_utf8(output.stderr).unwrap();
                assert!(stderr.len() < 1024, "{}", stderr.len());
                assert_eq!(stderr.lines().count(), 1);
                assert!(stderr.contains("agent-browser install doctor --json"));
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn runtime_interlock_unit_uses_bounded_routine_output() {
        let units = render_units(
            "/home/test/.local/bin/agent-browser",
            Path::new("/home/test/.local/lib/agent-browser/0.28.0"),
            Path::new("/home/test/.agent-browser/guacamole/secrets/guacamole.env"),
            4848,
        );
        let (_, unit) = units
            .iter()
            .find(|(name, _)| *name == "agent-browser-runtime-interlock.service")
            .unwrap();
        assert!(
            unit.contains(" install workstation reconcile\n"),
            "scheduled maintenance must use bounded routine output: {unit}"
        );
    }

    #[test]
    fn installed_units_are_source_free() {
        let units = render_units(
            "/home/test/.local/bin/agent-browser",
            Path::new("/home/test/.local/lib/agent-browser/0.28.0"),
            Path::new("/home/test/.agent-browser/guacamole/secrets/guacamole.env"),
            4848,
        );
        for (name, body) in units {
            assert!(!body.contains("pnpm"));
            assert!(!body.contains("WorkingDirectory="));
            assert!(!body.contains("workspace.local"));
            if name == "agent-browser-dashboard.service" {
                assert!(body.contains("EnvironmentFile=-%h/.agent-browser/.env"));
            }
            if name == "agent-browser-runtime-interlock.timer" {
                assert!(body.contains("OnActiveSec=5min"));
                assert!(!body.contains("OnBootSec="));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn stable_generation_link_accepts_equivalent_absolute_target() {
        use std::os::unix::fs::symlink;

        let root = env::temp_dir().join(format!(
            "agent-browser-equivalent-stable-link-{}",
            uuid::Uuid::new_v4()
        ));
        let link_dir = root.join("links");
        let target = root.join("current/units/example.service");
        let link = link_dir.join("example.service");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::create_dir_all(&link_dir).unwrap();
        fs::write(&target, b"unit\n").unwrap();
        symlink(&target, &link).unwrap();

        assert!(
            !ensure_stable_symlink(&link, Path::new("../current/units/example.service")).unwrap()
        );

        fs::remove_file(&link).unwrap();
        let unexpected = root.join("other/example.service");
        fs::create_dir_all(unexpected.parent().unwrap()).unwrap();
        fs::write(&unexpected, b"other unit\n").unwrap();
        symlink(&unexpected, &link).unwrap();
        assert!(
            ensure_stable_symlink(&link, Path::new("../current/units/example.service")).is_err()
        );

        fs::remove_file(&link).unwrap();
        fs::remove_file(unexpected).unwrap();
        fs::remove_file(target).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn manifest_records_binary_owned_runtime() {
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4848,
            guacamole_port: 8092,
        };
        let units = render_units(
            "/tmp/agent-browser",
            Path::new("/tmp/support"),
            Path::new("/tmp/secrets"),
            args.dashboard_port,
        );
        let manifest = render_manifest(&args, "fixture-binary-sha256", &units);
        assert!(manifest.contains(r#""runtimeController": "installed-binary""#));
        assert!(manifest.contains(r#""sourceCheckoutRequired": false"#));
        assert!(manifest.contains(r#""sha256": "fixture-binary-sha256""#));
        assert!(manifest.contains(r#""controllerAssets""#));
        assert!(manifest.contains(r#""guacamoleBundleManifestSha256""#));
        assert!(manifest.contains(r#""agent-browser-runtime-interlock.timer""#));
    }

    #[test]
    fn reviewed_payload_source_stages_exact_binary_bytes_and_rejects_drift() {
        let root = env::temp_dir().join(format!(
            "agent-browser-reviewed-payload-source-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let source_path = root.join("candidate/agent-browser");
        fs::create_dir_all(source_path.parent().unwrap()).unwrap();
        fs::write(&source_path, b"reviewed candidate bytes").unwrap();
        let expected_sha256 = workstation_file_sha256(&source_path).unwrap();
        let source =
            WorkstationPayloadSource::reviewed(source_path.clone(), expected_sha256.clone())
                .unwrap();
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4848,
            guacamole_port: 8092,
        };

        let prepared =
            prepare_payload_transaction_from_source(&root, &paths, &args, true, None, &source)
                .unwrap();
        assert_eq!(
            prepared.transaction.candidate_generation_id,
            prepared.staged.generation_id
        );
        assert_eq!(
            prepared.transaction.candidate_binary_sha256,
            expected_sha256
        );
        assert_eq!(prepared.staged.binary_sha256, expected_sha256);
        assert_eq!(
            fs::read(prepared.staged.generation_path.join("bin/agent-browser")).unwrap(),
            b"reviewed candidate bytes"
        );

        let support = prepared.staged.generation_path.join("support");
        let launcher = support.join("scripts/agent-browser-stable-time");
        assert_eq!(
            fs::read_to_string(&launcher).unwrap(),
            include_str!("../../scripts/lib/stable-time-launcher.sh"),
        );
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(support.join("manifest.json")).unwrap()).unwrap();
        let launcher_sha256 = workstation_file_sha256(&launcher).unwrap();
        assert!(manifest["controllerAssets"]["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|asset| asset["path"] == "scripts/agent-browser-stable-time"
                && asset["sha256"] == launcher_sha256));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_ne!(
                fs::metadata(&launcher).unwrap().permissions().mode() & 0o100,
                0
            );
        }

        fs::write(&source_path, b"changed candidate bytes").unwrap();
        let transaction_dir = root.join(".agent-browser/runtime-adoption/transactions");
        let transaction_count = fs::read_dir(&transaction_dir).unwrap().count();
        let error =
            prepare_payload_transaction_from_source(&root, &paths, &args, true, None, &source)
                .unwrap_err();
        assert!(error.contains("workstation_payload_source_digest_mismatch"));
        assert_eq!(
            fs::read_dir(transaction_dir).unwrap().count(),
            transaction_count,
            "digest drift must fail before a second transaction is recorded"
        );

        remove_generation_tree(&root).unwrap();
    }

    #[test]
    fn reviewed_candidate_artifact_binds_exact_seal_and_install_custody() {
        use agent_browser_candidate::{
            ArtifactClass, BuildIdentity, BuildProfileConfiguration, CandidateManifest,
            ExecutableInput, ExecutableInputClosure, ExecutableInputContext, InputCategory,
            SealedArtifact, SourceProvenance, SourceTreeState,
        };
        use std::collections::BTreeMap;

        let root = env::temp_dir().join(format!(
            "agent-browser-reviewed-candidate-artifact-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let source_path = root.join("candidate/agent-browser");
        fs::create_dir_all(source_path.parent().unwrap()).unwrap();
        fs::write(&source_path, b"sealed production candidate bytes").unwrap();
        let binary_sha256 = workstation_file_sha256(&source_path).unwrap();
        let closure = ExecutableInputClosure::new(
            ExecutableInputContext {
                target: "x86_64-unknown-linux-gnu".to_string(),
                toolchain: "rustc 1.90.0".to_string(),
                cargo_profile: "release".to_string(),
                resolved_build_profile: BuildProfileConfiguration::production_release(),
                features: vec!["service".to_string()],
                reviewed_environment_inputs: BTreeMap::new(),
            },
            vec![
                ExecutableInput {
                    path: "cli/src/main.rs".to_string(),
                    sha256: "a".repeat(64),
                    category: InputCategory::RustSource,
                },
                ExecutableInput {
                    path: "packages/dashboard/out/index.html".to_string(),
                    sha256: "b".repeat(64),
                    category: InputCategory::EmbeddedDashboard,
                },
                ExecutableInput {
                    path: "scripts/install-agent-browser-privileges.sh".to_string(),
                    sha256: "c".repeat(64),
                    category: InputCategory::EmbeddedAsset,
                },
            ],
        )
        .unwrap();
        let build_support_manifest_sha256 = "d".repeat(64);
        let mut manifest = CandidateManifest::new(
            SourceProvenance {
                commit: "e".repeat(40),
                tree: "f".repeat(64),
                state: SourceTreeState::Clean,
            },
            &closure,
            ArtifactClass::ProductionShaped,
            binary_sha256.clone(),
            build_support_manifest_sha256.clone(),
            "2026-09-16T01:00:00Z".to_string(),
        )
        .unwrap();
        manifest.validation_receipts = vec!["receipt://provider-free/exact-head".to_string()];
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        let manifest_sha256 = workstation_bytes_sha256(&manifest_bytes);
        let sealed = SealedArtifact::new(
            "build-operation-1",
            BuildIdentity::new(&closure, ArtifactClass::ProductionShaped),
            binary_sha256.clone(),
            build_support_manifest_sha256.clone(),
            manifest_sha256.clone(),
        )
        .unwrap();
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install(
                "install-request-1",
                &manifest.candidate_id,
                &sealed.seal_sha256,
            )
            .unwrap();
        let closure_bytes = serde_json::to_vec(&closure).unwrap();
        let sealed_bytes = serde_json::to_vec(&sealed).unwrap();
        let reviewed = ReviewedCandidatePayload::from_documents(
            source_path,
            &manifest_bytes,
            &closure_bytes,
            &sealed_bytes,
        )
        .unwrap();
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4848,
            guacamole_port: 8092,
        };

        let mut prepared = prepare_reviewed_candidate_payload_transaction(
            &root, &paths, &args, true, None, &reviewed, &custody,
        )
        .unwrap();
        let binding = &prepared.transaction.successor_fields["candidateArtifact"];
        assert_eq!(
            binding["schemaVersion"],
            "agent-browser.candidate-artifact-binding.v1"
        );
        assert_eq!(binding["candidateId"], manifest.candidate_id);
        assert_eq!(binding["buildOperationId"], sealed.operation_id);
        assert_eq!(binding["artifactSealSha256"], sealed.seal_sha256);
        assert_eq!(binding["candidateManifestSha256"], manifest_sha256);
        assert_eq!(
            binding["buildSupportManifestSha256"],
            build_support_manifest_sha256
        );
        assert_eq!(
            binding["executableInputSha256"],
            manifest.executable_input_sha256
        );
        assert_eq!(
            binding["validationReceipts"],
            serde_json::json!(manifest.validation_receipts)
        );
        assert_eq!(prepared.transaction.candidate_binary_sha256, binary_sha256);
        assert_ne!(
            prepared.transaction.candidate_support_manifest_sha256,
            binding["buildSupportManifestSha256"],
            "build support identity must remain distinct from install-specific support"
        );
        assert_eq!(
            prepared.transaction.successor_fields["candidateInstallCustody"],
            serde_json::json!({
                "schemaVersion": "agent-browser.candidate-install-custody.v1",
                "environmentId": "production",
                "operationId": "operation-install-request-1",
                "candidateId": manifest.candidate_id,
                "artifactId": sealed.seal_sha256,
                "revision": 1,
                "fencingGeneration": 1,
                "acquisitionOutcome": "started"
            })
        );
        let transaction_dir = root.join(".agent-browser/runtime-adoption/transactions");
        let transaction_count = fs::read_dir(&transaction_dir).unwrap().count();
        let joined = prepare_coordinated_reviewed_candidate_payload_transaction(
            &root, &paths, &args, true, None, &reviewed,
        )
        .unwrap_err();
        assert!(joined.contains("candidate_install_joined_existing"));
        assert_eq!(
            fs::read_dir(&transaction_dir).unwrap().count(),
            transaction_count,
            "a joined install must not create a competing workstation transaction"
        );

        activate_prepared_payload_transaction(&mut prepared, &paths, true).unwrap();
        let current = coordination.read().unwrap();
        coordination
            .apply(agent_browser_candidate::CoordinationRequest {
                request_id: "supersede-install-request-1".to_string(),
                candidate_id: "replacement-candidate".to_string(),
                artifact_id: "replacement-artifact".to_string(),
                expected_revision: current.revision,
                expected_fencing_generation: current.fencing_generation,
                action: agent_browser_candidate::CoordinationAction::Supersede {
                    operation_id: custody.operation_id.clone(),
                },
            })
            .unwrap();
        let selector_before = fs::read_link(&paths.current_selector).ok();
        let error = commit_prepared_payload_transaction(&paths, &args, &mut prepared).unwrap_err();
        assert!(error.contains("candidate_install_custody_lost"));
        assert_eq!(fs::read_link(&paths.current_selector).ok(), selector_before);

        let transaction_count = fs::read_dir(&transaction_dir).unwrap().count();
        let mut changed_manifest_bytes = manifest_bytes;
        changed_manifest_bytes.push(b'\n');
        let error = ReviewedCandidatePayload::from_documents(
            reviewed.source.binary_path.clone(),
            &changed_manifest_bytes,
            &closure_bytes,
            &sealed_bytes,
        )
        .unwrap_err();
        assert!(error.contains("candidate_manifest_digest_mismatch"));
        assert_eq!(
            fs::read_dir(transaction_dir).unwrap().count(),
            transaction_count,
            "manifest drift must fail before another transaction is recorded"
        );

        remove_generation_tree(&root).unwrap();
    }

    #[test]
    fn reviewed_candidate_apply_reaches_isolated_acceptance() {
        use agent_browser_candidate::{
            ArtifactClass, BuildIdentity, BuildProfileConfiguration, CandidateManifest,
            ExecutableInput, ExecutableInputClosure, ExecutableInputContext, InputCategory,
            SealedArtifact, SourceProvenance, SourceTreeState,
        };
        use std::collections::BTreeMap;

        let root = env::temp_dir().join(format!(
            "agent-browser-reviewed-candidate-apply-{}",
            uuid::Uuid::new_v4()
        ));
        let env_guard = EnvGuard::new(&["AGENT_BROWSER_WORKSTATION_ROOT"]);
        env_guard.set("AGENT_BROWSER_WORKSTATION_ROOT", root.to_str().unwrap());
        let source_path = root.join("candidate/agent-browser");
        fs::create_dir_all(source_path.parent().unwrap()).unwrap();
        fs::write(&source_path, b"sealed production candidate bytes").unwrap();
        let binary_sha256 = workstation_file_sha256(&source_path).unwrap();
        let closure = ExecutableInputClosure::new(
            ExecutableInputContext {
                target: "x86_64-unknown-linux-gnu".to_string(),
                toolchain: "rustc 1.90.0".to_string(),
                cargo_profile: "release".to_string(),
                resolved_build_profile: BuildProfileConfiguration::production_release(),
                features: vec!["service".to_string()],
                reviewed_environment_inputs: BTreeMap::new(),
            },
            vec![
                ExecutableInput {
                    path: "cli/src/main.rs".to_string(),
                    sha256: "a".repeat(64),
                    category: InputCategory::RustSource,
                },
                ExecutableInput {
                    path: "packages/dashboard/out/index.html".to_string(),
                    sha256: "b".repeat(64),
                    category: InputCategory::EmbeddedDashboard,
                },
                ExecutableInput {
                    path: "scripts/install-agent-browser-privileges.sh".to_string(),
                    sha256: "c".repeat(64),
                    category: InputCategory::EmbeddedAsset,
                },
            ],
        )
        .unwrap();
        let mut manifest = CandidateManifest::new(
            SourceProvenance {
                commit: "d".repeat(40),
                tree: "e".repeat(64),
                state: SourceTreeState::Clean,
            },
            &closure,
            ArtifactClass::ProductionShaped,
            binary_sha256.clone(),
            "f".repeat(64),
            "2026-09-16T12:00:00Z".to_string(),
        )
        .unwrap();
        manifest.validation_receipts = vec!["receipt://provider-free/exact-head".to_string()];
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        let sealed = SealedArtifact::new(
            "build-operation-apply",
            BuildIdentity::new(&closure, ArtifactClass::ProductionShaped),
            binary_sha256,
            manifest.support_manifest_sha256.clone(),
            workstation_bytes_sha256(&manifest_bytes),
        )
        .unwrap();
        let reviewed = ReviewedCandidatePayload::from_documents(
            source_path,
            &manifest_bytes,
            &serde_json::to_vec(&closure).unwrap(),
            &serde_json::to_vec(&sealed).unwrap(),
        )
        .unwrap();

        let apply_args = [
            "install".to_string(),
            "workstation".to_string(),
            "--apply".to_string(),
            "--json".to_string(),
        ];
        run_workstation_install_with_candidate(&apply_args, Some(reviewed.clone()));

        let transaction =
            latest_upgrade_transaction(&root.join(".agent-browser/runtime-adoption/transactions"))
                .unwrap()
                .unwrap();
        assert_eq!(
            transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::Accepted
        );
        assert_eq!(
            transaction.successor_fields["candidateArtifact"]["candidateId"],
            manifest.candidate_id
        );
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root)
                .read()
                .unwrap();
        assert!(coordination.active().is_none());
        assert_eq!(
            coordination
                .receipts()
                .last()
                .map(|receipt| receipt.outcome),
            Some(agent_browser_candidate::CoordinationOutcome::Completed)
        );
        let selected = install_paths(&root)
            .generations_dir
            .join(&transaction.candidate_generation_id)
            .join("bin/agent-browser");
        assert_eq!(
            fs::read(selected).unwrap(),
            b"sealed production candidate bytes"
        );

        let paths = install_paths(&root);
        let store = root.join(".agent-browser/runtime-adoption/transactions");
        let original_path = transaction_path(&root, &transaction.transaction_id);
        let original_record = fs::read(&original_path).unwrap();
        let original_coordination = serde_json::to_vec(&coordination).unwrap();
        let mut historical_failure = new_upgrade_transaction(
            &paths,
            transaction.candidate_generation_id.clone(),
            transaction.candidate_binary_sha256.clone(),
            transaction.candidate_support_manifest_sha256.clone(),
        );
        historical_failure.state =
            crate::runtime_adoption::UpgradeTransactionState::FailedPreservedOldGeneration;
        let failure_path = transaction_path(&root, &historical_failure.transaction_id);
        write_private_json_atomic(&failure_path, &historical_failure).unwrap();
        let failure_record = fs::read(&failure_path).unwrap();
        let original_transactions = fs::read_dir(&store).unwrap().count();
        let original_selector = fs::read_link(&paths.current_selector).unwrap();

        let parsed = parse_workstation_install_args(&apply_args).unwrap();
        assert!(matches!(
            selected_preserving_reapply(&paths, &parsed, Some(&reviewed)).unwrap(),
            Some(SelectedPreservingReapply::AlreadyAccepted(path)) if path == original_path
        ));
        // A receipt produced by a plain workstation install can match the
        // selected executable and support hashes without binding a reviewed seal.
        let mut unbound_transaction = transaction.clone();
        unbound_transaction
            .successor_fields
            .remove("candidateArtifact");
        write_private_json_atomic(&original_path, &unbound_transaction).unwrap();
        let unbound_reapply = selected_preserving_reapply(&paths, &parsed, Some(&reviewed));
        write_private_json_atomic(&original_path, &transaction).unwrap();
        assert!(matches!(
            unbound_reapply,
            Err(error) if error.contains("selected_generation_artifact_binding_changed")
        ));

        run_workstation_install_with_candidate(&apply_args, Some(reviewed.clone()));
        let mut changed_config = apply_args.to_vec();
        changed_config.extend(["--dashboard-port".to_string(), "4949".to_string()]);
        let parsed = parse_workstation_install_args(&changed_config).unwrap();
        assert!(matches!(
            selected_preserving_reapply(&paths, &parsed, Some(&reviewed)).unwrap(),
            Some(SelectedPreservingReapply::ConfigurationPlan)
        ));
        run_workstation_install_with_candidate(&changed_config, Some(reviewed));

        assert_eq!(
            fs::read_dir(&store).unwrap().count(),
            original_transactions,
            "reapplying accepted bytes must join the original transaction"
        );
        assert_eq!(fs::read(&original_path).unwrap(), original_record);
        assert_eq!(fs::read(&failure_path).unwrap(), failure_record);
        assert_eq!(
            serde_json::to_vec(
                &crate::candidate_coordination::CandidateCoordinationStore::production(&root)
                    .read()
                    .unwrap()
            )
            .unwrap(),
            original_coordination
        );
        assert_eq!(
            fs::read_link(&paths.current_selector).unwrap(),
            original_selector
        );

        remove_generation_tree(&root).unwrap();
    }

    #[test]
    fn superseded_candidate_cannot_publish_candidate_ready() {
        use crate::runtime_adoption::UpgradeTransactionState;

        let root = env::temp_dir().join(format!(
            "agent-browser-candidate-ready-fence-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install("candidate-ready", "candidate-a", "artifact-a")
            .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "candidate-a".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = UpgradeTransactionState::RuntimesTransferring;
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(&custody).unwrap(),
        );
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let admission_drain_path =
            root.join(".agent-browser/runtime-adoption/admission-drain.json");
        seed_legacy_upgrade_marker(&admission_drain_path, &transaction).unwrap();
        let transaction_before = fs::read(&transaction_path).unwrap();
        let drain_before = fs::read(&admission_drain_path).unwrap();
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "candidate-a".to_string(),
                generation_path: paths.generations_dir.join("candidate-a"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path.clone(),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };

        let current = coordination.read().unwrap();
        coordination
            .apply(agent_browser_candidate::CoordinationRequest {
                request_id: "candidate-ready-supersede".to_string(),
                candidate_id: "candidate-b".to_string(),
                artifact_id: "artifact-b".to_string(),
                expected_revision: current.revision,
                expected_fencing_generation: current.fencing_generation,
                action: agent_browser_candidate::CoordinationAction::Supersede {
                    operation_id: custody.operation_id,
                },
            })
            .unwrap();

        let error = complete_presentation_rebind_phase(&paths, &mut prepared).unwrap_err();

        assert!(error.contains("candidate_install_custody_lost"));
        assert_eq!(
            prepared.transaction.state,
            UpgradeTransactionState::RuntimesTransferring
        );
        assert_eq!(fs::read(&transaction_path).unwrap(), transaction_before);
        assert_eq!(fs::read(&admission_drain_path).unwrap(), drain_before);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn superseded_candidate_cannot_begin_post_commit_validation() {
        use crate::runtime_adoption::UpgradeTransactionState;

        let root = env::temp_dir().join(format!(
            "agent-browser-post-commit-validation-fence-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install("post-commit-validation", "candidate-a", "artifact-a")
            .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "candidate-a".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = UpgradeTransactionState::GenerationCommitted;
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(&custody).unwrap(),
        );
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let admission_drain_path =
            root.join(".agent-browser/runtime-adoption/admission-drain.json");
        seed_legacy_upgrade_marker(&admission_drain_path, &transaction).unwrap();
        let transaction_before = fs::read(&transaction_path).unwrap();
        let drain_before = fs::read(&admission_drain_path).unwrap();
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "candidate-a".to_string(),
                generation_path: paths.generations_dir.join("candidate-a"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path.clone(),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };

        let current = coordination.read().unwrap();
        coordination
            .apply(agent_browser_candidate::CoordinationRequest {
                request_id: "post-commit-validation-supersede".to_string(),
                candidate_id: "candidate-b".to_string(),
                artifact_id: "artifact-b".to_string(),
                expected_revision: current.revision,
                expected_fencing_generation: current.fencing_generation,
                action: agent_browser_candidate::CoordinationAction::Supersede {
                    operation_id: custody.operation_id,
                },
            })
            .unwrap();

        let error = begin_post_commit_validation(&paths, &mut prepared).unwrap_err();

        assert!(error.contains("candidate_install_custody_lost"));
        assert_eq!(
            prepared.transaction.state,
            UpgradeTransactionState::GenerationCommitted
        );
        assert_eq!(fs::read(&transaction_path).unwrap(), transaction_before);
        assert_eq!(fs::read(&admission_drain_path).unwrap(), drain_before);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn superseded_candidate_cannot_accept_transaction() {
        use crate::runtime_adoption::UpgradeTransactionState;

        let root = env::temp_dir().join(format!(
            "agent-browser-transaction-acceptance-fence-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install("transaction-acceptance", "candidate-a", "artifact-a")
            .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "candidate-a".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = UpgradeTransactionState::PostCommitValidating;
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(&custody).unwrap(),
        );
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let admission_drain_path =
            root.join(".agent-browser/runtime-adoption/admission-drain.json");
        seed_legacy_upgrade_marker(&admission_drain_path, &transaction).unwrap();
        let transaction_before = fs::read(&transaction_path).unwrap();
        let drain_before = fs::read(&admission_drain_path).unwrap();
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "candidate-a".to_string(),
                generation_path: paths.generations_dir.join("candidate-a"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path.clone(),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };

        let current = coordination.read().unwrap();
        coordination
            .apply(agent_browser_candidate::CoordinationRequest {
                request_id: "transaction-acceptance-supersede".to_string(),
                candidate_id: "candidate-b".to_string(),
                artifact_id: "artifact-b".to_string(),
                expected_revision: current.revision,
                expected_fencing_generation: current.fencing_generation,
                action: agent_browser_candidate::CoordinationAction::Supersede {
                    operation_id: custody.operation_id,
                },
            })
            .unwrap();

        let error = accept_prepared_payload_transaction(
            &paths,
            &mut prepared,
            PostCommitValidationReceipt {
                dashboard_summary: "validated".to_string(),
                presentation_summary: "validated".to_string(),
            },
            None,
        )
        .unwrap_err();

        assert!(error.contains("candidate_install_custody_lost"));
        assert_eq!(
            prepared.transaction.state,
            UpgradeTransactionState::PostCommitValidating
        );
        assert_eq!(fs::read(&transaction_path).unwrap(), transaction_before);
        assert_eq!(fs::read(&admission_drain_path).unwrap(), drain_before);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn accepted_candidate_completes_install_coordination() {
        use crate::runtime_adoption::UpgradeTransactionState;

        let root = env::temp_dir().join(format!(
            "agent-browser-terminal-install-coordination-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install("transaction-acceptance", "candidate-a", "artifact-a")
            .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "candidate-a".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = UpgradeTransactionState::PostCommitValidating;
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(&custody).unwrap(),
        );
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let admission_drain_path =
            root.join(".agent-browser/runtime-adoption/admission-drain.json");
        seed_legacy_upgrade_marker(&admission_drain_path, &transaction).unwrap();
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "candidate-a".to_string(),
                generation_path: paths.generations_dir.join("candidate-a"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path.clone(),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };

        let binary = paths.generations_dir.join("candidate-a/bin/agent-browser");
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::write(&binary, "fixture").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("generations/candidate-a", &paths.current_selector).unwrap();
        accept_prepared_payload_transaction(
            &paths,
            &mut prepared,
            PostCommitValidationReceipt {
                dashboard_summary: "validated".to_string(),
                presentation_summary: "validated".to_string(),
            },
            None,
        )
        .unwrap();

        assert_eq!(
            prepared.transaction.state,
            UpgradeTransactionState::Accepted
        );
        assert!(admission_drain_path.exists());
        let ledger = coordination.read().unwrap();
        assert!(ledger.active().is_none());
        assert_eq!(
            ledger.receipts().last().map(|receipt| receipt.outcome),
            Some(agent_browser_candidate::CoordinationOutcome::Completed)
        );
        let persisted: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&fs::read(&transaction_path).unwrap()).unwrap();
        assert_eq!(persisted.state, UpgradeTransactionState::Accepted);
        assert_eq!(persisted.terminal_result.as_deref(), Some("accepted"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn superseded_candidate_cannot_publish_runtime_transfer_start() {
        use crate::runtime_adoption::UpgradeTransactionState;

        let root = env::temp_dir().join(format!(
            "agent-browser-runtime-transfer-start-fence-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install("runtime-transfer-start", "candidate-a", "artifact-a")
            .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "candidate-a".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = UpgradeTransactionState::StateMigrationValidated;
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(&custody).unwrap(),
        );
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let transaction_before = fs::read(&transaction_path).unwrap();
        let admission_drain_path =
            root.join(".agent-browser/runtime-adoption/admission-drain.json");
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "candidate-a".to_string(),
                generation_path: paths.generations_dir.join("candidate-a"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path.clone(),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };

        let current = coordination.read().unwrap();
        coordination
            .apply(agent_browser_candidate::CoordinationRequest {
                request_id: "runtime-transfer-start-supersede".to_string(),
                candidate_id: "candidate-b".to_string(),
                artifact_id: "artifact-b".to_string(),
                expected_revision: current.revision,
                expected_fencing_generation: current.fencing_generation,
                action: agent_browser_candidate::CoordinationAction::Supersede {
                    operation_id: custody.operation_id,
                },
            })
            .unwrap();

        let error = publish_runtime_transfer_start(&paths, &mut prepared).unwrap_err();

        assert!(error.contains("candidate_install_custody_lost"));
        assert_eq!(
            prepared.transaction.state,
            UpgradeTransactionState::StateMigrationValidated
        );
        assert_eq!(fs::read(&transaction_path).unwrap(), transaction_before);
        assert!(!admission_drain_path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn active_candidate_publishes_runtime_transfer_start_under_custody() {
        use crate::runtime_adoption::UpgradeTransactionState;

        let root = env::temp_dir().join(format!(
            "agent-browser-runtime-transfer-start-active-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install("runtime-transfer-start", "candidate-a", "artifact-a")
            .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "candidate-a".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = UpgradeTransactionState::StateMigrationValidated;
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(&custody).unwrap(),
        );
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let admission_drain_path =
            root.join(".agent-browser/runtime-adoption/admission-drain.json");
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "candidate-a".to_string(),
                generation_path: paths.generations_dir.join("candidate-a"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path.clone(),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };

        publish_runtime_transfer_start(&paths, &mut prepared).unwrap();

        assert_eq!(
            prepared.transaction.state,
            UpgradeTransactionState::RuntimesTransferring
        );
        let persisted: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&fs::read(&transaction_path).unwrap()).unwrap();
        assert_eq!(persisted, prepared.transaction);
        assert!(!admission_drain_path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn active_candidate_resumes_runtime_transfer_start_under_custody() {
        use crate::runtime_adoption::UpgradeTransactionState;

        let root = env::temp_dir().join(format!(
            "agent-browser-runtime-transfer-resume-active-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install("runtime-transfer-resume", "candidate-a", "artifact-a")
            .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "candidate-a".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = UpgradeTransactionState::AdmissionDraining;
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(&custody).unwrap(),
        );
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let admission_drain_path =
            root.join(".agent-browser/runtime-adoption/admission-drain.json");
        seed_legacy_upgrade_marker(&admission_drain_path, &transaction).unwrap();
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "candidate-a".to_string(),
                generation_path: paths.generations_dir.join("candidate-a"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path.clone(),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };

        publish_runtime_transfer_start(&paths, &mut prepared).unwrap();

        assert_eq!(
            prepared.transaction.state,
            UpgradeTransactionState::RuntimesTransferring
        );
        let persisted: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&fs::read(&transaction_path).unwrap()).unwrap();
        assert_eq!(persisted, prepared.transaction);
        let legacy: serde_json::Value =
            serde_json::from_slice(&fs::read(&admission_drain_path).unwrap()).unwrap();
        assert!(legacy["transactionRevision"].as_u64().unwrap() < prepared.transaction.revision);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn superseded_candidate_cannot_commit_runtime_transfer_evidence() {
        use crate::runtime_adoption::UpgradeTransactionState;

        let root = env::temp_dir().join(format!(
            "agent-browser-runtime-transfer-evidence-fence-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install("runtime-transfer-evidence", "candidate-a", "artifact-a")
            .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "candidate-a".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = UpgradeTransactionState::RuntimesTransferring;
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(&custody).unwrap(),
        );
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let transaction_before = fs::read(&transaction_path).unwrap();
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "candidate-a".to_string(),
                generation_path: paths.generations_dir.join("candidate-a"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path.clone(),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };
        let host_identity = crate::runtime_adoption::RuntimeHostIdentityEvidence {
            endpoint_key: "candidate-endpoint".to_string(),
            generation_id: "candidate-a".to_string(),
            binary_sha256: "a".repeat(64),
            pid: 1234,
            process_start_token: "candidate-start".to_string(),
            socket_identity: "candidate-socket".to_string(),
            observation_only: true,
        };
        let candidate_backend = crate::runtime_host_ingress::RuntimeHostBackend {
            topology: crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
            generation_id: "candidate-a".to_string(),
            socket_dir: root.join("candidate-socket"),
            binary_sha256: "a".repeat(64),
            host_id: "candidate-host".to_string(),
            pid: 1234,
            socket_identity: "candidate-socket".to_string(),
        };

        let current = coordination.read().unwrap();
        coordination
            .apply(agent_browser_candidate::CoordinationRequest {
                request_id: "runtime-transfer-evidence-supersede".to_string(),
                candidate_id: "candidate-b".to_string(),
                artifact_id: "artifact-b".to_string(),
                expected_revision: current.revision,
                expected_fencing_generation: current.fencing_generation,
                action: agent_browser_candidate::CoordinationAction::Supersede {
                    operation_id: custody.operation_id,
                },
            })
            .unwrap();

        let error = commit_cooperative_runtime_transfer_evidence(
            &paths,
            &mut prepared,
            Vec::new(),
            Vec::new(),
            RuntimeTransferOutcome {
                evidence: Vec::new(),
                preserved_lane_sessions: std::collections::BTreeSet::new(),
            },
            host_identity.clone(),
            candidate_backend.clone(),
        )
        .unwrap_err();

        assert!(error.contains("candidate_install_custody_lost"));
        assert_eq!(fs::read(&transaction_path).unwrap(), transaction_before);
        let error = commit_full_shutdown_runtime_transfer_evidence(
            &paths,
            &mut prepared,
            host_identity,
            candidate_backend,
        )
        .unwrap_err();
        assert!(error.contains("candidate_install_custody_lost"));
        assert_eq!(fs::read(&transaction_path).unwrap(), transaction_before);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn superseded_candidate_cannot_persist_full_shutdown_checkpoint() {
        let root = env::temp_dir().join(format!(
            "agent-browser-full-shutdown-checkpoint-fence-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install("full-shutdown", "candidate-a", "artifact-a")
            .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "candidate-a".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(&custody).unwrap(),
        );
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let transaction_before = fs::read(&transaction_path).unwrap();
        let receipt = crate::runtime_replacement::RuntimeReplacementEffectReceipt {
            schema_version: "agent-browser.runtime-replacement-effect-receipt.v1".to_string(),
            state: crate::runtime_replacement::RuntimeReplacementEffectState::Planned,
            plan_digest: "c".repeat(64),
            closed_sessions: Vec::new(),
            forced_browser_ids: Vec::new(),
            final_census_digest: None,
            observation_warning: None,
            source_exit_proven: false,
            profiles_preserved: true,
        };

        let current = coordination.read().unwrap();
        coordination
            .apply(agent_browser_candidate::CoordinationRequest {
                request_id: "full-shutdown-supersede".to_string(),
                candidate_id: "candidate-b".to_string(),
                artifact_id: "artifact-b".to_string(),
                expected_revision: current.revision,
                expected_fencing_generation: current.fencing_generation,
                action: agent_browser_candidate::CoordinationAction::Supersede {
                    operation_id: custody.operation_id,
                },
            })
            .unwrap();

        let error =
            with_transaction_candidate_install_custody(&paths, &mut transaction, |transaction| {
                crate::runtime_replacement::persist_full_shutdown_checkpoint(
                    &transaction_path,
                    transaction,
                    &receipt,
                )
            })
            .unwrap_err();

        assert!(error.contains("candidate_install_custody_lost"));
        assert_eq!(fs::read(&transaction_path).unwrap(), transaction_before);
        assert!(
            crate::runtime_replacement::effect_receipt_from_upgrade_transaction(&transaction)
                .unwrap()
                .is_none()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn superseded_candidate_cannot_refresh_full_shutdown_service_state() {
        let root = env::temp_dir().join(format!(
            "agent-browser-full-shutdown-refresh-fence-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install("full-shutdown-refresh", "candidate-a", "artifact-a")
            .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "candidate-a".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(&custody).unwrap(),
        );
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let transaction_before = fs::read(&transaction_path).unwrap();
        let admission_drain_path =
            root.join(".agent-browser/runtime-adoption/admission-drain.json");
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "candidate-a".to_string(),
                generation_path: paths.generations_dir.join("candidate-a"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path.clone(),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };

        let current = coordination.read().unwrap();
        coordination
            .apply(agent_browser_candidate::CoordinationRequest {
                request_id: "full-shutdown-refresh-supersede".to_string(),
                candidate_id: "candidate-b".to_string(),
                artifact_id: "artifact-b".to_string(),
                expected_revision: current.revision,
                expected_fencing_generation: current.fencing_generation,
                action: agent_browser_candidate::CoordinationAction::Supersede {
                    operation_id: custody.operation_id,
                },
            })
            .unwrap();

        let error =
            refresh_full_shutdown_service_state_with_custody(&paths, &mut prepared).unwrap_err();

        assert!(error.contains("candidate_install_custody_lost"));
        assert_eq!(fs::read(&transaction_path).unwrap(), transaction_before);
        assert!(!admission_drain_path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_mutable_payload_migrates_to_a_sealed_rollback_generation() {
        let root = env::temp_dir().join(format!(
            "agent-browser-legacy-generation-migration-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        fs::create_dir_all(paths.binary.parent().unwrap()).unwrap();
        fs::create_dir_all(&paths.legacy_support_dir).unwrap();
        fs::create_dir_all(&paths.unit_dir).unwrap();
        fs::write(&paths.binary, b"legacy-binary").unwrap();
        set_executable(&paths.binary).unwrap();
        fs::write(paths.legacy_support_dir.join("manifest.json"), b"{}\n").unwrap();
        fs::write(paths.legacy_support_dir.join("README.txt"), b"legacy\n").unwrap();
        for unit in WORKSTATION_GENERATION_UNITS {
            if unit == "agent-browser-dashboard-backend.service" {
                continue;
            }
            fs::write(paths.unit_dir.join(unit), format!("legacy {unit}\n")).unwrap();
        }

        let generation_id = migrate_legacy_payload_to_generation(&paths).unwrap();
        let generation = paths.generations_dir.join(&generation_id);
        assert_eq!(
            fs::read_link(&paths.current_selector).unwrap(),
            PathBuf::from("generations").join(&generation_id)
        );
        assert_eq!(
            fs::read_link(&paths.binary).unwrap(),
            PathBuf::from("../lib/agent-browser/current/bin/agent-browser")
        );
        for unit in WORKSTATION_GENERATION_UNITS {
            assert_eq!(
                fs::read_link(paths.unit_dir.join(unit)).unwrap(),
                PathBuf::from("../../../.local/lib/agent-browser/current/units").join(unit)
            );
        }
        assert_eq!(
            fs::read(generation.join("bin/agent-browser")).unwrap(),
            b"legacy-binary"
        );
        assert!(generation.join("support/README.txt").is_file());
        assert!(fs::read_to_string(
            generation.join("units/agent-browser-dashboard-backend.service")
        )
        .unwrap()
        .contains("Inactive placeholder"));
        validate_generation_install_preconditions(&paths).unwrap();
        validate_sealed_generation_tree(&generation).unwrap();

        remove_generation_tree(&generation).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn operator_recovery_accepts_a_preserved_same_generation_selection() {
        let root = env::temp_dir().join(format!(
            "agent-browser-same-generation-recovery-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        fs::create_dir_all(paths.binary.parent().unwrap()).unwrap();
        fs::create_dir_all(&paths.legacy_support_dir).unwrap();
        fs::create_dir_all(&paths.unit_dir).unwrap();
        fs::write(&paths.binary, b"legacy-binary").unwrap();
        set_executable(&paths.binary).unwrap();
        fs::write(paths.legacy_support_dir.join("manifest.json"), b"{}\n").unwrap();
        for unit in WORKSTATION_GENERATION_UNITS {
            if unit != "agent-browser-dashboard-backend.service" {
                fs::write(paths.unit_dir.join(unit), format!("legacy {unit}\n")).unwrap();
            }
        }
        let old_generation_id = migrate_legacy_payload_to_generation(&paths).unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            old_generation_id.clone(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.old_generation_id = Some(old_generation_id.clone());
        transaction.state =
            crate::runtime_adoption::UpgradeTransactionState::OperatorRecoveryRequired;
        transaction.revision = 7;
        transaction.stop_reason = Some("candidate_activation_failed".to_string());
        transaction.terminal_result = Some("operator_recovery_required".to_string());
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let drain_path = root.join(".agent-browser/runtime-adoption/admission-drain.json");
        seed_legacy_upgrade_marker(&drain_path, &transaction).unwrap();

        let report =
            recover_operator_required_upgrade_for_root(&root, &transaction.transaction_id, true)
                .unwrap();

        assert_eq!(report["changed"], true);
        assert_eq!(report["selectedGenerationId"], old_generation_id);
        assert_eq!(report["candidateGenerationEqualsPreservedGeneration"], true);
        assert!(drain_path.exists());
        let recovered: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&fs::read(transaction_path).unwrap()).unwrap();
        assert_eq!(
            recovered.state,
            crate::runtime_adoption::UpgradeTransactionState::FailedPreservedOldGeneration
        );

        remove_generation_tree(&paths.generations_dir.join(old_generation_id)).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn operator_recovery_stops_only_a_receipted_rolled_back_candidate_host() {
        use crate::runtime_adoption::{
            RuntimeHostConvergenceRecord, RuntimeHostIdentityEvidence, RuntimeLaneTransferRecord,
            RuntimeLaneTransferState, UpgradeTransactionState,
        };

        let root = PathBuf::from("/tmp/agent-browser-rolled-back-host-fixture");
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = UpgradeTransactionState::OperatorRecoveryRequired;
        transaction.runtime_host_convergence = Some(RuntimeHostConvergenceRecord {
            schema_version: "agent-browser.runtime-host-convergence.v1".to_string(),
            deadline_at: "2026-08-22T00:00:00Z".to_string(),
            deadline_unix_seconds: 0,
            queue_transfer_policy: "drain_then_commit".to_string(),
            old_host: None,
            candidate_host: Some(RuntimeHostIdentityEvidence {
                endpoint_key: "runtime-host".to_string(),
                generation_id: "generation-candidate".to_string(),
                binary_sha256: "a".repeat(64),
                pid: 41,
                process_start_token: "linux:boot:41".to_string(),
                socket_identity: "unix:1:41".to_string(),
                observation_only: true,
            }),
            lanes: vec![RuntimeLaneTransferRecord {
                session_name: "source".to_string(),
                candidate_session_name: Some("candidate".to_string()),
                source_generation_id: Some("generation-old".to_string()),
                candidate_generation_id: "generation-candidate".to_string(),
                state: RuntimeLaneTransferState::RolledBack,
                owner_generation_before: Some(4),
                owner_generation_after: Some(5),
                rollback_owner_generation: Some(6),
                observation_receipt_id: Some("observation".to_string()),
                commit_receipt_id: Some("commit".to_string()),
                rollback_receipt_id: Some("rollback".to_string()),
                queued_work_count: 0,
            }],
        });
        assert!(operator_recovery_can_stop_rolled_back_candidate_host(
            &transaction
        ));

        transaction.runtime_host_convergence.as_mut().unwrap().lanes[0].rollback_receipt_id = None;
        assert!(!operator_recovery_can_stop_rolled_back_candidate_host(
            &transaction
        ));
    }

    #[cfg(unix)]
    #[test]
    fn finalized_runtime_host_grace_observes_self_exit_before_pidfd_fallback() {
        let root = env::temp_dir().join(format!(
            "agent-browser-finalized-host-grace-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        let executable = root.join("runtime-host-fixture");
        fs::copy("/bin/sleep", &executable).unwrap();
        let mut child = Command::new(&executable).arg("0.25").spawn().unwrap();
        let identity_deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let identity = loop {
            if let Some(identity) = crate::process_identity::capture_process_identity(
                child.id(),
                Some(&executable),
                None,
            ) {
                break identity;
            }
            assert!(
                std::time::Instant::now() < identity_deadline,
                "fixture process did not publish its final executable identity"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        };

        assert!(
            wait_for_recorded_process_exit(&identity, std::time::Duration::from_secs(1)).unwrap()
        );
        child.wait().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn finalized_runtime_host_grace_retries_only_ambiguous_observation() {
        let ambiguous = "Refusing to signal PID 42 because recorded process identity is ambiguous (process_observation_failed)";
        let mut observations =
            std::collections::VecDeque::from([Err(ambiguous.to_string()), Ok(false)]);
        assert!(
            wait_for_recorded_process_exit_with(std::time::Duration::from_secs(1), || observations
                .pop_front()
                .unwrap())
            .unwrap()
        );

        let reused = "Refusing to signal PID 42 because it no longer matches the recorded process identity (process_start_token_mismatch)";
        let error = wait_for_recorded_process_exit_with(std::time::Duration::from_secs(1), || {
            Err(reused.to_string())
        })
        .unwrap_err();
        assert_eq!(error, reused);
    }

    #[test]
    fn post_commit_supervisor_drift_requires_one_candidate_host_and_old_manifests() {
        let root = PathBuf::from("/tmp/agent-browser-supervisor-transition-fixture");
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.old_generation_id = Some("generation-old".to_string());
        let ready = serde_json::json!({
            "sessionSupervisors": {
                "sessions": [{
                    "manifest": {
                        "executablePath": "/home/test/generations/generation-old/bin/agent-browser"
                    }
                }],
                "issues": [{"code": "executable_drift"}]
            },
            "runtimeMultiplicity": {
                "runtimeHosts": [{"generationId": "generation-candidate"}],
                "legacyDaemons": []
            }
        });
        assert!(expected_upgrade_supervisor_transition_ready(
            &ready,
            &transaction
        ));

        let mut quiesced = ready.clone();
        quiesced["sessionSupervisors"] = serde_json::json!({"sessions": [], "issues": []});
        assert!(expected_upgrade_supervisor_transition_ready(
            &quiesced,
            &transaction
        ));

        let mut duplicate = ready.clone();
        duplicate["runtimeMultiplicity"]["runtimeHosts"] = serde_json::json!([
            {"generationId": "generation-candidate"},
            {"generationId": "generation-old"}
        ]);
        assert!(!expected_upgrade_supervisor_transition_ready(
            &duplicate,
            &transaction
        ));
    }

    #[cfg(unix)]
    #[test]
    fn operator_recovery_closes_verified_pre_admission_census_block_without_drain() {
        let root = env::temp_dir().join(format!(
            "agent-browser-pre-admission-recovery-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        fs::create_dir_all(paths.binary.parent().unwrap()).unwrap();
        fs::create_dir_all(&paths.legacy_support_dir).unwrap();
        fs::create_dir_all(&paths.unit_dir).unwrap();
        fs::write(&paths.binary, b"legacy-binary").unwrap();
        set_executable(&paths.binary).unwrap();
        fs::write(paths.legacy_support_dir.join("manifest.json"), b"{}\n").unwrap();
        for unit in WORKSTATION_GENERATION_UNITS {
            if unit != "agent-browser-dashboard-backend.service" {
                fs::write(paths.unit_dir.join(unit), format!("legacy {unit}\n")).unwrap();
            }
        }
        let old_generation_id = migrate_legacy_payload_to_generation(&paths).unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.old_generation_id = Some(old_generation_id.clone());
        transaction.state =
            crate::runtime_adoption::UpgradeTransactionState::BlockedAmbiguousRuntime;
        transaction.revision = 1;
        transaction.stop_reason = Some("runtime_census_ambiguous".to_string());
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();

        let report =
            recover_operator_required_upgrade_for_root(&root, &transaction.transaction_id, true)
                .unwrap();

        assert_eq!(report["changed"], true);
        assert_eq!(report["selectedGenerationId"], old_generation_id);
        assert!(report.get("admissionDrainPresent").is_none());
        let recovered: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&fs::read(transaction_path).unwrap()).unwrap();
        assert_eq!(
            recovered.state,
            crate::runtime_adoption::UpgradeTransactionState::FailedPreservedOldGeneration
        );
        assert_eq!(
            recovered.terminal_result.as_deref(),
            Some("old_generation_preserved")
        );
        assert!(recovered
            .checkpoints
            .iter()
            .any(|checkpoint| { checkpoint.name == "pre_admission_census_block_recovered" }));

        remove_generation_tree(&paths.generations_dir.join(old_generation_id)).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn relocated_legacy_daemon_identity_requires_exact_start_path_and_binary_digest() {
        let root = PathBuf::from("/tmp/agent-browser-legacy-daemon-identity-fixture");
        let paths = install_paths(&root);
        let recorded = crate::process_identity::RecordedProcessIdentity {
            pid: 41,
            start_token: "linux:boot:100".to_string(),
            executable_path: Some(paths.binary.display().to_string()),
            browser_family: None,
        };
        let relocated = paths
            .binary
            .parent()
            .unwrap()
            .join(".agent-browser.legacy-fixture");
        let observed = crate::process_identity::ObservedProcessIdentity {
            pid: 41,
            start_token: Some("linux:boot:100".to_string()),
            executable_path: Some(format!("{} (deleted)", relocated.display())),
            browser_family: None,
            command_line: Some(vec![paths.binary.display().to_string()]),
        };

        let reconciled = reconciled_legacy_daemon_identity(
            &paths,
            &recorded,
            &observed,
            "matching-sha",
            "matching-sha",
        )
        .unwrap();
        assert_eq!(reconciled.executable_path, observed.executable_path);

        let mut wrong_start = observed.clone();
        wrong_start.start_token = Some("linux:boot:101".to_string());
        assert!(reconciled_legacy_daemon_identity(
            &paths,
            &recorded,
            &wrong_start,
            "matching-sha",
            "matching-sha",
        )
        .is_none());
        assert!(reconciled_legacy_daemon_identity(
            &paths,
            &recorded,
            &observed,
            "matching-sha",
            "different-sha",
        )
        .is_none());

        let mut wrong_path = observed;
        wrong_path.executable_path = Some("/tmp/unrelated-agent-browser (deleted)".to_string());
        assert!(reconciled_legacy_daemon_identity(
            &paths,
            &recorded,
            &wrong_path,
            "matching-sha",
            "matching-sha",
        )
        .is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn deleted_idle_daemon_identity_requires_exact_start_path_family_and_binary_digest() {
        let recorded = crate::process_identity::RecordedProcessIdentity {
            pid: 73587,
            start_token: "linux:boot:44070287".to_string(),
            executable_path: Some("/workspace/cli/target/release/agent-browser".to_string()),
            browser_family: None,
        };
        let observed = crate::process_identity::ObservedProcessIdentity {
            pid: 73587,
            start_token: Some("linux:boot:44070287".to_string()),
            executable_path: Some(
                "/workspace/cli/target/release/agent-browser (deleted)".to_string(),
            ),
            browser_family: None,
            command_line: None,
        };
        let digest = "a".repeat(64);

        let reconciled =
            reconciled_deleted_idle_daemon_identity(&recorded, &observed, &digest, &digest)
                .expect("exact deleted idle daemon identity should reconcile");
        assert_eq!(
            reconciled.executable_path.as_deref(),
            Some("/workspace/cli/target/release/agent-browser (deleted)")
        );

        let mut wrong_start = observed.clone();
        wrong_start.start_token = Some("linux:boot:other".to_string());
        assert!(
            reconciled_deleted_idle_daemon_identity(&recorded, &wrong_start, &digest, &digest,)
                .is_none()
        );
        assert!(reconciled_deleted_idle_daemon_identity(
            &recorded,
            &observed,
            &digest,
            &"b".repeat(64),
        )
        .is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn verified_idle_daemon_retirement_escalates_after_grace_timeout() {
        use std::io::BufRead;

        let mut child = Command::new("sh")
            .args(["-c", "trap '' TERM; printf 'ready\\n'; while :; do :; done"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready, "ready\n");
        let identity = crate::process_identity::capture_process_identity(child.id(), None, None)
            .expect("fixture process identity");
        let process = crate::process_identity::VerifiedProcessTermination::open(&identity)
            .unwrap()
            .expect("fixture process must be live");

        retire_verified_idle_daemon_process(
            &process,
            std::time::Duration::from_millis(25),
            std::time::Duration::from_secs(1),
        )
        .unwrap();
        assert!(!process.is_running().unwrap());
        child.wait().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn generation_gc_retains_live_process_supervisor_and_unclosed_transaction_references() {
        use std::os::unix::fs::symlink;

        let root = env::temp_dir().join(format!(
            "agent-browser-generation-gc-references-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        fs::create_dir_all(&paths.generations_dir).unwrap();
        fs::create_dir_all(paths.current_selector.parent().unwrap()).unwrap();
        symlink(
            PathBuf::from("generations").join("selected-generation"),
            &paths.current_selector,
        )
        .unwrap();

        let mut transaction = new_upgrade_transaction(
            &paths,
            "transaction-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.old_generation_id = Some("transaction-old".to_string());
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::Accepted;
        transaction.checkpoints[0].recorded_at = "2026-08-20T10:00:00Z".to_string();
        write_private_json_atomic(
            &transaction_path(&root, &transaction.transaction_id),
            &transaction,
        )
        .unwrap();

        let mut resumable = new_upgrade_transaction(
            &paths,
            "resumable-candidate".to_string(),
            "c".repeat(64),
            "d".repeat(64),
        );
        resumable.old_generation_id = Some("selected-generation".to_string());
        resumable.state = crate::runtime_adoption::UpgradeTransactionState::BlockedAmbiguousRuntime;
        resumable.checkpoints[0].recorded_at = "2026-08-20T11:00:00Z".to_string();
        write_private_json_atomic(
            &transaction_path(&root, &resumable.transaction_id),
            &resumable,
        )
        .unwrap();

        let supervisor_dir = root.join(".config/agent-browser/session-supervisors");
        fs::create_dir_all(&supervisor_dir).unwrap();
        write_private_json_atomic(
            &supervisor_dir.join("supervisor.json"),
            &serde_json::json!({
                "executablePath": paths
                    .generations_dir
                    .join("supervisor-generation/bin/agent-browser")
            }),
        )
        .unwrap();

        let fake_proc = root.join("proc");
        let process_dir = fake_proc.join("4242");
        fs::create_dir_all(&process_dir).unwrap();
        symlink(
            paths
                .generations_dir
                .join("live-process-generation/bin/agent-browser"),
            process_dir.join("exe"),
        )
        .unwrap();

        let mut references = generation_references(&root, &paths).unwrap();
        collect_process_generation_references_from(&fake_proc, &paths, &mut references);
        for reasons in references.values_mut() {
            reasons.sort();
            reasons.dedup();
        }

        assert_eq!(
            references["selected-generation"],
            vec!["selected_generation", "transaction_old_generation"]
        );
        assert_eq!(
            references["transaction-old"],
            vec!["transaction_old_generation"]
        );
        assert_eq!(
            references["transaction-candidate"],
            vec!["transaction_candidate_generation"]
        );
        assert_eq!(
            references["resumable-candidate"],
            vec!["transaction_candidate_generation"]
        );
        assert_eq!(
            references["supervisor-generation"],
            vec!["session_supervisor"]
        );
        assert_eq!(references["live-process-generation"], vec!["live_process"]);

        let mut excluding_recovery_process = std::collections::BTreeMap::new();
        collect_process_generation_references_from_impl(
            &fake_proc,
            &paths,
            &mut excluding_recovery_process,
            Some(4242),
        );
        assert!(!excluding_recovery_process.contains_key("live-process-generation"));

        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn accepted_transaction_history_no_longer_pins_retired_generations() {
        use std::os::unix::fs::symlink;

        let root = env::temp_dir().join(format!(
            "agent-browser-p117-accepted-generation-history-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        fs::create_dir_all(&paths.generations_dir).unwrap();
        fs::create_dir_all(paths.current_selector.parent().unwrap()).unwrap();
        symlink(
            PathBuf::from("generations").join("selected-generation"),
            &paths.current_selector,
        )
        .unwrap();

        let mut transaction = new_upgrade_transaction(
            &paths,
            "accepted-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.old_generation_id = Some("accepted-old".to_string());
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::Accepted;
        transaction.dashboard_validation_summary = Some("ready".to_string());
        transaction.presentation_validation_summary = Some("ready".to_string());
        transaction.terminal_result = Some("accepted".to_string());
        transaction.checkpoints[0].recorded_at = "2026-08-01T00:00:00Z".to_string();
        write_private_json_atomic(
            &transaction_path(&root, &transaction.transaction_id),
            &transaction,
        )
        .unwrap();

        let references = generation_references(&root, &paths).unwrap();
        assert!(!references.contains_key("accepted-old"));
        assert!(!references.contains_key("accepted-candidate"));
        assert_eq!(
            references["selected-generation"],
            vec!["selected_generation"]
        );

        let plan = generation_retention_plan(&root, &paths, true).unwrap();
        assert_eq!(plan.finalizable_transaction_ids.len(), 1);
        let finalized: crate::runtime_adoption::UpgradeTransaction = serde_json::from_slice(
            &fs::read(transaction_path(&root, &transaction.transaction_id)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            finalized.state,
            crate::runtime_adoption::UpgradeTransactionState::OldGenerationRetirable
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stable_census_receipt_commits_before_any_payload_path_exists() {
        let root = env::temp_dir().join(format!(
            "agent-browser-census-gate-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        let paths = install_paths(&root);
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4848,
            guacamole_port: 8092,
        };
        let round = crate::runtime_adoption::collect_runtime_census_round(
            11,
            crate::runtime_adoption::runtime_census_sources()
                .into_iter()
                .map(
                    |source| crate::runtime_adoption::RuntimeCensusSourceSnapshot {
                        source,
                        source_revision: format!("{source:?}-stable"),
                        logical_browser_ids: Vec::new(),
                    },
                )
                .collect(),
            Vec::new(),
        )
        .unwrap();
        let mut calls = 0usize;
        let receipt = require_stable_runtime_census_with(&root, &paths, &args, || {
            calls += 1;
            Ok(round.clone())
        })
        .unwrap();

        assert_eq!(calls, 2);
        assert!(receipt.is_file());
        assert!(!paths.generations_dir.exists());
        assert!(!paths.current_selector.exists());
        assert!(!paths.binary.exists());
        let transaction: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
        assert_eq!(transaction["state"], "census_stable");
        assert_eq!(transaction["runtimeMigrations"], serde_json::json!([]));
        assert_eq!(
            transaction["runtimeCensusDigest"].as_str().unwrap().len(),
            64
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&receipt).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn runtime_census_requires_an_adjacent_stable_pair_within_the_bounded_window() {
        fn round(registry_revision: u64) -> crate::runtime_adoption::RuntimeCensusRound {
            use crate::runtime_adoption::{
                EvidenceAgreement, RuntimeCensusCandidate, RuntimeCensusSource,
                RuntimeCensusSourceSnapshot, RuntimeEvidenceSummary,
            };

            let runtime_id = "browser-a".to_string();
            crate::runtime_adoption::collect_runtime_census_round(
                registry_revision,
                crate::runtime_adoption::runtime_census_sources()
                    .into_iter()
                    .map(|source| RuntimeCensusSourceSnapshot {
                        source,
                        source_revision: format!("{source:?}-stable"),
                        logical_browser_ids: (source == RuntimeCensusSource::ServiceBrowserRecords)
                            .then(|| vec![runtime_id.clone()])
                            .unwrap_or_default(),
                    })
                    .collect(),
                vec![RuntimeCensusCandidate {
                    logical_browser_id: runtime_id,
                    session_names: Vec::new(),
                    profile_identity_digest: "a".repeat(64),
                    observation_digest: "b".repeat(64),
                    observed_sources: vec![RuntimeCensusSource::ServiceBrowserRecords],
                    evidence: RuntimeEvidenceSummary {
                        observation_rounds_agree: true,
                        registry_revision_stable: true,
                        manual_browser: true,
                        metadata_present: true,
                        profile_identity: EvidenceAgreement::Match,
                        ..RuntimeEvidenceSummary::default()
                    },
                }],
            )
            .unwrap()
        }

        let mut converging = std::collections::VecDeque::from([round(11), round(12), round(12)]);
        let converged = collect_stable_runtime_census_with(|| {
            converging
                .pop_front()
                .ok_or_else(|| "test census exhausted".to_string())
        })
        .unwrap();
        assert!(converged.activation_allowed);
        assert!(converging.is_empty());

        let mut late_convergence = (11..18)
            .map(round)
            .chain(std::iter::once(round(17)))
            .collect::<std::collections::VecDeque<_>>();
        let converged = collect_stable_runtime_census_with(|| {
            late_convergence
                .pop_front()
                .ok_or_else(|| "test census exhausted".to_string())
        })
        .unwrap();
        assert!(converged.activation_allowed);
        assert!(late_convergence.is_empty());

        let mut changing = (11..19)
            .map(round)
            .collect::<std::collections::VecDeque<_>>();
        let blocked = collect_stable_runtime_census_with(|| {
            changing
                .pop_front()
                .ok_or_else(|| "test census exhausted".to_string())
        })
        .unwrap();
        assert!(!blocked.activation_allowed);
        assert!(changing.is_empty());
        assert!(blocked.records[0]
            .reason_codes
            .contains(&"census_changed_during_classification".to_string()));
    }

    #[test]
    fn blocked_precondition_records_one_transaction_without_staging_payload() {
        let root = env::temp_dir().join(format!(
            "agent-browser-blocked-upgrade-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        let paths = install_paths(&root);
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4848,
            guacamole_port: 8092,
        };
        let receipt = record_blocked_upgrade_transaction(
            &root,
            &paths,
            &args,
            crate::runtime_adoption::UpgradeTransactionState::BlockedInflightEffect,
            "installer_lock_busy",
        )
        .unwrap();
        let transaction: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&fs::read(receipt).unwrap()).unwrap();

        assert_eq!(
            transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::BlockedInflightEffect
        );
        assert_eq!(
            transaction.stop_reason.as_deref(),
            Some("installer_lock_busy")
        );
        let revision = transaction.revision;
        let mut recovered = transaction.clone();
        recovered.terminal_result = Some("old_generation_preserved".to_string());
        crate::runtime_adoption::transition_upgrade_transaction(
            &mut recovered,
            revision,
            crate::runtime_adoption::UpgradeTransactionState::FailedPreservedOldGeneration,
            "pre_admission_inflight_block_recovered",
            "2026-08-21T21:45:00Z",
        )
        .expect("a pre-admission lock collision must have a terminal recovery transition");
        assert_eq!(
            recovered.state,
            crate::runtime_adoption::UpgradeTransactionState::FailedPreservedOldGeneration
        );
        assert!(!paths.generations_dir.exists());
        assert!(!paths.current_selector.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bootstrap_preflight_rejection_is_terminal_without_staging_payload() {
        let root = env::temp_dir().join(format!(
            "agent-browser-terminal-presentation-preflight-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        let paths = install_paths(&root);
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4848,
            guacamole_port: 8092,
        };

        let receipt = record_terminal_zero_effect_upgrade_transaction(
            &root,
            &paths,
            &args,
            crate::runtime_adoption::UpgradeTransactionState::BlockedCandidateIncompatible,
            "candidate_dashboard_bootstrap_prerequisite_unready",
        )
        .unwrap();
        let transaction: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&fs::read(receipt).unwrap()).unwrap();

        assert_eq!(
            transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::FailedPreservedOldGeneration
        );
        assert_eq!(transaction.revision, 2);
        assert_eq!(
            transaction.terminal_result.as_deref(),
            Some("old_generation_preserved")
        );
        assert_eq!(
            transaction.stop_reason.as_deref(),
            Some("candidate_dashboard_bootstrap_prerequisite_unready")
        );
        assert!(!paths.generations_dir.exists());
        assert!(!paths.current_selector.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn upgrade_accepts_ready_selected_doctor_after_previous_deadline() {
        use std::os::unix::fs::PermissionsExt;

        let root = env::temp_dir().join(format!(
            "agent-browser-doctor-deadline-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir(&root).unwrap();
        let mut paths = install_paths(&root);
        paths.binary = root.join("agent-browser");
        let transaction =
            new_upgrade_transaction(&paths, "candidate".into(), "a".repeat(64), "b".repeat(64));
        let payload = serde_json::json!({
            "success": false,
            "data": {
                "issues": [{"code": "workstation_upgrade_transaction_not_terminal"}],
                "liveDashboardRuntime": {"workstationUpgrade": {
                    "latestTransaction": {
                        "transactionId": transaction.transaction_id,
                        "state": "post_commit_validating"
                    },
                    "selectedGenerationId": transaction.candidate_generation_id
                }},
                "sessionSupervisors": {"sessions": [], "issues": []}
            }
        });
        let remote_payload = serde_json::json!({"data": {
            "install": {"data": payload},
            "remoteControl": {
                "rdpGatewayReady": true,
                "privateDisplayAllocatorReady": true,
                "routePoolReady": true,
                "routeUrlReady": true,
                "routeDisplayReady": true,
                "routeDisplayAccessReady": true,
                "browserLaunchReady": true
            }
        }});
        let program = format!(
            "#!/bin/sh\nif [ \"$1\" = install ]; then\n  sleep 46\n  printf '%s\\n' '{}'\nelse\n  printf '%s\\n' '{}'\nfi\n",
            payload, remote_payload
        );
        fs::write(&paths.binary, program).unwrap();
        fs::set_permissions(&paths.binary, fs::Permissions::from_mode(0o700)).unwrap();

        let outcome = verify_final_doctors(&paths, &root, &[], Some(&transaction), &[]);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(outcome, Ok(()));
    }

    #[cfg(unix)]
    #[test]
    fn upgrade_progress_doctor_command_timeout_is_actionable_and_bounded() {
        let started = std::time::Instant::now();
        let result = run_final_doctor_observed_with_timeout(
            "/bin/sh",
            &["-c", "exec sleep 0.2"],
            &env::temp_dir(),
            &[],
            std::time::Duration::from_millis(5),
        );
        assert!(
            result.is_err(),
            "a nonconverging doctor must return a typed timeout"
        );
        assert!(result
            .unwrap_err()
            .starts_with("post_commit_validation_command_timeout:"));
        assert!(started.elapsed() < std::time::Duration::from_millis(150));
    }

    #[test]
    fn upgrade_progress_phase_start_is_persisted_without_losing_successor_fields() {
        let root = env::temp_dir().join(format!(
            "agent-browser-progress-transition-{}",
            uuid::Uuid::new_v4()
        ));
        let mut transaction = new_upgrade_transaction(
            &install_paths(&root),
            "synthetic".into(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction
            .successor_fields
            .insert("futureEvidence".into(), serde_json::json!("preserved"));
        let path = transaction_path(&root, &transaction.transaction_id);
        persist_upgrade_transition(
            &path,
            &mut transaction,
            crate::runtime_adoption::UpgradeTransactionState::CandidateStaged,
            "candidate_payload_staged",
        )
        .unwrap();
        let persisted: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let progress = upgrade_transaction_progress(&persisted, time::OffsetDateTime::now_utc());
        assert_eq!(
            progress["phaseStartedAt"],
            persisted.checkpoints.last().unwrap().recorded_at
        );
        assert_eq!(persisted.successor_fields["futureEvidence"], "preserved");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn upgrade_progress_observes_only_successfully_persisted_checkpoints() {
        let root = env::temp_dir().join(format!(
            "agent-browser-progress-wire-{}",
            uuid::Uuid::new_v4()
        ));
        let mut transaction = new_upgrade_transaction(
            &install_paths(&root),
            "synthetic".into(),
            "a".repeat(64),
            "b".repeat(64),
        );
        let path = transaction_path(&root, &transaction.transaction_id);
        let (result, observation) = progress::capture(|| {
            persist_upgrade_transition(
                &path,
                &mut transaction,
                crate::runtime_adoption::UpgradeTransactionState::CandidateStaged,
                "candidate_payload_staged",
            )
        });
        result.unwrap();
        let persisted: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(observation["transactionRevision"], persisted.revision);
        assert_eq!(
            observation["lastProgressAt"],
            persisted.checkpoints.last().unwrap().recorded_at
        );
        let public = serde_json::to_string(&observation).unwrap();
        assert!(!public.contains(&root.display().to_string()));
        assert!(!public.contains("candidateBinarySha256"));
        let blocked_parent = root.join("not-a-directory");
        fs::write(&blocked_parent, b"block publication").unwrap();
        let (result, unpublished) = progress::capture(|| {
            persist_upgrade_transition(
                &blocked_parent.join("checkpoint.json"),
                &mut transaction,
                crate::runtime_adoption::UpgradeTransactionState::AdmissionDraining,
                "admission_draining",
            )
        });
        assert!(result.is_err());
        assert!(
            unpublished.is_null(),
            "a failed durable write must not appear as progress"
        );
        let retained: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(retained, persisted);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn upgrade_progress_read_never_fabricates_a_checkpoint() {
        let root = env::temp_dir();
        let mut transaction = new_upgrade_transaction(
            &install_paths(&root),
            "synthetic".into(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::PostCommitValidating;
        transaction.checkpoints[0].recorded_at = "2026-10-11T04:00:00Z".into();
        let now = time::OffsetDateTime::from_unix_timestamp(1791691260).unwrap();
        let unknown = upgrade_transaction_progress(&transaction, now);
        assert!(unknown["phaseStartedAt"].is_null());
        assert!(unknown["phaseElapsedMs"].is_null());
        transaction.checkpoints[0].name = "post_commit_validating".into();
        let first = upgrade_transaction_progress(&transaction, now);
        let later = upgrade_transaction_progress(&transaction, now + time::Duration::seconds(1));
        assert_eq!(first["phaseElapsedMs"], 60_000);
        assert_eq!(later["phaseElapsedMs"], 61_000);
        assert_eq!(first["lastProgressAt"], later["lastProgressAt"]);
        assert_ne!(first["observedAt"], later["observedAt"]);
        transaction.checkpoints[0].recorded_at = "invalid".into();
        assert!(upgrade_transaction_progress(&transaction, now)["phaseElapsedMs"].is_null());
    }

    #[test]
    fn upgrade_progress_status_exposes_recorded_phase_timing_and_deadline() {
        let root = env::temp_dir().join(format!("agent-browser-progress-{}", uuid::Uuid::new_v4()));
        let paths = install_paths(&root);
        let mut transaction =
            new_upgrade_transaction(&paths, "synthetic".into(), "a".repeat(64), "b".repeat(64));
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::PostCommitValidating;
        transaction.checkpoints = vec![crate::runtime_adoption::UpgradeCheckpoint {
            name: "post_commit_validating".into(),
            transaction_revision: 1,
            recorded_at: "2026-10-11T04:00:00Z".into(),
        }];
        write_private_json_atomic(
            &transaction_path(&root, &transaction.transaction_id),
            &transaction,
        )
        .unwrap();
        let status = workstation_upgrade_status_for_root(&root).unwrap();
        let summary = &status["latestTransaction"];
        assert_eq!(summary["phaseStartedAt"], "2026-10-11T04:00:00Z");
        assert_eq!(summary["lastProgressAt"], "2026-10-11T04:00:00Z");
        assert!(summary["phaseElapsedMs"].as_u64().is_some());
        assert_eq!(
            summary["deadlineAt"],
            transaction
                .runtime_host_convergence
                .as_ref()
                .unwrap()
                .deadline_at
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn upgrade_readiness_reports_all_seven_axes_and_never_accepts_an_active_transaction() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let root = env::temp_dir().join(format!(
            "agent-browser-upgrade-readiness-axes-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let generation_id = "generation-ready";
        let generation_root = paths.generations_dir.join(generation_id);
        fs::create_dir_all(&generation_root).unwrap();
        fs::set_permissions(&generation_root, fs::Permissions::from_mode(0o555)).unwrap();
        fs::create_dir_all(paths.current_selector.parent().unwrap()).unwrap();
        symlink(
            PathBuf::from("generations").join(generation_id),
            &paths.current_selector,
        )
        .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            generation_id.to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.runtime_census_digest = Some("c".repeat(64));
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::PostCommitValidating;
        let ingress = serde_json::json!({
            "dashboardIngressReady": true,
            "operatorJourneyReady": true,
        });

        let active = workstation_upgrade_readiness(
            &paths,
            Some(generation_id),
            Some(&transaction),
            &ingress,
        );
        for axis in [
            "payloadReady",
            "selectedGenerationReady",
            "runtimeConvergenceReady",
            "dashboardIngressReady",
            "operatorJourneyReady",
            "rollbackReady",
        ] {
            assert_eq!(active[axis], true, "{axis}");
        }
        assert_eq!(active["upgradeTransactionState"], "post_commit_validating");
        assert_eq!(active["ready"], false);

        transaction.state = crate::runtime_adoption::UpgradeTransactionState::Accepted;
        let ingress = serde_json::json!({
            "dashboardIngressReady": true,
            "operatorJourneyReady": false,
        });
        let accepted = workstation_upgrade_readiness(
            &paths,
            Some(generation_id),
            Some(&transaction),
            &ingress,
        );
        assert_eq!(accepted["operatorJourneyReady"], false);
        assert_eq!(accepted["ready"], true);

        transaction.state =
            crate::runtime_adoption::UpgradeTransactionState::OldGenerationRetirable;
        transaction.old_generation_id = Some("generation-already-collected".to_string());
        let finalized = workstation_upgrade_readiness(
            &paths,
            Some(generation_id),
            Some(&transaction),
            &ingress,
        );
        assert_eq!(finalized["rollbackReady"], true);
        assert_eq!(finalized["ready"], true);
        fs::set_permissions(&generation_root, fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn post_commit_validation_accepts_live_candidate_with_deferred_presentation() {
        use std::net::TcpListener;
        use std::os::unix::fs::{symlink, PermissionsExt};

        let root = env::temp_dir().join(format!(
            "agent-browser-post-commit-presentation-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let old_generation = "generation-old";
        let candidate_generation = "generation-candidate";
        let old_root = paths.generations_dir.join(old_generation);
        let candidate_root = paths.generations_dir.join(candidate_generation);
        fs::create_dir_all(&old_root).unwrap();
        fs::create_dir_all(&candidate_root).unwrap();
        fs::create_dir_all(candidate_root.join("bin")).unwrap();
        fs::write(candidate_root.join("bin/agent-browser"), "fixture").unwrap();
        fs::set_permissions(
            candidate_root.join("bin/agent-browser"),
            fs::Permissions::from_mode(0o555),
        )
        .unwrap();
        fs::set_permissions(
            candidate_root.join("bin"),
            fs::Permissions::from_mode(0o555),
        )
        .unwrap();
        fs::set_permissions(&old_root, fs::Permissions::from_mode(0o555)).unwrap();
        fs::set_permissions(&candidate_root, fs::Permissions::from_mode(0o555)).unwrap();
        fs::create_dir_all(paths.current_selector.parent().unwrap()).unwrap();
        symlink(
            PathBuf::from("generations").join(old_generation),
            &paths.current_selector,
        )
        .unwrap();

        let mut transaction = new_upgrade_transaction(
            &paths,
            candidate_generation.to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.runtime_census_digest = Some("c".repeat(64));
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::PostCommitValidating;
        transaction.revision = 6;
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let admission_drain_path = root
            .join(".agent-browser/runtime-adoption")
            .join("admission-drain.json");
        seed_legacy_upgrade_marker(&admission_drain_path, &transaction).unwrap();
        fs::remove_file(&paths.current_selector).unwrap();
        symlink(
            PathBuf::from("generations").join(candidate_generation),
            &paths.current_selector,
        )
        .unwrap();

        let manifest = serde_json::json!({
            "dashboard": {"assetCount": 82, "totalBytes": 3252390},
            "schemaVersion": "agent-browser.runtime-manifest.v1",
        });
        let manifest_body = manifest.to_string();
        let manifest_sha256 = workstation_bytes_sha256(manifest_body.as_bytes());
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let candidate_port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).unwrap();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                manifest_body.len(),
                manifest_body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        let ingress_path = root.join(".agent-browser/dashboard-ingress.json");
        let repository = crate::dashboard_ingress::DashboardIngressRepository::new(&ingress_path);
        repository
            .initialize(crate::dashboard_ingress::DashboardBackend::new(
                old_generation,
                candidate_port.saturating_add(1),
                "old-manifest",
            ))
            .unwrap();
        let staged = repository
            .stage_candidate(
                1,
                crate::dashboard_ingress::DashboardBackend::new(
                    candidate_generation,
                    candidate_port,
                    manifest_sha256,
                ),
            )
            .unwrap();
        repository
            .commit_candidate_deployment(staged.revision)
            .unwrap();
        server.join().unwrap();

        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: candidate_generation.to_string(),
                generation_path: candidate_root.clone(),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path,
            transaction,
            previous_selector: Some(PathBuf::from("generations").join(old_generation)),
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };

        let validation = validate_post_commit_transaction(&root, &paths, &prepared).unwrap();
        assert_eq!(
            validation.dashboard_summary,
            "candidate_dashboard_generation_health_validated"
        );
        assert_eq!(
            validation.presentation_summary,
            "operator_journey_deferred_nonblocking"
        );
        accept_prepared_payload_transaction(&paths, &mut prepared, validation, None).unwrap();
        let finalized = finalize_accepted_upgrade_for_root(&root).unwrap();
        assert_eq!(finalized["changed"], true);
        assert_eq!(finalized["state"], "old_generation_retirable");
        let latest =
            latest_upgrade_transaction(&root.join(".agent-browser/runtime-adoption/transactions"))
                .unwrap()
                .unwrap();
        assert_eq!(
            latest.state,
            crate::runtime_adoption::UpgradeTransactionState::OldGenerationRetirable
        );

        fs::set_permissions(&old_root, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&candidate_root, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(
            candidate_root.join("bin"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn candidate_dashboard_wait_observes_one_concurrent_authenticated_commit() {
        use std::net::TcpListener;

        let root = env::temp_dir().join(format!(
            "agent-browser-candidate-dashboard-wait-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let generation_id = "generation-candidate";
        let manifest = serde_json::json!({
            "schemaVersion": "agent-browser.runtime-manifest.v1",
            "dashboard": {"assetCount": 82, "totalBytes": 3252390},
        });
        let manifest_body = manifest.to_string();
        let manifest_sha256 = workstation_bytes_sha256(manifest_body.as_bytes());
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).unwrap();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                manifest_body.len(),
                manifest_body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        let ingress_path = root.join(".agent-browser/dashboard-ingress.json");
        let repository = crate::dashboard_ingress::DashboardIngressRepository::new(&ingress_path);
        let initial = repository
            .initialize(crate::dashboard_ingress::DashboardBackend::new(
                "generation-old",
                port.saturating_add(1),
                "old-manifest",
            ))
            .unwrap();
        let backend =
            crate::dashboard_ingress::DashboardBackend::new(generation_id, port, manifest_sha256);
        let staged = repository
            .stage_candidate(initial.revision, backend.clone())
            .unwrap();
        let staged_revision = staged.revision;
        let commit_path = ingress_path.clone();
        let committer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            crate::dashboard_ingress::DashboardIngressRepository::new(commit_path)
                .commit_candidate(
                    staged_revision,
                    crate::dashboard_ingress::CandidateOperatorJourney::ready(
                        crate::dashboard_ingress::PresentationEvidence {
                            receipt_id: "presentation-concurrent".to_string(),
                            dashboard_deployment_generation: generation_id.to_string(),
                            coordinator_generation: generation_id.to_string(),
                            daemon_generation: generation_id.to_string(),
                            logical_browser_id: "browser-fixture".to_string(),
                            process_instance_digest: "d".repeat(64),
                            selected_target_generation: 3,
                            selected_target_identity_digest: "e".repeat(64),
                            required_stream_provider: "rdp".to_string(),
                            observed_stream_provider: "rdp".to_string(),
                            display_allocation_id: "display-fixture".to_string(),
                            geometry_epoch: "geometry-fixture".to_string(),
                            route_generation: 2,
                            guacamole_connection_generation: Some(1),
                            authenticated_ingress_probe_at: runtime_adoption_timestamp(),
                            operator_surface_load_result: "ready".to_string(),
                        },
                    ),
                )
                .unwrap();
        });
        let transaction = new_upgrade_transaction(
            &paths,
            generation_id.to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: generation_id.to_string(),
                generation_path: paths.generations_dir.join(generation_id),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path(&root, &transaction.transaction_id),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: Some(PreparedDashboardCandidate {
                child: None,
                backend,
                ingress_path: ingress_path.clone(),
                staged_revision,
            }),
        };

        wait_for_dashboard_candidate_commit(&mut prepared, std::time::Duration::from_secs(2))
            .unwrap();
        committer.join().unwrap();
        server.join().unwrap();
        let selected = repository.load().unwrap();
        assert_eq!(selected.selected_backend().generation_id, generation_id);
        fs::remove_file(ingress_path.with_extension("json.lock")).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ForwardDashboardRecoveryCase {
        Healthy,
        ForeignStagedGeneration,
        LostCustody,
        ChangedSeal,
        FailedPhysicalProof,
        CustodyLostDuringProof,
    }

    #[test]
    fn forward_recovery_lost_custody_during_physical_proof_cannot_accept() {
        forward_recovery_dashboard_fixture(ForwardDashboardRecoveryCase::CustodyLostDuringProof);
    }

    #[test]
    fn forward_recovery_promotes_healthy_staged_dashboard_before_physical_proof() {
        forward_recovery_dashboard_fixture(ForwardDashboardRecoveryCase::Healthy);
    }

    #[test]
    fn forward_recovery_rejects_foreign_staged_dashboard_without_promotion() {
        forward_recovery_dashboard_fixture(ForwardDashboardRecoveryCase::ForeignStagedGeneration);
    }

    #[test]
    fn forward_recovery_rejects_lost_install_custody_without_promotion() {
        forward_recovery_dashboard_fixture(ForwardDashboardRecoveryCase::LostCustody);
    }

    #[test]
    fn forward_recovery_rejects_changed_candidate_seal_without_promotion() {
        forward_recovery_dashboard_fixture(ForwardDashboardRecoveryCase::ChangedSeal);
    }

    #[test]
    fn forward_recovery_does_not_accept_after_failed_physical_proof() {
        forward_recovery_dashboard_fixture(ForwardDashboardRecoveryCase::FailedPhysicalProof);
    }

    fn forward_recovery_dashboard_fixture(case: ForwardDashboardRecoveryCase) {
        use std::net::TcpListener;
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };

        let root = env::temp_dir().join(format!(
            "agent-browser-forward-dashboard-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let managed_port = listener.local_addr().unwrap().port();
        let manifest = serde_json::json!({
            "schemaVersion": "agent-browser.runtime-manifest.v1",
            "dashboard": {"assetCount": 82, "totalBytes": 3252390},
        })
        .to_string();
        let manifest_sha = workstation_bytes_sha256(manifest.as_bytes());
        let done = Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let server = std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream
                            .set_read_timeout(Some(std::time::Duration::from_secs(1)))
                            .unwrap();
                        let mut request = [0; 1024];
                        let _ = stream.read(&mut request);
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            manifest.len(),
                            manifest
                        );
                        let _ = stream.write_all(response.as_bytes());
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(1))
                    }
                    Err(error) => panic!("fixture listener failed: {error}"),
                }
            }
        });
        let env_guard = EnvGuard::new(&["AGENT_BROWSER_WORKSTATION_ROOT"]);
        env_guard.set("AGENT_BROWSER_WORKSTATION_ROOT", root.to_str().unwrap());
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: managed_port - 1,
            guacamole_port: 8092,
        };
        let mut prepared = prepare_payload_transaction(&root, &paths, &args, true).unwrap();
        activate_prepared_payload_transaction(&mut prepared, &paths, true).unwrap();
        commit_prepared_payload_transaction(&paths, &args, &mut prepared).unwrap();
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install("forward-dashboard", "candidate", "artifact")
            .unwrap();
        prepared.transaction.successor_fields.insert(
            "candidateInstallCustody".into(),
            serde_json::to_value(&custody).unwrap(),
        );
        prepared.transaction.state =
            crate::runtime_adoption::UpgradeTransactionState::OperatorRecoveryRequired;
        prepared.transaction.stop_reason = Some("post_commit_doctor_failed".into());
        if case == ForwardDashboardRecoveryCase::ChangedSeal {
            prepared.transaction.candidate_binary_sha256 = "f".repeat(64);
        }
        if case == ForwardDashboardRecoveryCase::LostCustody {
            let current = coordination.read().unwrap();
            coordination
                .apply(agent_browser_candidate::CoordinationRequest {
                    request_id: "cancel-fixture-writer".into(),
                    candidate_id: custody.candidate_id.clone(),
                    artifact_id: custody.artifact_id.clone(),
                    expected_revision: current.revision,
                    expected_fencing_generation: current.fencing_generation,
                    action: agent_browser_candidate::CoordinationAction::CancelActive {
                        operation_id: custody.operation_id.clone(),
                    },
                })
                .unwrap();
        }
        write_private_json_atomic(&prepared.transaction_path, &prepared.transaction).unwrap();
        assert!(
            crate::runtime_adoption::upgrade_runtime_preservation_proven(&prepared.transaction)
        );
        let original_transaction = fs::read(&prepared.transaction_path).unwrap();
        let generation = prepared.transaction.candidate_generation_id.clone();
        let ingress_path = root.join(".agent-browser/dashboard-ingress.json");
        let repository = crate::dashboard_ingress::DashboardIngressRepository::new(&ingress_path);
        let old = repository
            .initialize(crate::dashboard_ingress::DashboardBackend::new(
                "generation-old",
                managed_port + 2,
                "old-manifest",
            ))
            .unwrap();
        let staged_generation = if case == ForwardDashboardRecoveryCase::ForeignStagedGeneration {
            "foreign-generation"
        } else {
            &generation
        };
        repository
            .stage_candidate(
                old.revision,
                crate::dashboard_ingress::DashboardBackend::new(
                    staged_generation,
                    managed_port + 1,
                    manifest_sha,
                ),
            )
            .unwrap();
        env_guard.remove("AGENT_BROWSER_WORKSTATION_ROOT");
        let recovered = recover_operator_required_upgrade_with_runtime(
            &root,
            &prepared.transaction.transaction_id,
            false,
            |_, _| Ok(serde_json::json!({"state":"ready"})),
            |_, expected, ingress| {
                if ingress["selectedBackend"]["generationId"] != expected {
                    return Err("current_selection_dashboard_identity_unproven".into());
                }
                assert!(ingress["presentationReceipt"].is_null());
                if case == ForwardDashboardRecoveryCase::FailedPhysicalProof {
                    return Err("fixture_physical_proof_rejected".into());
                }
                if case == ForwardDashboardRecoveryCase::CustodyLostDuringProof {
                    let current = coordination.read().unwrap();
                    coordination
                        .apply(agent_browser_candidate::CoordinationRequest {
                            request_id: "cancel-during-physical-proof".into(),
                            candidate_id: custody.candidate_id.clone(),
                            artifact_id: custody.artifact_id.clone(),
                            expected_revision: current.revision,
                            expected_fencing_generation: current.fencing_generation,
                            action: agent_browser_candidate::CoordinationAction::CancelActive {
                                operation_id: custody.operation_id.clone(),
                            },
                        })
                        .unwrap();
                }
                Ok(())
            },
        );
        done.store(true, Ordering::Release);
        server.join().unwrap();
        if case == ForwardDashboardRecoveryCase::Healthy {
            let result = recovered.expect(
                "healthy staged candidate must be promoted before selected-generation proof",
            );
            assert_eq!(result["state"], "accepted");
            assert_eq!(
                repository.load().unwrap().selected_backend().generation_id,
                generation
            );
            assert_ne!(
                fs::read(&prepared.transaction_path).unwrap(),
                original_transaction
            );
        } else {
            let expected = match case {
                ForwardDashboardRecoveryCase::ForeignStagedGeneration => {
                    "workstation_forward_recovery_staged_dashboard_mismatch"
                }
                ForwardDashboardRecoveryCase::LostCustody => "candidate_install_custody_lost",
                ForwardDashboardRecoveryCase::ChangedSeal => {
                    "install_transaction_candidate_generation_changed"
                }
                ForwardDashboardRecoveryCase::FailedPhysicalProof => {
                    "fixture_physical_proof_rejected"
                }
                ForwardDashboardRecoveryCase::CustodyLostDuringProof => {
                    "candidate_install_custody_lost"
                }
                ForwardDashboardRecoveryCase::Healthy => unreachable!(),
            };
            assert!(recovered.unwrap_err().contains(expected));
            assert!(
                fs::read(&prepared.transaction_path).unwrap() == original_transaction,
                "failed or fenced recovery must not persist Accepted"
            );
            let selected = repository
                .load()
                .unwrap()
                .selected_backend()
                .generation_id
                .clone();
            assert_eq!(
                selected,
                if matches!(
                    case,
                    ForwardDashboardRecoveryCase::FailedPhysicalProof
                        | ForwardDashboardRecoveryCase::CustodyLostDuringProof
                ) {
                    generation
                } else {
                    "generation-old".into()
                }
            );
        }
        assert!(repository
            .load()
            .unwrap()
            .last_presentation_receipt()
            .is_none());
        remove_generation_tree(&root).unwrap();
    }

    #[test]
    fn managed_dashboard_promotion_accepts_exact_already_selected_backend() {
        use std::net::TcpListener;

        let root = env::temp_dir().join(format!(
            "agent-browser-managed-dashboard-resume-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let generation_id = "generation-candidate";
        let manifest = serde_json::json!({
            "schemaVersion": "agent-browser.runtime-manifest.v1",
            "dashboard": {"assetCount": 82, "totalBytes": 3252390},
        });
        let manifest_body = manifest.to_string();
        let manifest_sha256 = workstation_bytes_sha256(manifest_body.as_bytes());
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let managed_port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).unwrap();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                manifest_body.len(),
                manifest_body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        let ingress_path = root.join(".agent-browser/dashboard-ingress.json");
        let repository = crate::dashboard_ingress::DashboardIngressRepository::new(&ingress_path);
        let managed_backend = crate::dashboard_ingress::DashboardBackend::new(
            generation_id,
            managed_port,
            manifest_sha256.clone(),
        );
        repository.initialize(managed_backend.clone()).unwrap();

        let transaction = new_upgrade_transaction(
            &paths,
            generation_id.to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: generation_id.to_string(),
                generation_path: paths.generations_dir.join(generation_id),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path(&root, &transaction.transaction_id),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: Some(PreparedDashboardCandidate {
                child: None,
                backend: crate::dashboard_ingress::DashboardBackend::new(
                    generation_id,
                    managed_port.saturating_add(1),
                    manifest_sha256,
                ),
                ingress_path: ingress_path.clone(),
                staged_revision: 0,
            }),
        };
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: managed_port - 1,
            guacamole_port: 8092,
        };

        promote_dashboard_candidate_to_managed_backend(&paths, &args, &mut prepared).unwrap();
        server.join().unwrap();
        let registry = repository.load().unwrap();
        assert_eq!(registry.selected_backend(), &managed_backend);
        assert!(registry.candidate_backend().is_none());
        assert_eq!(registry.revision, 1);

        fs::remove_file(ingress_path.with_extension("json.lock")).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn superseded_candidate_cannot_promote_dashboard_ingress() {
        let root = env::temp_dir().join(format!(
            "agent-browser-managed-dashboard-fence-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let ingress_path = root.join(".agent-browser/dashboard-ingress.json");
        let repository = crate::dashboard_ingress::DashboardIngressRepository::new(&ingress_path);
        let initial = repository
            .initialize(crate::dashboard_ingress::DashboardBackend::new(
                "generation-old",
                4849,
                "old-manifest",
            ))
            .unwrap();
        let candidate_backend = crate::dashboard_ingress::DashboardBackend::new(
            "candidate-a",
            4850,
            "candidate-manifest",
        );
        let staged = repository
            .stage_candidate(initial.revision, candidate_backend.clone())
            .unwrap();
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install("dashboard-promotion", "candidate-a", "artifact-a")
            .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "candidate-a".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(&custody).unwrap(),
        );
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "candidate-a".to_string(),
                generation_path: paths.generations_dir.join("candidate-a"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path(&root, &transaction.transaction_id),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: Some(PreparedDashboardCandidate {
                child: None,
                backend: candidate_backend,
                ingress_path: ingress_path.clone(),
                staged_revision: staged.revision,
            }),
        };
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4850,
            guacamole_port: 8092,
        };
        let ingress_before = fs::read(&ingress_path).unwrap();
        let current = coordination.read().unwrap();
        coordination
            .apply(agent_browser_candidate::CoordinationRequest {
                request_id: "dashboard-promotion-supersede".to_string(),
                candidate_id: "candidate-b".to_string(),
                artifact_id: "artifact-b".to_string(),
                expected_revision: current.revision,
                expected_fencing_generation: current.fencing_generation,
                action: agent_browser_candidate::CoordinationAction::Supersede {
                    operation_id: custody.operation_id,
                },
            })
            .unwrap();

        let error = promote_dashboard_candidate_to_managed_backend(&paths, &args, &mut prepared)
            .unwrap_err();

        assert!(error.contains("candidate_install_custody_lost"));
        assert_eq!(fs::read(&ingress_path).unwrap(), ingress_before);
        fs::remove_file(ingress_path.with_extension("json.lock")).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn superseded_candidate_cannot_start_dashboard_shadow() {
        let root = env::temp_dir().join(format!(
            "agent-browser-dashboard-shadow-fence-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let coordination =
            crate::candidate_coordination::CandidateCoordinationStore::production(&root);
        let custody = coordination
            .start_or_join_install("dashboard-shadow", "candidate-a", "artifact-a")
            .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "candidate-a".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.successor_fields.insert(
            "candidateInstallCustody".to_string(),
            serde_json::to_value(&custody).unwrap(),
        );
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "candidate-a".to_string(),
                generation_path: paths.generations_dir.join("candidate-a"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path(&root, &transaction.transaction_id),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4850,
            guacamole_port: 8092,
        };
        let current = coordination.read().unwrap();
        coordination
            .apply(agent_browser_candidate::CoordinationRequest {
                request_id: "dashboard-shadow-supersede".to_string(),
                candidate_id: "candidate-b".to_string(),
                artifact_id: "artifact-b".to_string(),
                expected_revision: current.revision,
                expected_fencing_generation: current.fencing_generation,
                action: agent_browser_candidate::CoordinationAction::Supersede {
                    operation_id: custody.operation_id,
                },
            })
            .unwrap();

        let error =
            prepare_dashboard_candidate_for_transaction(&root, &args, &mut prepared).unwrap_err();

        assert!(error.contains("candidate_install_custody_lost"));
        assert!(prepared.dashboard_candidate.is_none());
        assert!(!root.join(".agent-browser/dashboard-ingress.json").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn candidate_presentation_failure_rolls_back_shadow_without_changing_selected_generation() {
        use std::os::unix::fs::symlink;

        let root = env::temp_dir().join(format!(
            "agent-browser-candidate-presentation-rollback-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        fs::create_dir_all(&paths.generations_dir).unwrap();
        symlink("generation-old", &paths.current_selector).unwrap();
        let ingress_path = root.join(".agent-browser/dashboard-ingress.json");
        let repository = crate::dashboard_ingress::DashboardIngressRepository::new(&ingress_path);
        let initial = repository
            .initialize(crate::dashboard_ingress::DashboardBackend::new(
                "generation-old",
                4849,
                "old-manifest",
            ))
            .unwrap();
        repository
            .stage_candidate(
                initial.revision,
                crate::dashboard_ingress::DashboardBackend::new(
                    "generation-candidate",
                    4850,
                    "candidate-manifest",
                ),
            )
            .unwrap();

        rollback_dashboard_candidate_for_transaction(&root, "generation-candidate").unwrap();

        let registry = repository.load().unwrap();
        assert_eq!(registry.selected_backend().generation_id, "generation-old");
        assert!(registry.candidate_backend().is_none());
        assert_eq!(
            fs::read_link(&paths.current_selector).unwrap(),
            PathBuf::from("generation-old")
        );

        fs::remove_file(ingress_path.with_extension("json.lock")).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn candidate_dashboard_targets_the_transaction_runtime_host() {
        let binary = Path::new("/opt/agent-browser/candidate/bin/agent-browser");
        let socket_dir = Path::new("/run/user/1000/agent-browser/runtime-hosts/transaction-a");
        let command = candidate_dashboard_command(binary, 4850, "generation-candidate", socket_dir);
        let env = command
            .get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();

        assert_eq!(
            env.get("AGENT_BROWSER_SOCKET_DIR").and_then(Clone::clone),
            Some(socket_dir.display().to_string())
        );
        assert_eq!(
            env.get("AGENT_BROWSER_DASHBOARD_GENERATION")
                .and_then(Clone::clone),
            Some("generation-candidate".to_string())
        );
        assert_eq!(
            env.get(crate::runtime_host::RUNTIME_HOST_ENV)
                .and_then(Clone::clone),
            Some("1".to_string())
        );
        assert_eq!(
            env.get("AGENT_BROWSER_DASHBOARD_BACKEND_ONLY")
                .and_then(Clone::clone),
            Some("1".to_string())
        );
    }

    #[test]
    fn installed_command_environment_clears_ambient_route_pool() {
        let paths = install_paths(Path::new("/tmp/workstation-command-env"));
        let command_env = workstation_command_env(&paths);
        assert!(command_env.iter().any(|(key, value)| {
            key == "AGENT_BROWSER_RDP_ROUTE_POOL_JSON" && value.is_empty()
        }));
    }

    #[test]
    fn post_commit_reconcile_targets_the_candidate_runtime_host() {
        let paths = install_paths(Path::new("/tmp/workstation-reconcile-command-env"));
        let candidate_socket_dir =
            Path::new("/run/user/1000/agent-browser/runtime-hosts/upgrade-candidate");
        let command_env = workstation_reconcile_command_env(&paths, Some(candidate_socket_dir));

        assert!(command_env.iter().any(|(key, value)| {
            key == "AGENT_BROWSER_SOCKET_DIR"
                && value == &candidate_socket_dir.display().to_string()
        }));
        assert!(command_env.iter().any(|(key, value)| {
            key == "AGENT_BROWSER_ROUTE_DISPLAY_AGENT_BROWSER_CMD"
                && value == &paths.binary.display().to_string()
        }));
    }

    #[test]
    fn canonical_route_pool_accepts_dynamic_distinct_displays() {
        let route_pool = vec![
            serde_json::json!({
                "id": "guacamole-rdp-a",
                "routeId": "guacamole:1",
                "target": {"displayName": ":10"}
            }),
            serde_json::json!({
                "id": "guacamole-rdp-b",
                "routeId": "guacamole:2",
                "target": {"displayName": ":11"}
            }),
        ];
        validate_canonical_route_pool(&route_pool).unwrap();
    }

    #[test]
    fn canonical_route_pool_accepts_four_opaque_distinct_routes() {
        let route_pool = (0..4)
            .map(|index| {
                serde_json::json!({
                    "id": format!("route-slot-{index}"),
                    "routeId": format!("guacamole:{}", 20 + index),
                    "target": {"displayName": format!(":{}", 30 + index)}
                })
            })
            .collect::<Vec<_>>();

        validate_canonical_route_pool(&route_pool).unwrap();
    }

    #[test]
    fn canonical_route_pool_rejects_route_or_display_drift() {
        let duplicate_route = vec![
            serde_json::json!({
                "id": "guacamole-rdp-a",
                "routeId": "guacamole:2",
                "target": {"displayName": ":10"}
            }),
            serde_json::json!({
                "id": "guacamole-rdp-b",
                "routeId": "guacamole:2",
                "target": {"displayName": ":11"}
            }),
        ];
        assert!(validate_canonical_route_pool(&duplicate_route)
            .unwrap_err()
            .contains("duplicate routeId"));

        let collapsed_display = vec![
            serde_json::json!({
                "id": "guacamole-rdp-a",
                "routeId": "guacamole:1",
                "target": {"displayName": ":10"}
            }),
            serde_json::json!({
                "id": "guacamole-rdp-b",
                "routeId": "guacamole:2",
                "target": {"displayName": ":10"}
            }),
        ];
        assert!(validate_canonical_route_pool(&collapsed_display)
            .unwrap_err()
            .contains("multiple routes"));
    }

    #[test]
    fn service_reconcile_rejects_active_route_conflicts() {
        let accepted = serde_json::json!({
            "success": true,
            "data": {
                "routePoolRefresh": {
                    "skippedActiveConflictEntryIds": []
                }
            }
        });
        validate_service_reconcile_payload(&accepted).unwrap();

        let conflict = serde_json::json!({
            "success": true,
            "data": {
                "routePoolRefresh": {
                    "skippedActiveConflictEntryIds": ["legacy-route"]
                }
            }
        });
        assert!(validate_service_reconcile_payload(&conflict)
            .unwrap_err()
            .contains("active conflicting route"));

        let rejected = serde_json::json!({"success": false});
        assert!(validate_service_reconcile_payload(&rejected)
            .unwrap_err()
            .contains("rejected"));
    }

    #[test]
    fn service_reconcile_uses_a_transaction_scoped_daemon_session() {
        let transaction_env = vec![(
            crate::runtime_adoption::RUNTIME_ADMISSION_TRANSACTION_ID_ENV.to_string(),
            "upgrade-test-a".to_string(),
        )];
        let same_transaction_env = transaction_env.clone();
        let other_transaction_env = vec![(
            crate::runtime_adoption::RUNTIME_ADMISSION_TRANSACTION_ID_ENV.to_string(),
            "upgrade-test-b".to_string(),
        )];

        let session = workstation_reconcile_session(&transaction_env);
        assert!(session.starts_with("workstation-reconcile-"));
        assert_eq!(
            session,
            workstation_reconcile_session(&same_transaction_env)
        );
        assert_ne!(
            session,
            workstation_reconcile_session(&other_transaction_env)
        );
        assert_eq!(workstation_reconcile_session(&[]), "workstation-reconcile");
    }

    #[test]
    fn protected_secrets_are_private_and_idempotent() {
        let root = env::temp_dir().join(format!(
            "agent-browser-workstation-secret-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        let secret_file = root.join("guacamole.env");

        ensure_secret_values(&secret_file).unwrap();
        set_private_file(&secret_file).unwrap();
        let first = fs::read_to_string(&secret_file).unwrap();
        ensure_secret_values(&secret_file).unwrap();
        let second = fs::read_to_string(&secret_file).unwrap();

        assert_eq!(first, second);
        for key in [
            "POSTGRES_PASSWORD",
            "XRDP_AGENT_BROWSER_ROUTE_A_USERNAME",
            "XRDP_AGENT_BROWSER_ROUTE_A_PASSWORD",
            "XRDP_AGENT_BROWSER_ROUTE_B_USERNAME",
            "XRDP_AGENT_BROWSER_ROUTE_B_PASSWORD",
        ] {
            assert_eq!(
                second
                    .lines()
                    .filter(|line| line.starts_with(&format!("{key}=")))
                    .count(),
                1
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&secret_file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn retained_postgres_password_replaces_drifted_protected_secret() {
        let root = env::temp_dir().join(format!(
            "agent-browser-workstation-postgres-secret-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        let secret_file = root.join("guacamole.env");
        fs::write(
            &secret_file,
            "POSTGRES_PASSWORD=stale\nXRDP_AGENT_BROWSER_ROUTE_A_USERNAME=preserved\n",
        )
        .unwrap();
        set_private_file(&secret_file).unwrap();

        assert!(reconcile_protected_secret_value(
            &secret_file,
            "POSTGRES_PASSWORD",
            "retained-container-password",
        )
        .unwrap());
        assert!(!reconcile_protected_secret_value(
            &secret_file,
            "POSTGRES_PASSWORD",
            "retained-container-password",
        )
        .unwrap());

        let contents = fs::read_to_string(&secret_file).unwrap();
        assert!(contents.contains("POSTGRES_PASSWORD=retained-container-password\n"));
        assert!(contents.contains("XRDP_AGENT_BROWSER_ROUTE_A_USERNAME=preserved\n"));
        assert!(!contents.contains("POSTGRES_PASSWORD=stale\n"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&secret_file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn retained_compose_project_is_used_for_reconcile() {
        let args = guacamole_compose_args(
            Path::new("/state/.env"),
            Path::new("/state/secrets/guacamole.env"),
            Path::new("/support/guacamole/compose.yml"),
            Some("guacamole"),
        );
        assert_eq!(&args[..3], ["compose", "--project-name", "guacamole"]);
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--env-file", "/state/.env"]));
        assert!(args.ends_with(&["up".to_string(), "-d".to_string(), "--wait".to_string()]));

        let fresh = guacamole_compose_args(
            Path::new("/state/.env"),
            Path::new("/state/secrets/guacamole.env"),
            Path::new("/support/guacamole/compose.yml"),
            None,
        );
        assert_eq!(fresh.first().map(String::as_str), Some("compose"));
        assert!(!fresh.iter().any(|value| value == "--project-name"));
    }

    #[test]
    fn guacamole_defaults_extension_packages_text_input_migration() {
        let root = env::temp_dir().join(format!(
            "agent-browser-guacamole-defaults-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();

        materialize_guacamole_defaults_extension(&root).unwrap();
        let bundle = fs::File::open(root.join("extensions/agent-browser-defaults.jar")).unwrap();
        let mut archive = zip::ZipArchive::new(bundle).unwrap();
        let mut manifest = String::new();
        archive
            .by_name("guac-manifest.json")
            .unwrap()
            .read_to_string(&mut manifest)
            .unwrap();
        assert!(manifest.contains(r#""namespace": "agent-browser-defaults""#));
        drop(archive);

        let bundle = fs::File::open(root.join("extensions/agent-browser-defaults.jar")).unwrap();
        let mut archive = zip::ZipArchive::new(bundle).unwrap();
        let mut script = String::new();
        archive
            .by_name("agent-browser-defaults.js")
            .unwrap()
            .read_to_string(&mut script)
            .unwrap();
        assert!(script.contains("preferences.inputMethod = 'text'"));
        assert!(script.contains("AGENT_BROWSER_GUAC_DEFAULTS_VERSION"));

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn materialized_guacamole_bundle_keeps_defaults_extension_sources() {
        let root = env::temp_dir().join(format!(
            "agent-browser-guacamole-bundle-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();

        materialize_guacamole_assets(&root).unwrap();
        for relative in [
            "guacamole/start-guacamole.sh",
            "guacamole/extensions/guac-manifest.json",
            "guacamole/extensions/agent-browser-defaults.js",
            "guacamole/extensions/agent-browser-defaults.jar",
        ] {
            assert!(root.join(relative).is_file(), "missing {relative}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_ne!(
                fs::metadata(root.join("guacamole/start-guacamole.sh"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o111,
                0
            );
            assert_eq!(
                fs::metadata(root.join("guacamole/extensions"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o755
            );
            for relative in [
                "guacamole/extensions/guac-manifest.json",
                "guacamole/extensions/agent-browser-defaults.js",
                "guacamole/extensions/agent-browser-defaults.jar",
            ] {
                assert_eq!(
                    fs::metadata(root.join(relative))
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777,
                    0o644,
                    "container-readable Guacamole extension mode for {relative}"
                );
            }
        }

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn workstation_disk_preflight_fails_closed_below_minimum() {
        assert!(!workstation_disk_space_ready(None));
        assert!(!workstation_disk_space_ready(Some(
            MIN_WORKSTATION_FREE_DISK_BYTES - 1
        )));
        assert!(workstation_disk_space_ready(Some(
            MIN_WORKSTATION_FREE_DISK_BYTES
        )));
    }

    #[cfg(target_family = "unix")]
    #[test]
    fn statvfs_available_bytes_accepts_platform_integer_widths_and_saturates() {
        assert_eq!(statvfs_available_bytes(3_u32, 4096_u64), 12_288);
        assert_eq!(statvfs_available_bytes(u64::MAX, 2_u32), u64::MAX);
    }

    #[test]
    fn guacamole_header_user_postcondition_requires_exactly_one_database_user() {
        assert!(guacamole_header_user_ready(b" 1\n"));
        assert!(!guacamole_header_user_ready(b"0\n"));
        assert!(!guacamole_header_user_ready(b"2\n"));
        assert!(!guacamole_header_user_ready(b""));
    }

    #[test]
    fn systemd_reset_only_targets_a_failed_unit() {
        assert_eq!(systemd_unit_is_failed(b"failed\n"), Ok(true));
        assert_eq!(systemd_unit_is_failed(b"inactive\n"), Ok(false));
        assert_eq!(systemd_unit_is_failed(b"unknown\n"), Ok(false));
        assert!(systemd_unit_is_failed(b"").is_err());
    }

    #[test]
    fn systemd_reconcile_quiesce_set_preserves_its_running_service() {
        assert!(WORKSTATION_RECONCILE_QUIESCE_UNITS
            .contains(&"agent-browser-dashboard-backend.service"));
        assert!(!WORKSTATION_RECONCILE_QUIESCE_UNITS.contains(&"agent-browser-dashboard.service"));
        assert!(
            WORKSTATION_RECONCILE_QUIESCE_UNITS.contains(&"agent-browser-runtime-interlock.timer")
        );
        assert!(WORKSTATION_RECONCILE_QUIESCE_UNITS
            .contains(&"agent-browser-guacamole-postgres-backup.timer"));
        assert!(!WORKSTATION_RECONCILE_QUIESCE_UNITS
            .contains(&"agent-browser-runtime-interlock.service"));
    }

    #[test]
    fn reconcile_failure_restores_previously_active_user_units() {
        let restored = std::cell::Cell::new(false);
        let result = complete_reconcile_with_unit_restore::<()>(
            Err("route readiness failed".to_string()),
            || {
                restored.set(true);
                Ok(())
            },
        );

        assert!(restored.get());
        let error = result.unwrap_err();
        assert!(error.contains("route readiness failed"));
        assert!(error.contains("previously active workstation user units were restored"));
    }

    #[test]
    fn reconcile_failure_reports_restoration_failure_without_hiding_original_error() {
        let result = complete_reconcile_with_unit_restore::<()>(
            Err("route readiness failed".to_string()),
            || Err("systemctl start failed".to_string()),
        );

        let error = result.unwrap_err();
        assert!(error.contains("route readiness failed"));
        assert!(error.contains("failed to restore previously active workstation user units"));
        assert!(error.contains("systemctl start failed"));
    }

    #[test]
    fn reconciliation_restoration_returns_units_to_their_exact_prior_state() {
        let snapshot = QuiescedUserUnits::from_states([
            ("agent-browser-dashboard-backend.service", true),
            ("agent-browser-runtime-interlock.timer", true),
            ("agent-browser-guacamole-postgres-backup.timer", false),
        ]);

        assert_eq!(
            snapshot.units_to_start(),
            vec![
                "agent-browser-dashboard-backend.service",
                "agent-browser-runtime-interlock.timer"
            ]
        );
        assert_eq!(
            snapshot.units_to_stop(),
            vec!["agent-browser-guacamole-postgres-backup.timer"]
        );
    }

    #[test]
    fn reconciliation_failure_receipt_is_durable_and_diagnostic() {
        let receipt = workstation_reconcile_failure_receipt("route readiness failed");

        assert_eq!(
            receipt["schemaVersion"],
            "agent-browser.workstation-reconcile-failure.v1"
        );
        assert_eq!(receipt["success"], false);
        assert_eq!(receipt["error"], "route readiness failed");
        assert_eq!(receipt["version"], env!("CARGO_PKG_VERSION"));
        assert!(receipt["recordedAtUnixMs"].as_u64().unwrap() > 0);
    }

    #[test]
    fn workstation_reconcile_accepts_only_proven_advisory_install_doctor_issues() {
        let advisory = serde_json::json!({
            "success": false,
            "data": {
                "issues": [
                    {"code": "service_duplicate_profile_pressure"},
                    {
                        "code": "profile_lease_legacy_principal_unproven",
                        "severity": "warning"
                    },
                    {
                        "code": "profile_lease_owner_generation_or_binding_mismatch",
                        "severity": "warning"
                    },
                    {"code": "executable_drift", "severity": "warning"}
                ],
                "sessionSupervisors": {
                    "sessions": [{"activeState": "inactive"}],
                    "issues": [{"code": "executable_drift", "severity": "warning"}]
                }
            }
        });
        assert!(final_doctor_reports_ready(
            "install doctor",
            &advisory,
            false,
            "/success"
        ));

        let active_supervisor = serde_json::json!({
            "success": false,
            "data": {
                "issues": [{"code": "executable_drift", "severity": "warning"}],
                "sessionSupervisors": {
                    "sessions": [{"activeState": "active"}],
                    "issues": [{"code": "executable_drift", "severity": "warning"}]
                }
            }
        });
        assert!(!install_doctor_reports_workstation_ready(
            &active_supervisor
        ));

        let route_blocker = serde_json::json!({
            "success": false,
            "data": {
                "issues": [{"code": "dashboard_runtime_stale_or_unreadable"}],
                "sessionSupervisors": {"sessions": [], "issues": []}
            }
        });
        assert!(!install_doctor_reports_workstation_ready(&route_blocker));

        let remote_view_ready = serde_json::json!({
            "data": {"remoteControl": {"ready": true}}
        });
        assert!(!final_doctor_reports_ready(
            "remote-view doctor",
            &remote_view_ready,
            false,
            "/data/remoteControl/ready"
        ));
    }

    #[test]
    fn doctor_failure_diagnostics_report_only_sorted_issue_codes() {
        let payload = serde_json::json!({
            "data": {
                "issues": [
                    {"code": "workstation_upgrade_transaction_not_terminal", "message": "private detail"},
                    {"code": "dashboard_runtime_stale_or_unreadable", "path": "/private/path"},
                    {"code": "dashboard_runtime_stale_or_unreadable"}
                ]
            }
        });

        assert_eq!(
            doctor_issue_codes(&payload),
            "dashboard_runtime_stale_or_unreadable,workstation_upgrade_transaction_not_terminal"
        );
    }

    #[test]
    fn transaction_validation_accepts_only_its_exact_inflight_doctor_blocker() {
        let root = env::temp_dir().join(format!(
            "agent-browser-upgrade-doctor-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-new".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.old_generation_id = Some("generation-old".to_string());
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::PostCommitValidating;
        let report = serde_json::json!({
            "success": false,
            "data": {
                "issues": [
                    {
                        "code": "workstation_upgrade_transaction_not_terminal",
                        "state": "post_commit_validating",
                    },
                    {"code": "runtime_monitor_not_ready"},
                    {"code": "runtime_pressure_ownership_unknown"},
                    {"code": "service_duplicate_profile_pressure"},
                    {"code": "profile_lease_legacy_principal_unproven"},
                ],
                "serviceResources": {
                    "available": true,
                    "candidateCount": 0,
                    "readinessImpactingCandidates": 0,
                },
                "sessionSupervisors": {"sessions": [], "issues": []},
                "liveDashboardRuntime": {
                    "workstationUpgrade": {
                        "selectedGenerationId": "generation-new",
                        "latestTransaction": {
                            "transactionId": transaction.transaction_id.clone(),
                            "state": "post_commit_validating",
                        }
                    }
                }
            }
        });

        assert!(install_doctor_reports_expected_upgrade_ready(
            &report,
            &transaction,
            &[]
        ));
        let mut older_candidate_report = report.clone();
        older_candidate_report["data"]["issues"]
            .as_array_mut()
            .unwrap()
            .retain(|issue| {
                issue.get("code").and_then(Value::as_str)
                    != Some("workstation_upgrade_transaction_not_terminal")
            });
        assert!(install_doctor_reports_expected_upgrade_ready(
            &older_candidate_report,
            &transaction,
            &[]
        ));
        assert!(!install_doctor_reports_workstation_ready(&report));

        let mut reclaimable = report.clone();
        reclaimable["data"]["serviceResources"]["candidateCount"] = Value::from(1);
        assert!(!install_doctor_reports_expected_upgrade_ready(
            &reclaimable,
            &transaction,
            &[]
        ));

        let mut wrong = report;
        wrong["data"]["liveDashboardRuntime"]["workstationUpgrade"]["latestTransaction"]
            ["transactionId"] = Value::String("another-transaction".to_string());
        assert!(!install_doctor_reports_expected_upgrade_ready(
            &wrong,
            &transaction,
            &[]
        ));
    }

    #[test]
    fn transaction_validation_allows_only_exact_transitional_source_sessions() {
        let root = env::temp_dir().join(format!(
            "agent-browser-upgrade-source-doctor-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-new".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::PostCommitValidating;
        let report = serde_json::json!({
            "success": false,
            "data": {
                "issues": [
                    {"code": "workstation_upgrade_transaction_not_terminal"},
                    {"code": "active_runtime_stale_executable", "session": "source-owner"},
                ],
                "sessionSupervisors": {"sessions": [], "issues": []},
                "liveDashboardRuntime": {
                    "workstationUpgrade": {
                        "selectedGenerationId": "generation-new",
                        "latestTransaction": {
                            "transactionId": transaction.transaction_id.clone(),
                            "state": "post_commit_validating",
                        }
                    }
                }
            }
        });

        assert!(install_doctor_reports_expected_upgrade_ready(
            &report,
            &transaction,
            &["source-owner".to_string()]
        ));
        assert!(!install_doctor_reports_expected_upgrade_ready(
            &report,
            &transaction,
            &["another-source".to_string()]
        ));

        let remote_report = serde_json::json!({
            "data": {
                "install": {"data": report},
                "remoteControl": {
                    "ready": false,
                    "rdpGatewayReady": true,
                    "privateDisplayAllocatorReady": true,
                    "routePoolReady": true,
                    "routeUrlReady": true,
                    "routeDisplayReady": true,
                    "routeDisplayAccessReady": true,
                    "browserLaunchReady": true,
                }
            }
        });
        assert!(remote_view_doctor_reports_expected_upgrade_ready(
            &remote_report,
            &transaction,
            &["source-owner".to_string()]
        ));
        let mut route_blocked = remote_report;
        route_blocked["data"]["remoteControl"]["routePoolReady"] = Value::Bool(false);
        assert!(!remote_view_doctor_reports_expected_upgrade_ready(
            &route_blocked,
            &transaction,
            &["source-owner".to_string()]
        ));
    }

    #[test]
    fn transaction_validation_allows_only_the_exact_runtime_host_pair() {
        use crate::runtime_adoption::{RuntimeHostConvergenceRecord, RuntimeHostIdentityEvidence};

        let root = env::temp_dir().join(format!(
            "agent-browser-upgrade-host-doctor-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-new".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.old_generation_id = Some("generation-old".to_string());
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::PostCommitValidating;
        let host =
            |generation_id: &str, pid: u32, observation_only: bool| RuntimeHostIdentityEvidence {
                endpoint_key: "runtime-host".to_string(),
                generation_id: generation_id.to_string(),
                binary_sha256: if observation_only { "a" } else { "c" }.repeat(64),
                pid,
                process_start_token: format!("linux:boot:{pid}"),
                socket_identity: format!("unix:1:{pid}"),
                observation_only,
            };
        transaction.runtime_host_convergence = Some(RuntimeHostConvergenceRecord {
            schema_version: "agent-browser.runtime-host-convergence.v1".to_string(),
            deadline_at: "2026-08-26T00:00:00Z".to_string(),
            deadline_unix_seconds: 0,
            queue_transfer_policy: "drain_then_commit".to_string(),
            old_host: Some(host("generation-old", 41, false)),
            candidate_host: Some(host("generation-new", 42, true)),
            lanes: Vec::new(),
        });
        let report = serde_json::json!({
            "success": false,
            "data": {
                "issues": [
                    {"code": "workstation_upgrade_transaction_not_terminal"},
                    {"code": "executable_drift"},
                    {"code": "active_runtime_stale_executable", "session": "runtime-host"},
                    {"code": "daemon_socket_multiple_listeners"},
                ],
                "sessionSupervisors": {"sessions": [], "issues": []},
                "runtimeMultiplicity": {
                    "selectedGenerationId": "generation-new",
                    "convergenceWindow": {
                        "active": true,
                        "transactionId": transaction.transaction_id.clone(),
                    },
                    "runtimeHosts": [
                        {
                            "generationId": "generation-old",
                            "pid": 41,
                            "processStartToken": "linux:boot:41",
                            "binarySha256": "c".repeat(64),
                            "socketIdentity": "unix:1:41",
                        },
                        {
                            "generationId": "generation-new",
                            "pid": 42,
                            "processStartToken": "linux:boot:42",
                            "binarySha256": "a".repeat(64),
                            "socketIdentity": "unix:1:42",
                        },
                    ],
                },
                "daemonListenerInventory": {
                    "listeners": [{"pid": 41}, {"pid": 42}],
                },
                "liveDashboardRuntime": {
                    "workstationUpgrade": {
                        "selectedGenerationId": "generation-new",
                        "latestTransaction": {
                            "transactionId": transaction.transaction_id.clone(),
                            "state": "post_commit_validating",
                        }
                    }
                }
            }
        });

        assert!(install_doctor_reports_expected_upgrade_ready(
            &report,
            &transaction,
            &[]
        ));
        let replacement_socket = candidate_runtime_host_socket_dir(&transaction.transaction_id)
            .unwrap()
            .join("runtime-host.sock");
        let mut restarted_transaction = transaction.clone();
        restarted_transaction
            .runtime_host_convergence
            .as_mut()
            .unwrap()
            .candidate_host
            .as_mut()
            .unwrap()
            .pid = u32::MAX;
        let mut restarted_candidate = report.clone();
        restarted_candidate["data"]["runtimeMultiplicity"]["runtimeHosts"][1] = serde_json::json!({
            "generationId": "generation-new",
            "pid": 44,
            "processStartToken": "linux:boot:44",
            "binarySha256": "a".repeat(64),
            "socketIdentity": "unix:1:44",
        });
        restarted_candidate["data"]["daemonListenerInventory"]["listeners"][1] = serde_json::json!({
            "pid": 44,
            "processStartToken": "linux:boot:44",
            "binarySha256": "a".repeat(64),
            "socketIdentity": "unix:1:44",
            "socketPath": replacement_socket,
        });
        assert!(install_doctor_reports_expected_upgrade_ready(
            &restarted_candidate,
            &restarted_transaction,
            &[]
        ));
        let mut wrong_replacement_socket = restarted_candidate.clone();
        wrong_replacement_socket["data"]["daemonListenerInventory"]["listeners"][1]["socketPath"] =
            Value::String("/tmp/foreign/runtime-host.sock".to_string());
        assert!(!install_doctor_reports_expected_upgrade_ready(
            &wrong_replacement_socket,
            &restarted_transaction,
            &[]
        ));
        let mut reused_process = transaction.clone();
        reused_process
            .runtime_host_convergence
            .as_mut()
            .unwrap()
            .candidate_host
            .as_mut()
            .unwrap()
            .process_start_token = "linux:other-boot:42".to_string();
        assert!(!install_doctor_reports_expected_upgrade_ready(
            &report,
            &reused_process,
            &[]
        ));
        let mut different_binary = transaction.clone();
        different_binary
            .runtime_host_convergence
            .as_mut()
            .unwrap()
            .candidate_host
            .as_mut()
            .unwrap()
            .binary_sha256 = "b".repeat(64);
        assert!(!install_doctor_reports_expected_upgrade_ready(
            &report,
            &different_binary,
            &[]
        ));
        let mut different_socket = transaction.clone();
        different_socket
            .runtime_host_convergence
            .as_mut()
            .unwrap()
            .candidate_host
            .as_mut()
            .unwrap()
            .socket_identity = "unix:other:42".to_string();
        assert!(!install_doctor_reports_expected_upgrade_ready(
            &report,
            &different_socket,
            &[]
        ));
        let mut multi_source_transaction = transaction.clone();
        multi_source_transaction.runtime_handoffs =
            vec![crate::runtime_adoption::UpgradeRuntimeHandoff {
                source_session: "additional-source".to_string(),
                candidate_session: "additional-candidate".to_string(),
                source_socket_dir: Some(
                    "/run/user/1000/agent-browser/runtime-hosts/extra".to_string(),
                ),
                source_runtime_host: true,
                source_process_identity: Some(crate::process_identity::RecordedProcessIdentity {
                    pid: 43,
                    start_token: "linux:boot:43".to_string(),
                    executable_path: Some("/tmp/older-agent-browser".to_string()),
                    browser_family: None,
                }),
                mode: crate::runtime_adoption::BrowserAdoptionMode::CooperativeTransfer,
                committed: true,
                source_finalized: false,
                irreversible_source_revocation: false,
            }];
        let mut multi_source_report = report.clone();
        multi_source_report["data"]["issues"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "code": "runtime_multiplicity_convergence_window_multiplicity_exceeded"
            }));
        multi_source_report["data"]["runtimeMultiplicity"]["runtimeHosts"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "generationId": "generation-old",
                "pid": 43,
                "processStartToken": "linux:boot:43",
                "binarySha256": "d".repeat(64),
                "socketIdentity": "unix:1:43",
            }));
        multi_source_report["data"]["daemonListenerInventory"]["listeners"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"pid": 43}));
        assert!(install_doctor_reports_expected_upgrade_ready(
            &multi_source_report,
            &multi_source_transaction,
            &[]
        ));
        multi_source_transaction.runtime_handoffs[0]
            .source_process_identity
            .as_mut()
            .unwrap()
            .start_token = "linux:other-boot:43".to_string();
        assert!(!install_doctor_reports_expected_upgrade_ready(
            &multi_source_report,
            &multi_source_transaction,
            &[]
        ));
        let mut unrelated = report;
        unrelated["data"]["daemonListenerInventory"]["listeners"] =
            serde_json::json!([{"pid": 41}, {"pid": 42}, {"pid": 43}]);
        assert!(!install_doctor_reports_expected_upgrade_ready(
            &unrelated,
            &transaction,
            &[]
        ));
    }

    #[test]
    fn transaction_validation_includes_only_exact_manual_preservation_sessions() {
        let handoffs = vec![PreparedRuntimeHandoff {
            source_session: "cooperative-source".to_string(),
            candidate_session: "cooperative-candidate".to_string(),
            source_socket_dir: None,
            source_runtime_host: false,
            source_process_identity: None,
            mode: crate::runtime_adoption::BrowserAdoptionMode::CooperativeTransfer,
            committed: true,
            source_finalized: false,
            irreversible_source_revocation: false,
        }];
        let migrations = vec![
            runtime_migration("session:manual-source"),
            runtime_migration("browser-without-session-prefix"),
        ];

        assert_eq!(
            permitted_stale_source_sessions(&handoffs, &migrations),
            vec![
                "cooperative-source".to_string(),
                "manual-source".to_string(),
            ]
        );

        let finalized_handoffs = vec![PreparedRuntimeHandoff {
            source_finalized: true,
            ..handoffs.into_iter().next().unwrap()
        }];
        assert_eq!(
            permitted_stale_source_sessions(&finalized_handoffs, &migrations),
            vec!["manual-source".to_string()]
        );
    }

    #[test]
    fn multi_host_handoff_selects_the_unique_live_session_marker() {
        let root = env::temp_dir().join(format!(
            "agent-browser-runtime-source-marker-{}",
            uuid::Uuid::new_v4()
        ));
        let first = root.join("first");
        let second = root.join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(second.join("owner-route.engine"), "chrome").unwrap();
        let mut migration = runtime_migration("browser-a");
        migration.session_names = vec!["owner-route".to_string()];
        let selected = select_runtime_handoff_source(
            vec![
                RuntimeHandoffSource {
                    socket_dir: first,
                    is_runtime_host: true,
                    process_identity: None,
                },
                RuntimeHandoffSource {
                    socket_dir: second.clone(),
                    is_runtime_host: true,
                    process_identity: None,
                },
            ],
            &migration,
            None,
        )
        .unwrap();
        assert_eq!(selected.socket_dir, second);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn multi_host_handoff_rejects_unproven_source_identity() {
        let root = env::temp_dir().join(format!(
            "agent-browser-runtime-source-ambiguous-{}",
            uuid::Uuid::new_v4()
        ));
        let first = root.join("first");
        let second = root.join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let migration = runtime_migration("browser-a");
        let error = select_runtime_handoff_source(
            vec![
                RuntimeHandoffSource {
                    socket_dir: first,
                    is_runtime_host: true,
                    process_identity: None,
                },
                RuntimeHandoffSource {
                    socket_dir: second,
                    is_runtime_host: true,
                    process_identity: None,
                },
            ],
            &migration,
            None,
        )
        .unwrap_err();
        assert_eq!(error, "runtime_handoff_source_host_ambiguous:browser-a");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn multi_host_handoff_prefers_browser_parent_over_stale_marker() {
        let root = env::temp_dir().join(format!(
            "agent-browser-runtime-source-parent-{}",
            uuid::Uuid::new_v4()
        ));
        let parent_host = root.join("parent");
        let stale_host = root.join("stale");
        fs::create_dir_all(&parent_host).unwrap();
        fs::create_dir_all(&stale_host).unwrap();
        fs::write(stale_host.join("owner-route.engine"), "chrome").unwrap();
        let identity =
            crate::process_identity::capture_process_identity(std::process::id(), None, None)
                .unwrap();
        let mut migration = runtime_migration("browser-a");
        migration.session_names = vec!["owner-route".to_string()];
        let selected = select_runtime_handoff_source(
            vec![
                RuntimeHandoffSource {
                    socket_dir: parent_host.clone(),
                    is_runtime_host: true,
                    process_identity: Some(identity),
                },
                RuntimeHandoffSource {
                    socket_dir: stale_host,
                    is_runtime_host: true,
                    process_identity: None,
                },
            ],
            &migration,
            Some(std::process::id()),
        )
        .unwrap();
        assert_eq!(selected.socket_dir, parent_host);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn finalized_lane_does_not_require_its_exact_preserved_source_host_to_exit() {
        let root = env::temp_dir().join(format!(
            "agent-browser-preserved-source-host-exit-proof-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        let identity =
            crate::process_identity::capture_process_identity(std::process::id(), None, None)
                .expect("capture current test process identity");
        let handoff = PreparedRuntimeHandoff {
            source_session: "source-session".to_string(),
            candidate_session: "candidate-session".to_string(),
            source_socket_dir: None,
            source_runtime_host: false,
            source_process_identity: Some(identity.clone()),
            mode: crate::runtime_adoption::BrowserAdoptionMode::CooperativeTransfer,
            committed: true,
            source_finalized: true,
            irreversible_source_revocation: false,
        };

        prove_finalized_source_exit(&transaction, &[handoff], true).unwrap();
    }

    #[test]
    fn missing_fallback_defers_only_browserless_supervised_source_retirement() {
        let root = env::temp_dir().join(format!(
            "agent-browser-deferred-source-retirement-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.runtime_host_convergence =
            Some(crate::runtime_adoption::RuntimeHostConvergenceRecord {
                schema_version: "agent-browser.runtime-host-convergence.v1".to_string(),
                deadline_at: runtime_adoption_timestamp(),
                deadline_unix_seconds: 0,
                queue_transfer_policy: "drain_then_commit".to_string(),
                old_host: Some(crate::runtime_adoption::RuntimeHostIdentityEvidence {
                    endpoint_key: crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY.to_string(),
                    generation_id: "generation-old".to_string(),
                    binary_sha256: "c".repeat(64),
                    pid: 41,
                    process_start_token: "linux:boot:41".to_string(),
                    socket_identity: "unix:1:41".to_string(),
                    observation_only: false,
                }),
                candidate_host: None,
                lanes: Vec::new(),
            });

        assert!(source_retirement_can_defer_to_supervisor(
            &transaction,
            &[],
            Some(41),
            1,
            true,
        ));
        assert!(!source_retirement_can_defer_to_supervisor(
            &transaction,
            &[],
            Some(42),
            1,
            true,
        ));
        assert!(!source_retirement_can_defer_to_supervisor(
            &transaction,
            &[],
            Some(41),
            0,
            true,
        ));
        assert!(!source_retirement_can_defer_to_supervisor(
            &transaction,
            &[],
            Some(41),
            1,
            false,
        ));

        let handoff = PreparedRuntimeHandoff {
            source_session: "source-session".to_string(),
            candidate_session: "candidate-session".to_string(),
            source_socket_dir: None,
            source_runtime_host: true,
            source_process_identity: None,
            mode: crate::runtime_adoption::BrowserAdoptionMode::CooperativeTransfer,
            committed: true,
            source_finalized: false,
            irreversible_source_revocation: false,
        };
        assert!(!source_retirement_can_defer_to_supervisor(
            &transaction,
            std::slice::from_ref(&handoff),
            Some(41),
            1,
            true,
        ));

        transaction
            .runtime_host_convergence
            .as_mut()
            .unwrap()
            .old_host
            .as_mut()
            .unwrap()
            .pid = u32::MAX;
        assert_eq!(
            finalize_without_source_backend(&transaction, &[], || {
                panic!("an absent source has no supervisor readiness dependency")
            }),
            Ok(())
        );
        assert_eq!(
            finalize_without_source_backend(&transaction, &[handoff], || Ok((Some(42), 1, true))),
            Err("runtime source ingress backend is missing before finalize".to_string())
        );
    }

    #[test]
    fn transaction_validation_accepts_the_healthy_shadow_without_presentation() {
        let root = env::temp_dir().join(format!(
            "agent-browser-upgrade-shadow-dashboard-doctor-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-new".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.old_generation_id = Some("generation-old".to_string());
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::PostCommitValidating;
        let report = serde_json::json!({
            "success": false,
            "data": {
                "issues": [
                    {"code": "workstation_upgrade_transaction_not_terminal"},
                    {"code": "dashboard_runtime_stale_or_unreadable"},
                ],
                "sessionSupervisors": {"sessions": [], "issues": []},
                "liveDashboardRuntime": {
                    "workstationUpgrade": {
                        "selectedGenerationId": "generation-new",
                        "dashboardIngress": {
                            "dashboardIngressReady": true,
                            "operatorJourneyReady": true,
                            "selectedBackend": {"generationId": "generation-new"},
                            "presentationReceipt": {
                                "dashboardDeploymentGeneration": "generation-new",
                                "state": "ready",
                                "receiptId": "presentation-ready",
                            }
                        },
                        "latestTransaction": {
                            "transactionId": transaction.transaction_id.clone(),
                            "state": "post_commit_validating",
                        }
                    }
                }
            }
        });

        assert!(install_doctor_reports_expected_upgrade_ready(
            &report,
            &transaction,
            &[]
        ));

        let mut journey_missing = report.clone();
        journey_missing["data"]["liveDashboardRuntime"]["workstationUpgrade"]["dashboardIngress"]
            ["operatorJourneyReady"] = Value::Bool(false);
        journey_missing["data"]["liveDashboardRuntime"]["workstationUpgrade"]["dashboardIngress"]
            ["presentationReceipt"] = Value::Null;
        journey_missing["data"]["issues"] = serde_json::json!([
            {"code": "workstation_upgrade_transaction_not_terminal"},
            {"code": "dashboard_operator_journey_not_ready"},
            {"code": "workstation_upgrade_readiness_not_ready"},
            {"code": "runtime_monitor_not_ready"},
        ]);
        journey_missing["data"]["runtimeMultiplicity"] = serde_json::json!({
            "selectedGenerationId": "generation-new",
            "convergenceWindow": {
                "active": true,
                "transactionId": transaction.transaction_id.clone(),
            },
            "runtimeHosts": [],
        });
        assert!(install_doctor_reports_expected_upgrade_ready(
            &journey_missing,
            &transaction,
            &[]
        ));

        let mut wrong_generation = report;
        wrong_generation["data"]["liveDashboardRuntime"]["workstationUpgrade"]
            ["dashboardIngress"]["selectedBackend"]["generationId"] =
            Value::String("another-generation".to_string());
        assert!(!install_doctor_reports_expected_upgrade_ready(
            &wrong_generation,
            &transaction,
            &[]
        ));

        let mut quiesced_older_candidate = journey_missing;
        quiesced_older_candidate["data"]["issues"] = serde_json::json!([
            {"code": "executable_drift"},
            {"code": "profile_lease_legacy_principal_unproven"},
            {"code": "runtime_monitor_not_ready"},
        ]);
        quiesced_older_candidate["data"]["liveDashboardRuntime"] =
            serde_json::json!({"workstationUpgrade": {}});
        quiesced_older_candidate["data"]["runtimeMultiplicity"] = serde_json::json!({
            "runtimeHosts": [{"generationId": "generation-new"}],
            "legacyDaemons": [],
        });
        assert!(install_doctor_reports_expected_upgrade_ready(
            &quiesced_older_candidate,
            &transaction,
            &[]
        ));
    }

    #[test]
    fn runtime_transaction_failure_classifies_only_handoff_protocol_absence() {
        let typed = serde_json::json!({"type": "unknown_command"});
        assert_eq!(
            runtime_transaction_failure_kind(Some(&typed), "", &["handoff", "prepare"]),
            RuntimeTransactionCommandFailureKind::ProtocolUnavailable
        );
        assert_eq!(
            runtime_transaction_failure_kind(
                None,
                "Unknown subcommand 'handoff'",
                &["handoff", "prepare"]
            ),
            RuntimeTransactionCommandFailureKind::ProtocolUnavailable
        );
        assert_eq!(
            runtime_transaction_failure_kind(Some(&typed), "", &["service", "resource", "list"]),
            RuntimeTransactionCommandFailureKind::CommandFailed
        );
        let runtime_failure = serde_json::json!({"type": "cdp_error"});
        assert_eq!(
            runtime_transaction_failure_kind(
                Some(&runtime_failure),
                "handoff target verification failed",
                &["handoff", "prepare"]
            ),
            RuntimeTransactionCommandFailureKind::CommandFailed
        );
        assert_eq!(
            runtime_transaction_failure_kind(
                Some(&runtime_failure),
                "runtime_owner_current_evidence_mismatch: existing profile owner does not match the preparing daemon",
                &["handoff", "prepare"]
            ),
            RuntimeTransactionCommandFailureKind::LegacyTransferredOwnerRejected
        );
        assert_eq!(
            runtime_transaction_failure_kind(
                Some(&runtime_failure),
                "runtime_owner_generation_stale: daemon is no longer the effect-capable browser owner",
                &["handoff", "prepare"]
            ),
            RuntimeTransactionCommandFailureKind::LegacyTransferredOwnerRejected
        );
        assert_eq!(
            runtime_transaction_failure_kind(
                Some(&runtime_failure),
                "runtime_owner_current_evidence_mismatch: existing profile owner does not match the preparing daemon",
                &["handoff", "resume"]
            ),
            RuntimeTransactionCommandFailureKind::CommandFailed
        );
        assert_eq!(
            runtime_transaction_failure_kind(
                Some(&runtime_failure),
                "runtime_owner_observation_only: candidate cannot issue browser effects before owner compare-and-swap",
                &["handoff", "prepare"]
            ),
            RuntimeTransactionCommandFailureKind::ObservationOnlyAlias
        );
        assert_eq!(
            runtime_transaction_failure_kind(
                Some(&runtime_failure),
                "runtime_owner_observation_only: candidate cannot issue browser effects before owner compare-and-swap",
                &["handoff", "resume"]
            ),
            RuntimeTransactionCommandFailureKind::CommandFailed
        );
        assert_eq!(
            runtime_transaction_failure_kind(
                Some(&runtime_failure),
                "Cannot prepare runtime handoff for session 'historical-alias': browser PID is unavailable",
                &["handoff", "prepare"]
            ),
            RuntimeTransactionCommandFailureKind::BrowserUnavailableAlias
        );
        assert_eq!(
            runtime_transaction_failure_kind(
                Some(&runtime_failure),
                "browser PID is unavailable",
                &["handoff", "resume"]
            ),
            RuntimeTransactionCommandFailureKind::CommandFailed
        );
    }

    #[test]
    fn runtime_handoff_prepare_replans_only_after_no_effect_stale_revision() {
        let mut attempts = 0_u8;
        let result = retry_no_effect_runtime_handoff_prepare(&["handoff", "prepare"], || {
            attempts = attempts.saturating_add(1);
            if attempts < 3 {
                Err(RuntimeTransactionCommandFailure {
                    kind: RuntimeTransactionCommandFailureKind::CommandFailed,
                    message: format!(
                        "Runtime transaction command failed for session 'fixture': service_state_stale_revision: expected={}; actual={}",
                        attempts,
                        attempts + 1
                    ),
                })
            } else {
                Ok(serde_json::json!({"success": true}))
            }
        });

        assert_eq!(result.unwrap()["success"], true);
        assert_eq!(attempts, 3);

        let mut non_prepare_attempts = 0_u8;
        let result = retry_no_effect_runtime_handoff_prepare(&["handoff", "resume"], || {
            non_prepare_attempts = non_prepare_attempts.saturating_add(1);
            Err(RuntimeTransactionCommandFailure {
                kind: RuntimeTransactionCommandFailureKind::CommandFailed,
                message: "service_state_stale_revision: expected=4; actual=5".to_string(),
            })
        });
        assert!(result.is_err());
        assert_eq!(non_prepare_attempts, 1);
    }

    #[test]
    fn runtime_handoff_prepare_stale_revision_retry_is_bounded() {
        let mut attempts = 0_u8;
        let result = retry_no_effect_runtime_handoff_prepare(&["handoff", "prepare"], || {
            attempts = attempts.saturating_add(1);
            Err(RuntimeTransactionCommandFailure {
                kind: RuntimeTransactionCommandFailureKind::CommandFailed,
                message: "service_state_stale_revision: expected=8; actual=9".to_string(),
            })
        });

        assert!(result.is_err());
        assert_eq!(attempts, 3);
    }

    #[test]
    fn shared_runtime_host_quiesce_closes_only_proven_browserless_competing_lanes() {
        let actions = std::cell::RefCell::new(Vec::new());
        let primary_sessions = std::collections::BTreeSet::from([
            "bill-soylei".to_string(),
            "accounting-primary".to_string(),
        ]);
        let closed = quiesce_browserless_shared_runtime_lanes_with(
            &primary_sessions,
            vec![
                "bill-soylei".to_string(),
                "accounting-primary".to_string(),
                "dashboard-service-backend".to_string(),
                "dashboard-service-backend".to_string(),
            ],
            |session| {
                actions.borrow_mut().push(format!("observe:{session}"));
                Ok(serde_json::json!({
                    "data": {
                        "control_plane": {
                            "browser_health": "NotStarted"
                        }
                    }
                }))
            },
            |session| {
                actions.borrow_mut().push(format!("close:{session}"));
                Ok(serde_json::json!({"success": true}))
            },
        )
        .unwrap();

        assert_eq!(closed, vec!["dashboard-service-backend"]);
        assert_eq!(
            *actions.borrow(),
            vec![
                "observe:dashboard-service-backend",
                "close:dashboard-service-backend"
            ]
        );
    }

    #[test]
    fn preserving_upgrade_quiesces_legacy_runtime_before_admission_drain() {
        let root = env::temp_dir().join(format!(
            "agent-browser-pre-drain-legacy-runtime-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state =
            crate::runtime_adoption::UpgradeTransactionState::StateMigrationValidated;
        transaction.revision = 6;
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let admission_drain_path = root.join("admission-drain.json");
        let actions = std::cell::RefCell::new(Vec::new());
        let primary_sessions = std::collections::BTreeSet::from(["bill-soylei".to_string()]);

        begin_runtime_transfer_after_quiescence_with(
            &transaction_path,
            &mut transaction,
            true,
            |_| {
                let closed = quiesce_browserless_shared_runtime_lanes_with(
                    &primary_sessions,
                    vec![
                        "bill-soylei".to_string(),
                        "dashboard-service-backend".to_string(),
                    ],
                    |session| {
                        assert!(!admission_drain_path.exists());
                        actions.borrow_mut().push(format!("status:{session}"));
                        Ok(serde_json::json!({
                            "data": {
                                "control_plane": {
                                    "browser_health": "NotStarted"
                                }
                            }
                        }))
                    },
                    |session| {
                        assert!(!admission_drain_path.exists());
                        actions.borrow_mut().push(format!("close:{session}"));
                        Ok(serde_json::json!({"success": true}))
                    },
                )?;
                assert_eq!(closed, vec!["dashboard-service-backend"]);
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(
            transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::AdmissionDraining
        );
        assert!(!admission_drain_path.exists());
        assert_eq!(
            *actions.borrow(),
            vec![
                "status:dashboard-service-backend",
                "close:dashboard-service-backend"
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_pre_drain_quiescence_leaves_preserving_upgrade_retryable() {
        let root = env::temp_dir().join(format!(
            "agent-browser-pre-drain-retryable-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state =
            crate::runtime_adoption::UpgradeTransactionState::StateMigrationValidated;
        transaction.revision = 6;
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let admission_drain_path = root.join("admission-drain.json");
        let close_count = std::cell::Cell::new(0_u8);

        let error = begin_runtime_transfer_after_quiescence_with(
            &transaction_path,
            &mut transaction,
            true,
            |_| {
                assert!(!admission_drain_path.exists());
                close_count.set(close_count.get().saturating_add(1));
                Err("runtime_host_service_state_writer_not_quiesced:before=91:after=92".to_string())
            },
        )
        .unwrap_err();

        assert_eq!(
            error,
            "runtime_host_service_state_writer_not_quiesced:before=91:after=92"
        );
        assert_eq!(close_count.get(), 1);
        assert_eq!(
            transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::StateMigrationValidated
        );
        assert_eq!(transaction.revision, 6);
        assert!(!admission_drain_path.exists());
        let persisted: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&fs::read(&transaction_path).unwrap()).unwrap();
        assert_eq!(persisted.state, transaction.state);
        assert_eq!(persisted.revision, transaction.revision);

        begin_runtime_transfer_after_quiescence_with(
            &transaction_path,
            &mut transaction,
            true,
            |_| {
                assert!(!admission_drain_path.exists());
                close_count.set(close_count.get().saturating_add(1));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::AdmissionDraining
        );
        assert!(!admission_drain_path.exists());
        assert_eq!(close_count.get(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn full_shutdown_enters_admission_drain_without_preserving_quiescence() {
        let root = env::temp_dir().join(format!(
            "agent-browser-full-shutdown-admission-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state =
            crate::runtime_adoption::UpgradeTransactionState::StateMigrationValidated;
        transaction.revision = 6;
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        let admission_drain_path = root.join("admission-drain.json");
        let quiesce_called = std::cell::Cell::new(false);

        begin_runtime_transfer_after_quiescence_with(
            &transaction_path,
            &mut transaction,
            false,
            |_| {
                quiesce_called.set(true);
                Ok(())
            },
        )
        .unwrap();

        assert!(!quiesce_called.get());
        assert_eq!(
            transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::AdmissionDraining
        );
        assert!(!admission_drain_path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pre_drain_quiescence_is_limited_to_nonisolated_cooperative_transfer() {
        let root = env::temp_dir().join(format!(
            "agent-browser-pre-drain-scope-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );

        assert!(!pre_drain_quiescence_required(&transaction, false, false));
        transaction
            .runtime_migrations
            .push(crate::runtime_adoption::RuntimeMigrationRecord {
                logical_browser_id: "session:bill-soylei".to_string(),
                session_names: vec!["bill-soylei".to_string()],
                profile_identity_digest: "profile-digest".to_string(),
                classification:
                    crate::runtime_adoption::RuntimeClassification::CooperativeLiveOwner,
                disposition: crate::runtime_adoption::RuntimeDisposition::CooperativeTransfer,
                adoption_receipt_id: None,
                reason_codes: Vec::new(),
            });
        assert!(pre_drain_quiescence_required(&transaction, false, false));
        assert!(!pre_drain_quiescence_required(&transaction, true, false));
        assert!(!pre_drain_quiescence_required(&transaction, false, true));
    }

    #[test]
    fn pre_drain_quiescence_rejects_changed_runtime_host_socket() {
        assert!(require_runtime_host_quiesce_source_socket(
            Path::new("/run/user/1000/agent-browser/runtime-hosts/selected"),
            Path::new("/run/user/1000/agent-browser/runtime-hosts/selected"),
        )
        .is_ok());
        assert_eq!(
            require_runtime_host_quiesce_source_socket(
                Path::new("/run/user/1000/agent-browser/runtime-hosts/selected"),
                Path::new("/run/user/1000/agent-browser/runtime-hosts/replacement"),
            )
            .unwrap_err(),
            "runtime_host_quiesce_source_socket_changed"
        );
    }

    #[test]
    fn shared_runtime_host_quiesce_ignores_a_legacy_marker() {
        let root = env::temp_dir().join(format!("quiesce-legacy-marker-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("admission-drain.json");
        fs::write(&path, "invalid-json").unwrap();
        let primary_sessions = std::collections::BTreeSet::new();
        assert!(quiesce_browserless_shared_runtime_lanes(
            Path::new("/not-invoked"),
            &primary_sessions,
            &root
        )
        .unwrap()
        .is_empty());
        assert_eq!(fs::read_to_string(path).unwrap(), "invalid-json");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shared_runtime_host_quiesce_fails_closed_for_another_browser_bearing_lane() {
        let mut close_attempted = false;
        let primary_sessions = std::collections::BTreeSet::from(["bill-soylei".to_string()]);
        let error = quiesce_browserless_shared_runtime_lanes_with(
            &primary_sessions,
            vec!["other-browser".to_string()],
            |_| {
                Ok(serde_json::json!({
                    "data": {
                        "control_plane": {
                            "browser_health": "Ready"
                        }
                    }
                }))
            },
            |_| {
                close_attempted = true;
                Ok(serde_json::json!({"success": true}))
            },
        )
        .unwrap_err();

        assert_eq!(
            error,
            "runtime_host_competing_lane_not_browserless:other-browser:Ready"
        );
        assert!(!close_attempted);
    }

    #[test]
    fn shared_runtime_host_quiesce_requires_exact_worker_health_evidence() {
        let primary_sessions = std::collections::BTreeSet::from(["bill-soylei".to_string()]);
        let error = quiesce_browserless_shared_runtime_lanes_with(
            &primary_sessions,
            vec!["unproven-lane".to_string()],
            |_| Ok(serde_json::json!({"data": {}})),
            |_| Ok(serde_json::json!({"success": true})),
        )
        .unwrap_err();

        assert_eq!(
            error,
            "runtime_host_competing_lane_browser_health_unavailable:unproven-lane"
        );
    }

    #[test]
    fn shared_runtime_host_quiesce_requires_a_stable_revision_window() {
        let mut observations = vec![91_u64, 91_u64].into_iter();
        let revision =
            require_stable_service_state_revision_with(|| Ok(observations.next().unwrap()), || {})
                .unwrap();
        assert_eq!(revision, 91);

        let mut observations = vec![91_u64, 92_u64].into_iter();
        let error =
            require_stable_service_state_revision_with(|| Ok(observations.next().unwrap()), || {})
                .unwrap_err();
        assert_eq!(
            error,
            "runtime_host_service_state_writer_not_quiesced:before=91:after=92"
        );
    }

    #[test]
    fn only_an_exact_transferred_owner_can_use_legacy_prepare_rejection_fallback() {
        use crate::native::service_model::ServiceState;
        use crate::runtime_adoption::{
            RuntimeClassification, RuntimeDisposition, RuntimeMigrationRecord,
        };
        use crate::runtime_owner_transfer::{ProfileOwner, ProfileOwnerState};

        let migration = RuntimeMigrationRecord {
            logical_browser_id: "session:logical-browser".to_string(),
            session_names: vec!["logical-browser".to_string()],
            profile_identity_digest: "profile-digest".to_string(),
            classification: RuntimeClassification::CooperativeLiveOwner,
            disposition: RuntimeDisposition::CooperativeTransfer,
            adoption_receipt_id: None,
            reason_codes: Vec::new(),
        };
        let owner = ProfileOwner {
            owner_id: "owner-transfer-issued".to_string(),
            profile_identity_digest: migration.profile_identity_digest.clone(),
            state: ProfileOwnerState::Ready,
            owner_generation: 2,
            browser_id: migration.logical_browser_id.clone(),
            daemon_session_route: "handoff-candidate".to_string(),
            process_instance_digest: "process-digest".to_string(),
            browser_family: "chrome".to_string(),
            cdp_endpoint_identity_digest: "cdp-digest".to_string(),
            target_set_digest: "targets-digest".to_string(),
            pending_transfer: None,
            last_transition: None,
        };
        let mut service_state = ServiceState::default();
        crate::runtime_owner_transfer::edit_registry_fixture(
            &mut service_state.runtime_owner_registry,
        )
        .owner_records
        .insert(migration.profile_identity_digest.clone(), owner.clone());

        assert!(legacy_transferred_owner_prepare_rejection_can_fallback(
            &service_state,
            &migration,
            "handoff-candidate",
            false,
        ));
        assert!(!legacy_transferred_owner_prepare_rejection_can_fallback(
            &service_state,
            &migration,
            "different-route",
            false,
        ));

        let mut generation_one_state = service_state;
        crate::runtime_owner_transfer::edit_registry_fixture(
            &mut generation_one_state.runtime_owner_registry,
        )
        .owner_records
        .get_mut(&migration.profile_identity_digest)
        .unwrap()
        .owner_generation = 1;
        assert!(!legacy_transferred_owner_prepare_rejection_can_fallback(
            &generation_one_state,
            &migration,
            "handoff-candidate",
            false,
        ));
        assert!(legacy_transferred_owner_prepare_rejection_can_fallback(
            &generation_one_state,
            &migration,
            "handoff-candidate",
            true,
        ));
        crate::runtime_owner_transfer::edit_registry_fixture(
            &mut generation_one_state.runtime_owner_registry,
        )
        .lifecycle_rows
        .insert(
            migration.logical_browser_id.clone(),
            crate::runtime_owner_transfer::RuntimeLifecycleRecord::default(),
        );
        assert!(!legacy_transferred_owner_prepare_rejection_can_fallback(
            &generation_one_state,
            &migration,
            "handoff-candidate",
            true,
        ));

        let mut same_route_state = ServiceState::default();
        let mut same_route_owner = owner.clone();
        same_route_owner.owner_generation = 5;
        same_route_owner.browser_id = migration.logical_browser_id.clone();
        same_route_owner.daemon_session_route = "logical-browser".to_string();
        crate::runtime_owner_transfer::edit_registry_fixture(
            &mut same_route_state.runtime_owner_registry,
        )
        .owner_records
        .insert(migration.profile_identity_digest.clone(), same_route_owner);
        assert!(legacy_transferred_owner_prepare_rejection_can_fallback(
            &same_route_state,
            &migration,
            "logical-browser",
            false,
        ));

        let reversed_migration = RuntimeMigrationRecord {
            logical_browser_id: "session:logical-browser".to_string(),
            session_names: vec!["logical-browser".to_string()],
            profile_identity_digest: "1".repeat(64),
            classification: RuntimeClassification::CooperativeLiveOwner,
            disposition: RuntimeDisposition::CooperativeTransfer,
            adoption_receipt_id: None,
            reason_codes: Vec::new(),
        };
        let mut reversed_registry = crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
            crate::runtime_owner_transfer::ProfileOwner {
                owner_id: "owner-old".to_string(),
                profile_identity_digest: reversed_migration.profile_identity_digest.clone(),
                state: ProfileOwnerState::Ready,
                owner_generation: 7,
                browser_id: "session:logical-browser".to_string(),
                daemon_session_route: "logical-browser".to_string(),
                process_instance_digest: "2".repeat(64),
                browser_family: "chrome".to_string(),
                cdp_endpoint_identity_digest: "3".repeat(64),
                target_set_digest: "4".repeat(64),
                pending_transfer: None,
                last_transition: None,
            },
        );
        let request = crate::runtime_owner_transfer::OwnerTransferRequest {
            mode: crate::runtime_adoption::BrowserAdoptionMode::CooperativeTransfer,
            logical_browser_id: reversed_migration.logical_browser_id.clone(),
            profile_identity_digest: reversed_migration.profile_identity_digest.clone(),
            expected_owner_id: Some("owner-old".to_string()),
            expected_owner_generation: 7,
            candidate_owner_id: "owner-new".to_string(),
            candidate_daemon_session_route: "candidate".to_string(),
            process_instance_digest: "2".repeat(64),
            browser_family: "chrome".to_string(),
            cdp_endpoint_identity_digest: "3".repeat(64),
            target_set_digest: "4".repeat(64),
            selected_target_identity_digest: "5".repeat(64),
            transfer_nonce_digest: "6".repeat(64),
        };
        let proposal = reversed_registry.begin_transfer(request.clone()).unwrap();
        reversed_registry
            .commit_candidate(
                crate::runtime_owner_transfer::CandidateOwnerAttachment::from_request(
                    &request,
                    proposal.candidate_owner_generation,
                ),
            )
            .unwrap();
        reversed_registry
            .reverse_transfer(crate::runtime_owner_transfer::ReverseOwnerTransferRequest {
                profile_identity_digest: reversed_migration.profile_identity_digest.clone(),
                expected_candidate_owner_id: "owner-new".to_string(),
                expected_candidate_owner_generation: proposal.candidate_owner_generation,
                transfer_nonce_digest: "6".repeat(64),
                reverse_nonce_digest: "7".repeat(64),
            })
            .unwrap();
        let mut reversed_state = ServiceState::default();
        reversed_state.runtime_owner_registry = reversed_registry;
        assert!(legacy_transferred_owner_prepare_rejection_can_fallback(
            &reversed_state,
            &reversed_migration,
            "logical-browser",
            false,
        ));
    }

    #[test]
    fn ownerless_bootstrap_requires_legacy_v1_and_explicit_census_reason() {
        let mut migration = runtime_migration("session:legacy-ownerless");
        migration.classification =
            crate::runtime_adoption::RuntimeClassification::CooperativeLiveOwner;
        migration.disposition = crate::runtime_adoption::RuntimeDisposition::CooperativeTransfer;
        migration.reason_codes = vec!["cooperative_owner_registration_required".to_string()];

        assert!(legacy_ownerless_orphan_bootstrap_allowed(
            &migration, false, true
        ));
        assert!(!legacy_ownerless_orphan_bootstrap_allowed(
            &migration, false, false
        ));
        assert!(!legacy_ownerless_orphan_bootstrap_allowed(
            &migration, true, true
        ));
        migration.reason_codes = vec!["cooperative_owner_verified".to_string()];
        assert!(!legacy_ownerless_orphan_bootstrap_allowed(
            &migration, false, true
        ));
    }

    #[test]
    fn legacy_prepare_payload_distinguishes_browserless_aliases_from_retained_browsers() {
        let browserless = serde_json::json!({
            "success": true,
            "data": {"prepared": false, "browserPresent": false, "sessionName": "alias"}
        });
        assert_eq!(
            runtime_handoff_prepare_response_kind(&browserless),
            RuntimeHandoffPrepareResponseKind::NoBrowser
        );

        let legacy = serde_json::json!({
            "success": true,
            "data": {"prepared": true, "browserPresent": true, "sessionName": "legacy"}
        });
        assert_eq!(
            runtime_handoff_prepare_response_kind(&legacy),
            RuntimeHandoffPrepareResponseKind::LegacyBrowser
        );

        let cooperative = serde_json::json!({
            "success": true,
            "data": {
                "prepared": true,
                "browserPresent": true,
                "sessionName": "current",
                "candidateSessionName": "candidate"
            }
        });
        assert_eq!(
            runtime_handoff_prepare_response_kind(&cooperative),
            RuntimeHandoffPrepareResponseKind::Cooperative
        );
    }

    #[test]
    fn legacy_browser_alias_candidates_include_all_sessions_bound_to_the_logical_browser() {
        use crate::native::service_model::{BrowserSession, ServiceState};

        let mut service_state = ServiceState::default();
        for session_id in ["p116-beta", "p116-beta-daemon"] {
            service_state.sessions.insert(
                session_id.to_string(),
                BrowserSession {
                    id: session_id.to_string(),
                    browser_ids: vec!["session:p116-beta".to_string()],
                    ..BrowserSession::default()
                },
            );
        }

        assert_eq!(
            alternate_runtime_source_sessions(&service_state, "session:p116-beta", "p116-beta",),
            vec!["p116-beta-daemon".to_string()]
        );
    }

    #[test]
    fn runtime_handoff_prepare_retires_browserless_alias_after_selecting_primary() {
        let candidates = vec!["primary".to_string(), "historical-alias".to_string()];
        let mut prepared_sessions = Vec::new();
        let mut retired_sessions = Vec::new();

        let (selected_session, payload, retired_aliases) = prepare_runtime_handoff_candidates(
            "session:logical-browser",
            "primary",
            candidates,
            |session| {
                prepared_sessions.push(session.to_string());
                Ok(if session == "primary" {
                    serde_json::json!({
                        "data": {
                            "prepared": true,
                            "browserPresent": true,
                            "candidateSessionName": "candidate"
                        }
                    })
                } else {
                    serde_json::json!({
                        "data": {"prepared": false, "browserPresent": false}
                    })
                })
            },
            |session| {
                retired_sessions.push(session.to_string());
                Ok(())
            },
        )
        .expect("one browser-bearing session should be selected");

        assert_eq!(selected_session, "primary");
        assert_eq!(
            payload.pointer("/data/candidateSessionName"),
            Some(&serde_json::json!("candidate"))
        );
        assert_eq!(prepared_sessions, vec!["primary", "historical-alias"]);
        assert_eq!(retired_sessions, vec!["historical-alias"]);
        assert_eq!(retired_aliases, vec!["historical-alias"]);
    }

    #[test]
    fn runtime_handoff_prepare_retires_legacy_browser_unavailable_alias_after_owner_selection() {
        let candidates = vec![
            "current-owner-route".to_string(),
            "historical-alias".to_string(),
        ];
        let mut retired_sessions = Vec::new();

        let (selected_session, _, retired_aliases) = prepare_runtime_handoff_candidates(
            "session:last30days-facebook--last30days-facebook",
            "current-owner-route",
            candidates,
            |session| {
                if session == "current-owner-route" {
                    Ok(serde_json::json!({
                        "data": {
                            "prepared": true,
                            "browserPresent": true,
                            "candidateSessionName": "candidate"
                        }
                    }))
                } else {
                    Err(RuntimeTransactionCommandFailure {
                        kind: RuntimeTransactionCommandFailureKind::BrowserUnavailableAlias,
                        message: "Cannot prepare runtime handoff: browser PID is unavailable"
                            .to_string(),
                    })
                }
            },
            |session| {
                retired_sessions.push(session.to_string());
                Ok(())
            },
        )
        .expect("the current owner route must supersede a browserless historical alias");

        assert_eq!(selected_session, "current-owner-route");
        assert_eq!(retired_sessions, vec!["historical-alias"]);
        assert_eq!(retired_aliases, vec!["historical-alias"]);
    }

    #[test]
    fn runtime_handoff_prepare_rejects_browser_unavailable_primary() {
        let (_, error) = prepare_runtime_handoff_candidates(
            "session:logical-browser",
            "owner-route",
            vec!["owner-route".to_string()],
            |_| {
                Err(RuntimeTransactionCommandFailure {
                    kind: RuntimeTransactionCommandFailureKind::BrowserUnavailableAlias,
                    message: "browser PID is unavailable".to_string(),
                })
            },
            |_| Ok(()),
        )
        .expect_err("the authoritative source route must have a browser PID");

        assert_eq!(
            error.kind,
            RuntimeTransactionCommandFailureKind::BrowserUnavailableAlias
        );
    }

    #[test]
    fn runtime_handoff_prepare_reports_all_browserless_sources_as_unavailable() {
        let (_, error) = prepare_runtime_handoff_candidates(
            "session:logical-browser",
            "owner-route",
            vec!["owner-route".to_string()],
            |_| {
                Ok(serde_json::json!({
                    "data": {
                        "prepared": false,
                        "browserPresent": false
                    }
                }))
            },
            |_| Ok(()),
        )
        .expect_err("a browserless source must be reported as unavailable");

        assert_eq!(
            error.kind,
            RuntimeTransactionCommandFailureKind::BrowserUnavailableAlias
        );
        assert!(runtime_handoff_source_disappeared(&error));
    }

    #[test]
    fn runtime_handoff_prepare_rejects_second_browser_bearing_alias() {
        let candidates = vec!["primary".to_string(), "conflicting-alias".to_string()];

        let (_, error) = prepare_runtime_handoff_candidates(
            "session:logical-browser",
            "primary",
            candidates,
            |session| {
                Ok(serde_json::json!({
                    "data": {
                        "prepared": true,
                        "browserPresent": true,
                        "candidateSessionName": format!("candidate-{session}")
                    }
                }))
            },
            |_| Ok(()),
        )
        .expect_err("multiple browser-bearing aliases must fail closed");

        assert_eq!(
            error.message,
            "runtime_handoff_alternate_browser_conflict:session:logical-browser:primary:conflicting-alias"
        );
    }

    #[test]
    fn runtime_handoff_prepare_retires_observation_only_alias_after_owner_selection() {
        let candidates = vec!["owner-route".to_string(), "stale-alias".to_string()];
        let mut retired_sessions = Vec::new();

        let (selected_session, _, retired_aliases) = prepare_runtime_handoff_candidates(
            "session:logical-browser",
            "owner-route",
            candidates,
            |session| {
                if session == "owner-route" {
                    Ok(serde_json::json!({
                        "data": {
                            "prepared": true,
                            "browserPresent": true,
                            "candidateSessionName": "candidate"
                        }
                    }))
                } else {
                    Err(RuntimeTransactionCommandFailure {
                        kind: RuntimeTransactionCommandFailureKind::ObservationOnlyAlias,
                        message: "runtime_owner_observation_only".to_string(),
                    })
                }
            },
            |session| {
                retired_sessions.push(session.to_string());
                Ok(())
            },
        )
        .expect("an observation-only non-owner alias should be retired");

        assert_eq!(selected_session, "owner-route");
        assert_eq!(retired_sessions, vec!["stale-alias"]);
        assert_eq!(retired_aliases, vec!["stale-alias"]);
    }

    #[test]
    fn runtime_handoff_prepare_retires_rejected_transferred_alias_after_owner_selection() {
        let candidates = vec!["owner-route".to_string(), "transferred-alias".to_string()];
        let mut retired_sessions = Vec::new();

        let (selected_session, _, retired_aliases) = prepare_runtime_handoff_candidates(
            "session:logical-browser",
            "owner-route",
            candidates,
            |session| {
                if session == "owner-route" {
                    Ok(serde_json::json!({
                        "data": {
                            "prepared": true,
                            "browserPresent": true,
                            "candidateSessionName": "candidate"
                        }
                    }))
                } else {
                    Err(RuntimeTransactionCommandFailure {
                        kind: RuntimeTransactionCommandFailureKind::LegacyTransferredOwnerRejected,
                        message: "runtime_owner_current_evidence_mismatch".to_string(),
                    })
                }
            },
            |session| {
                retired_sessions.push(session.to_string());
                Ok(())
            },
        )
        .expect("a rejected non-owner transfer alias should be retired");

        assert_eq!(selected_session, "owner-route");
        assert_eq!(retired_sessions, vec!["transferred-alias"]);
        assert_eq!(retired_aliases, vec!["transferred-alias"]);
    }

    #[test]
    fn runtime_handoff_prepare_rejects_observation_only_primary() {
        let (_, error) = prepare_runtime_handoff_candidates(
            "session:logical-browser",
            "owner-route",
            vec!["owner-route".to_string()],
            |_| {
                Err(RuntimeTransactionCommandFailure {
                    kind: RuntimeTransactionCommandFailureKind::ObservationOnlyAlias,
                    message: "runtime_owner_observation_only".to_string(),
                })
            },
            |_| Ok(()),
        )
        .expect_err("the authoritative source route must remain effect-capable");

        assert_eq!(
            error.kind,
            RuntimeTransactionCommandFailureKind::ObservationOnlyAlias
        );
    }

    #[test]
    fn orphan_handoffs_skip_source_finalize_and_legacy_revocation_requires_recovery() {
        use crate::runtime_adoption::BrowserAdoptionMode;

        let cooperative = PreparedRuntimeHandoff {
            source_session: "source".to_string(),
            candidate_session: "candidate".to_string(),
            source_socket_dir: None,
            source_runtime_host: false,
            source_process_identity: None,
            mode: BrowserAdoptionMode::CooperativeTransfer,
            committed: true,
            source_finalized: false,
            irreversible_source_revocation: false,
        };
        assert!(cooperative.should_finalize_source());
        assert!(!cooperative.rollback_requires_operator_recovery());

        let finalized = PreparedRuntimeHandoff {
            source_finalized: true,
            ..cooperative
        };
        assert!(finalized.rollback_requires_operator_recovery());

        let orphan = PreparedRuntimeHandoff {
            mode: BrowserAdoptionMode::OrphanAdoption,
            source_finalized: false,
            ..finalized
        };
        assert!(!orphan.should_finalize_source());
        assert!(!orphan.rollback_requires_operator_recovery());

        let legacy = PreparedRuntimeHandoff {
            irreversible_source_revocation: true,
            ..orphan
        };
        assert!(!legacy.should_finalize_source());
        assert!(legacy.rollback_requires_operator_recovery());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn legacy_daemon_revocation_kills_only_the_exact_recorded_process() {
        let root = env::temp_dir().join(format!(
            "agent-browser-legacy-daemon-revocation-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        let old_binary = root.join("old-agent-browser");
        let wrong_binary = root.join("wrong-agent-browser");
        let browser_binary = root.join("retained-browser");
        fs::copy("/bin/sleep", &old_binary).unwrap();
        fs::copy("/bin/true", &wrong_binary).unwrap();
        fs::copy("/bin/sleep", &browser_binary).unwrap();

        let mut daemon = Command::new(&old_binary).arg("30").spawn().unwrap();
        let daemon_identity = (0..50)
            .find_map(|_| {
                let identity = crate::process_identity::capture_process_identity(
                    daemon.id(),
                    Some(&old_binary),
                    None,
                );
                if identity.is_none() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                identity
            })
            .expect("copied daemon fixture should reach its expected executable identity");
        let mut browser = Command::new(&browser_binary).arg("30").spawn().unwrap();

        let mut source_authority_unavailable = false;
        let wrong_hashes =
            std::collections::BTreeSet::from([workstation_file_sha256(&wrong_binary).unwrap()]);
        let mismatch = revoke_verified_legacy_daemon_process(
            &daemon_identity,
            &wrong_hashes,
            std::time::Duration::from_secs(1),
            &mut source_authority_unavailable,
        )
        .unwrap_err();
        assert_eq!(mismatch, "legacy_daemon_executable_provenance_mismatch");
        assert!(!source_authority_unavailable);
        assert!(daemon.try_wait().unwrap().is_none());
        assert!(browser.try_wait().unwrap().is_none());

        let authorized_hashes =
            std::collections::BTreeSet::from([workstation_file_sha256(&old_binary).unwrap()]);
        revoke_verified_legacy_daemon_process(
            &daemon_identity,
            &authorized_hashes,
            std::time::Duration::from_secs(2),
            &mut source_authority_unavailable,
        )
        .unwrap();
        assert!(source_authority_unavailable);
        assert!(daemon.wait().unwrap().code().is_none());
        assert!(browser.try_wait().unwrap().is_none());

        browser.kill().unwrap();
        browser.wait().unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn identityless_legacy_daemon_can_be_registry_fenced_only_when_unreachable() {
        let missing = |_session: &str| {
            Err::<crate::process_identity::RecordedProcessIdentity, _>(
                "daemon process identity is unavailable".to_string(),
            )
        };

        assert!(
            legacy_daemon_identity_for_revocation("stale-lane", missing, |_| false)
                .unwrap()
                .is_none()
        );

        let error =
            legacy_daemon_identity_for_revocation("live-lane", missing, |_| true).unwrap_err();
        assert!(error.starts_with("legacy_daemon_identity_unavailable_while_reachable:live-lane:"));
    }

    #[test]
    fn retained_generation_hash_authorizes_an_identical_daemon_binary_copy() {
        let root = env::temp_dir().join(format!(
            "agent-browser-retained-generation-provenance-{}",
            uuid::Uuid::new_v4()
        ));
        let generations_dir = root.join("generations");
        let generation_id = "generation-a";
        let generation = generations_dir.join(generation_id);
        let binary = generation.join("bin/agent-browser");
        let copied_binary = root.join("workspace-agent-browser");
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::copy("/bin/true", &binary).unwrap();
        fs::copy(&binary, &copied_binary).unwrap();
        let binary_sha256 = workstation_file_sha256(&binary).unwrap();
        fs::write(
            generation.join("generation.json"),
            serde_json::to_vec(&serde_json::json!({
                "schemaVersion": "agent-browser.runtime-generation.v1",
                "generationId": generation_id,
                "binarySha256": binary_sha256,
            }))
            .unwrap(),
        )
        .unwrap();
        seal_generation_tree(&generation).unwrap();

        let hashes = authorized_runtime_generation_binary_hashes(&generations_dir).unwrap();
        assert!(hashes.contains(&workstation_file_sha256(&copied_binary).unwrap()));

        remove_generation_tree(&generation).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn install_transactions_list_and_inspect_are_exact_and_read_only() {
        let root = env::temp_dir().join(format!(
            "agent-browser-install-transactions-read-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.runtime_census_digest = Some("c".repeat(64));
        let path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&path, &transaction).unwrap();
        let before = fs::read(&path).unwrap();

        let listed = list_install_transactions(&root).unwrap();
        assert_eq!(listed["count"], 1);
        assert_eq!(
            listed["transactions"][0]["transactionId"],
            transaction.transaction_id
        );
        assert_eq!(
            listed["transactions"][0]["safeActions"],
            serde_json::json!(["inspect", "rollback"])
        );
        assert_eq!(
            listed["transactions"][0]["runtimeCensusDigest"],
            "c".repeat(64)
        );
        let inspected = inspect_install_transaction(&root, &transaction.transaction_id).unwrap();
        assert_eq!(inspected["revision"], 0);
        assert_eq!(inspected["state"], "planned");
        assert_eq!(inspected["nextSafeAction"], "rollback");
        assert_eq!(inspected["runtimeCensusDigest"], "c".repeat(64));
        assert_eq!(fs::read(&path).unwrap(), before);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn service_state_migration_commit_and_rollback_preserve_exact_original_bytes() {
        let root = env::temp_dir().join(format!(
            "agent-browser-install-state-migration-{}",
            uuid::Uuid::new_v4()
        ));
        let state_path = root.join(".agent-browser/service/state.json");
        fs::create_dir_all(state_path.parent().unwrap()).unwrap();
        let original = br#"{
  "profiles": {
    "fedex": { "id": "fedex", "name": "FedEx" }
  }
}
"#;
        fs::write(&state_path, original).unwrap();
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::CensusStable;
        transaction.runtime_census_digest = Some("census-stable".to_string());
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();

        prepare_service_state_migration_transaction(&root, &transaction_path, &mut transaction)
            .unwrap();
        assert_eq!(
            transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::StateMigrationValidated
        );
        assert_eq!(fs::read(&state_path).unwrap(), original);
        let migration = transaction.service_state_migration.as_ref().unwrap();
        assert!(migration.summary["protectedRecordRemovals"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(migration.contamination_report["defaultEffect"], "none");
        assert!(Path::new(migration.backup_locator.as_deref().unwrap()).is_file());
        assert!(!Path::new(migration.receipt_path.as_deref().unwrap()).exists());
        commit_prepared_service_state_migration(&mut transaction).unwrap();
        let committed: Value = serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
        assert_eq!(
            committed["schemaVersion"],
            crate::native::service_state_migration::SERVICE_STATE_SCHEMA_VERSION
        );
        let receipt_path = transaction
            .service_state_migration
            .as_ref()
            .unwrap()
            .receipt_path
            .clone()
            .unwrap();
        let committed_receipt: Value =
            serde_json::from_slice(&fs::read(&receipt_path).unwrap()).unwrap();
        assert_eq!(committed_receipt["terminalResult"], "committed");
        assert_eq!(
            committed_receipt["backupLocator"].as_str(),
            transaction
                .service_state_migration
                .as_ref()
                .unwrap()
                .backup_locator
                .as_deref()
        );

        restore_service_state_migration_record(
            transaction.service_state_migration.as_mut().unwrap(),
        )
        .unwrap();
        assert_eq!(fs::read(&state_path).unwrap(), original);
        let rollback_receipt: Value =
            serde_json::from_slice(&fs::read(&receipt_path).unwrap()).unwrap();
        assert_eq!(rollback_receipt["terminalResult"], "rolled_back");

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workstation_migration_preview_is_source_free_and_read_only() {
        let root = env::temp_dir().join(format!(
            "agent-browser-install-migration-preview-{}",
            uuid::Uuid::new_v4()
        ));
        let state_path = root.join(".agent-browser/service/state.json");
        fs::create_dir_all(state_path.parent().unwrap()).unwrap();
        let original = br#"{
  "browsers": {
    "browser-cdp": {"id": "browser-cdp"}
  },
  "futureActionRecords": {
    "future": {"actionType": "future_exact_repair"}
  }
}
"#;
        fs::write(&state_path, original).unwrap();

        let preview = workstation_service_state_migration_preview(&root);
        assert_eq!(preview["mutation"], false);
        assert_eq!(preview["backupCreated"], false);
        assert_eq!(preview["contaminationReport"]["defaultEffect"], "none");
        assert_eq!(
            preview["summary"]["unknownTopLevelFieldsPreserved"],
            serde_json::json!(["futureActionRecords"])
        );
        assert_eq!(fs::read(&state_path).unwrap(), original);
        assert!(!root
            .join(".agent-browser/runtime-adoption/transaction-artifacts")
            .exists());

        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sqlite_installation_preview_and_upgrade_leave_selected_state_intact() {
        use crate::native::service_store::{LockedServiceStateRepository, ServiceStateRepository};
        let root = env::temp_dir().join(format!("sqlite-install-{}", uuid::Uuid::new_v4()));
        let path = root.join(".agent-browser/service/state.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let repository = LockedServiceStateRepository::for_installation(path.clone()).unwrap();
        let db = path.join("service.sqlite3");
        let before = fs::read(&db).unwrap();
        let preview = workstation_service_state_migration_preview(&root);
        assert_eq!(preview["mutation"], false, "{preview}");
        assert_eq!(
            workstation_state_schema_compatibility(&root)["compatible"],
            true
        );
        assert_eq!(fs::read(&db).unwrap(), before);
        let mut transaction = new_upgrade_transaction(
            &install_paths(&root),
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::CensusStable;
        transaction.runtime_census_digest = Some("census-stable".to_string());
        let receipt = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&receipt, &transaction).unwrap();
        prepare_service_state_migration_transaction(&root, &receipt, &mut transaction).unwrap();
        repository
            .mutate(|state| {
                state
                    .unknown_fields
                    .insert("later".into(), serde_json::json!(true));
                Ok(())
            })
            .unwrap();
        commit_prepared_service_state_migration(&mut transaction).unwrap();
        restore_service_state_migration_record(
            transaction.service_state_migration.as_mut().unwrap(),
        )
        .unwrap();
        assert_eq!(
            repository.load_snapshot().unwrap().unknown_fields["later"],
            true
        );
        assert!(db.is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn no_change_service_state_migration_preserves_live_acceptance_updates() {
        let root = env::temp_dir().join(format!(
            "agent-browser-install-state-no-change-{}",
            uuid::Uuid::new_v4()
        ));
        let state_path = root.join(".agent-browser/service/state.json");
        fs::create_dir_all(state_path.parent().unwrap()).unwrap();
        let original = serde_json::to_vec_pretty(&serde_json::json!({
            "schemaVersion": crate::native::service_state_migration::SERVICE_STATE_SCHEMA_VERSION,
            "profileLeaseSchemaVersion": "agent-browser.profile-lease.v1",
        }))
        .unwrap();
        fs::write(&state_path, &original).unwrap();
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::CensusStable;
        transaction.runtime_census_digest = Some("census-stable".to_string());
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();

        prepare_service_state_migration_transaction(&root, &transaction_path, &mut transaction)
            .unwrap();
        assert_eq!(
            transaction.service_state_migration.as_ref().unwrap().status,
            "staged_validated_no_change"
        );
        let live_acceptance_update = serde_json::to_vec_pretty(&serde_json::json!({
            "schemaVersion": crate::native::service_state_migration::SERVICE_STATE_SCHEMA_VERSION,
            "profileLeaseSchemaVersion": "agent-browser.profile-lease.v1",
            "events": [{"kind": "candidate_presentation_ready"}],
        }))
        .unwrap();
        fs::write(&state_path, &live_acceptance_update).unwrap();

        commit_prepared_service_state_migration(&mut transaction).unwrap();
        assert_eq!(fs::read(&state_path).unwrap(), live_acceptance_update);
        restore_service_state_migration_record(
            transaction.service_state_migration.as_mut().unwrap(),
        )
        .unwrap();
        assert_eq!(fs::read(&state_path).unwrap(), live_acceptance_update);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn post_commit_migration_failure_restores_exact_original_bytes() {
        let root = env::temp_dir().join(format!(
            "agent-browser-install-state-migration-fault-{}",
            uuid::Uuid::new_v4()
        ));
        let state_path = root.join(".agent-browser/service/state.json");
        fs::create_dir_all(state_path.parent().unwrap()).unwrap();
        let original = b"{}\n";
        fs::write(&state_path, original).unwrap();
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::CensusStable;
        transaction.runtime_census_digest = Some("census-stable".to_string());
        let transaction_path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&transaction_path, &transaction).unwrap();
        prepare_service_state_migration_transaction(&root, &transaction_path, &mut transaction)
            .unwrap();
        let guard = EnvGuard::new(&["AGENT_BROWSER_WORKSTATION_FAIL_AFTER"]);
        guard.set(
            "AGENT_BROWSER_WORKSTATION_FAIL_AFTER",
            "state-migration-after-commit",
        );

        assert!(commit_prepared_service_state_migration(&mut transaction)
            .unwrap_err()
            .contains("state-migration-after-commit"));
        assert_eq!(fs::read(&state_path).unwrap(), original);
        assert!(
            !transaction
                .service_state_migration
                .as_ref()
                .unwrap()
                .committed
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn payload_preparation_orders_candidate_census_and_migration_phases() {
        let root = env::temp_dir().join(format!(
            "agent-browser-payload-migration-order-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4848,
            guacamole_port: 8092,
        };

        let prepared = prepare_payload_transaction(&root, &paths, &args, true).unwrap();
        assert_eq!(
            prepared.transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::StateMigrationValidated
        );
        let checkpoints = prepared
            .transaction
            .checkpoints
            .iter()
            .map(|checkpoint| checkpoint.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            checkpoints,
            vec![
                "transaction_planned",
                "candidate_staged",
                "candidate_preflight_ready",
                "census_stable",
                "state_snapshot_created",
                "state_migration_staged",
                "state_migration_validated",
            ]
        );

        remove_generation_tree(&root).unwrap();
    }

    #[test]
    fn guarded_install_transaction_rollback_and_close_are_exact() {
        let root = env::temp_dir().join(format!(
            "agent-browser-guarded-install-transaction-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        let path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&path, &transaction).unwrap();
        let guard = InstallTransactionMutationGuard {
            transaction_id: transaction.transaction_id.clone(),
            expected_revision: 0,
            candidate_generation_id: transaction.candidate_generation_id.clone(),
            census_digest: None,
        };

        let rollback = rollback_install_transaction(&root, &guard).unwrap();
        assert_eq!(rollback["changed"], true);
        assert_eq!(
            rollback
                .pointer("/transaction/state")
                .and_then(Value::as_str),
            Some("rolled_back_before_commit")
        );
        assert_eq!(
            load_guarded_install_transaction(&root, &guard).unwrap_err(),
            "install_transaction_compare_and_swap_rejected"
        );

        transaction = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let close_guard = InstallTransactionMutationGuard {
            transaction_id: transaction.transaction_id.clone(),
            expected_revision: transaction.revision,
            candidate_generation_id: transaction.candidate_generation_id.clone(),
            census_digest: None,
        };
        let close = close_install_transaction(&root, &close_guard).unwrap();
        assert_eq!(close["changed"], true);
        assert_eq!(
            close.pointer("/transaction/state").and_then(Value::as_str),
            Some("failed_preserved_old_generation")
        );
        let persisted: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            persisted.terminal_result.as_deref(),
            Some("old_generation_preserved")
        );
        assert_eq!(
            install_transaction_classification(&persisted),
            "terminal_zero_effect_history"
        );
        let legacy_projection: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(legacy_projection.get("runtimeHandoffs").is_none());
        assert!(legacy_projection.get("serviceStateMigration").is_none());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn started_full_shutdown_is_forward_only_for_guarded_actions() {
        let root = env::temp_dir().join(format!(
            "agent-browser-forward-only-runtime-replacement-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::RuntimesTransferring;
        transaction.successor_fields.insert(
            "runtimeReplacementEffectReceipt".to_string(),
            serde_json::json!({
                "schemaVersion": "agent-browser.runtime-replacement-effect-receipt.v1",
                "state": "browsers_closing",
                "planDigest": "c".repeat(64),
                "closedSessions": ["reviewed-session"],
                "finalCensusDigest": null,
                "sourceExitProven": false,
                "profilesPreserved": true
            }),
        );
        let path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&path, &transaction).unwrap();
        let guard = InstallTransactionMutationGuard {
            transaction_id: transaction.transaction_id.clone(),
            expected_revision: transaction.revision,
            candidate_generation_id: transaction.candidate_generation_id.clone(),
            census_digest: None,
        };

        assert_eq!(
            install_transaction_safe_actions(&transaction),
            vec!["inspect", "resume"]
        );
        assert_eq!(
            rollback_install_transaction(&root, &guard).unwrap_err(),
            "install_transaction_forward_only"
        );

        transaction.state =
            crate::runtime_adoption::UpgradeTransactionState::OperatorRecoveryRequired;
        assert_eq!(
            install_transaction_safe_actions(&transaction),
            vec!["inspect", "resume"]
        );

        transaction.state = crate::runtime_adoption::UpgradeTransactionState::BlockedInflightEffect;
        write_private_json_atomic(&path, &transaction).unwrap();
        assert_eq!(
            close_install_transaction(&root, &guard).unwrap_err(),
            "install_transaction_forward_only"
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn committed_cooperative_handoff_is_forward_only_for_guarded_actions() {
        let root = env::temp_dir().join(format!(
            "agent-browser-forward-only-cooperative-handoff-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state =
            crate::runtime_adoption::UpgradeTransactionState::OperatorRecoveryRequired;
        transaction.runtime_handoffs = vec![crate::runtime_adoption::UpgradeRuntimeHandoff {
            source_session: "retained-source".to_string(),
            candidate_session: "handoff-candidate".to_string(),
            source_socket_dir: Some("/run/user/1000/agent-browser/source".to_string()),
            source_runtime_host: true,
            source_process_identity: None,
            mode: crate::runtime_adoption::BrowserAdoptionMode::CooperativeTransfer,
            committed: true,
            source_finalized: false,
            irreversible_source_revocation: false,
        }];
        let path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&path, &transaction).unwrap();
        let guard = InstallTransactionMutationGuard {
            transaction_id: transaction.transaction_id.clone(),
            expected_revision: transaction.revision,
            candidate_generation_id: transaction.candidate_generation_id.clone(),
            census_digest: None,
        };

        assert_eq!(
            install_transaction_safe_actions(&transaction),
            vec!["inspect", "resume"]
        );
        assert_eq!(
            rollback_install_transaction(&root, &guard).unwrap_err(),
            "install_transaction_forward_only"
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn committed_generation_is_forward_only_without_runtime_handoffs() {
        let root = env::temp_dir().join(format!(
            "agent-browser-forward-only-generation-commit-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::PostCommitValidating;

        assert!(install_transaction_requires_forward_completion(&transaction).unwrap());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn full_shutdown_refreshes_migration_rollback_baseline_after_live_state_ends() {
        let root = env::temp_dir().join(format!(
            "agent-browser-runtime-replacement-state-baseline-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let artifacts = root.join("artifacts");
        let state_path = root.join("state.json");
        let snapshot_path = artifacts.join("state.before.json");
        let staged_path = artifacts.join("state.candidate.json");
        let transaction_path = artifacts.join("transaction.json");
        let original = b"{\"legacyAudit\":true}\n";
        let post_shutdown = b"{}\n";
        write_private_bytes_atomic(&snapshot_path, original).unwrap();
        write_private_bytes_atomic(&staged_path, original).unwrap();
        write_private_bytes_atomic(&state_path, post_shutdown).unwrap();

        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.service_state_migration =
            Some(crate::runtime_adoption::UpgradeServiceStateMigration {
                schema_version: "agent-browser.upgrade-service-state-migration.v1".to_string(),
                source_state_schema: "agent-browser.service-state.unversioned".to_string(),
                target_state_schema: "agent-browser.service-state.v2".to_string(),
                source_profile_lease_schema: None,
                target_profile_lease_schema: "agent-browser.profile-lease.v1".to_string(),
                status: "staged_validated_forward".to_string(),
                authoritative_state_path: state_path.display().to_string(),
                authoritative_state_existed: true,
                snapshot_path: Some(snapshot_path.display().to_string()),
                snapshot_sha256: Some(workstation_bytes_sha256(original)),
                staged_path: Some(staged_path.display().to_string()),
                staged_sha256: Some(workstation_bytes_sha256(original)),
                committed: false,
                rollback_ready: true,
                old_reader_compatible: true,
                summary: serde_json::json!({}),
                contamination_report: serde_json::json!({}),
                backup_locator: Some(snapshot_path.display().to_string()),
                restore_procedure: "inspect then recover forward".to_string(),
                receipt_path: None,
                successor_fields: std::collections::BTreeMap::new(),
            });

        refresh_service_state_migration_after_full_shutdown(&transaction_path, &mut transaction)
            .unwrap();

        let audit_path = snapshot_path.with_extension("pre-full-shutdown.audit.json");
        assert_eq!(fs::read(audit_path).unwrap(), original);
        assert_eq!(fs::read(&snapshot_path).unwrap(), post_shutdown);
        let staged: Value = serde_json::from_slice(&fs::read(&staged_path).unwrap()).unwrap();
        assert_eq!(
            staged["schemaVersion"],
            crate::native::service_state_migration::SERVICE_STATE_SCHEMA_VERSION
        );
        let migration = transaction.service_state_migration.as_ref().unwrap();
        assert_eq!(
            migration
                .successor_fields
                .get("runtimeReplacementBaseline")
                .and_then(Value::as_str),
            Some("post_full_shutdown")
        );
        assert_eq!(
            migration.snapshot_sha256.as_deref(),
            Some(workstation_bytes_sha256(post_shutdown).as_str())
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn guarded_close_rewrites_legacy_incompatible_zero_effect_state() {
        let root = env::temp_dir().join(format!(
            "agent-browser-legacy-zero-effect-transaction-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::ClosedZeroEffect;
        transaction.revision = 4;
        transaction.terminal_result = Some("closed_zero_effect".to_string());
        let path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&path, &transaction).unwrap();
        let inspect = inspect_install_transaction(&root, &transaction.transaction_id).unwrap();
        assert_eq!(
            inspect["safeActions"],
            serde_json::json!(["inspect", "close"])
        );
        assert_eq!(inspect["nextSafeAction"], "close");
        let guard = InstallTransactionMutationGuard {
            transaction_id: transaction.transaction_id.clone(),
            expected_revision: transaction.revision,
            candidate_generation_id: transaction.candidate_generation_id.clone(),
            census_digest: None,
        };

        let close = close_install_transaction(&root, &guard).unwrap();
        assert_eq!(close["changed"], true);
        assert_eq!(
            close.pointer("/transaction/state").and_then(Value::as_str),
            Some("failed_preserved_old_generation")
        );
        let persisted: crate::runtime_adoption::UpgradeTransaction =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted.revision, 5);
        assert_eq!(
            persisted.terminal_result.as_deref(),
            Some("old_generation_preserved")
        );
        assert_eq!(
            install_transaction_classification(&persisted),
            "terminal_zero_effect_history"
        );
        let legacy_projection: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(legacy_projection.get("runtimeHandoffs").is_none());
        assert!(legacy_projection.get("serviceStateMigration").is_none());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unattended_reconcile_normalizes_terminal_candidate_fields_for_old_reader() {
        let root = env::temp_dir().join(format!(
            "agent-browser-terminal-ledger-compatibility-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state =
            crate::runtime_adoption::UpgradeTransactionState::FailedPreservedOldGeneration;
        transaction.revision = 12;
        transaction.terminal_result = Some("old_generation_preserved".to_string());
        transaction.service_state_migration =
            Some(crate::runtime_adoption::UpgradeServiceStateMigration {
                schema_version: "agent-browser.upgrade-service-state-migration.v1".to_string(),
                source_state_schema: "agent-browser.service-state.unversioned".to_string(),
                target_state_schema: "agent-browser.service-state.v2".to_string(),
                source_profile_lease_schema: None,
                target_profile_lease_schema: "agent-browser.profile-lease.v1".to_string(),
                status: "staged_validated_forward".to_string(),
                authoritative_state_path: root
                    .join(".agent-browser/service/state.json")
                    .display()
                    .to_string(),
                authoritative_state_existed: true,
                snapshot_path: Some("snapshot.json".to_string()),
                snapshot_sha256: Some("c".repeat(64)),
                staged_path: Some("staged.json".to_string()),
                staged_sha256: Some("d".repeat(64)),
                committed: false,
                rollback_ready: true,
                old_reader_compatible: true,
                summary: serde_json::json!({}),
                contamination_report: serde_json::json!({}),
                backup_locator: Some("snapshot.json".to_string()),
                restore_procedure: "inspect then rollback".to_string(),
                receipt_path: Some("migration-receipt.json".to_string()),
                successor_fields: std::collections::BTreeMap::new(),
            });
        transaction.successor_fields.insert(
            "futureTerminalBookkeeping".to_string(),
            serde_json::json!({"state": "preserve"}),
        );
        transaction
            .service_state_migration
            .as_mut()
            .unwrap()
            .successor_fields
            .insert(
                "futureMigrationBookkeeping".to_string(),
                serde_json::json!({"state": "preserve"}),
            );
        let path = transaction_path(&root, &transaction.transaction_id);
        write_private_json_atomic(&path, &transaction).unwrap();

        let normalized = normalize_terminal_install_transactions_for_old_reader(&root).unwrap();
        assert_eq!(normalized, vec![transaction.transaction_id.clone()]);
        let legacy_projection: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(legacy_projection.get("runtimeHandoffs").is_none());
        assert!(legacy_projection.get("serviceStateMigration").is_none());
        assert_eq!(
            legacy_projection["futureTerminalBookkeeping"]["state"],
            "preserve"
        );
        assert_eq!(legacy_projection["revision"], 13);
        assert_eq!(
            legacy_projection["checkpoints"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["name"],
            "terminal_ledger_old_reader_compatible"
        );
        let detail = root
            .join(".agent-browser/runtime-adoption/transaction-artifacts")
            .join(format!(
                "{}.terminal-detail.json",
                transaction.transaction_id
            ));
        let retained_detail: Value = serde_json::from_slice(&fs::read(detail).unwrap()).unwrap();
        assert!(retained_detail.get("serviceStateMigration").is_some());
        assert_eq!(
            retained_detail["serviceStateMigration"]["futureMigrationBookkeeping"]["state"],
            "preserve"
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn exact_resume_from_validated_migration_reaches_isolated_acceptance() {
        let root = env::temp_dir().join(format!(
            "agent-browser-exact-resume-isolated-{}",
            uuid::Uuid::new_v4()
        ));
        let env_guard = EnvGuard::new(&["AGENT_BROWSER_WORKSTATION_ROOT"]);
        env_guard.set("AGENT_BROWSER_WORKSTATION_ROOT", root.to_str().unwrap());
        let paths = install_paths(&root);
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4848,
            guacamole_port: 8092,
        };
        let prepared = prepare_payload_transaction(&root, &paths, &args, true).unwrap();
        let guard = InstallTransactionMutationGuard {
            transaction_id: prepared.transaction.transaction_id.clone(),
            expected_revision: prepared.transaction.revision,
            candidate_generation_id: prepared.transaction.candidate_generation_id.clone(),
            census_digest: prepared.transaction.runtime_census_digest.clone(),
        };
        drop(prepared);

        let resumed = resume_install_transaction(&root, &guard).unwrap();
        assert_eq!(resumed["changed"], true);
        assert_eq!(
            resumed
                .pointer("/transaction/state")
                .and_then(Value::as_str),
            Some("accepted")
        );
        assert_eq!(
            selected_generation_id(&install_paths(&root)),
            resumed
                .pointer("/transaction/candidateGenerationId")
                .and_then(Value::as_str)
                .map(str::to_string)
        );

        remove_generation_tree(&root).unwrap();
    }

    #[test]
    fn exact_resume_from_candidate_ready_reaches_isolated_acceptance() {
        let root = env::temp_dir().join(format!(
            "agent-browser-exact-resume-candidate-ready-{}",
            uuid::Uuid::new_v4()
        ));
        let env_guard = EnvGuard::new(&["AGENT_BROWSER_WORKSTATION_ROOT"]);
        env_guard.set("AGENT_BROWSER_WORKSTATION_ROOT", root.to_str().unwrap());
        let paths = install_paths(&root);
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4848,
            guacamole_port: 8092,
        };
        let mut prepared = prepare_payload_transaction(&root, &paths, &args, true).unwrap();
        activate_prepared_payload_transaction(&mut prepared, &paths, true).unwrap();
        assert_eq!(
            prepared.transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::CandidateReady
        );
        let guard = InstallTransactionMutationGuard {
            transaction_id: prepared.transaction.transaction_id.clone(),
            expected_revision: prepared.transaction.revision,
            candidate_generation_id: prepared.transaction.candidate_generation_id.clone(),
            census_digest: prepared.transaction.runtime_census_digest.clone(),
        };
        drop(prepared);

        let resumed = resume_install_transaction(&root, &guard).unwrap();
        assert_eq!(
            resumed
                .pointer("/transaction/state")
                .and_then(Value::as_str),
            Some("accepted")
        );

        remove_generation_tree(&root).unwrap();
    }

    #[test]
    fn committed_cooperative_handoff_resumes_from_last_proven_candidate_phase() {
        let root = env::temp_dir().join(format!(
            "agent-browser-forward-resume-cooperative-{}",
            uuid::Uuid::new_v4()
        ));
        let env_guard = EnvGuard::new(&["AGENT_BROWSER_WORKSTATION_ROOT"]);
        env_guard.set("AGENT_BROWSER_WORKSTATION_ROOT", root.to_str().unwrap());
        let paths = install_paths(&root);
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4848,
            guacamole_port: 8092,
        };
        let mut prepared = prepare_payload_transaction(&root, &paths, &args, true).unwrap();
        activate_prepared_payload_transaction(&mut prepared, &paths, true).unwrap();
        prepared.transaction.runtime_handoffs =
            vec![crate::runtime_adoption::UpgradeRuntimeHandoff {
                source_session: "retained-source".to_string(),
                candidate_session: "handoff-candidate".to_string(),
                source_socket_dir: Some("/run/user/1000/agent-browser/source".to_string()),
                source_runtime_host: true,
                source_process_identity: None,
                mode: crate::runtime_adoption::BrowserAdoptionMode::CooperativeTransfer,
                committed: true,
                source_finalized: true,
                irreversible_source_revocation: false,
            }];
        persist_upgrade_transition(
            &prepared.transaction_path,
            &mut prepared.transaction,
            crate::runtime_adoption::UpgradeTransactionState::RollbackBeforeCommit,
            "rollback_before_commit",
        )
        .unwrap();
        persist_upgrade_transition(
            &prepared.transaction_path,
            &mut prepared.transaction,
            crate::runtime_adoption::UpgradeTransactionState::OperatorRecoveryRequired,
            "operator_recovery_required",
        )
        .unwrap();
        seed_legacy_upgrade_marker(
            &root.join(".agent-browser/runtime-adoption/admission-drain.json"),
            &prepared.transaction,
        )
        .unwrap();
        let guard = InstallTransactionMutationGuard {
            transaction_id: prepared.transaction.transaction_id.clone(),
            expected_revision: prepared.transaction.revision,
            candidate_generation_id: prepared.transaction.candidate_generation_id.clone(),
            census_digest: prepared.transaction.runtime_census_digest.clone(),
        };
        drop(prepared);

        let resumed = resume_install_transaction(&root, &guard).unwrap();
        assert_eq!(
            resumed
                .pointer("/transaction/state")
                .and_then(Value::as_str),
            Some("accepted")
        );

        remove_generation_tree(&root).unwrap();
    }

    #[test]
    fn candidate_failure_after_committed_handoff_preserves_forward_recovery() {
        let root = env::temp_dir().join(format!(
            "agent-browser-forward-failure-cooperative-{}",
            uuid::Uuid::new_v4()
        ));
        let env_guard = EnvGuard::new(&["AGENT_BROWSER_WORKSTATION_ROOT"]);
        env_guard.set("AGENT_BROWSER_WORKSTATION_ROOT", root.to_str().unwrap());
        let paths = install_paths(&root);
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4848,
            guacamole_port: 8092,
        };
        let mut prepared = prepare_payload_transaction(&root, &paths, &args, true).unwrap();
        activate_prepared_payload_transaction(&mut prepared, &paths, true).unwrap();
        prepared.runtime_handoffs = vec![crate::runtime_adoption::UpgradeRuntimeHandoff {
            source_session: "retained-source".to_string(),
            candidate_session: "handoff-candidate".to_string(),
            source_socket_dir: Some("/run/user/1000/agent-browser/source".to_string()),
            source_runtime_host: true,
            source_process_identity: None,
            mode: crate::runtime_adoption::BrowserAdoptionMode::CooperativeTransfer,
            committed: true,
            source_finalized: false,
            irreversible_source_revocation: false,
        }];
        prepared.transaction.runtime_handoffs = prepared.runtime_handoffs.clone();

        let error = rollback_prepared_payload_transaction(
            &paths,
            &mut prepared,
            false,
            "candidate_dashboard_presentation_unproven",
        )
        .unwrap_err();

        assert!(error.contains("install_transaction_forward_only"));
        assert_eq!(
            prepared.transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::OperatorRecoveryRequired
        );
        assert_eq!(
            prepared.transaction.terminal_result.as_deref(),
            Some("forward_completion_required")
        );
        assert!(prepared.runtime_handoffs[0].committed);
        assert!(prepared
            .transaction
            .checkpoints
            .iter()
            .all(|checkpoint| checkpoint.name != "rollback_before_commit"));
        assert!(!root
            .join(".agent-browser/runtime-adoption/admission-drain.json")
            .exists());

        remove_generation_tree(&root).unwrap();
    }

    #[test]
    fn forward_resume_restages_a_missing_dashboard_candidate() {
        let root = env::temp_dir().join(format!(
            "agent-browser-forward-dashboard-restage-{}",
            uuid::Uuid::new_v4()
        ));
        let paths = install_paths(&root);
        let ingress_path = root.join(".agent-browser/dashboard-ingress.json");
        crate::dashboard_ingress::DashboardIngressRepository::new(&ingress_path)
            .initialize(crate::dashboard_ingress::DashboardBackend::new(
                "generation-old",
                4849,
                "old-manifest",
            ))
            .unwrap();
        let mut transaction = new_upgrade_transaction(
            &paths,
            "generation-candidate".to_string(),
            "a".repeat(64),
            "b".repeat(64),
        );
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::RuntimesTransferring;
        transaction.runtime_handoffs = vec![crate::runtime_adoption::UpgradeRuntimeHandoff {
            source_session: "retained-source".to_string(),
            candidate_session: "handoff-candidate".to_string(),
            source_socket_dir: Some("/run/user/1000/agent-browser/source".to_string()),
            source_runtime_host: true,
            source_process_identity: None,
            mode: crate::runtime_adoption::BrowserAdoptionMode::CooperativeTransfer,
            committed: true,
            source_finalized: false,
            irreversible_source_revocation: false,
        }];

        assert!(rehydrate_dashboard_candidate(&root, &transaction)
            .unwrap()
            .is_none());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn exact_resume_from_admission_drain_reaches_isolated_acceptance() {
        let root = env::temp_dir().join(format!(
            "agent-browser-exact-resume-admission-{}",
            uuid::Uuid::new_v4()
        ));
        let env_guard = EnvGuard::new(&["AGENT_BROWSER_WORKSTATION_ROOT"]);
        env_guard.set("AGENT_BROWSER_WORKSTATION_ROOT", root.to_str().unwrap());
        let paths = install_paths(&root);
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4848,
            guacamole_port: 8092,
        };
        let mut prepared = prepare_payload_transaction(&root, &paths, &args, true).unwrap();
        persist_upgrade_transition(
            &prepared.transaction_path,
            &mut prepared.transaction,
            crate::runtime_adoption::UpgradeTransactionState::AdmissionDraining,
            "admission_draining",
        )
        .unwrap();
        seed_legacy_upgrade_marker(
            &root.join(".agent-browser/runtime-adoption/admission-drain.json"),
            &prepared.transaction,
        )
        .unwrap();
        let guard = InstallTransactionMutationGuard {
            transaction_id: prepared.transaction.transaction_id.clone(),
            expected_revision: prepared.transaction.revision,
            candidate_generation_id: prepared.transaction.candidate_generation_id.clone(),
            census_digest: prepared.transaction.runtime_census_digest.clone(),
        };
        drop(prepared);

        let resumed = resume_install_transaction(&root, &guard).unwrap();
        assert_eq!(
            resumed
                .pointer("/transaction/state")
                .and_then(Value::as_str),
            Some("accepted")
        );

        remove_generation_tree(&root).unwrap();
    }

    #[test]
    fn exact_post_commit_rollback_is_forward_only_and_preserves_committed_state() {
        let root = env::temp_dir().join(format!(
            "agent-browser-exact-post-commit-rollback-{}",
            uuid::Uuid::new_v4()
        ));
        let env_guard = EnvGuard::new(&["AGENT_BROWSER_WORKSTATION_ROOT"]);
        env_guard.set("AGENT_BROWSER_WORKSTATION_ROOT", root.to_str().unwrap());
        let paths = install_paths(&root);
        let args = WorkstationInstallArgs {
            mode: InstallMode::Apply,
            json: true,
            force_browserless_upgrade: false,
            runtime_replacement_policy: RuntimeReplacementPolicy::Preserve,
            expected_runtime_replacement_plan_digest: None,
            dashboard_port: 4848,
            guacamole_port: 8092,
        };
        let mut prepared = prepare_payload_transaction(&root, &paths, &args, true).unwrap();
        activate_prepared_payload_transaction(&mut prepared, &paths, true).unwrap();
        commit_prepared_payload_transaction(&paths, &args, &mut prepared).unwrap();
        assert_eq!(
            prepared.transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::GenerationCommitted
        );
        assert!(root.join(".agent-browser/service/state.json").is_file());
        let guard = InstallTransactionMutationGuard {
            transaction_id: prepared.transaction.transaction_id.clone(),
            expected_revision: prepared.transaction.revision,
            candidate_generation_id: prepared.transaction.candidate_generation_id.clone(),
            census_digest: prepared.transaction.runtime_census_digest.clone(),
        };
        drop(prepared);

        assert_eq!(
            rollback_install_transaction(&root, &guard).unwrap_err(),
            "install_transaction_forward_only"
        );
        assert_eq!(
            selected_generation_id(&install_paths(&root)).as_deref(),
            Some(guard.candidate_generation_id.as_str())
        );
        assert!(root.join(".agent-browser/service/state.json").is_file());
        let (_, persisted) = load_guarded_install_transaction(&root, &guard).unwrap();
        assert_eq!(
            persisted.state,
            crate::runtime_adoption::UpgradeTransactionState::GenerationCommitted
        );
        assert!(persisted
            .service_state_migration
            .as_ref()
            .is_some_and(|migration| migration.committed));

        remove_generation_tree(&root).unwrap();
    }

    #[test]
    fn every_precommit_migration_phase_preserves_authoritative_bytes() {
        let env_guard = EnvGuard::new(&["AGENT_BROWSER_WORKSTATION_FAIL_AFTER"]);
        for (failure_point, expected_state) in [
            (
                "state-migration-snapshot-created",
                crate::runtime_adoption::UpgradeTransactionState::StateSnapshotCreated,
            ),
            (
                "state-migration-staged",
                crate::runtime_adoption::UpgradeTransactionState::StateMigrationStaged,
            ),
            (
                "state-migration-validated",
                crate::runtime_adoption::UpgradeTransactionState::StateMigrationValidated,
            ),
        ] {
            let root = env::temp_dir().join(format!(
                "agent-browser-migration-failure-{failure_point}-{}",
                uuid::Uuid::new_v4()
            ));
            let state_path = root.join(".agent-browser/service/state.json");
            fs::create_dir_all(state_path.parent().unwrap()).unwrap();
            let original = b"{\"profiles\":{}}\n".to_vec();
            fs::write(&state_path, &original).unwrap();
            let paths = install_paths(&root);
            let mut transaction = new_upgrade_transaction(
                &paths,
                "generation-candidate".to_string(),
                "a".repeat(64),
                "b".repeat(64),
            );
            transaction.state = crate::runtime_adoption::UpgradeTransactionState::CensusStable;
            transaction.revision = 1;
            transaction.runtime_census_digest = Some("c".repeat(64));
            let transaction_path = transaction_path(&root, &transaction.transaction_id);
            write_private_json_atomic(&transaction_path, &transaction).unwrap();
            env_guard.set("AGENT_BROWSER_WORKSTATION_FAIL_AFTER", failure_point);

            assert!(prepare_service_state_migration_transaction(
                &root,
                &transaction_path,
                &mut transaction,
            )
            .unwrap_err()
            .contains(failure_point));
            assert_eq!(transaction.state, expected_state);
            assert_eq!(fs::read(&state_path).unwrap(), original);

            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn accepted_upgrade_rebinds_then_supervises_when_lane_manifests_exist() {
        let takeover_calls = std::cell::Cell::new(0_u32);
        let result = complete_accepted_upgrade_supervisor_transition_with(
            Path::new("/selected/agent-browser"),
            |_| Ok(serde_json::json!({"state": "rebound", "reboundCount": 2})),
            || {
                takeover_calls.set(takeover_calls.get() + 1);
                Ok(serde_json::json!({"state": "accepted"}))
            },
        )
        .unwrap();

        assert_eq!(takeover_calls.get(), 1);
        assert_eq!(
            result.pointer("/rebind/reboundCount"),
            Some(&Value::from(2))
        );
        assert_eq!(
            result.pointer("/takeover/state"),
            Some(&Value::from("accepted"))
        );
    }

    #[test]
    fn accepted_upgrade_skips_takeover_without_lane_manifests() {
        let result = complete_accepted_upgrade_supervisor_transition_with(
            Path::new("/selected/agent-browser"),
            |_| {
                Ok(serde_json::json!({
                    "state": "not_configured",
                    "reboundCount": 0
                }))
            },
            || -> Result<Value, String> {
                panic!("takeover must not run without a configured supervisor lane")
            },
        )
        .unwrap();

        assert_eq!(result["state"], "not_configured");
    }
    #[test]
    fn native_workstation_plan_excludes_legacy_privileged_effects() {
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_REMOTE_VIEW_ORIGIN",
            "AGENT_BROWSER_REMOTE_VIEW_POOL",
        ]);
        guard.set("AGENT_BROWSER_REMOTE_VIEW_ORIGIN", "http://127.0.0.1:19096");
        guard.set("AGENT_BROWSER_REMOTE_VIEW_POOL", "main");
        let plan = build_host_plan(true, Path::new("/tmp"));
        for action in plan.actions {
            assert!(
                ![
                    "sudo",
                    "privileged helper",
                    "docker",
                    "Docker",
                    "XRDP",
                    "remote-view host dependencies"
                ]
                .iter()
                .any(|legacy| action.contains(legacy)),
                "native install proposed legacy effect: {action}"
            );
        }
    }
    #[test]
    fn native_workstation_partial_configuration_fails_without_legacy_provisioning() {
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_REMOTE_VIEW_ORIGIN",
            "AGENT_BROWSER_REMOTE_VIEW_POOL",
        ]);
        guard.set("AGENT_BROWSER_REMOTE_VIEW_ORIGIN", "http://127.0.0.1:19096");
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_POOL");
        assert_eq!(
            prepare_workstation_host(true).unwrap_err(),
            "native_remote_view_prerequisite_not_ready:pool_missing"
        );
        assert!(!workstation_group_refresh_required());
    }
    #[test]
    fn operator_observation_is_advisory_even_when_unavailable_or_live() {
        let unavailable = live_work_observation(Err("synthetic observation unavailable".into()));
        assert_eq!(unavailable["success"], true);
        assert_eq!(unavailable["advisory"], true);
        assert_eq!(unavailable["operatorControlsUpgrade"], true);
        assert_eq!(unavailable["available"], false);
        assert!(unavailable["runtimes"].is_null());
        let census = unknown_runtime_census("synthetic incomplete observation");
        let paths = install_paths(Path::new("/synthetic/operator-observation"));
        let mut transaction =
            new_upgrade_transaction(&paths, "candidate".into(), "a".repeat(64), "b".repeat(64));
        crate::runtime_adoption::persist_runtime_census(
            &mut transaction,
            &census,
            "2026-10-24T00:00:00Z",
        );
        assert_eq!(
            transaction.state,
            crate::runtime_adoption::UpgradeTransactionState::CensusStable
        );
        assert!(transaction.stop_reason.is_none());
        assert_eq!(
            transaction.runtime_migrations[0].disposition,
            crate::runtime_adoption::RuntimeDisposition::ManualPreservation
        );
        assert_eq!(
            transaction.successor_fields["runtimeObservation"]["advisory"],
            true
        );
        assert_eq!(
            transaction.successor_fields["runtimeObservation"]["complete"],
            false
        );
    }

    #[test]
    fn operator_status_ignores_all_legacy_marker_shapes_without_mutating_them() {
        for shape in 0..4 {
            let root =
                env::temp_dir().join(format!("operator-legacy-marker-{}", uuid::Uuid::new_v4()));
            let path = root.join(".agent-browser/runtime-adoption/admission-drain.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            match shape {
                0 => {}
                1 => fs::write(&path, br#"{"transactionId":"upgrade-does-not-exist"}"#).unwrap(),
                2 => fs::write(&path, "invalid-json").unwrap(),
                _ => {
                    fs::create_dir(&path).unwrap();
                    fs::write(path.join("sentinel"), "preserve").unwrap();
                }
            }
            let before = fs::read(&path).ok();
            let report = workstation_upgrade_status_for_root(&root).unwrap();
            assert_eq!(report["success"], true);
            assert!(report["latestTransaction"].is_null());
            assert!(report.get("admissionDraining").is_none());
            assert_eq!(fs::read(&path).ok(), before);
            if shape == 3 {
                assert_eq!(
                    fs::read_to_string(path.join("sentinel")).unwrap(),
                    "preserve"
                );
            }
            if shape == 0 {
                assert!(!path.exists());
            }
            fs::remove_dir_all(root).unwrap();
        }
    }
}
