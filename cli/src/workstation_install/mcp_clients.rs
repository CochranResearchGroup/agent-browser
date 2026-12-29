//! Installed stdio MCP clients participate in generation convergence. The host
//! owns their pipes; retirement ends old connections rather than spawning an
//! unattached replacement. Only exact user-owned installed processes qualify.

use crate::process_identity::{
    RecordedProcessIdentity, VerifiedProcessSignal, VerifiedProcessTermination,
};
use crate::runtime_adoption::UpgradeTransaction;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(super) const POPULATION_FIELD: &str = "mcpClientPopulation";
pub(super) const RECOVERY_FIELD: &str = "mcpClientRecovery";
const POPULATION_EVIDENCE_FIELD: &str = "mcpClientPopulationEvidence";
const POPULATION_SCAN_BUDGET: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Client {
    pub(crate) identity: RecordedProcessIdentity,
    pub(crate) generation_id: String,
    pub(crate) stale: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Inventory {
    pub(crate) schema_version: &'static str,
    pub(crate) state: &'static str,
    pub(crate) clients: Vec<Client>,
    pub(crate) stale_count: usize,
}

pub(crate) fn inventory(root: &Path) -> Result<Inventory, String> {
    inventory_until(root, None)
}

fn inventory_until(root: &Path, deadline: Option<Instant>) -> Result<Inventory, String> {
    if !cfg!(target_os = "linux") {
        return Ok(report("unsupported_platform", Vec::new()));
    }
    let selector = root.join(".local/lib/agent-browser/current");
    let generations = root.join(".local/lib/agent-browser/generations");
    let selected = match std::fs::symlink_metadata(&selector) {
        Ok(_) => Some(
            std::fs::canonicalize(selector.join("bin/agent-browser"))
                .map_err(|e| format!("mcp_selected_executable_unproven:{e}"))?,
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("mcp_selection_unproven:{e}")),
    };
    if selected.is_none() && !generations.try_exists().map_err(|e| e.to_string())? {
        return Ok(report("not_installed", Vec::new()));
    }
    let generations =
        std::fs::canonicalize(generations).map_err(|e| format!("mcp_generations_unproven:{e}"))?;
    if selected
        .as_ref()
        .is_some_and(|path| installed_generation(&generations, path).is_none())
    {
        return Err("mcp_selected_executable_outside_installation".to_string());
    }
    // After a failed first install removes selection, every installed client is
    // stale. Never hide candidate clients merely because rollback has no selector.
    let clients = scan(root, selected.as_deref().unwrap_or(Path::new("")), deadline)?;
    let state = if clients.iter().any(|c| c.stale) {
        "stale"
    } else if selected.is_some() {
        "ready"
    } else {
        "not_installed"
    };
    Ok(report(state, clients))
}

fn report(state: &'static str, clients: Vec<Client>) -> Inventory {
    Inventory {
        schema_version: "agent-browser.installed-mcp-clients.v1",
        state,
        stale_count: clients.iter().filter(|c| c.stale).count(),
        clients,
    }
}

#[cfg(target_os = "linux")]
fn scan(root: &Path, selected: &Path, deadline: Option<Instant>) -> Result<Vec<Client>, String> {
    use std::os::unix::fs::MetadataExt;
    let generations = std::fs::canonicalize(root.join(".local/lib/agent-browser/generations"))
        .map_err(|e| format!("mcp_generations_unproven:{e}"))?;
    let mut clients = Vec::new();
    for entry in
        std::fs::read_dir("/proc").map_err(|e| format!("mcp_process_inventory_unavailable:{e}"))?
    {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err("mcp_population_scan_deadline_elapsed".to_string());
        }
        let entry = entry.map_err(|e| format!("mcp_process_inventory_unavailable:{e}"))?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let proc = entry.path();
        let Ok(metadata) = proc.metadata() else {
            continue;
        };
        if metadata.uid() != unsafe { libc::geteuid() } {
            continue;
        }
        let Ok(executable) = std::fs::read_link(proc.join("exe")) else {
            continue;
        };
        let generation = installed_generation(&generations, &executable).or_else(|| {
            (without_deleted_suffix(&executable) == root.join(".local/bin/agent-browser"))
                .then(|| "legacy_mutable".to_string())
        });
        let Some(generation) = generation else {
            continue;
        };
        // Keep the role and runtime-home reads tied to the observed process birth.
        let birth_before_scope_check =
            deadline.map(|_| crate::process_identity::linux_live_process_start_token(pid));
        let cmd = match std::fs::read(proc.join("cmdline")) {
            Ok(cmd) => cmd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("mcp_command_unproven:{pid}:{e}")),
        };
        if !is_mcp_command(&cmd) {
            continue;
        }
        let environment = match std::fs::read(proc.join("environ")) {
            Ok(environment) => environment,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("mcp_environment_unproven:{pid}:{e}")),
        };
        if !in_installation(root, &environment) {
            continue;
        }
        let Some(identity) =
            crate::process_identity::capture_process_identity(pid, Some(&executable), None)
        else {
            if matches!(
                crate::process_identity::observe_process(pid),
                crate::process_identity::ProcessObservation::Missing
            ) {
                continue;
            }
            return Err(format!("mcp_process_identity_unproven:{pid}"));
        };
        if birth_before_scope_check
            .is_some_and(|birth| birth.as_deref() != Some(identity.start_token.as_str()))
        {
            return Err("mcp_population_process_birth_changed".to_string());
        }
        clients.push(Client {
            identity,
            generation_id: generation,
            stale: executable != selected,
        });
    }
    clients.sort_by_key(|c| c.identity.pid);
    Ok(clients)
}

