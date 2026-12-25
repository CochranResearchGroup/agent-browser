//! Separate, receipt-bound retirement of local Agent Browser machinery.
use super::{workstation_root, WorkstationLock};
use crate::process_identity::RecordedProcessIdentity;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[path = "terminal_shutdown_linux.rs"]
#[cfg(target_os = "linux")]
mod linux;

const PLAN_SCHEMA: &str = "agent-browser.terminal-shutdown-plan.v1";
const RECEIPT_SCHEMA: &str = "agent-browser.terminal-shutdown-receipt.v1";
const DEADLINE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Disposition {
    Preserve,
    Close,
    RejectAsAmbiguous,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BrowserTarget {
    id: String,
    profile_id: String,
    session_ids: Vec<String>,
    tab_ids: Vec<String>,
    process: Option<RecordedProcessIdentity>,
    profile_path: Option<PathBuf>,
    cdp_port: Option<u16>,
    cdp_identity: Option<String>,
    profile_lock: Option<PathBuf>,
    disposition: Disposition,
    blocker: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MachineTarget {
    process: RecordedProcessIdentity,
    role: String,
    generation: String,
    sockets: Vec<PathBuf>,
    tcp_listener_inodes: Vec<String>,
}

impl MachineTarget {
    fn matches_current(&self, current: &Self) -> bool {
        self.process == current.process
            && self.role == current.role
            && self.generation == current.generation
            && current
                .sockets
                .iter()
                .all(|socket| self.sockets.contains(socket))
            && current
                .tcp_listener_inodes
                .iter()
                .all(|inode| self.tcp_listener_inodes.contains(inode))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UnitTarget {
    name: String,
    invocation: String,
    fragment: PathBuf,
    main: Option<RecordedProcessIdentity>,
    control_group: String,
    tcp_listener_inodes: Vec<String>,
}

impl UnitTarget {
    fn matches_current(&self, current: &Self) -> bool {
        self.name == current.name
            && self.invocation == current.invocation
            && self.fragment == current.fragment
            && self.main == current.main
            && self.control_group == current.control_group
            && current
                .tcp_listener_inodes
                .iter()
                .all(|inode| self.tcp_listener_inodes.contains(inode))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CoordinationObservation {
    name: String,
    state: String,
    sha256: Option<String>,
    transaction_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    observation_error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AuthorityTargets {
    profile_owners: Vec<agent_browser_lease_authority::ProfileOwner>,
    service_session_fingerprints: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Targets {
    root: PathBuf,
    boot: String,
    socket_directory: PathBuf,
    browsers: Vec<BrowserTarget>,
    machinery: Vec<MachineTarget>,
    units: Vec<UnitTarget>,
    coordination: Vec<CoordinationObservation>,
    authority: AuthorityTargets,
    blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Plan {
    schema_version: String,
    deadline_ms: u64,
    targets: Targets,
    digest: String,
}

impl Plan {
    fn new(targets: Targets) -> Result<Self, String> {
        let mut plan = Self {
            schema_version: PLAN_SCHEMA.into(),
            deadline_ms: DEADLINE.as_millis() as u64,
            targets,
            digest: String::new(),
        };
        plan.digest = digest(&plan)?;
        Ok(plan)
    }

    fn selections(&self) -> BTreeMap<String, Disposition> {
        self.targets
            .browsers
            .iter()
            .filter(|target| target.disposition != Disposition::RejectAsAmbiguous)
            .map(|target| (target.id.clone(), target.disposition))
            .collect()
    }

    fn validate(&self, expected: &str, root: &Path) -> Result<(), String> {
        if self.targets.root != root
            || self.digest != expected
            || &Self::new(self.targets.clone())? != self
        {
            return Err("terminal_shutdown_plan_identity_mismatch".into());
        }
        if !self.targets.blockers.is_empty()
            || self
                .targets
                .browsers
                .iter()
                .any(|b| b.disposition == Disposition::RejectAsAmbiguous || b.blocker.is_some())
        {
            return Err("terminal_shutdown_plan_rejected_as_ambiguous".into());
        }
        let pids: BTreeSet<_> = self
            .targets
            .browsers
            .iter()
            .filter_map(|b| b.process.as_ref().map(|process| process.pid))
            .chain(self.targets.machinery.iter().map(|m| m.process.pid))
            .collect();
        if pids.len() != self.targets.browsers.len() + self.targets.machinery.len() {
            return Err("terminal_shutdown_conflicting_process_targets".into());
        }
        Ok(())
    }
}

fn digest(value: &impl Serialize) -> Result<String, String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", Sha256::digest(&bytes)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Planned,
    Prepared,
    AuthorityReleased,
    Retiring,
    Completed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CloseCheckpoint {
    Uncertain,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BrowserPostcondition {
    id: String,
    process: String,
    cdp: String,
    profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    observation_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Postconditions {
    browsers: Vec<BrowserPostcondition>,
    authority: Value,
    machinery: Value,
    listeners: Value,
    drain: Vec<CoordinationObservation>,
    transactions: Vec<CoordinationObservation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    schema_version: String,
    plan: Plan,
    phase: Phase,
    close: BTreeMap<String, CloseCheckpoint>,
    postconditions: Option<Postconditions>,
    last_error: Option<String>,
}

impl Receipt {
    fn prepared(plan: Plan) -> Self {
        Self {
            schema_version: RECEIPT_SCHEMA.into(),
            plan,
            phase: Phase::Planned,
            close: BTreeMap::new(),
            postconditions: None,
            last_error: None,
        }
    }
}

/// The process executing an operation owns one monotonic budget. No stage
/// starts, waits, or escalates using a fresh timeout.
#[derive(Debug, Clone, Copy)]
struct Budget(Instant);

impl Budget {
    fn new() -> Self {
        Self(Instant::now() + DEADLINE)
    }

    fn remaining(self) -> Result<Duration, String> {
        self.0
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
            .ok_or_else(|| "terminal_shutdown_deadline_exhausted".into())
    }
}

trait Effects {
    fn verify_new_plan(&self, plan: &Plan, budget: Budget) -> Result<(), String>;
    fn prepare(&mut self, receipt: &Receipt, budget: Budget) -> Result<(), String>;
    fn release_authority(&mut self, plan: &Plan, budget: Budget) -> Result<(), String>;
    fn observe_browser(
        &self,
        target: &BrowserTarget,
        budget: Budget,
    ) -> Result<BrowserPostcondition, String>;
    fn close_browser(
        &mut self,
        plan_digest: &str,
        target: &BrowserTarget,
        budget: Budget,
    ) -> Result<(), String>;
    fn retire_machinery(&mut self, plan: &Plan, budget: Budget) -> Result<(), String>;
    /// Return evidence even when independent observations cannot all be proved.
    fn observe_postconditions(
        &self,
        receipt: &Receipt,
        budget: Budget,
    ) -> (Postconditions, Result<(), String>);
}

fn execute(
    receipt: &mut Receipt,
    effects: &mut impl Effects,
    checkpoint: impl Fn(&Receipt) -> Result<(), String>,
    budget: Budget,
) -> Result<(), String> {
    budget.remaining()?;
    if receipt.phase == Phase::Planned {
        effects.verify_new_plan(&receipt.plan, budget)?;
        receipt.phase = Phase::Prepared;
        checkpoint(receipt)?;
    }
    effects.prepare(receipt, budget)?;
    if receipt.phase == Phase::Completed {
        // Replay is observation-only. A completed result does not authorize
        // a shutdown of subsequently started machinery or any new browser.
        effects.observe_postconditions(receipt, budget).1?;
        return Ok(());
    }
    if receipt.phase == Phase::Prepared {
        budget.remaining()?;
        effects.release_authority(&receipt.plan, budget)?;
        receipt.phase = Phase::AuthorityReleased;
        checkpoint(receipt)?;
    }
    for target in &receipt.plan.targets.browsers {
        budget.remaining()?;
        let observation = effects.observe_browser(target, budget)?;
        if target.disposition == Disposition::Preserve {
            verify_preserve(&observation)?;
            continue;
        }
        if closed_verified(&observation) {
            receipt
                .close
                .insert(target.id.clone(), CloseCheckpoint::Closed);
            checkpoint(receipt)?;
            continue;
        }
        if receipt.close.contains_key(&target.id) {
            return Err(format!(
                "terminal_shutdown_browser_close_uncertain:{}",
                target.id
            ));
        }
        receipt
            .close
            .insert(target.id.clone(), CloseCheckpoint::Uncertain);
        checkpoint(receipt)?;
        budget.remaining()?;
        effects.close_browser(&receipt.plan.digest, target, budget)?;
        let observed = effects.observe_browser(target, budget)?;
        if !closed_verified(&observed) {
            return Err(format!(
                "terminal_shutdown_browser_close_unproved:{}",
                target.id
            ));
        }
        receipt
            .close
            .insert(target.id.clone(), CloseCheckpoint::Closed);
        checkpoint(receipt)?;
    }
    receipt.phase = Phase::Retiring;
    checkpoint(receipt)?;
    budget.remaining()?;
    effects.retire_machinery(&receipt.plan, budget)?;
    let (postconditions, settled) = effects.observe_postconditions(receipt, budget);
    receipt.postconditions = Some(postconditions);
    settled?;
    receipt.phase = Phase::Completed;
    receipt.last_error = None;
    checkpoint(receipt)
}

fn closed_verified(observed: &BrowserPostcondition) -> bool {
    observed.process == "exact_absent"
        && observed.cdp == "listener_absent"
        && observed.profile == "released"
}

fn verify_preserve(observation: &BrowserPostcondition) -> Result<(), String> {
    if observation.process == "same_live"
        && observation.cdp == "same_reachable"
        && observation.profile == "externally_occupied"
    {
        Ok(())
    } else {
        Err(format!(
            "terminal_shutdown_browser_preservation_unproved:{}",
            observation.id
        ))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Options {
    Plan(BTreeMap<String, Disposition>),
    Apply { path: PathBuf, expected: String },
}

fn options(args: &[String]) -> Result<Options, String> {
    let mut rest = args.iter().filter(|arg| arg.as_str() != "--json");
    match rest.next().map(String::as_str) {
        Some("plan") => {
            let mut selections = BTreeMap::new();
            while let Some(flag) = rest.next() {
                let disposition = match flag.as_str() {
                    "--preserve" => Disposition::Preserve,
                    "--close" => Disposition::Close,
                    _ => return Err(format!("terminal_shutdown_invalid_plan_argument:{flag}")),
                };
                let id = rest
                    .next()
                    .filter(|value| !value.starts_with('-'))
                    .ok_or("terminal_shutdown_browser_id_required")?;
                if selections.insert(id.clone(), disposition).is_some() {
                    return Err(format!(
                        "terminal_shutdown_duplicate_browser_disposition:{id}"
                    ));
                }
            }
            Ok(Options::Plan(selections))
        }
        Some("apply") => {
            let mut path = None;
            let mut expected = None;
            while let Some(flag) = rest.next() {
                let value = rest
                    .next()
                    .filter(|value| !value.starts_with('-'))
                    .ok_or("terminal_shutdown_option_value_required")?;
                match flag.as_str() {
                    "--plan" if path.is_none() => path = Some(PathBuf::from(value)),
                    "--expected-digest" if expected.is_none() => expected = Some(value.clone()),
                    _ => return Err(format!("terminal_shutdown_invalid_apply_argument:{flag}")),
                }
            }
            let expected = expected
                .filter(|hash: &String| {
                    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
                })
                .ok_or("terminal_shutdown_expected_digest_required")?;
            Ok(Options::Apply {
                path: path.ok_or("terminal_shutdown_plan_file_required")?,
                expected,
            })
        }
        _ => Err("terminal_shutdown_requires_plan_or_apply".into()),
    }
}

#[cfg(target_os = "linux")]
pub(super) fn run(args: &[String]) -> Result<Value, String> {
    let options = options(args)?;
    let budget = Budget::new();
    let root = workstation_root()?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    match options {
        Options::Plan(selections) => {
            let adapter = linux::LocalEffects::new(root)?;
            let plan = Plan::new(adapter.observe_targets(&selections, budget)?)?;
            serde_json::to_value(plan).map_err(|e| e.to_string())
        }
        Options::Apply { path, expected } => {
            let plan: Plan = read_json(&path)?;
            plan.validate(&expected, &root)?;
            let _writer = WorkstationLock::acquire(&root)?;
            let adapter = linux::LocalEffects::new(root.clone())?;
            apply_plan(plan, &root, adapter, budget)
        }
    }
}

/// Native host-side authorization for the private Linux control request.
pub(super) fn authorize_host_preparation(
    peer_pid: u32,
    socket_dir: &Path,
    digest: &str,
) -> Result<(), String> {
    let root = dirs::home_dir()
        .ok_or("terminal_shutdown_home_unavailable")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !super::writer::terminal_writer_matches(&root, peer_pid)? {
        return Err("terminal_shutdown_host_peer_has_no_workstation_writer_claim".into());
    }
    let path = root
        .join(".agent-browser/convergence/terminal-shutdown")
        .join(format!("{digest}.json"));
    let receipt: Receipt = read_json(&path)?;
    receipt.plan.validate(digest, &root)?;
    let current = crate::process_identity::capture_process_identity(std::process::id(), None, None)
        .ok_or("terminal_shutdown_host_process_identity_unavailable")?;
    if receipt.schema_version != RECEIPT_SCHEMA
        || matches!(receipt.phase, Phase::Planned | Phase::Completed)
        || crate::process_identity::current_boot_epoch().as_ref()
            != Some(&receipt.plan.targets.boot)
        || !receipt.plan.targets.machinery.iter().any(|host| {
            host.role == "runtime_host"
                && host.process == current
                && host.sockets.contains(&socket_dir.join("runtime-host.sock"))
        })
    {
        return Err("terminal_shutdown_host_not_in_live_workstation_plan".into());
    }
    Ok(())
}

/// CLOCK_MONOTONIC deadlines only cross a verified shared Linux time namespace.
pub(crate) fn terminal_host_monotonic_nanos() -> Result<u64, String> {
    let mut clock = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock is writable for the duration of this call.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut clock) } != 0 {
        return Err("terminal_shutdown_monotonic_clock_unavailable".into());
    }
    u64::try_from(i128::from(clock.tv_sec) * 1_000_000_000 + i128::from(clock.tv_nsec))
        .map_err(|_| "terminal_shutdown_monotonic_clock_unavailable".into())
}

pub(crate) fn terminal_host_deadline(peer: u32, nanos: Option<u64>) -> Result<Instant, String> {
    use std::os::unix::fs::MetadataExt;

    let nanos = nanos.ok_or("terminal_shutdown_host_deadline_unavailable")?;
    let time_namespace = |pid| {
        fs::metadata(format!("/proc/{pid}/ns/time"))
            .map(|metadata| (metadata.dev(), metadata.ino()))
            .map_err(|_| "terminal_shutdown_host_time_namespace_unavailable")
    };
    if time_namespace(peer)? != time_namespace(std::process::id())? {
        return Err("terminal_shutdown_host_time_namespace_mismatch".into());
    }
    // Take the local sample first so conversion cannot extend the caller's bound.
    let observed = Instant::now();
    let remaining = nanos
        .checked_sub(terminal_host_monotonic_nanos()?)
        .filter(|remaining| *remaining != 0)
        .map(Duration::from_nanos)
        .ok_or("terminal_shutdown_host_preparation_deadline_exhausted")?;
    if remaining > DEADLINE {
        return Err("terminal_shutdown_host_deadline_out_of_scope".into());
    }
    Ok(observed + remaining)
}

#[cfg(test)]
pub(crate) fn terminal_host_fixture_writer(root: &Path, socket_dir: &Path) -> (String, impl Drop) {
    let plan = Plan::new(Targets {
        root: root.to_path_buf(),
        boot: crate::process_identity::current_boot_epoch().unwrap(),
        socket_directory: socket_dir.to_path_buf(),
        browsers: Vec::new(),
        machinery: vec![MachineTarget {
            process: crate::process_identity::capture_process_identity(
                std::process::id(),
                None,
                None,
            )
            .unwrap(),
            generation: "fixture".into(),
            role: "runtime_host".into(),
            sockets: vec![socket_dir.join("runtime-host.sock")],
            tcp_listener_inodes: Vec::new(),
        }],
        units: Vec::new(),
        coordination: Vec::new(),
        authority: AuthorityTargets::default(),
        blockers: Vec::new(),
    })
    .unwrap();
    let writer = WorkstationLock::acquire(root).unwrap();
    let digest = plan.digest.clone();
    let mut receipt = Receipt::prepared(plan);
    receipt.phase = Phase::Prepared;
    let path = root
        .join(".agent-browser/convergence/terminal-shutdown")
        .join(format!("{digest}.json"));
    crate::runtime_reset::persist_private_receipt(&path, &receipt).unwrap();
    (digest, writer)
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    use std::io::Read;
    const LIMIT: u64 = 2 * 1024 * 1024;
    use std::os::unix::fs::OpenOptionsExt;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("terminal_shutdown_record_requires_regular_file".into());
    }
    let mut file = file.take(LIMIT + 1);
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err("terminal_shutdown_record_too_large".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("terminal_shutdown_record_invalid:{e}"))
}

fn apply_plan(
    plan: Plan,
    root: &Path,
    mut adapter: impl Effects,
    budget: Budget,
) -> Result<Value, String> {
    let path = root
        .join(".agent-browser/convergence/terminal-shutdown")
        .join(format!("{}.json", plan.digest));
    let mut receipt = if path.try_exists().map_err(|e| e.to_string())? {
        let receipt: Receipt = read_json(&path)?;
        if receipt.plan != plan || receipt.schema_version != RECEIPT_SCHEMA {
            return Err("terminal_shutdown_checkpoint_identity_mismatch".into());
        }
        receipt
    } else {
        Receipt::prepared(plan)
    };
    let checkpoint =
        |receipt: &Receipt| crate::runtime_reset::persist_private_receipt(&path, receipt);
    let replayed = receipt.phase == Phase::Completed;
    if !replayed {
        // A prior attempt's evidence cannot attest to this attempt's state.
        receipt.postconditions = None;
    }
    let result = execute(&mut receipt, &mut adapter, checkpoint, budget);
    if let Err(error) = result {
        if receipt.phase != Phase::Completed {
            if receipt.postconditions.is_none() {
                receipt.postconditions = Some(adapter.observe_postconditions(&receipt, budget).0);
            }
            receipt.last_error = Some(error.clone());
            checkpoint(&receipt)?;
        }
        return Err(format!(
            "{error}; terminal shutdown receipt={}",
            path.display()
        ));
    }
    Ok(json!({"receipt":path,"result":receipt,"replayed":replayed}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn make_plan(disposition: Disposition) -> Plan {
        let process = RecordedProcessIdentity {
            pid: 1234,
            start_token: "linux:original".into(),
            executable_path: Some("/fixture/browser".into()),
            browser_family: Some("chrome".into()),
        };
        let mut host = process.clone();
        host.pid = 1235;
        host.executable_path = Some("/fixture/agent-browser".into());
        let mut candidate = host.clone();
        candidate.pid = 1236;
        candidate.executable_path = Some("/fixture/agent-browser-candidate".into());
        Plan::new(Targets {
            root: "/fixture".into(),
            boot: "linux:boot".into(),
            socket_directory: "/fixture/runtime".into(),
            browsers: vec![BrowserTarget {
                id: "original".into(),
                profile_id: "profile".into(),
                session_ids: vec!["original-task".into()],
                tab_ids: vec!["original-tab".into()],
                process: Some(process),
                profile_path: Some("/fixture/profile".into()),
                cdp_port: Some(9123),
                cdp_identity: Some("same-endpoint".into()),
                profile_lock: Some("fixture-1234".into()),
                disposition,
                blocker: None,
            }],
            machinery: vec![
                MachineTarget {
                    process: host,
                    role: "runtime_host".into(),
                    generation: "selected".into(),
                    sockets: vec!["/fixture/runtime/runtime-host.sock".into()],
                    tcp_listener_inodes: vec![],
                },
                MachineTarget {
                    process: candidate,
                    role: "runtime_host".into(),
                    generation: "failed-candidate".into(),
                    sockets: vec!["/fixture/candidate/runtime-host.sock".into()],
                    tcp_listener_inodes: vec![],
                },
            ],
            units: Vec::new(),
            coordination: vec![
                CoordinationObservation {
                    name: "legacy_drain".into(),
                    state: "malformed_retained".into(),
                    sha256: Some("old-drain".into()),
                    transaction_state: None,
                    observation_error: None,
                },
                CoordinationObservation {
                    name: "upgrade_transaction:fixture".into(),
                    state: "observed_retained".into(),
                    sha256: Some("old-transaction".into()),
                    transaction_state: Some("failed_preserved_old_generation".into()),
                    observation_error: None,
                },
            ],
            authority: AuthorityTargets::default(),
            blockers: Vec::new(),
        })
        .unwrap()
    }

    #[derive(Default)]
    struct Fixture {
        visits: RefCell<Vec<&'static str>>,
        browser_absent: bool,
        uncertain_close: bool,
        fail_retire: bool,
    }

    impl Effects for Fixture {
        fn verify_new_plan(&self, _: &Plan, _: Budget) -> Result<(), String> {
            self.visits.borrow_mut().push("plan_verified");
            Ok(())
        }
        fn prepare(&mut self, _receipt: &Receipt, _: Budget) -> Result<(), String> {
            self.visits.borrow_mut().push("prepare");
            Ok(())
        }
        fn release_authority(&mut self, _: &Plan, _: Budget) -> Result<(), String> {
            self.visits.borrow_mut().push("authority_released");
            Ok(())
        }
        fn observe_browser(
            &self,
            target: &BrowserTarget,
            _: Budget,
        ) -> Result<BrowserPostcondition, String> {
            self.visits.borrow_mut().push("browser_observed");
            let (process, cdp, profile) = if self.browser_absent {
                ("exact_absent", "listener_absent", "released")
            } else {
                ("same_live", "same_reachable", "externally_occupied")
            };
            Ok(BrowserPostcondition {
                id: target.id.clone(),
                process: process.into(),
                cdp: cdp.into(),
                profile: profile.into(),
                observation_error: None,
            })
        }
        fn close_browser(&mut self, _: &str, _: &BrowserTarget, _: Budget) -> Result<(), String> {
            self.visits.borrow_mut().push("browser_close");
            if self.uncertain_close {
                return Err("transport_lost_after_close_might_have_run".into());
            }
            self.browser_absent = true;
            Ok(())
        }
        fn retire_machinery(&mut self, _: &Plan, _: Budget) -> Result<(), String> {
            self.visits.borrow_mut().push("retire");
            if self.fail_retire {
                Err("fixture_retirement_timeout".into())
            } else {
                Ok(())
            }
        }
        fn observe_postconditions(
            &self,
            receipt: &Receipt,
            budget: Budget,
        ) -> (Postconditions, Result<(), String>) {
            self.visits.borrow_mut().push("settle");
            let browsers = receipt
                .plan
                .targets
                .browsers
                .iter()
                .map(|target| self.observe_browser(target, budget))
                .collect::<Result<_, _>>()
                .unwrap();
            let (drain, transactions) = receipt
                .plan
                .targets
                .coordination
                .iter()
                .cloned()
                .partition(|record| record.name == "legacy_drain");
            let (machinery, status) = if self.fail_retire {
                let error = "fixture_machinery_observation_unavailable";
                (
                    json!({"status":"unavailable","error":error}),
                    Err(error.into()),
                )
            } else {
                (json!("exact_absent"), Ok(()))
            };
            (
                Postconditions {
                    browsers,
                    authority: json!("released"),
                    machinery,
                    listeners: json!("verified_absent"),
                    drain,
                    transactions,
                },
                status,
            )
        }
    }

    #[test]
    fn terminal_shutdown_plans_and_replays_in_a_browserless_private_namespace() {
        let root =
            std::env::temp_dir().join(format!("ab-terminal-no-browser-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let socket_dir = root.join("sockets");
        fs::create_dir(&socket_dir).unwrap();
        let guard = crate::test_utils::EnvGuard::new(&[
            "HOME",
            "AGENT_BROWSER_SOCKET_DIR",
            "AGENT_BROWSER_WORKSTATION_ROOT",
            "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
            "AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE",
        ]);
        guard.set("HOME", root.to_str().unwrap());
        guard.set("AGENT_BROWSER_WORKSTATION_ROOT", root.to_str().unwrap());
        guard.set("AGENT_BROWSER_SOCKET_DIR", socket_dir.to_str().unwrap());
        guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
        guard.remove("AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE");
        let plan = run(&["plan".into()]).unwrap();
        assert_eq!(plan["targets"]["blockers"], json!([]));
        assert_eq!(plan["targets"]["browsers"], json!([]));
        assert_eq!(plan["targets"]["units"], json!([]));
        assert!(
            !root.join(".agent-browser").exists(),
            "inspection must not create runtime state"
        );

        let plan_path = root.join("plan.json");
        fs::write(&plan_path, serde_json::to_vec(&plan).unwrap()).unwrap();
        let args = vec![
            "apply".into(),
            "--plan".into(),
            plan_path.to_string_lossy().into_owned(),
            "--expected-digest".into(),
            plan["digest"].as_str().unwrap().into(),
        ];
        let parsed_plan: Plan = serde_json::from_value(plan).unwrap();
        let partial_path = root
            .join(".agent-browser/convergence/terminal-shutdown")
            .join(format!("{}.json", parsed_plan.digest));
        let error = apply_plan(
            parsed_plan,
            &root,
            linux::LocalEffects::new(root.clone()).unwrap(),
            Budget(Instant::now()),
        )
        .unwrap_err();
        assert!(error.starts_with("terminal_shutdown_deadline_exhausted"));
        let interrupted: Receipt = read_json(&partial_path).unwrap();
        assert_eq!(interrupted.phase, Phase::Planned);
        let observed = interrupted
            .postconditions
            .expect("typed deadline observations");
        assert!(observed.browsers.is_empty());
        for axis in [observed.authority, observed.machinery, observed.listeners] {
            assert_eq!(axis["status"], "unavailable");
            assert_eq!(axis["error"], "terminal_shutdown_deadline_exhausted");
        }
        assert_eq!(observed.drain[0].state, "observation_unavailable");
        assert_eq!(observed.transactions[0].state, "observation_unavailable");

        let first = run(&args).unwrap();
        assert_eq!(first["result"]["phase"], "completed");
        let receipt = first["receipt"].as_str().unwrap();
        let bytes = fs::read(receipt).unwrap();
        assert_eq!(run(&args).unwrap()["replayed"], true);
        assert_eq!(fs::read(receipt).unwrap(), bytes);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn terminal_shutdown_unavailable_history_is_advisory_during_plan_and_settlement() {
        let root =
            std::env::temp_dir().join(format!("ab-terminal-history-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let socket_dir = root.join("sockets");
        fs::create_dir(&socket_dir).unwrap();
        let guard = crate::test_utils::EnvGuard::new(&[
            "HOME",
            "AGENT_BROWSER_SOCKET_DIR",
            "AGENT_BROWSER_WORKSTATION_ROOT",
            "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
            "AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE",
        ]);
        guard.set("HOME", root.to_str().unwrap());
        guard.set("AGENT_BROWSER_WORKSTATION_ROOT", root.to_str().unwrap());
        guard.set("AGENT_BROWSER_SOCKET_DIR", socket_dir.to_str().unwrap());
        guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
        guard.remove("AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE");
        let history = root.join(".agent-browser/runtime-adoption/transactions");
        fs::create_dir_all(history.parent().unwrap()).unwrap();
        // ENOTDIR is deterministic even under privileged fixture runners.
        fs::write(&history, "unavailable history inventory").unwrap();
        let warning = json!({
            "name": "upgrade_transaction_inventory",
            "state": "observation_unavailable",
            "sha256": null,
            "transactionState": null,
        });
        let plan = run(&["plan".into()]).unwrap();
        assert_eq!(plan["targets"]["blockers"], json!([]));
        assert_eq!(plan["targets"]["browsers"], json!([]));
        assert_eq!(plan["targets"]["units"], json!([]));
        assert!(plan["targets"]["coordination"]
            .as_array()
            .unwrap()
            .contains(&warning));

        let plan_path = root.join("plan.json");
        fs::write(&plan_path, serde_json::to_vec(&plan).unwrap()).unwrap();
        let args = vec![
            "apply".into(),
            "--plan".into(),
            plan_path.to_string_lossy().into_owned(),
            "--expected-digest".into(),
            plan["digest"].as_str().unwrap().into(),
        ];
        let first = run(&args).unwrap();
        assert_eq!(first["result"]["phase"], "completed");
        assert!(first["result"]["postconditions"]["transactions"]
            .as_array()
            .unwrap()
            .contains(&warning));
        assert_eq!(
            fs::read_to_string(&history).unwrap(),
            "unavailable history inventory"
        );
        let receipt = first["receipt"].as_str().unwrap();
        let bytes = fs::read(receipt).unwrap();
        assert_eq!(run(&args).unwrap()["replayed"], true);
        assert_eq!(fs::read(receipt).unwrap(), bytes);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn terminal_shutdown_preserves_original_with_failed_metadata_and_two_generations() {
        let plan = make_plan(Disposition::Preserve);
        plan.validate(&plan.digest, Path::new("/fixture")).unwrap();
        let mut receipt = Receipt::prepared(plan);
        let mut effects = Fixture::default();
        execute(&mut receipt, &mut effects, |_| Ok(()), Budget::new()).unwrap();
        assert_eq!(receipt.phase, Phase::Completed);
        assert_eq!(
            *effects.visits.borrow(),
            [
                "plan_verified",
                "prepare",
                "authority_released",
                "browser_observed",
                "retire",
                "settle",
                "browser_observed"
            ]
        );
        let observed = receipt.postconditions.as_ref().unwrap();
        assert_eq!(observed.browsers[0].profile, "externally_occupied");
        assert_eq!(
            observed.transactions[0].transaction_state.as_deref(),
            Some("failed_preserved_old_generation")
        );
        assert_eq!(observed.drain[0].state, "malformed_retained");
        effects.visits.borrow_mut().clear();
        execute(
            &mut receipt,
            &mut effects,
            |_| panic!("completed replay must be read-only"),
            Budget::new(),
        )
        .unwrap();
        assert_eq!(
            *effects.visits.borrow(),
            ["prepare", "settle", "browser_observed"]
        );
    }

    #[test]
    fn terminal_shutdown_never_replays_a_browser_close_with_uncertain_delivery() {
        let mut receipt = Receipt::prepared(make_plan(Disposition::Close));
        let mut effects = Fixture {
            uncertain_close: true,
            ..Default::default()
        };
        let capture = RefCell::new(None);
        let checkpoint = |receipt: &Receipt| {
            *capture.borrow_mut() = Some(receipt.clone());
            Ok(())
        };
        assert_eq!(
            execute(&mut receipt, &mut effects, checkpoint, Budget::new()).unwrap_err(),
            "transport_lost_after_close_might_have_run"
        );
        let mut recovered = capture.into_inner().unwrap();
        assert_eq!(
            recovered.close.get("original"),
            Some(&CloseCheckpoint::Uncertain)
        );
        effects.visits.borrow_mut().clear();
        assert_eq!(
            execute(&mut recovered, &mut effects, |_| Ok(()), Budget::new()).unwrap_err(),
            "terminal_shutdown_browser_close_uncertain:original"
        );
        assert_eq!(*effects.visits.borrow(), ["prepare", "browser_observed"]);
        effects.browser_absent = true;
        effects.visits.borrow_mut().clear();
        execute(&mut recovered, &mut effects, |_| Ok(()), Budget::new()).unwrap();
        assert_eq!(
            recovered.close.get("original"),
            Some(&CloseCheckpoint::Closed)
        );
        assert_eq!(
            *effects.visits.borrow(),
            [
                "prepare",
                "browser_observed",
                "retire",
                "settle",
                "browser_observed"
            ]
        );
    }

    #[test]
    fn terminal_shutdown_persists_independent_observations_after_interruption() {
        let root =
            std::env::temp_dir().join(format!("ab-terminal-partial-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let plan = make_plan(Disposition::Preserve);
        let path = root
            .join(".agent-browser/convergence/terminal-shutdown")
            .join(format!("{}.json", plan.digest));
        let error = apply_plan(
            plan,
            &root,
            Fixture {
                fail_retire: true,
                ..Default::default()
            },
            Budget::new(),
        )
        .unwrap_err();
        let receipt: Receipt = read_json(&path).unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(error.starts_with("fixture_retirement_timeout"));
        assert_eq!(receipt.phase, Phase::Retiring);
        let evidence = receipt
            .postconditions
            .expect("interrupted attempt observations");
        assert_eq!(evidence.browsers[0].process, "same_live");
        assert_eq!(evidence.browsers[0].profile, "externally_occupied");
        assert_eq!(evidence.authority, json!("released"));
        assert_eq!(evidence.machinery["status"], "unavailable");
        assert_eq!(evidence.listeners, json!("verified_absent"));
        assert_eq!(evidence.drain[0].state, "malformed_retained");
        assert_eq!(evidence.transactions[0].state, "observed_retained");
    }

    #[test]
    fn terminal_shutdown_partial_machinery_retry_reobserves_without_releasing_twice() {
        let mut receipt = Receipt::prepared(make_plan(Disposition::Preserve));
        let mut effects = Fixture {
            fail_retire: true,
            ..Default::default()
        };
        assert_eq!(
            execute(&mut receipt, &mut effects, |_| Ok(()), Budget::new()).unwrap_err(),
            "fixture_retirement_timeout"
        );
        assert_eq!(receipt.phase, Phase::Retiring);
        effects.fail_retire = false;
        effects.visits.borrow_mut().clear();
        execute(&mut receipt, &mut effects, |_| Ok(()), Budget::new()).unwrap();
        assert_eq!(
            *effects.visits.borrow(),
            [
                "prepare",
                "browser_observed",
                "retire",
                "settle",
                "browser_observed"
            ]
        );
    }

    #[test]
    fn terminal_shutdown_refuses_ambiguous_plan_and_exhausted_total_budget() {
        let plan = make_plan(Disposition::RejectAsAmbiguous);
        assert_eq!(
            plan.validate(&plan.digest, Path::new("/fixture"))
                .unwrap_err(),
            "terminal_shutdown_plan_rejected_as_ambiguous"
        );
        let mut receipt = Receipt::prepared(make_plan(Disposition::Preserve));
        let mut effects = Fixture::default();
        assert_eq!(
            execute(
                &mut receipt,
                &mut effects,
                |_| panic!("no progress after deadline"),
                Budget(Instant::now() - Duration::from_millis(5))
            )
            .unwrap_err(),
            "terminal_shutdown_deadline_exhausted"
        );
        assert!(effects.visits.borrow().is_empty());
    }

    #[test]
    fn terminal_shutdown_dispositions_must_be_unambiguous_and_apply_has_a_digest_pin() {
        let conflicting = ["plan", "--preserve", "same", "--close", "same"].map(str::to_string);
        assert_eq!(
            options(&conflicting).unwrap_err(),
            "terminal_shutdown_duplicate_browser_disposition:same"
        );
        let missing_digest = ["apply", "--plan", "plan.json"].map(str::to_string);
        assert_eq!(
            options(&missing_digest).unwrap_err(),
            "terminal_shutdown_expected_digest_required"
        );
        let plan = make_plan(Disposition::Preserve);
        assert_eq!(
            plan.validate("wrong", Path::new("/fixture")).unwrap_err(),
            "terminal_shutdown_plan_identity_mismatch"
        );
    }
}