#[cfg(not(target_os = "linux"))]
fn scan(_root: &Path, _selected: &Path, _deadline: Option<Instant>) -> Result<Vec<Client>, String> {
    Err("installed_mcp_inventory_unsupported_platform".to_string())
}

/// Capture once before the first retirement. A resumed transaction from an older
/// installer may already have retired clients without keeping a baseline.
pub(super) fn record_population_before(root: &Path, transaction: &mut UpgradeTransaction) {
    if transaction.successor_fields.contains_key(POPULATION_FIELD) {
        return;
    }
    let observation = if transaction
        .successor_fields
        .contains_key("mcpClientRetirement")
    {
        Err("baseline_not_recorded")
    } else {
        observe_population(root, POPULATION_SCAN_BUDGET)
    };
    let (before, evidence) = population_receipts(observation);
    transaction.successor_fields.insert(
        POPULATION_FIELD.to_string(),
        json!({
            "schemaVersion": "agent-browser.mcp-client-population.v1",
            "before": before,
            "after": null,
        }),
    );
    transaction.successor_fields.insert(
        POPULATION_EVIDENCE_FIELD.to_string(),
        json!({"before": evidence, "after": null}),
    );
}

pub(super) fn record_population_after(root: &Path, transaction: &mut UpgradeTransaction) {
    let Some(population) = transaction
        .successor_fields
        .get(POPULATION_FIELD)
        .and_then(Value::as_object)
    else {
        return;
    };
    let before_evidence = transaction.successor_fields.get(POPULATION_EVIDENCE_FIELD);
    let before = population
        .get("before")
        .zip(before_evidence.and_then(|evidence| evidence.get("before")))
        .and_then(|(observation, evidence)| comparable_births(observation, evidence));
    let observation = observe_population_with(root, POPULATION_SCAN_BUDGET, move |inventory| {
        let recovery = before
            .as_ref()
            .map(|before| compare_births(before, &inventory.clients));
        (inventory, recovery)
    });
    let recovery = recovery_receipt(
        observation
            .as_ref()
            .ok()
            .and_then(|(_, recovery)| recovery.as_ref()),
    );
    let (after, evidence) = population_receipts(observation.map(|(inventory, _)| inventory));
    if let Some(population) = transaction
        .successor_fields
        .get_mut(POPULATION_FIELD)
        .and_then(Value::as_object_mut)
    {
        population.insert("after".to_string(), after);
    }
    if let Some(private_receipt) = transaction
        .successor_fields
        .get_mut(POPULATION_EVIDENCE_FIELD)
        .and_then(Value::as_object_mut)
    {
        private_receipt.insert("after".to_string(), evidence);
    }
    transaction
        .successor_fields
        .insert(RECOVERY_FIELD.to_string(), recovery);
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProcessBirth {
    pid: u32,
    start_token: String,
}

fn comparable_births(observation: &Value, evidence: &Value) -> Option<BTreeMap<u32, String>> {
    let count = observation["processCount"].as_u64()?;
    let evidence = evidence.as_array()?;
    if observation["state"] != "observed" || count != evidence.len() as u64 {
        return None;
    }
    let mut births = BTreeMap::new();
    for row in evidence {
        let birth: ProcessBirth = ProcessBirth::deserialize(row).ok()?;
        if birth.pid == 0
            || birth.start_token.is_empty()
            || births.insert(birth.pid, birth.start_token).is_some()
        {
            return None;
        }
    }
    Some(births)
}

#[derive(Default)]
struct RecoveryCounts {
    returned: usize,
    needs_attention: usize,
    unknown: usize,
}

fn compare_births(before: &BTreeMap<u32, String>, after: &[Client]) -> RecoveryCounts {
    let after: BTreeMap<_, _> = after
        .iter()
        .map(|client| (client.identity.pid, client))
        .collect();
    let mut counts = RecoveryCounts::default();
    for (&pid, birth) in before {
        match after.get(&pid) {
            Some(client) if &client.identity.start_token == birth && client.stale => {
                counts.needs_attention += 1;
            }
            Some(client) if &client.identity.start_token == birth => counts.returned += 1,
            None if process_birth_has_exited(pid, birth) => counts.needs_attention += 1,
            _ => counts.unknown += 1,
        }
    }
    counts
}

#[cfg(target_os = "linux")]
fn process_birth_has_exited(pid: u32, birth: &str) -> bool {
    crate::process_identity::linux_process_birth_has_exited(pid, birth)
}

#[cfg(not(target_os = "linux"))]
fn process_birth_has_exited(_pid: u32, _birth: &str) -> bool {
    false
}

fn recovery_receipt(counts: Option<&RecoveryCounts>) -> Value {
    let state = if counts.is_some_and(|counts| counts.unknown == 0) {
        "observed"
    } else {
        "unknown"
    };
    let guidance = counts
        .is_none_or(|counts| counts.needs_attention > 0 || counts.unknown > 0)
        .then_some(
            "Check the Agent Browser connection in each affected MCP client host. Reconnect from that host if the connection is unavailable or uses a different generation.",
        );
    json!({
        "schemaVersion": "agent-browser.mcp-client-recovery.v1",
        "state": state,
        "evidenceScope": "installed_process_birth",
        "returnedCount": counts.map(|counts| counts.returned),
        "needsAttentionCount": counts.map(|counts| counts.needs_attention),
        "unknownCount": counts.map(|counts| counts.unknown),
        "reconnectGuidance": guidance,
    })
}

fn observe_population(root: &Path, budget: Duration) -> Result<Inventory, &'static str> {
    observe_population_with(root, budget, std::convert::identity)
}

/// Run one read-only scan. An unresponsive filesystem cannot delay the outcome
/// beyond the observation budget, including the private birth comparison.
fn observe_population_with<T: Send + 'static>(
    root: &Path,
    budget: Duration,
    project: impl FnOnce(Inventory) -> T + Send + 'static,
) -> Result<T, &'static str> {
    let deadline = Instant::now() + budget;
    if budget.is_zero() {
        return Err("deadline_elapsed");
    }
    let (send, receive) = mpsc::sync_channel(1);
    let root = root.to_path_buf();
    let _worker = std::thread::Builder::new()
        .name("mcp-population".into())
        .spawn(move || {
            let observation = inventory_until(&root, Some(deadline))
                .map_err(|_| "inventory_unavailable")
                .and_then(|inventory| {
                    if inventory.state == "unsupported_platform" {
                        Err("unsupported_platform")
                    } else {
                        Ok(project(inventory))
                    }
                });
            let _ = send.send(observation);
        })
        .map_err(|_| "inventory_unavailable")?;
    let observation = receive
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => "deadline_elapsed",
            mpsc::RecvTimeoutError::Disconnected => "inventory_unavailable",
        })?;
    if Instant::now() >= deadline {
        return Err("deadline_elapsed");
    }
    observation
}

/// Publish aggregate observations and fixed reasons. Retain only PID and birth
/// token in the private transaction for later exact process-instance comparison.
fn population_receipts(observation: Result<Inventory, &'static str>) -> (Value, Value) {
    match observation {
        Ok(inventory) => (
            json!({"state": "observed", "processCount": inventory.clients.len()}),
            json!(inventory
                .clients
                .iter()
                .map(|client| json!({
                    "pid": client.identity.pid,
                    "startToken": client.identity.start_token,
                }))
                .collect::<Vec<_>>()),
        ),
        Err(reason) => (
            json!({"state": "unavailable", "processCount": null, "reason": reason}),
            Value::Null,
        ),
    }
}

fn without_deleted_suffix(executable: &Path) -> &Path {
    executable
        .to_str()
        .and_then(|path| path.strip_suffix(" (deleted)"))
        .map(Path::new)
        .unwrap_or(executable)
}

fn installed_generation(generations: &Path, executable: &Path) -> Option<String> {
    let relative = without_deleted_suffix(executable)
        .strip_prefix(generations)
        .ok()?;
    let parts = relative.components().collect::<Vec<_>>();
    if parts.len() != 3 || parts[1].as_os_str() != "bin" || parts[2].as_os_str() != "agent-browser"
    {
        return None;
    }
    Some(parts[0].as_os_str().to_str()?.to_string())
}

#[cfg(target_os = "linux")]
fn is_mcp_command(command: &[u8]) -> bool {
    mcp_serve_arguments(command).is_some_and(|args| args.is_empty())
}

#[cfg(target_os = "linux")]
pub(super) fn mcp_serve_arguments(command: &[u8]) -> Option<Vec<String>> {
    // Reuse the CLI's pure flag normalization, including flags after `serve`.
    // A command argument containing MCP-looking text is not an MCP process.
    let args = command
        .strip_suffix(b"\0")
        .unwrap_or(command)
        .split(|b| *b == 0)
        .skip(1)
        .map(|arg| std::str::from_utf8(arg).map(str::to_owned))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let mut args = crate::flags::clean_args(&args);
    match args.as_slice() {
        [command, subcommand, ..] if command == "mcp" && subcommand == "serve" => {
            Some(args.split_off(2))
        }
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn in_installation(root: &Path, environment: &[u8]) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let value = |key: &[u8]| {
        environment
            .split(|b| *b == 0)
            .find_map(|entry| entry.strip_prefix(key))
            .map(|value| std::path::PathBuf::from(std::ffi::OsStr::from_bytes(value)))
    };
    let same_path = |a: &Path, b: &Path| {
        a == b
            || std::fs::canonicalize(a)
                .ok()
                .zip(std::fs::canonicalize(b).ok())
                .is_some_and(|(a, b)| a == b)
    };
    if value(b"AGENT_BROWSER_WORKSTATION_ROOT=").is_some_and(|actual| !same_path(&actual, root)) {
        return false;
    }
    // A client can use installed bytes with a disposable HOME. Executable
    // location alone never grants ownership over that separate runtime namespace.
    let app_home = value(b"AGENT_BROWSER_HOME=")
        .or_else(|| value(b"HOME=").map(|home| home.join(".agent-browser")));
    app_home.is_some_and(|actual| same_path(&actual, &root.join(".agent-browser")))
}

/// Persist the exact target list before signaling and the verified outcome
/// afterward. No physical transaction lock spans shutdown or waiting.
pub(crate) fn retire(
    root: &Path,
    mut persist: impl FnMut(&serde_json::Value) -> Result<(), String>,
) -> Result<(), String> {
    let before = inventory(root)?;
    let targets = before
        .clients
        .into_iter()
        .filter(|c| c.stale)
        .collect::<Vec<_>>();
    let mut receipt = serde_json::json!({
        "schemaVersion": "agent-browser.mcp-client-retirement.v1",
        "attemptId": uuid::Uuid::new_v4().to_string(),
        "state": "planned", "targets": targets, "reconnectRequired": !targets.is_empty(),
    });
    if targets.is_empty() {
        receipt["state"] = "ready".into();
        persist(&receipt)?;
        return Ok(());
    }
    persist(&receipt)?;
    let mut handles = Vec::new();
    for client in &targets {
        receipt["state"] = "retiring".into();
        receipt["signalingPid"] = client.identity.pid.into();
        persist(&receipt)?;
        if let Some(process) = VerifiedProcessTermination::open(&client.identity)? {
            process.signal(VerifiedProcessSignal::Terminate)?;
            handles.push(process);
        }
    }
    wait(&handles, Duration::from_secs(5))?;
    for process in &handles {
        if process.is_running()? {
            process.signal(VerifiedProcessSignal::Kill)?;
        }
    }
    wait(&handles, Duration::from_secs(5))?;
    if handles.iter().any(|p| p.is_running().unwrap_or(true)) {
        receipt["state"] = "exit_unproven".into();
        persist(&receipt)?;
        return Err("installed_mcp_client_exit_unproven".to_string());
    }
    let after = inventory(root)?;
    receipt["state"] = if after.stale_count == 0 {
        "retired"
    } else {
        "stale_clients_remain"
    }
    .into();
    receipt["after"] = serde_json::to_value(&after).map_err(|e| e.to_string())?;
    persist(&receipt)?;
    if after.stale_count != 0 {
        return Err("installed_mcp_clients_remain_after_retirement".to_string());
    }
    Ok(())
}

fn wait(processes: &[VerifiedProcessTermination], grace: Duration) -> Result<(), String> {
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline {
        let running = processes
            .iter()
            .map(|p| p.is_running())
            .collect::<Result<Vec<_>, _>>()?;
        if running.iter().all(|p| !p) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::fs;
    use std::process::{Child, Command, Stdio};

    struct Fixture {
        root: std::path::PathBuf,
        children: Vec<Child>,
    }
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "agent-browser-mcp-convergence-{}",
                uuid::Uuid::new_v4()
            ));
            let generations = root.join(".local/lib/agent-browser/generations");
            for generation in ["old", "current"] {
                let bin = generations.join(generation).join("bin");
                fs::create_dir_all(&bin).unwrap();
                fs::copy("/bin/bash", bin.join("agent-browser")).unwrap();
            }
            fs::write(root.join("mcp"), "if [ \"$FIXTURE_STUBBORN\" = 1 ]; then trap '' TERM; fi\n: > \"$FIXTURE_READY\"\nread -r -t 60 unused\n").unwrap();
            std::os::unix::fs::symlink(
                "generations/current",
                root.join(".local/lib/agent-browser/current"),
            )
            .unwrap();
            Self {
                root,
                children: Vec::new(),
            }
        }
        fn spawn(&mut self, generation: &str, foreign_home: bool, stubborn: bool) -> u32 {
            let ready = self.root.join(uuid::Uuid::new_v4().to_string());
            let child = Command::new(
                self.root
                    .join(".local/lib/agent-browser/generations")
                    .join(generation)
                    .join("bin/agent-browser"),
            )
            .args(["mcp", "serve"])
            .current_dir(&self.root)
            .env("FIXTURE_READY", &ready)
            .env("FIXTURE_STUBBORN", if stubborn { "1" } else { "0" })
            .env(
                "AGENT_BROWSER_HOME",
                if foreign_home {
                    self.root.join("development")
                } else {
                    self.root.join(".agent-browser")
                },
            )
            .env("AGENT_BROWSER_WORKSTATION_ROOT", &self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
            let pid = child.id();
            self.children.push(child);
            let deadline = Instant::now() + Duration::from_secs(5);
            while !ready.exists() {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(10));
            }
            pid
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            for child in &mut self.children {
                let _ = child.kill();
                let _ = child.wait();
            }
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn old_mcp_clients_are_retired_current_and_development_clients_survive() {
        let mut fixture = Fixture::new();
        let old = fixture.spawn("old", false, false);
        let current = fixture.spawn("current", false, false);
        let foreign = fixture.spawn("old", true, false);
        let before = inventory(&fixture.root).unwrap();
        assert_eq!(before.state, "stale");
        assert_eq!(before.stale_count, 1);
        assert_eq!(before.clients.len(), 2);
        assert_eq!(
            before
                .clients
                .iter()
                .find(|c| c.stale)
                .unwrap()
                .identity
                .pid,
            old
        );
        let mut receipts = Vec::new();
        retire(&fixture.root, |receipt| {
            receipts.push(receipt.clone());
            Ok(())
        })
        .unwrap();
        assert_eq!(receipts.first().unwrap()["state"], "planned");
        assert_eq!(receipts.last().unwrap()["state"], "retired");
        assert!(fixture.children[0].try_wait().unwrap().is_some());
        for pid in [current, foreign] {
            assert!(fixture
                .children
                .iter_mut()
                .find(|c| c.id() == pid)
                .unwrap()
                .try_wait()
                .unwrap()
                .is_none());
        }
        assert_eq!(inventory(&fixture.root).unwrap().state, "ready");
        retire(&fixture.root, |receipt| {
            assert_eq!(receipt["state"], "ready");
            assert!(receipt["targets"].as_array().unwrap().is_empty());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn failed_receipt_prevents_signals_and_exact_stubborn_client_escalates() {
        let mut fixture = Fixture::new();
        fixture.spawn("old", false, true);
        assert_eq!(
            retire(&fixture.root, |_| Err("receipt_unavailable".into())).unwrap_err(),
            "receipt_unavailable"
        );
        assert!(fixture.children[0].try_wait().unwrap().is_none());
        retire(&fixture.root, |_| Ok(())).unwrap();
        assert!(fixture.children[0].try_wait().unwrap().is_some());
    }

    #[test]
    fn deleted_old_executable_remains_a_retirement_target() {
        let mut fixture = Fixture::new();
        fixture.spawn("old", false, false);
        fs::remove_file(
            fixture
                .root
                .join(".local/lib/agent-browser/generations/old/bin/agent-browser"),
        )
        .unwrap();
        assert_eq!(inventory(&fixture.root).unwrap().stale_count, 1);
        retire(&fixture.root, |_| Ok(())).unwrap();
        assert!(fixture.children[0].try_wait().unwrap().is_some());
    }

    fn process_birth_fixture(pid: u32) -> Value {
        json!({
            "pid": pid,
            "startToken": crate::process_identity::linux_live_process_start_token(pid).unwrap(),
        })
    }

    #[test]
    fn installer_records_retirement_before_validation_and_replays_acceptance() {
        use super::super::*;
        let mut fixture = Fixture::new();
        let mut old = [
            fixture.spawn("old", false, false),
            fixture.spawn("old", false, false),
        ];
        old.sort_unstable();
        let expected_births = old.map(process_birth_fixture);
        fixture.spawn("current", true, false);
        let paths = install_paths(&fixture.root);
        let mut transaction =
            new_upgrade_transaction(&paths, "current".into(), "a".repeat(64), "b".repeat(64));
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::GenerationCommitted;
        let path = transaction_path(&fixture.root, &transaction.transaction_id);
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "current".into(),
                generation_path: paths.generations_dir.join("current"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: path.clone(),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };
        begin_post_commit_validation(&paths, &mut prepared).unwrap();
        for child in &mut fixture.children[..2] {
            assert!(child.try_wait().unwrap().is_some());
        }
        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["mcpClientRetirement"]["state"], "retired");
        assert_eq!(
            persisted["mcpClientRetirement"]["targets"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            persisted["mcpClientPopulation"]["before"],
            serde_json::json!({"state": "observed", "processCount": 2})
        );
        assert_eq!(
            persisted[POPULATION_EVIDENCE_FIELD]["before"],
            json!(expected_births),
        );
        let arrival = fixture.spawn("current", false, false);
        accept_prepared_payload_transaction(
            &paths,
            &mut prepared,
            PostCommitValidationReceipt {
                dashboard_summary: "fixture".into(),
                presentation_summary: "fixture".into(),
            },
            None,
        )
        .unwrap();
        assert_eq!(
            prepared.transaction.terminal_result.as_deref(),
            Some("accepted")
        );
        assert_eq!(
            prepared.transaction.successor_fields["mcpClientRetirement"]["state"],
            "ready"
        );
        assert_eq!(
            prepared.transaction.successor_fields["mcpClientRetirement"]["reconnectRequired"],
            true
        );
        assert_eq!(
            prepared.transaction.successor_fields["mcpClientRetirementHistory"][0]["state"],
            "retired"
        );
        assert_eq!(
            prepared.transaction.successor_fields[POPULATION_EVIDENCE_FIELD]["after"],
            json!([process_birth_fixture(arrival)]),
        );
        let status = workstation_upgrade_status_for_root(&fixture.root).unwrap();
        assert!(status["latestTransaction"]
            .get(POPULATION_EVIDENCE_FIELD)
            .is_none());
        assert_eq!(
            status["latestTransaction"]["mcpClientPopulation"],
            serde_json::json!({
                "schemaVersion": "agent-browser.mcp-client-population.v1",
                "before": {"state": "observed", "processCount": 2},
                "after": {"state": "observed", "processCount": 1}
            })
        );
        for child in &mut fixture.children[2..] {
            assert!(child.try_wait().unwrap().is_none());
        }
    }

    #[test]
    fn recovery_reports_exact_survivor_and_unreaped_exit() {
        use super::super::*;

        let mut fixture = Fixture::new();
        let retired_pid = fixture.spawn("old", false, false);
        fixture.spawn("current", false, false);
        fixture.spawn("old", true, false);
        let paths = install_paths(&fixture.root);
        let mut transaction =
            new_upgrade_transaction(&paths, "current".into(), "a".repeat(64), "b".repeat(64));
        record_population_before(&fixture.root, &mut transaction);
        retire(&fixture.root, |receipt| {
            transaction
                .successor_fields
                .insert("mcpClientRetirement".to_string(), receipt.clone());
            Ok(())
        })
        .unwrap();
        let retired_stat = || fs::read_to_string(format!("/proc/{retired_pid}/stat")).unwrap();
        let assert_unreaped = || {
            let stat = retired_stat();
            assert!(stat.rsplit_once(')').unwrap().1.starts_with(" Z "));
        };
        assert_unreaped();
        fixture.spawn("current", false, false);
        record_population_after(&fixture.root, &mut transaction);
        assert_unreaped();
        write_private_json_atomic(
            &transaction_path(&fixture.root, &transaction.transaction_id),
            &transaction,
        )
        .unwrap();

        let status = workstation_upgrade_status_for_root(&fixture.root).unwrap();
        let latest = &status["latestTransaction"];
        let recovery = &latest["mcpClientRecovery"];
        assert_eq!(latest[POPULATION_FIELD]["before"]["processCount"], 2);
        assert_eq!(latest[POPULATION_FIELD]["after"]["processCount"], 2);
        assert_eq!(recovery["state"], "observed");
        assert_eq!(recovery["returnedCount"], 1);
        assert_eq!(recovery["needsAttentionCount"], 1);
        assert_eq!(recovery["unknownCount"], 0);
        assert!(recovery["reconnectGuidance"]
            .as_str()
            .unwrap()
            .contains("affected MCP client"));
        assert_eq!(latest["mcpClientRetirement"]["reconnectRequired"], true);
        let output = json!([recovery, latest[POPULATION_FIELD]]).to_string();
        for private_field in ["startToken", "executablePath", "signalingPid", "pid"] {
            assert!(
                !output.contains(&format!(r#""{private_field}""#)),
                "{output}"
            );
        }
        assert!(latest.get(POPULATION_EVIDENCE_FIELD).is_none());
    }

    #[test]
    fn recovery_reports_stale_survivor_as_needing_attention() {
        use super::super::*;

        let mut fixture = Fixture::new();
        fixture.spawn("old", false, false);
        let paths = install_paths(&fixture.root);
        let mut transaction =
            new_upgrade_transaction(&paths, "current".into(), "a".repeat(64), "b".repeat(64));
        record_population_before(&fixture.root, &mut transaction);
        record_population_after(&fixture.root, &mut transaction);

        let recovery = &transaction.successor_fields[RECOVERY_FIELD];
        assert_eq!(recovery["state"], "observed");
        assert_eq!(recovery["returnedCount"], 0);
        assert_eq!(recovery["needsAttentionCount"], 1);
        assert_eq!(recovery["unknownCount"], 0);
        assert!(recovery["reconnectGuidance"].is_string());
        assert!(fixture.children[0].try_wait().unwrap().is_none());
    }

    #[test]
    fn recovery_reports_unknown_for_reused_pid_and_unavailable_baseline() {
        use super::super::*;

        let mut fixture = Fixture::new();
        fixture.spawn("current", false, false);
        let paths = install_paths(&fixture.root);
        let mut transaction =
            new_upgrade_transaction(&paths, "current".into(), "a".repeat(64), "b".repeat(64));
        record_population_before(&fixture.root, &mut transaction);
        transaction
            .successor_fields
            .get_mut(POPULATION_EVIDENCE_FIELD)
            .unwrap()["before"][0]["startToken"] = json!("linux:fixture-previous-boot:1");
        record_population_after(&fixture.root, &mut transaction);
        let recovery = &transaction.successor_fields["mcpClientRecovery"];
        assert_eq!(recovery["state"], "unknown");
        assert_eq!(recovery["returnedCount"], 0);
        assert_eq!(recovery["needsAttentionCount"], 0);
        assert_eq!(recovery["unknownCount"], 1);
        assert!(recovery["reconnectGuidance"].is_string());

        let (before, evidence) =
            population_receipts(observe_population(&fixture.root, Duration::ZERO));
        transaction
            .successor_fields
            .get_mut(POPULATION_FIELD)
            .unwrap()["before"] = before;
        transaction
            .successor_fields
            .get_mut(POPULATION_EVIDENCE_FIELD)
            .unwrap()["before"] = evidence;
        record_population_after(&fixture.root, &mut transaction);
        let recovery = &transaction.successor_fields["mcpClientRecovery"];
        assert_eq!(recovery["state"], "unknown");
        assert!(recovery["returnedCount"].is_null());
        assert!(recovery["needsAttentionCount"].is_null());
        assert!(recovery["unknownCount"].is_null());
        assert!(recovery["reconnectGuidance"].is_string());
    }

    #[test]
    fn forward_only_failure_converges_mcp_clients_on_selected_candidate() {
        use super::super::*;
        let mut fixture = Fixture::new();
        fixture.spawn("old", false, false);
        fixture.spawn("current", false, false);
        let paths = install_paths(&fixture.root);
        let mut transaction =
            new_upgrade_transaction(&paths, "current".into(), "a".repeat(64), "b".repeat(64));
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::PostCommitValidating;
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "current".into(),
                generation_path: paths.generations_dir.join("current"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path(&fixture.root, &transaction.transaction_id),
            transaction,
            previous_selector: Some("generations/old".into()),
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };
        let error =
            rollback_prepared_payload_transaction(&paths, &mut prepared, true, "fixture_failure")
                .unwrap_err();
        assert!(error.contains("install_transaction_forward_only"));
        assert_eq!(selected_generation_id(&paths).as_deref(), Some("current"));
        assert!(fixture.children[0].try_wait().unwrap().is_some());
        assert!(fixture.children[1].try_wait().unwrap().is_none());
        assert_eq!(
            prepared.transaction.successor_fields["mcpClientRetirement"]["state"],
            "retired"
        );
        assert_eq!(inventory(&fixture.root).unwrap().stale_count, 0);
        assert_eq!(
            prepared.transaction.successor_fields[POPULATION_FIELD]["after"],
            json!({"state": "observed", "processCount": 1}),
        );
    }

    #[test]
    fn population_observation_distinguishes_empty_unavailable_and_timed_out_inventory() {
        let fixture = Fixture::new();
        assert_eq!(
            population_receipts(observe_population(&fixture.root, POPULATION_SCAN_BUDGET)),
            (json!({"state": "observed", "processCount": 0}), json!([])),
        );
        assert_eq!(
            population_receipts(observe_population(&fixture.root, Duration::ZERO)),
            (
                json!({"state": "unavailable", "processCount": null, "reason": "deadline_elapsed"}),
                Value::Null
            ),
        );
        fs::remove_file(fixture.root.join(".local/lib/agent-browser/current")).unwrap();
        std::os::unix::fs::symlink(
            "generations/missing",
            fixture.root.join(".local/lib/agent-browser/current"),
        )
        .unwrap();
        assert_eq!(
            population_receipts(observe_population(&fixture.root, POPULATION_SCAN_BUDGET)),
            (
                json!({"state": "unavailable", "processCount": null, "reason": "inventory_unavailable"}),
                Value::Null
            ),
        );
    }

    #[test]
    fn resume_does_not_invent_a_missing_pre_retirement_population() {
        use super::super::*;
        let mut fixture = Fixture::new();
        let paths = install_paths(&fixture.root);
        let mut transaction =
            new_upgrade_transaction(&paths, "current".into(), "a".repeat(64), "b".repeat(64));
        transaction.successor_fields.insert(
            "mcpClientRetirement".to_string(),
            json!({"state": "retired", "reconnectRequired": true}),
        );
        fixture.spawn("current", false, false);

        record_population_before(&fixture.root, &mut transaction);
        record_population_after(&fixture.root, &mut transaction);

        assert_eq!(
            transaction.successor_fields[POPULATION_FIELD],
            json!({
                "schemaVersion": "agent-browser.mcp-client-population.v1",
                "before": {
                    "state": "unavailable",
                    "processCount": null,
                    "reason": "baseline_not_recorded",
                },
                "after": {"state": "observed", "processCount": 1}
            }),
        );
        assert_eq!(
            transaction.successor_fields[POPULATION_EVIDENCE_FIELD]["before"],
            Value::Null
        );
    }

    #[test]
    fn rollback_keeps_original_outcome_when_population_inventory_is_unavailable() {
        use super::super::*;
        let fixture = Fixture::new();
        let paths = install_paths(&fixture.root);
        let mut transaction =
            new_upgrade_transaction(&paths, "current".into(), "a".repeat(64), "b".repeat(64));
        transaction.state = crate::runtime_adoption::UpgradeTransactionState::CandidateReady;
        record_population_before(&fixture.root, &mut transaction);
        let mut prepared = PreparedPayloadTransaction {
            staged: StagedWorkstationGeneration {
                generation_id: "current".into(),
                generation_path: paths.generations_dir.join("current"),
                binary_sha256: "a".repeat(64),
                support_manifest_sha256: "b".repeat(64),
                rendered_units: Vec::new(),
            },
            transaction_path: transaction_path(&fixture.root, &transaction.transaction_id),
            transaction,
            previous_selector: None,
            runtime_handoffs: Vec::new(),
            dashboard_candidate: None,
        };
        fs::remove_file(&paths.current_selector).unwrap();
        std::os::unix::fs::symlink("generations/missing", &paths.current_selector).unwrap();

        let error = rollback_resumed_transaction(
            &paths,
            &mut prepared,
            false,
            None,
            "fixture_rollback_reason",
            "fixture_original_failure".to_string(),
        );

        assert_eq!(error, "fixture_original_failure");
        let latest =
            &workstation_upgrade_status_for_root(&fixture.root).unwrap()["latestTransaction"];
        assert_eq!(latest["terminalResult"], "old_generation_preserved");
        assert_eq!(latest["stopReason"], "fixture_rollback_reason");
        assert_eq!(
            latest[POPULATION_FIELD]["after"],
            json!({"state": "unavailable", "processCount": null, "reason": "inventory_unavailable"}),
        );
    }

    #[test]
    fn failed_first_install_cannot_hide_clients_by_removing_selection() {
        let mut fixture = Fixture::new();
        fixture.spawn("current", false, false);
        fs::remove_file(fixture.root.join(".local/lib/agent-browser/current")).unwrap();
        assert_eq!(inventory(&fixture.root).unwrap().stale_count, 1);
        retire(&fixture.root, |_| Ok(())).unwrap();
        assert!(fixture.children[0].try_wait().unwrap().is_some());
    }

    #[test]
    fn changed_process_birth_cannot_be_signaled() {
        let mut fixture = Fixture::new();
        fixture.spawn("old", false, false);
        let mut identity = inventory(&fixture.root).unwrap().clients[0]
            .identity
            .clone();
        identity.start_token.push_str("changed");
        assert!(VerifiedProcessTermination::open(&identity).is_err());
        assert!(fixture.children[0].try_wait().unwrap().is_none());
    }

    #[test]
    fn runtime_home_is_positive_installation_ownership_evidence() {
        let root = Path::new("/synthetic/operator");
        assert!(in_installation(root, b"HOME=/synthetic/operator\0"));
        assert!(!in_installation(root, b"HOME=/synthetic/development\0"));
        assert!(in_installation(
            root,
            b"HOME=/synthetic/development\0AGENT_BROWSER_HOME=/synthetic/operator/.agent-browser\0"
        ));
        assert!(!in_installation(
            root,
            b"HOME=/synthetic/operator\0AGENT_BROWSER_WORKSTATION_ROOT=/synthetic/development\0"
        ));
        assert!(!in_installation(root, b"PATH=/usr/bin\0"));
    }

    #[test]
    fn exact_role_and_generation_boundaries_and_broken_selection() {
        assert!(is_mcp_command(
            b"agent-browser\0--session\0one\0mcp\0serve\0"
        ));
        assert!(!is_mcp_command(b"agent-browser\0eval\0mcp serve\0"));
        assert!(is_mcp_command(
            b"agent-browser\0mcp\0serve\0--session\0one\0--json\0"
        ));
        assert!(!is_mcp_command(b"agent-browser\0eval\0mcp\0serve\0"));
        assert!(!is_mcp_command(b"agent-browser\0mcp\0serve\0other\0"));
        assert!(installed_generation(
            Path::new("/install/generations"),
            Path::new("/install/generations/old/bin/agent-browser")
        )
        .is_some());
        assert!(installed_generation(
            Path::new("/install/generations"),
            Path::new("/install/generations/old/bin/foreign")
        )
        .is_none());
        assert!(installed_generation(
            Path::new("/install/generations"),
            Path::new("/install-dev/generations/old/bin/agent-browser")
        )
        .is_none());
        let fixture = Fixture::new();
        fs::remove_file(fixture.root.join(".local/lib/agent-browser/current")).unwrap();
        std::os::unix::fs::symlink(
            "generations/missing",
            fixture.root.join(".local/lib/agent-browser/current"),
        )
        .unwrap();
        assert!(inventory(&fixture.root).is_err());
    }
}
