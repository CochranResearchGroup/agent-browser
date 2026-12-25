//! Linux observations and effects for workstation shutdown. Discovery joins
//! the current kernel listener or launch identity to product-owned state.
use super::*;
use crate::native::browser_session_store::{
    release_terminal_browser_sessions, terminal_browser_session_release_readback,
    BrowserSessionSqliteStore, TerminalBrowserSessions,
};
use crate::native::service_model::{
    BrowserHealth, BrowserHost, BrowserSession, LeaseState, ServiceState,
};
use crate::native::service_store::{
    default_service_state_path, selected_service_state, JsonServiceStateStore,
    LockedServiceStateRepository, ServiceStateStore,
};
use crate::process_identity::{
    assess_process_ownership, capture_process_identity, current_boot_epoch,
    linux_live_process_start_token, observe_census_until, observe_process, LegacyProfileProof,
    ProcessObservation, RuntimeProcessOwnership, VerifiedProcessSignal, VerifiedProcessTermination,
};
use crate::workstation_install::mcp_clients::mcp_serve_arguments;
use agent_browser_lease_authority::{
    canonical_profile_identity_digest, LeaseResourceKey, OwnerAuthorityClaim, ProfileOwnerState,
    RuntimeLaneLifecycleState, RuntimeLifecycleIntent,
};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::thread;

const HINT_LIMIT: u64 = 1024 * 1024;
const HOST_SOCKET: &str = "runtime-host.sock";
const DISCOVERY_TIME: Duration = Duration::from_secs(1);
const GRACE: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(25);

pub(super) struct LocalEffects {
    root: PathBuf,
    boot: String,
    socket_directory: PathBuf,
    default_socket_directory: PathBuf,
    ingress_path: PathBuf,
    current_executable: PathBuf,
    account_workstation: bool,
    startup_guards: Vec<crate::connection::DaemonStartupLock>,
}

impl LocalEffects {
    pub(super) fn new(root: PathBuf) -> Result<Self, String> {
        let home = dirs::home_dir().ok_or("terminal_shutdown_home_unavailable")?;
        let service_path = default_service_state_path()?;
        if home.canonicalize().map_err(|e| e.to_string())? != root
            || !service_path.starts_with(root.join(".agent-browser/service"))
        {
            return Err("terminal_shutdown_workstation_home_mismatch".into());
        }
        let ingress_path =
            crate::runtime_host_ingress::RuntimeHostIngressRepository::default_path();
        if !ingress_path.starts_with(root.join(".agent-browser")) {
            return Err("terminal_shutdown_ingress_registry_out_of_scope".into());
        }
        let registry = read_hint(&ingress_path).ok().flatten().and_then(|bytes| {
            serde_json::from_slice::<crate::runtime_host_ingress::RuntimeHostIngressRegistry>(
                &bytes,
            )
            .ok()
        });
        let default_socket_directory = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .map(|path| path.join("agent-browser"))
            .unwrap_or_else(|| root.join(".agent-browser"));
        let socket_directory = std::env::var_os("AGENT_BROWSER_SOCKET_DIR")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                registry.and_then(|registry| {
                    (registry.boot_epoch_status()
                        == crate::process_identity::BootEpochStatus::Current
                        && registry.selected_backend().topology
                            == crate::runtime_host_ingress::RuntimeHostTopology::SingleHost)
                        .then(|| registry.selected_backend().socket_dir.clone())
                })
            })
            .unwrap_or_else(|| default_socket_directory.clone());
        let account_workstation =
            account_home()?.canonicalize().map_err(|e| e.to_string())? == root;
        if !valid_socket_directory(&root, &socket_directory, account_workstation) {
            return Err("terminal_shutdown_socket_directory_out_of_scope".into());
        }
        Ok(Self {
            root,
            boot: current_boot_epoch().ok_or("terminal_shutdown_boot_unavailable")?,
            socket_directory,
            default_socket_directory,
            ingress_path,
            account_workstation,
            startup_guards: Vec::new(),
            current_executable: std::env::current_exe()
                .and_then(|path| path.canonicalize())
                .map_err(|e| e.to_string())?,
        })
    }

    pub(super) fn observe_targets(
        &self,
        selections: &BTreeMap<String, Disposition>,
        budget: Budget,
    ) -> Result<Targets, String> {
        let (machinery, mut blockers) = self.observe_machinery(budget)?;
        let units = self.observe_units(&machinery, budget, &mut blockers)?;
        let service = read_service_state()?;
        let browsers = browser_targets(selections, budget)?;
        for id in selections.keys() {
            if browsers.iter().all(|b| &b.id != id) {
                blockers.push(format!("terminal_shutdown_browser_selection_unknown:{id}"));
            }
        }
        let authority = authority_targets(&service, &browsers, &mut blockers)?;
        unaccounted_browser_children(&machinery, &browsers, budget, &mut blockers)?;
        if !machinery
            .iter()
            .any(|machine| machine.role == "runtime_host")
            && browsers.iter().any(|browser| browser.process.is_some())
        {
            blockers.push("terminal_shutdown_browser_without_proven_runtime_host".into());
        }
        let coordination = self.observe_coordination(budget)?;
        Ok(Targets {
            root: self.root.clone(),
            boot: self.boot.clone(),
            socket_directory: self.socket_directory.clone(),
            browsers,
            machinery,
            units,
            coordination,
            authority,
            blockers,
        })
    }

    fn socket_directories(&self) -> Result<BTreeSet<PathBuf>, String> {
        let mut dirs = BTreeSet::from([self.socket_directory.clone()]);
        if self.account_workstation
            && valid_socket_directory(&self.root, &self.default_socket_directory, true)
        {
            dirs.insert(self.default_socket_directory.clone());
        }
        if let Ok(Some(bytes)) = read_hint(&self.ingress_path) {
            if let Ok(registry) = serde_json::from_slice::<
                crate::runtime_host_ingress::RuntimeHostIngressRegistry,
            >(&bytes)
            {
                for backend in [
                    Some(registry.selected_backend()),
                    registry.candidate_backend(),
                    registry.fallback_backend(),
                ]
                .into_iter()
                .flatten()
                {
                    if valid_socket_directory(
                        &self.root,
                        &backend.socket_dir,
                        self.account_workstation,
                    ) {
                        dirs.insert(backend.socket_dir.clone());
                    }
                }
            }
        }
        // Deployment-qualified internal generation sockets remain observable
        // even when the registry or a prior failed candidate is stale.
        let mut bases = BTreeSet::from([self.socket_directory.join("runtime-hosts")]);
        if self.account_workstation {
            bases.insert(PathBuf::from(format!(
                "/run/user/{}/agent-browser/runtime-hosts",
                uid()
            )));
        }
        for base in bases {
            let entries = match fs::read_dir(&base) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    return Err(format!(
                        "terminal_shutdown_generation_inventory_unavailable:{e}"
                    ))
                }
            };
            for entry in entries {
                let entry = entry.map_err(|e| e.to_string())?;
                if entry.file_type().map_err(|e| e.to_string())?.is_dir()
                    && valid_socket_directory(&self.root, &entry.path(), self.account_workstation)
                {
                    dirs.insert(entry.path());
                }
            }
        }
        Ok(dirs)
    }

    fn observe_machinery(
        &self,
        budget: Budget,
    ) -> Result<(Vec<MachineTarget>, Vec<String>), String> {
        let dirs = self.socket_directories()?;
        let listening = unix_listeners()?;
        let mut machinery = BTreeMap::<u32, MachineTarget>::new();
        let mut blockers = Vec::new();
        for socket in listening {
            if !socket.parent().is_some_and(|parent| dirs.contains(parent)) {
                continue;
            }
            budget.remaining()?;
            if socket.file_name().is_none_or(|name| name != HOST_SOCKET) {
                blockers.push(format!(
                    "terminal_shutdown_unqualified_listener:{}",
                    socket.display()
                ));
                continue;
            }
            match self.qualify_host(&socket, budget) {
                Ok(host) if !machinery.contains_key(&host.process.pid) => {
                    machinery.insert(host.process.pid, host);
                }
                Ok(_) => blockers.push("terminal_shutdown_shared_host_listener_ambiguous".into()),
                Err(error) => blockers.push(error),
            }
        }
        // A recorded PID that now belongs to an unrelated process is stale
        // evidence. A same-instance daemon without its listener is ambiguous.
        for dir in dirs {
            let path = dir.join("runtime-host.identity.json");
            if let Ok(Some(raw)) = read_hint(&path) {
                if let Ok(identity) = serde_json::from_slice::<RecordedProcessIdentity>(&raw) {
                    if !machinery.contains_key(&identity.pid) && instance_present(&identity)? {
                        blockers.push(format!(
                            "terminal_shutdown_host_listener_unproved:{}",
                            identity.pid
                        ));
                    }
                }
            }
        }
        for mcp in self.observe_mcp_processes(budget, &mut blockers)? {
            if machinery.insert(mcp.process.pid, mcp).is_some() {
                blockers.push("terminal_shutdown_machinery_role_collision".into());
            }
        }
        Ok((machinery.into_values().collect(), blockers))
    }

    fn executable_generation(&self, identity: &RecordedProcessIdentity) -> Option<String> {
        let executable = identity.executable_path.as_deref().map(Path::new)?;
        if executable == self.current_executable {
            return Some("current-binary".into());
        }
        let suffix = executable
            .strip_prefix(self.root.join(".local/lib/agent-browser/generations"))
            .ok()?;
        let generation = suffix.components().next()?.as_os_str();
        (suffix == Path::new(generation).join("bin/agent-browser"))
            .then(|| generation.to_string_lossy().into_owned())
    }

    fn qualify_host(&self, path: &Path, budget: Budget) -> Result<MachineTarget, String> {
        let stream = connect_unix(path, budget)?;
        let pid = unix_peer(&stream)?;
        let identity = capture_process_identity(pid, None, None)
            .ok_or("terminal_shutdown_host_process_identity_unavailable")?;
        let generation = self.executable_generation(&identity).ok_or_else(|| {
            format!("terminal_shutdown_host_executable_outside_workstation:{pid}")
        })?;
        if !proc_environment_contains(pid, "HOME", &self.root)? || !instance_present(&identity)? {
            return Err(format!("terminal_shutdown_host_namespace_unproved:{pid}"));
        }
        control_host(stream, path, pid, "probe", None, budget)?;
        Ok(MachineTarget {
            process: identity,
            generation,
            role: "runtime_host".into(),
            sockets: vec![path.to_path_buf()],
            tcp_listener_inodes: process_tcp_listener_inodes(pid, None)?
                .into_iter()
                .collect(),
        })
    }

    fn observe_coordination(&self, budget: Budget) -> Result<Vec<CoordinationObservation>, String> {
        let mut records = self.observe_drain(budget)?;
        records.extend(self.observe_transactions(budget)?);
        Ok(records)
    }

    fn observe_drain(&self, budget: Budget) -> Result<Vec<CoordinationObservation>, String> {
        budget.remaining()?;
        let path = self
            .root
            .join(".agent-browser/runtime-adoption/admission-drain.json");
        Ok(vec![coordination_file("legacy_drain", &path)?])
    }

    fn observe_transactions(&self, budget: Budget) -> Result<Vec<CoordinationObservation>, String> {
        budget.remaining()?;
        let adoption = self.root.join(".agent-browser/runtime-adoption");
        let mut records = vec![coordination_file("runtime_ingress", &self.ingress_path)?];
        for directory in self.socket_directories()? {
            budget.remaining()?;
            let sidecar = directory.join("runtime-host.identity.json");
            let mut record = coordination_file(
                &format!("runtime_metadata:{}", directory.display()),
                &sidecar,
            )?;
            if let Ok(Some(raw)) = read_hint(&sidecar) {
                if let Ok(identity) = serde_json::from_slice::<RecordedProcessIdentity>(&raw) {
                    record.state = match instance_present(&identity) {
                        Ok(true) => "recorded_process_present",
                        Ok(false) => "stale_recorded_process_absent",
                        Err(_) => "recorded_process_observation_unavailable",
                    }
                    .into();
                }
            }
            records.push(record);
        }
        let unavailable = || CoordinationObservation {
            name: "upgrade_transaction_inventory".into(),
            state: "observation_unavailable".into(),
            sha256: None,
            transaction_state: None,
            observation_error: Some(
                "terminal_shutdown_upgrade_transaction_inventory_unavailable".into(),
            ),
        };
        let entries = match fs::read_dir(adoption.join("transactions")) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(records),
            Err(_) => {
                records.push(unavailable());
                return Ok(records);
            }
        };
        let mut paths = Vec::new();
        let mut incomplete = false;
        for entry in entries {
            budget.remaining()?;
            match entry {
                Ok(entry)
                    if entry
                        .path()
                        .extension()
                        .is_some_and(|extension| extension == "json") =>
                {
                    paths.push(entry.path());
                }
                Ok(_) => {}
                Err(_) => incomplete = true,
            }
        }
        paths.sort();
        for path in paths {
            budget.remaining()?;
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                incomplete = true;
                continue;
            };
            let mut record = coordination_file(&format!("upgrade_transaction:{name}"), &path)?;
            if let Ok(Some(bytes)) = read_hint(&path) {
                if record.sha256.as_deref()
                    == Some(format!("{:x}", Sha256::digest(&bytes)).as_str())
                {
                    let transaction = serde_json::from_slice::<
                        crate::runtime_adoption::UpgradeTransaction,
                    >(&bytes);
                    record.transaction_state = transaction.ok().and_then(|transaction| {
                        serde_json::to_value(transaction.state)
                            .ok()?
                            .as_str()
                            .map(str::to_owned)
                    });
                } else {
                    record.state = "changed_during_observation".into();
                    record.sha256 = None;
                }
            }
            records.push(record);
        }
        if incomplete {
            records.push(unavailable());
        }
        Ok(records)
    }
}

impl Effects for LocalEffects {
    fn verify_new_plan(&self, plan: &Plan, budget: Budget) -> Result<(), String> {
        let fresh = self.observe_targets(&plan.selections(), budget)?;
        let expected = &plan.targets;
        if fresh.root != expected.root
            || fresh.boot != expected.boot
            || fresh.socket_directory != expected.socket_directory
            || fresh.browsers != expected.browsers
            || fresh.machinery != expected.machinery
            || fresh.units != expected.units
            || fresh.authority != expected.authority
            || !fresh.blockers.is_empty()
        {
            return Err(format!(
                "terminal_shutdown_reviewed_targets_changed:{:?}",
                fresh.blockers
            ));
        }
        Ok(())
    }

    fn prepare(&mut self, receipt: &Receipt, budget: Budget) -> Result<(), String> {
        let plan = &receipt.plan;
        if self.boot != plan.targets.boot || self.socket_directory != plan.targets.socket_directory
        {
            return Err("terminal_shutdown_runtime_scope_changed".into());
        }
        let (machinery, mut blockers) = self.observe_machinery(budget)?;
        let units = self.observe_units(&machinery, budget, &mut blockers)?;
        if !blockers.is_empty()
            || machinery.iter().any(|target| {
                !plan
                    .targets
                    .machinery
                    .iter()
                    .any(|original| original.matches_current(target))
            })
            || units.iter().any(|unit| {
                !plan
                    .targets
                    .units
                    .iter()
                    .any(|original| original.matches_current(unit))
            })
        {
            return Err(format!("terminal_shutdown_machinery_changed:{blockers:?}"));
        }
        if receipt.phase == Phase::Completed {
            return Ok(());
        }
        let fresh_browsers = browser_targets(&plan.selections(), budget)?;
        unaccounted_browser_children(&machinery, &plan.targets.browsers, budget, &mut blockers)?;
        if !blockers.is_empty() {
            return Err(format!(
                "terminal_shutdown_physical_ownership_ambiguous:{blockers:?}"
            ));
        }
        for browser in &fresh_browsers {
            if !plan.targets.browsers.contains(browser) {
                return Err(format!(
                    "terminal_shutdown_browser_target_changed:{}",
                    browser.id
                ));
            }
        }
        // All exact browser identities are reobserved before the first effect.
        for target in &plan.targets.browsers {
            let observation = self.observe_browser(target, budget)?;
            if target.disposition == Disposition::Preserve || receipt.phase == Phase::Prepared {
                verify_preserve(&observation)?;
            }
        }
        let service = read_service_state()?;
        validate_authority(&service, plan)?;
        for dir in self.socket_directories()? {
            if dir.is_dir() {
                budget.remaining()?;
                self.startup_guards
                    .push(crate::connection::acquire_terminal_startup_guard(&dir)?);
            }
        }
        let (stable_machinery, mut blockers) = self.observe_machinery(budget)?;
        self.observe_units(&stable_machinery, budget, &mut blockers)?;
        if stable_machinery != machinery || !blockers.is_empty() {
            return Err(format!(
                "terminal_shutdown_machinery_changed_during_admission:{blockers:?}"
            ));
        }
        for host in machinery
            .iter()
            .filter(|machine| machine.role == "runtime_host")
        {
            let socket = &host.sockets[0];
            let stream = connect_unix(socket, budget)?;
            if unix_peer(&stream)? != host.process.pid || !instance_present(&host.process)? {
                return Err("terminal_shutdown_host_changed_before_prepare".into());
            }
            control_host(
                stream,
                socket,
                host.process.pid,
                "prepare",
                Some(&plan.digest),
                budget,
            )
            .map_err(|error| {
                format!(
                    "terminal_shutdown_host_preparation_unconfirmed:{}:{error}",
                    host.process.pid
                )
            })?;
        }
        Ok(())
    }

    fn release_authority(&mut self, plan: &Plan, budget: Budget) -> Result<(), String> {
        for currently_bound in browser_targets(&plan.selections(), budget)? {
            if !plan.targets.browsers.contains(&currently_bound) {
                return Err(format!(
                    "terminal_shutdown_browser_target_changed_after_quiescence:{}",
                    currently_bound.id
                ));
            }
        }
        for target in &plan.targets.browsers {
            verify_preserve(&observe_browser(target, budget)?)?;
        }
        let approved = plan
            .targets
            .browsers
            .iter()
            .map(|target| {
                Ok((
                    target.id.clone(),
                    TerminalBrowserSessions {
                        pid: target
                            .process
                            .as_ref()
                            .ok_or("terminal_shutdown_browser_identity_missing")?
                            .pid,
                        profile_id: target.profile_id.clone(),
                        sessions: target.session_ids.clone(),
                        tabs: target.tab_ids.clone(),
                    },
                ))
            })
            .collect::<Result<BTreeMap<_, _>, String>>()?;
        if !plan.targets.authority.profile_owners.is_empty()
            || !plan
                .targets
                .authority
                .service_session_fingerprints
                .is_empty()
        {
            LockedServiceStateRepository::default_json()?
                .mutate_with_lock_timeout(budget.remaining()?.min(DISCOVERY_TIME), |state| {
                    release_service_authority(state, plan)
                })?;
        }
        release_terminal_browser_sessions(
            &plan.digest,
            &approved,
            chrono::Utc::now()
                .timestamp_millis()
                .try_into()
                .map_err(|_| "terminal_shutdown_audit_time_unavailable")?,
            budget.remaining()?.min(DISCOVERY_TIME),
        )?;
        Ok(())
    }

    fn observe_browser(
        &self,
        target: &BrowserTarget,
        budget: Budget,
    ) -> Result<BrowserPostcondition, String> {
        observe_browser(target, budget)
    }

    fn close_browser(
        &mut self,
        plan_digest: &str,
        target: &BrowserTarget,
        budget: Budget,
    ) -> Result<(), String> {
        if target.disposition != Disposition::Close {
            return Err("terminal_shutdown_close_not_authorized".into());
        }
        verify_preserve(&observe_browser(target, budget)?)?;
        let identity = target
            .process
            .as_ref()
            .ok_or("terminal_shutdown_browser_identity_missing")?;
        let released = terminal_browser_session_release_readback(plan_digest)?;
        if released
            .as_ref()
            .and_then(|targets| targets.get(&target.id))
            .is_none_or(|original| {
                original.pid != identity.pid
                    || original.profile_id != target.profile_id
                    || original.sessions != target.session_ids
                    || original.tabs != target.tab_ids
            })
        {
            return Err("terminal_shutdown_browser_close_custody_unproved".into());
        }
        retire_exact(identity, budget)
    }

    fn retire_machinery(&mut self, plan: &Plan, budget: Budget) -> Result<(), String> {
        let (fresh, mut blockers) = self.observe_machinery(budget)?;
        self.observe_units(&fresh, budget, &mut blockers)?;
        if !blockers.is_empty() {
            return Err(format!(
                "terminal_shutdown_machinery_identity_unproved:{blockers:?}"
            ));
        }
        for machine in &plan.targets.machinery {
            if instance_present(&machine.process)?
                && !fresh.iter().any(|current| machine.matches_current(current))
            {
                return Err(format!(
                    "terminal_shutdown_machinery_retirement_custody_unproved:{}",
                    machine.process.pid
                ));
            }
        }
        confirm_closed_lifecycles(plan, budget)?;
        for role in ["mcp_stdio", "runtime_host"] {
            for machine in fresh.iter().filter(|target| target.role == role) {
                if plan
                    .targets
                    .machinery
                    .iter()
                    .any(|original| original.matches_current(machine))
                {
                    retire_exact(&machine.process, budget)?;
                }
            }
        }
        Ok(())
    }

    fn observe_postconditions(
        &self,
        receipt: &Receipt,
        budget: Budget,
    ) -> (Postconditions, Result<(), String>) {
        let mut first_error = None;
        let browsers = receipt
            .plan
            .targets
            .browsers
            .iter()
            .map(|target| {
                let evidence = observe_browser_details(target, budget).unwrap_or_else(|error| {
                    BrowserPostcondition {
                        id: target.id.clone(),
                        process: "observation_unavailable".into(),
                        cdp: "observation_unavailable".into(),
                        profile: "observation_unavailable".into(),
                        observation_error: Some(error),
                    }
                });
                let verified = match &evidence.observation_error {
                    Some(error) => Err(error.clone()),
                    None => match target.disposition {
                        Disposition::Preserve => verify_preserve(&evidence),
                        Disposition::Close if closed_verified(&evidence) => Ok(()),
                        _ => Err(format!(
                            "terminal_shutdown_browser_postcondition_unproved:{}",
                            target.id
                        )),
                    },
                };
                if let Err(error) = verified {
                    first_error.get_or_insert(error);
                }
                evidence
            })
            .collect();
        let authority = collect_postcondition(
            budget,
            &mut first_error,
            || observe_authority_postcondition(&receipt.plan, budget),
            unavailable_postcondition,
        );
        let machinery = collect_postcondition(
            budget,
            &mut first_error,
            || self.observe_machinery_postcondition(&receipt.plan, budget),
            unavailable_postcondition,
        );
        let listeners = collect_postcondition(
            budget,
            &mut first_error,
            || self.observe_listener_postcondition(&receipt.plan, budget),
            unavailable_postcondition,
        );
        let drain = collect_postcondition(
            budget,
            &mut first_error,
            || self.observe_drain(budget),
            |error| unavailable_coordination("legacy_drain", error),
        );
        let transactions = collect_postcondition(
            budget,
            &mut first_error,
            || self.observe_transactions(budget),
            |error| unavailable_coordination("transaction_inventory", error),
        );
        (
            Postconditions {
                browsers,
                authority,
                machinery,
                listeners,
                drain,
                transactions,
            },
            first_error.map_or(Ok(()), Err),
        )
    }
}

impl LocalEffects {
    fn observe_machinery_postcondition(
        &self,
        plan: &Plan,
        budget: Budget,
    ) -> Result<Value, String> {
        let (machinery, mut blockers) = self.observe_machinery(budget)?;
        budget.remaining()?;
        let units = self.observe_units(&machinery, budget, &mut blockers)?;
        if !machinery.is_empty() || !units.is_empty() || !blockers.is_empty() {
            return Err("terminal_shutdown_machinery_or_listener_remains".into());
        }
        for target in &plan.targets.machinery {
            budget.remaining()?;
            if instance_present(&target.process)? {
                return Err(format!(
                    "terminal_shutdown_exact_machinery_remains:{}",
                    target.process.pid
                ));
            }
        }
        for unit in &plan.targets.units {
            budget.remaining()?;
            if let Some(main) = &unit.main {
                if instance_present(main)? {
                    return Err(format!(
                        "terminal_shutdown_systemd_original_main_remains:{}",
                        unit.name
                    ));
                }
            }
        }
        Ok(json!({
            "exactProcessesAbsent": true,
            "processes": plan.targets.machinery.len(),
            "serviceUnitsInactive": true,
            "units": plan.targets.units.iter().map(|unit| unit.name.as_str()).collect::<Vec<_>>()
        }))
    }

    fn observe_listener_postcondition(&self, plan: &Plan, budget: Budget) -> Result<Value, String> {
        let listeners = unix_listeners()?;
        let socket_dirs = self.socket_directories()?;
        if listeners.iter().any(|path| {
            path.parent()
                .is_some_and(|parent| socket_dirs.contains(parent))
        }) {
            return Err("terminal_shutdown_machinery_or_listener_remains".into());
        }
        budget.remaining()?;
        let remaining_tcp = tcp_listener_inodes(std::process::id(), None)?;
        let target_tcp = plan
            .targets
            .machinery
            .iter()
            .flat_map(|machine| &machine.tcp_listener_inodes)
            .chain(
                plan.targets
                    .units
                    .iter()
                    .flat_map(|unit| &unit.tcp_listener_inodes),
            )
            .collect::<BTreeSet<_>>();
        if target_tcp
            .iter()
            .any(|inode| remaining_tcp.contains(*inode))
        {
            return Err("terminal_shutdown_exact_tcp_listener_remains".into());
        }
        Ok(json!({
            "runtimeSocketListenersAbsent": true,
            "exactTcpListenersAbsent": true,
            "tcpListenerCount": target_tcp.len()
        }))
    }
}

fn observe_authority_postcondition(plan: &Plan, budget: Budget) -> Result<Value, String> {
    let service = read_service_state()?;
    budget.remaining()?;
    validate_authority(&service, plan)?;
    budget.remaining()?;
    let native = BrowserSessionSqliteStore::default_session_state_read_only()?;
    if native.is_some_and(|native| !native.browsers.is_empty() || !native.sessions.is_empty()) {
        return Err("terminal_shutdown_runtime_authority_remains".into());
    }
    for original in &plan.targets.authority.profile_owners {
        let current = service
            .runtime_owner_registry
            .owner(&original.profile_identity_digest)
            .ok_or("terminal_shutdown_service_owner_unavailable")?;
        if !service
            .runtime_owner_registry
            .is_terminally_relinquished(current)
        {
            return Err("terminal_shutdown_service_owner_or_cleanup_custody_remains".into());
        }
    }
    if !active_service_targets(&service, &plan.targets.browsers)?.is_empty() {
        return Err("terminal_shutdown_service_session_lease_remains".into());
    }
    Ok(json!({
        "scope": "planned_runtime_targets",
        "browserRuntimeSessions": "released",
        "serviceSessionLeases": "released",
        "canonicalProfileClaims": "none",
        "runtimeOwners": "released"
    }))
}

fn collect_postcondition<T>(
    budget: Budget,
    first_error: &mut Option<String>,
    observe: impl FnOnce() -> Result<T, String>,
    unavailable: impl FnOnce(String) -> T,
) -> T {
    let result = budget.remaining().and_then(|_| {
        let observed = observe()?;
        budget.remaining()?;
        Ok(observed)
    });
    match result {
        Ok(observed) => observed,
        Err(error) => {
            first_error.get_or_insert_with(|| error.clone());
            unavailable(error)
        }
    }
}

fn unavailable_postcondition(error: String) -> Value {
    json!({"status":"unavailable","error":error})
}

fn unavailable_coordination(name: &str, error: String) -> Vec<CoordinationObservation> {
    vec![CoordinationObservation {
        name: name.into(),
        state: "observation_unavailable".into(),
        sha256: None,
        transaction_state: None,
        observation_error: Some(error),
    }]
}

fn uid() -> u32 {
    // SAFETY: geteuid only returns the current effective UID.
    unsafe { libc::geteuid() }
}

fn valid_socket_directory(root: &Path, path: &Path, account_workstation: bool) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        && (path.starts_with(root)
            || (account_workstation
                && path.starts_with(format!("/run/user/{}/agent-browser", uid()))))
        && match path.canonicalize() {
            Ok(resolved) => resolved == path,
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        }
}

fn read_hint(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if !metadata.is_file() || metadata.len() > HINT_LIMIT {
        return Err(format!(
            "terminal_shutdown_metadata_unreadable:{}",
            path.display()
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(HINT_LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > HINT_LIMIT {
        return Err("terminal_shutdown_metadata_exceeds_limit".into());
    }
    Ok(Some(bytes))
}

fn coordination_file(name: &str, path: &Path) -> Result<CoordinationObservation, String> {
    let raw = match read_hint(path) {
        Ok(raw) => raw,
        Err(_) => {
            return Ok(CoordinationObservation {
                name: name.into(),
                state: "observation_unavailable".into(),
                sha256: None,
                transaction_state: None,
                observation_error: None,
            })
        }
    };
    Ok(CoordinationObservation {
        name: name.into(),
        state: match raw.as_ref() {
            None => "absent",
            Some(bytes) if serde_json::from_slice::<Value>(bytes).is_ok() => "observed_retained",
            Some(_) => "malformed_retained",
        }
        .into(),
        sha256: raw.map(|bytes| format!("{:x}", Sha256::digest(bytes))),
        transaction_state: None,
        observation_error: None,
    })
}

fn unix_listeners() -> Result<BTreeSet<PathBuf>, String> {
    let table = fs::read_to_string("/proc/net/unix")
        .map_err(|e| format!("terminal_shutdown_unix_listener_inventory_unavailable:{e}"))?;
    let mut listeners = BTreeSet::new();
    for line in table.lines().skip(1) {
        let mut fields = line.split_whitespace();
        if fields.nth(3) != Some("00010000") || fields.next() != Some("0001") {
            continue;
        }
        let Some(inode) = fields.nth(1) else { continue };
        let Some((_, remainder)) = line.split_once(&format!(" {inode} ")) else {
            continue;
        };
        let path = Path::new(remainder);
        if path.is_absolute() {
            listeners.insert(path.to_path_buf());
        }
    }
    Ok(listeners)
}

fn connect_unix(path: &Path, budget: Budget) -> Result<UnixStream, String> {
    let socket = socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None)
        .map_err(|e| e.to_string())?;
    let address = socket2::SockAddr::unix(path).map_err(|e| e.to_string())?;
    socket
        .connect_timeout(&address, budget.remaining()?.min(DISCOVERY_TIME))
        .map_err(|e| {
            format!(
                "terminal_shutdown_host_listener_unverified:{}:{e}",
                path.display()
            )
        })?;
    Ok(socket.into())
}

fn unix_peer(stream: &UnixStream) -> Result<u32, String> {
    let mut credentials = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt writes at most length bytes to the allocated ucred.
    let status = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            credentials.as_mut_ptr().cast(),
            &mut length,
        )
    };
    if status != 0 || length as usize != std::mem::size_of::<libc::ucred>() {
        return Err("terminal_shutdown_host_peer_credentials_unavailable".into());
    }
    // SAFETY: a successful call with the exact returned size initialized ucred.
    let credentials = unsafe { credentials.assume_init() };
    if credentials.uid != uid() || credentials.pid <= 0 {
        return Err("terminal_shutdown_host_peer_credentials_mismatch".into());
    }
    Ok(credentials.pid as u32)
}

fn control_host(
    mut stream: UnixStream,
    socket: &Path,
    pid: u32,
    operation: &str,
    digest: Option<&str>,
    budget: Budget,
) -> Result<(), String> {
    let token_path = socket.with_extension("token");
    let metadata = fs::symlink_metadata(&token_path)
        .map_err(|_| "terminal_shutdown_host_token_unavailable")?;
    if !metadata.is_file()
        || metadata.uid() != uid()
        || metadata.mode() & 0o077 != 0
        || metadata.len() > 256
    {
        return Err("terminal_shutdown_host_token_unqualified".into());
    }
    let token =
        fs::read_to_string(&token_path).map_err(|_| "terminal_shutdown_host_token_unavailable")?;
    let deadline = if operation == "prepare" {
        // Reading the wire clock before the local remaining duration prevents
        // serialization latency from extending the executor's original budget.
        let sample = terminal_host_monotonic_nanos()?;
        let remaining = u64::try_from(budget.remaining()?.as_nanos())
            .map_err(|_| "terminal_shutdown_host_deadline_out_of_scope")?;
        Some(
            sample
                .checked_add(remaining)
                .ok_or("terminal_shutdown_host_deadline_out_of_scope")?,
        )
    } else {
        None
    };
    let command = json!({
        "action":crate::native::daemon::TERMINAL_SHUTDOWN_CONTROL,
        "_agentBrowserAuthToken":token.trim(),
        "operation":operation,
        "expectedPid":pid,
        "planDigest":digest,
        "deadlineMonotonicNanos":deadline,
    });
    stream
        .set_write_timeout(Some(budget.remaining()?.min(DISCOVERY_TIME)))
        .map_err(|e| e.to_string())?;
    writeln!(stream, "{command}").map_err(|_| "terminal_shutdown_host_request_unconfirmed")?;
    // Socket timeouts apply to individual reads. A fragmented reply must
    // share the original deadline, even if every fragment arrives in time.
    let mut reply = [0; 4096];
    let mut used = 0;
    let response: Value = loop {
        stream
            .set_read_timeout(Some(budget.remaining()?))
            .map_err(|e| e.to_string())?;
        let read = stream.read(&mut reply[used..]);
        budget.remaining()?;
        let count = read.map_err(|_| "terminal_shutdown_host_response_unconfirmed")?;
        if count == 0 {
            return Err("terminal_shutdown_host_response_unconfirmed".into());
        }
        if let Some(end) = reply[used..used + count].iter().position(|b| *b == b'\n') {
            break serde_json::from_slice(&reply[..used + end])
                .map_err(|_| "terminal_shutdown_host_response_unqualified")?;
        }
        used += count;
        if used == reply.len() {
            return Err("terminal_shutdown_host_response_unqualified".into());
        }
    };
    if response["success"] != true || response["pid"].as_u64() != Some(u64::from(pid)) {
        return Err(format!(
            "terminal_shutdown_host_operation_refused:{pid}:{operation}"
        ));
    }
    if response["controlVersion"].as_u64()
        != Some(crate::native::daemon::TERMINAL_SHUTDOWN_CONTROL_VERSION)
    {
        return Err(format!(
            "terminal_shutdown_host_deadline_protocol_unavailable:{pid}"
        ));
    }
    Ok(())
}

fn proc_environment_contains(pid: u32, name: &str, value: &Path) -> Result<bool, String> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = fs::read(format!("/proc/{pid}/environ"))
        .map_err(|_| format!("terminal_shutdown_process_environment_unobservable:{pid}"))?;
    let mut expected = format!("{name}=").into_bytes();
    expected.extend_from_slice(value.as_os_str().as_bytes());
    Ok(bytes.split(|byte| *byte == 0).any(|part| part == expected))
}

fn instance_present(identity: &RecordedProcessIdentity) -> Result<bool, String> {
    classify_instance(identity, observe_process(identity.pid))
}

fn classify_instance(
    identity: &RecordedProcessIdentity,
    observation: ProcessObservation,
) -> Result<bool, String> {
    let result =
        assess_process_ownership(Some(identity), observation, LegacyProfileProof::Unproven);
    match result.ownership {
        RuntimeProcessOwnership::MatchingBrowser => Ok(true),
        RuntimeProcessOwnership::Missing => Ok(false),
        RuntimeProcessOwnership::ReusedUnrelated
            if result.reason == "process_start_token_mismatch" =>
        {
            Ok(false)
        }
        _ => Err(format!(
            "terminal_shutdown_process_identity_ambiguous:{}",
            identity.pid
        )),
    }
}

fn retire_exact(identity: &RecordedProcessIdentity, budget: Budget) -> Result<(), String> {
    budget.remaining()?;
    if !instance_present(identity)? {
        return Ok(());
    }
    let Some(process) = VerifiedProcessTermination::open(identity)? else {
        return Ok(());
    };
    retire_verified(
        || instance_present(identity),
        || process.is_running(),
        |signal| process.signal(signal).map(|_| ()),
        GRACE,
        budget,
    )
    .map_err(|error| format!("{error}:{}", identity.pid))
}

/// Exiting the original process completes the effect even when its integer
/// PID has already been reused. No signal follows an uncertain recheck.
fn retire_verified(
    exact: impl Fn() -> Result<bool, String>,
    running: impl Fn() -> Result<bool, String>,
    signal: impl Fn(VerifiedProcessSignal) -> Result<(), String>,
    grace: Duration,
    budget: Budget,
) -> Result<(), String> {
    budget.remaining()?;
    if !exact()? {
        return Ok(());
    }
    signal(VerifiedProcessSignal::Terminate)?;
    let grace_budget = Budget(Instant::now() + budget.remaining()?.min(grace));
    if wait_exact(&running, grace_budget)? {
        return Ok(());
    }
    budget.remaining()?;
    if running()? && exact()? {
        signal(VerifiedProcessSignal::Kill)?;
    }
    if wait_exact(&running, budget)? {
        Ok(())
    } else {
        Err("terminal_shutdown_process_exit_unproved".into())
    }
}

fn wait_exact(running: impl Fn() -> Result<bool, String>, budget: Budget) -> Result<bool, String> {
    while running()? {
        let Ok(remaining) = budget.remaining() else {
            return Ok(false);
        };
        thread::sleep(POLL.min(remaining));
    }
    Ok(true)
}

fn browser_targets(
    selections: &BTreeMap<String, Disposition>,
    budget: Budget,
) -> Result<Vec<BrowserTarget>, String> {
    let path = BrowserSessionSqliteStore::default_sqlite_path()?;
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(Vec::new());
    }
    let store = BrowserSessionSqliteStore::open_read_only(&path)?;
    let (state, catalog) = store.load_workspace_snapshot()?;
    let mut targets = Vec::new();
    for browser in state.browsers.values() {
        budget.remaining()?;
        let requested = selections.get(&browser.id).copied();
        let mut target = BrowserTarget {
            id: browser.id.clone(),
            profile_id: browser.profile_id.clone(),
            session_ids: state
                .sessions
                .values()
                .filter(|row| row.browser_id == browser.id)
                .map(|row| row.id.clone())
                .collect(),
            tab_ids: state
                .tabs
                .values()
                .filter(|row| row.browser_id == browser.id)
                .map(|row| row.id.clone())
                .collect(),
            process: store.original_browser_identity(&state, browser),
            profile_path: catalog
                .profiles
                .get(&browser.profile_id)
                .or_else(|| {
                    state
                        .disposable_profiles
                        .get(&browser.profile_id)
                        .map(|entry| &entry.profile)
                })
                .and_then(|profile| Path::new(&profile.user_data_dir).canonicalize().ok()),
            cdp_port: None,
            cdp_identity: None,
            profile_lock: None,
            disposition: requested.unwrap_or(Disposition::RejectAsAmbiguous),
            blocker: None,
        };
        if requested == Some(Disposition::Close)
            && (state.shared_browser_ids.contains(&browser.id)
                || state.app_browser_attachments.contains_key(&browser.id))
        {
            target.disposition = Disposition::RejectAsAmbiguous;
            target.blocker = Some("terminal_shutdown_external_browser_close_refused".into());
        } else if let Err(error) = seal_physical_browser(&mut target, &browser.cdp_endpoint, budget)
        {
            target.disposition = Disposition::RejectAsAmbiguous;
            target.blocker = Some(error);
        } else if requested.is_none() {
            target.blocker = Some("terminal_shutdown_choose_browser_disposition".into());
        }
        targets.push(target);
    }
    Ok(targets)
}

fn seal_physical_browser(
    target: &mut BrowserTarget,
    endpoint: &str,
    budget: Budget,
) -> Result<(), String> {
    let process = target
        .process
        .as_ref()
        .ok_or("terminal_shutdown_original_browser_identity_unavailable")?;
    let profile = target
        .profile_path
        .as_ref()
        .ok_or("terminal_shutdown_profile_identity_unavailable")?;
    if !instance_present(process)? || process.executable_path.is_none() {
        return Err("terminal_shutdown_original_browser_unproved".into());
    }
    if !process_uses_profile(process.pid, profile)? {
        return Err("terminal_shutdown_browser_profile_argument_unproved".into());
    }
    let lock = fs::read_link(profile.join("SingletonLock"))
        .map_err(|_| "terminal_shutdown_profile_lock_unavailable")?;
    if crate::runtime_profile::local_singleton_pid(&lock)? != process.pid {
        return Err("terminal_shutdown_profile_lock_owner_changed".into());
    }
    let endpoint_url = reqwest::Url::parse(endpoint)
        .map_err(|_| "terminal_shutdown_original_cdp_identity_invalid")?;
    let port = endpoint_url
        .port()
        .filter(|_| {
            endpoint_url.scheme() == "ws"
                && endpoint_url.host_str() == Some("127.0.0.1")
                && endpoint_url.username().is_empty()
                && endpoint_url.password().is_none()
                && endpoint_url.path().starts_with("/devtools/browser/")
        })
        .ok_or("terminal_shutdown_original_cdp_identity_invalid")?;
    if !process_owns_listener(process.pid, port)? {
        return Err("terminal_shutdown_original_cdp_listener_unproved".into());
    }
    let actual = read_cdp_endpoint(port, budget)?;
    let actual_url =
        reqwest::Url::parse(&actual).map_err(|_| "terminal_shutdown_cdp_response_invalid")?;
    if actual_url != endpoint_url {
        return Err("terminal_shutdown_cdp_endpoint_changed".into());
    }
    target.cdp_port = Some(port);
    target.cdp_identity = Some(digest(&actual)?);
    target.profile_lock = Some(lock);
    Ok(())
}

fn process_uses_profile(pid: u32, profile: &Path) -> Result<bool, String> {
    let ProcessObservation::Observed(current) = observe_process(pid) else {
        return Err("terminal_shutdown_browser_profile_argument_unavailable".into());
    };
    let argv = current
        .command_line
        .ok_or("terminal_shutdown_browser_profile_argument_unavailable")?;
    let paths: Vec<_> = argv
        .iter()
        .enumerate()
        .filter_map(|(index, arg)| {
            if arg == "--user-data-dir" {
                argv.get(index + 1).map(String::as_str)
            } else {
                arg.strip_prefix("--user-data-dir=")
            }
        })
        .collect();
    Ok(matches!(paths.as_slice(), [path]
        if Path::new(path).canonicalize().is_ok_and(|resolved| resolved == profile)))
}

fn observe_browser(target: &BrowserTarget, budget: Budget) -> Result<BrowserPostcondition, String> {
    let observation = observe_browser_details(target, budget)?;
    if let Some(error) = observation.observation_error {
        return Err(error);
    }
    Ok(observation)
}

fn observe_browser_details(
    target: &BrowserTarget,
    budget: Budget,
) -> Result<BrowserPostcondition, String> {
    budget.remaining()?;
    let original = target
        .process
        .as_ref()
        .ok_or("terminal_shutdown_original_browser_identity_unavailable")?;
    let profile = target
        .profile_path
        .as_ref()
        .ok_or("terminal_shutdown_profile_identity_unavailable")?;
    if profile
        .canonicalize()
        .map_err(|_| "terminal_shutdown_profile_path_changed")?
        != *profile
    {
        return Err("terminal_shutdown_profile_path_changed".into());
    }
    let live = instance_present(original)?;
    let lock = match fs::read_link(profile.join("SingletonLock")) {
        Ok(lock) => Some(lock),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Err("terminal_shutdown_profile_lock_observation_unavailable".into()),
    };
    budget.remaining()?;
    let (process, physical_profile) = if live {
        (
            "same_live",
            if lock.is_some() && lock == target.profile_lock {
                "externally_occupied"
            } else {
                "unverified"
            },
        )
    } else {
        // A newer borrower or stale lock requires explicit reconciliation.
        (
            "exact_absent",
            if lock.is_none() {
                "released"
            } else {
                "occupied_or_stale"
            },
        )
    };
    let endpoint = observe_browser_endpoint(target, original, live, budget);
    let (cdp, observation_error) = match endpoint {
        Ok(state) => (state, None),
        Err(error) => ("observation_unavailable", Some(error)),
    };
    Ok(BrowserPostcondition {
        id: target.id.clone(),
        process: process.into(),
        cdp: cdp.into(),
        profile: physical_profile.into(),
        observation_error,
    })
}

fn observe_browser_endpoint(
    target: &BrowserTarget,
    original: &RecordedProcessIdentity,
    live: bool,
    budget: Budget,
) -> Result<&'static str, String> {
    let port = target
        .cdp_port
        .ok_or("terminal_shutdown_cdp_port_unavailable")?;
    let remaining = budget.remaining()?;
    if live {
        let endpoint = process_owns_listener(original.pid, port)?
            .then(|| read_cdp_endpoint(port, budget).and_then(|value| digest(&value)))
            .transpose()?;
        budget.remaining()?;
        return Ok(if endpoint.is_some() && endpoint == target.cdp_identity {
            "same_reachable"
        } else {
            "unverified"
        });
    }
    let endpoint_absent = matches!(TcpStream::connect_timeout(
        &SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into(),
        remaining.min(DISCOVERY_TIME),
    ), Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused);
    budget.remaining()?;
    Ok(if endpoint_absent {
        "listener_absent"
    } else {
        "unverified"
    })
}

fn tcp_listener_inodes(pid: u32, port: Option<u16>) -> Result<BTreeSet<String>, String> {
    let mut listeners = BTreeSet::new();
    for table in ["tcp", "tcp6"] {
        let table = fs::read_to_string(format!("/proc/{pid}/net/{table}"))
            .map_err(|e| format!("terminal_shutdown_tcp_listener_table_unavailable:{pid}:{e}"))?;
        for line in table.lines().skip(1) {
            let mut fields = line.split_whitespace();
            let local = fields.nth(1).and_then(|address| address.rsplit_once(':'));
            let state = fields.nth(1);
            if state == Some("0A")
                && port.is_none_or(|port| {
                    local.and_then(|(_, p)| u16::from_str_radix(p, 16).ok()) == Some(port)
                })
            {
                if let Some(inode) = fields.nth(5) {
                    listeners.insert(inode.to_string());
                }
            }
        }
    }
    Ok(listeners)
}

fn process_tcp_listener_inodes(pid: u32, port: Option<u16>) -> Result<BTreeSet<String>, String> {
    let namespace = fs::read_link(format!("/proc/{pid}/ns/net")).map_err(|e| e.to_string())?;
    if namespace != fs::read_link("/proc/self/ns/net").map_err(|e| e.to_string())? {
        return Err(format!(
            "terminal_shutdown_tcp_listener_namespace_unproved:{pid}"
        ));
    }
    let listeners = tcp_listener_inodes(pid, port)?;
    let mut owned = BTreeSet::new();
    let fds = fs::read_dir(format!("/proc/{pid}/fd"))
        .map_err(|e| format!("terminal_shutdown_tcp_listener_owner_unavailable:{pid}:{e}"))?;
    for entry in fds {
        let entry = entry.map_err(|e| e.to_string())?;
        let link = match fs::read_link(entry.path()) {
            Ok(link) => link,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                return Err(format!(
                    "terminal_shutdown_tcp_listener_fd_unavailable:{pid}:{e}"
                ))
            }
        };
        if let Some(inode) = link
            .to_str()
            .and_then(|value| value.strip_prefix("socket:["))
            .and_then(|value| value.strip_suffix(']'))
            .filter(|inode| listeners.contains(*inode))
        {
            owned.insert(inode.to_string());
        }
    }
    Ok(owned)
}

fn process_owns_listener(pid: u32, port: u16) -> Result<bool, String> {
    let listening = tcp_listener_inodes(pid, Some(port))?;
    Ok(listening.len() == 1 && process_tcp_listener_inodes(pid, Some(port))? == listening)
}

fn read_cdp_endpoint(port: u16, budget: Budget) -> Result<String, String> {
    let mut stream = TcpStream::connect_timeout(
        &SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into(),
        budget.remaining()?.min(DISCOVERY_TIME),
    )
    .map_err(|_| "terminal_shutdown_cdp_connection_unavailable")?;
    stream
        .set_write_timeout(Some(budget.remaining()?.min(DISCOVERY_TIME)))
        .map_err(|e| e.to_string())?;
    write!(
        stream,
        "GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .map_err(|_| "terminal_shutdown_cdp_request_failed")?;
    read_cdp_version_response(budget, |buffer, timeout| {
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| e.to_string())?;
        stream
            .read(buffer)
            .map_err(|_| "terminal_shutdown_cdp_response_unavailable".into())
    })
}

fn read_cdp_version_response(
    budget: Budget,
    mut read: impl FnMut(&mut [u8], Duration) -> Result<usize, String>,
) -> Result<String, String> {
    let mut bytes = Vec::new();
    let mut buffer = [0; 2048];
    while bytes.len() < 16 * 1024 {
        let count = read(&mut buffer, budget.remaining()?.min(DISCOVERY_TIME))?;
        budget.remaining()?;
        if count == 0 {
            return Err("terminal_shutdown_cdp_response_invalid".into());
        }
        bytes.extend_from_slice(&buffer[..count]);
        // Chrome accepts HTTP/1.1 and can keep the connection open after the body.
        let Some(split) = bytes.windows(4).position(|part| part == b"\r\n\r\n") else {
            continue;
        };
        let invalid = "terminal_shutdown_cdp_response_invalid";
        let header = std::str::from_utf8(&bytes[..split]).map_err(|_| invalid)?;
        let mut lines = header.lines();
        if !lines
            .next()
            .is_some_and(|line| line.starts_with("HTTP/1.1 200 "))
        {
            return Err(invalid.into());
        }
        let mut length = None;
        for line in lines {
            let (name, value) = line.split_once(':').ok_or(invalid)?;
            if name.eq_ignore_ascii_case("transfer-encoding") {
                return Err(invalid.into());
            }
            if name.eq_ignore_ascii_case("content-length") {
                if length.is_some() {
                    return Err(invalid.into());
                }
                length = Some(value.trim().parse::<usize>().map_err(|_| invalid)?);
            }
        }
        let length = length.ok_or(invalid)?;
        let body = &bytes[split + 4..];
        if body.len() < length {
            continue;
        }
        if body.len() != length || bytes.len() > 16 * 1024 {
            return Err(invalid.into());
        }
        let value: Value = serde_json::from_slice(body).map_err(|_| invalid)?;
        return value["webSocketDebuggerUrl"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| invalid.into());
    }
    Err("terminal_shutdown_cdp_response_too_large".into())
}

fn read_service_state() -> Result<ServiceState, String> {
    let path = default_service_state_path()?;
    if let Some(state) = selected_service_state(&path)? {
        return Ok(state);
    }
    let store = JsonServiceStateStore::new(&path);
    if store.recovery_required() {
        return Err("terminal_shutdown_service_state_recovery_pending".into());
    }
    store.load_without_recovery()
}

fn active_service_targets(
    service: &ServiceState,
    targets: &[BrowserTarget],
) -> Result<BTreeMap<String, String>, String> {
    let browsers: BTreeSet<_> = targets.iter().map(|target| target.id.as_str()).collect();
    let profiles: BTreeSet<_> = targets
        .iter()
        .map(|target| target.profile_id.as_str())
        .collect();
    let mut leases = BTreeMap::new();
    for (id, session) in &service.sessions {
        if session.lease.is_inactive() {
            continue;
        }
        let matches_browser = session
            .browser_ids
            .iter()
            .any(|id| browsers.contains(id.as_str()));
        let matches_profile = session
            .profile_id
            .as_ref()
            .is_some_and(|id| profiles.contains(id.as_str()));
        if !matches_browser && !matches_profile {
            continue;
        }
        if session
            .browser_ids
            .iter()
            .any(|id| !browsers.contains(id.as_str()))
        {
            return Err(format!(
                "terminal_shutdown_service_session_crosses_target_set:{id}"
            ));
        }
        if session.lease == LeaseState::HumanTakeover {
            return Err(format!(
                "terminal_shutdown_independent_human_authority_present:{id}"
            ));
        }
        leases.insert(id.clone(), service_session_fingerprint(session)?);
    }
    Ok(leases)
}

fn service_session_fingerprint(session: &BrowserSession) -> Result<String, String> {
    digest(&json!({
        "owner": session.owner,
        "principal": session.principal_id,
        "profile": session.profile_id,
        "workLease": session.work_lease_id,
        "workLeaseRevision": session.work_lease_revision,
        "lease": session.lease,
        "browsers": session.browser_ids,
    }))
}

fn authority_targets(
    state: &ServiceState,
    targets: &[BrowserTarget],
    blockers: &mut Vec<String>,
) -> Result<AuthorityTargets, String> {
    let mut source = AuthorityTargets::default();
    for target in targets {
        let Some(profile) = target.profile_path.as_ref() else {
            continue;
        };
        let profile_digest = canonical_profile_identity_digest(profile)?;
        if state
            .protected_browser_owner_observations
            .contains_key(&target.id)
        {
            blockers.push(format!(
                "terminal_shutdown_protected_browser_authority_requires_its_owner:{}",
                target.id
            ));
        }
        if state
            .current_lease_claim(
                &LeaseResourceKey::profile(&target.profile_id),
                "1970-01-01T00:00:00Z",
            )
            .is_some()
        {
            blockers.push(format!(
                "terminal_shutdown_canonical_profile_claim_requires_its_holder:{}",
                target.profile_id
            ));
        }
        let Some(owner) = state.runtime_owner_registry.owner(&profile_digest) else {
            continue;
        };
        if state
            .runtime_owner_registry
            .is_terminally_relinquished(owner)
        {
            continue;
        }
        let lifecycle_busy = state
            .runtime_owner_registry
            .lifecycle_records()
            .get(&owner.browser_id)
            .is_some_and(|lifecycle| {
                lifecycle.owner_generation != owner.owner_generation
                    || !lifecycle.terminal_evidence.is_empty()
                    || matches!(
                        lifecycle.lifecycle_state,
                        RuntimeLaneLifecycleState::Closing
                            | RuntimeLaneLifecycleState::Terminal
                            | RuntimeLaneLifecycleState::Quarantined
                    )
            });
        if !matches!(
            owner.state,
            ProfileOwnerState::Ready | ProfileOwnerState::Orphaned
        ) || owner.owner_generation == 0
            || lifecycle_busy
            || owner
                .pending_transfer
                .as_ref()
                .is_some_and(|transfer| transfer.candidate_effect_capable)
        {
            blockers.push(format!(
                "terminal_shutdown_profile_owner_transition_unproved:{}",
                target.id
            ));
        } else if owner.browser_id != target.id
            || target.process.as_ref().map(digest).transpose()?.as_deref()
                != Some(owner.process_instance_digest.as_str())
        {
            blockers.push(format!(
                "terminal_shutdown_profile_owner_identity_mismatch:{}",
                target.id
            ));
        } else {
            source.profile_owners.push(owner.clone());
        }
    }
    match active_service_targets(state, targets) {
        Ok(leases) => source.service_session_fingerprints = leases,
        Err(error) => blockers.push(error),
    }
    Ok(source)
}

fn validate_authority(state: &ServiceState, plan: &Plan) -> Result<(), String> {
    let mut blockers = Vec::new();
    let current = authority_targets(state, &plan.targets.browsers, &mut blockers)?;
    if !blockers.is_empty()
        || current
            .profile_owners
            .iter()
            .any(|owner| !plan.targets.authority.profile_owners.contains(owner))
        || current
            .service_session_fingerprints
            .iter()
            .any(|(id, fingerprint)| {
                plan.targets.authority.service_session_fingerprints.get(id) != Some(fingerprint)
            })
    {
        return Err(format!(
            "terminal_shutdown_service_authority_changed:{blockers:?}"
        ));
    }
    for original in &plan.targets.authority.profile_owners {
        let owner = state
            .runtime_owner_registry
            .owner(&original.profile_identity_digest)
            .ok_or("terminal_shutdown_service_owner_unavailable")?;
        let mut successor_claim = OwnerAuthorityClaim::from_owner(original);
        successor_claim.owner_generation = original
            .owner_generation
            .checked_add(1)
            .ok_or("terminal_shutdown_owner_generation_exhausted")?;
        if owner != original
            && !(OwnerAuthorityClaim::from_owner(owner) == successor_claim
                && state
                    .runtime_owner_registry
                    .is_terminally_relinquished(owner))
        {
            return Err("terminal_shutdown_service_owner_generation_changed".into());
        }
    }
    Ok(())
}

fn release_service_authority(state: &mut ServiceState, plan: &Plan) -> Result<(), String> {
    validate_authority(state, plan)?;
    // Check the exact active rows before any mutation. A replacement may
    // have moved outside the profile and browser scope used for discovery.
    for (id, expected) in &plan.targets.authority.service_session_fingerprints {
        if let Some(session) = state
            .sessions
            .get(id)
            .filter(|row| !row.lease.is_inactive())
        {
            if &service_session_fingerprint(session)? != expected {
                return Err(format!("terminal_shutdown_service_authority_changed:{id}"));
            }
        }
    }
    for owner in &plan.targets.authority.profile_owners {
        if state
            .runtime_owner_registry
            .owner(&owner.profile_identity_digest)
            != Some(owner)
        {
            continue;
        }
        state.apply_runtime_lifecycle_transition_atomically(
            RuntimeLifecycleIntent::RelinquishForTerminalShutdown {
                claim: OwnerAuthorityClaim::from_owner(owner),
                expected_transfer_nonce_digest: owner
                    .pending_transfer
                    .as_ref()
                    .map(|transfer| transfer.request.transfer_nonce_digest.clone()),
            },
        )?;
    }
    for id in plan.targets.authority.service_session_fingerprints.keys() {
        if let Some(session) = state
            .sessions
            .get_mut(id)
            .filter(|session| !session.lease.is_inactive())
        {
            session.lease = LeaseState::Released;
        }
    }
    for target in &plan.targets.browsers {
        if let Some(browser) = state.browsers.get_mut(&target.id) {
            browser.active_session_ids.clear();
            browser.host = BrowserHost::AttachedExisting;
            if target.disposition == Disposition::Close {
                // Process and lock absence are verified separately by the
                // terminal operation before its receipt may be completed.
                browser.health = BrowserHealth::CdpDisconnected;
            }
        }
    }
    state.refresh_derived_views();
    Ok(())
}

/// Store physical absence after a close without letting it masquerade as the
/// earlier logical release. Preserved profiles retain the external occupancy
/// fence and never receive process or profile absence evidence here.
fn confirm_closed_lifecycles(plan: &Plan, budget: Budget) -> Result<(), String> {
    let mut owner_targets = Vec::new();
    for target in plan
        .targets
        .browsers
        .iter()
        .filter(|target| target.disposition == Disposition::Close)
    {
        let Some(owner) = plan
            .targets
            .authority
            .profile_owners
            .iter()
            .find(|owner| owner.browser_id == target.id)
        else {
            continue;
        };
        if !closed_verified(&observe_browser(target, budget)?) {
            return Err(format!(
                "terminal_shutdown_browser_close_unproved:{}",
                target.id
            ));
        }
        owner_targets.push(owner);
    }
    if owner_targets.is_empty() {
        return Ok(());
    }
    LockedServiceStateRepository::default_json()?.mutate_with_lock_timeout(
        budget.remaining()?.min(DISCOVERY_TIME),
        |state| {
            validate_authority(state, plan)?;
            for original in &owner_targets {
                let current = state
                    .runtime_owner_registry
                    .owner(&original.profile_identity_digest)
                    .ok_or("terminal_shutdown_service_owner_unavailable")?;
                state.apply_runtime_lifecycle_transition_atomically(
                    RuntimeLifecycleIntent::ConfirmRelinquishedBrowserClosed {
                        claim: OwnerAuthorityClaim::from_owner(current),
                    },
                )?;
            }
            Ok(())
        },
    )
}

const OWNED_UNITS: &[&str] = &[
    "agent-browser-runtime-interlock.timer",
    "agent-browser-runtime-interlock.service",
    "agent-browser-dashboard.service",
    "agent-browser-dashboard-backend.service",
    "agent-browser-runtime-host.service",
];

impl LocalEffects {
    fn observe_mcp_processes(
        &self,
        budget: Budget,
        blockers: &mut Vec<String>,
    ) -> Result<Vec<MachineTarget>, String> {
        let approved_sockets = self.socket_directories()?;
        let mut candidates = BTreeMap::new();
        for entry in fs::read_dir("/proc").map_err(|e| e.to_string())? {
            budget.remaining()?;
            let entry = entry.map_err(|e| e.to_string())?;
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            if !entry
                .metadata()
                .is_ok_and(|metadata| metadata.uid() == uid())
            {
                continue;
            }
            // Inspect only enough arguments to identify a stdio candidate
            // before performing any full namespace-aware process observation.
            let Ok(command) = fs::read(entry.path().join("cmdline")) else {
                continue;
            };
            let Some(args) = mcp_serve_arguments(&command) else {
                continue;
            };
            if let Some(start) = linux_live_process_start_token(pid) {
                candidates.insert(pid, (start, command, args));
            }
        }

        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        // Command shape only selects candidates. The batched observer still
        // requires fresh executable and exact process birth evidence.
        let expected = candidates
            .iter()
            .map(|(&pid, (start, _, _))| (pid, start.clone()))
            .collect();
        let observed = observe_census_until(&expected, budget.0);
        budget.remaining()?;
        let observed = observed
            .map_err(|error| format!("terminal_shutdown_mcp_census_unobservable:{error}"))?;
        let mut targets = Vec::new();
        for (pid, (start, command, args)) in candidates {
            budget.remaining()?;
            let sample = match observed.get(&pid) {
                Some(ProcessObservation::Observed(sample)) => sample,
                Some(ProcessObservation::Missing) => continue,
                _ => {
                    blockers.push(format!("terminal_shutdown_mcp_identity_unobservable:{pid}"));
                    continue;
                }
            };
            let identity = RecordedProcessIdentity {
                pid,
                start_token: start,
                executable_path: sample.executable_path.clone(),
                browser_family: sample.browser_family.clone(),
            };
            let Some(generation) = self.executable_generation(&identity) else {
                continue;
            };
            if !proc_environment_contains(pid, "HOME", &self.root)? {
                continue;
            }
            let environment = fs::read(format!("/proc/{pid}/environ"))
                .map_err(|_| format!("terminal_shutdown_mcp_environment_unobservable:{pid}"))?;
            let explicit_socket = environment
                .split(|byte| *byte == 0)
                .find_map(|field| field.strip_prefix(b"AGENT_BROWSER_SOCKET_DIR="))
                .and_then(|value| std::str::from_utf8(value).ok())
                .filter(|value| !value.is_empty());
            if explicit_socket.is_some_and(|path| !approved_sockets.contains(Path::new(path))) {
                continue;
            }
            if explicit_socket.is_none() {
                let peer_runtime = environment
                    .split(|byte| *byte == 0)
                    .find_map(|field| field.strip_prefix(b"XDG_RUNTIME_DIR="))
                    .and_then(|value| std::str::from_utf8(value).ok())
                    .filter(|value| !value.is_empty());
                let own_runtime = std::env::var("XDG_RUNTIME_DIR").ok();
                if peer_runtime != own_runtime.as_deref() {
                    continue;
                }
            }
            if !instance_present(&identity)? {
                continue;
            }
            let current_command = fs::read(format!("/proc/{pid}/cmdline"))
                .map_err(|_| format!("terminal_shutdown_mcp_command_unobservable:{pid}"))?;
            if current_command != command {
                blockers.push(format!("terminal_shutdown_mcp_command_changed:{pid}"));
                continue;
            }
            if args
                .iter()
                .any(|argument| matches!(argument.split('=').next(), Some("--listen" | "--http")))
            {
                blockers.push(format!(
                    "terminal_shutdown_non_stdio_mcp_requires_owner:{pid}"
                ));
                continue;
            }
            targets.push(MachineTarget {
                process: identity,
                role: "mcp_stdio".into(),
                generation,
                sockets: Vec::new(),
                tcp_listener_inodes: process_tcp_listener_inodes(pid, None)?
                    .into_iter()
                    .collect(),
            });
        }
        targets.sort_by_key(|target| target.process.pid);
        Ok(targets)
    }

    fn observe_units(
        &self,
        machinery: &[MachineTarget],
        budget: Budget,
        blockers: &mut Vec<String>,
    ) -> Result<Vec<UnitTarget>, String> {
        if !self.account_workstation {
            return Ok(Vec::new());
        }
        Ok(review_systemd_units(
            |name| self.observe_unit(name, machinery, budget),
            blockers,
        ))
    }

    fn observe_unit(
        &self,
        name: &str,
        machinery: &[MachineTarget],
        budget: Budget,
    ) -> Result<Option<UnitTarget>, String> {
        if !OWNED_UNITS.contains(&name) {
            return Err("terminal_shutdown_systemd_unit_outside_allowlist".into());
        }
        let properties = systemctl(&[
            "show",
            "--property=Id,LoadState,ActiveState,MainPID,InvocationID,FragmentPath,ControlGroup,KillMode,ExecStop,ExecStopPost,ConsistsOf,BoundBy,PropagatesStopTo",
            name,
        ], budget)?;
        let values: BTreeMap<_, _> = properties
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect();
        let field = |property| values.get(property).copied().unwrap_or_default();
        if matches!(field("ActiveState"), "inactive" | "failed")
            && matches!(field("MainPID"), "" | "0")
        {
            return Ok(None);
        }
        if field("Id") != name
            || field("LoadState") != "loaded"
            || field("ActiveState") != "active"
            || field("InvocationID").len() != 32
            || !field("InvocationID")
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(format!(
                "terminal_shutdown_systemd_unit_identity_unproved:{name}"
            ));
        }
        let fragment = Path::new(field("FragmentPath"))
            .canonicalize()
            .map_err(|_| format!("terminal_shutdown_systemd_unit_fragment_unproved:{name}"))?;
        if !self.owns_unit_fragment(&fragment, name)
            || ["ConsistsOf", "BoundBy", "PropagatesStopTo"]
                .into_iter()
                .flat_map(|property| field(property).split_whitespace())
                .any(|unit| !OWNED_UNITS.contains(&unit))
            || !field("ExecStop").is_empty()
            || !field("ExecStopPost").is_empty()
        {
            return Err(format!(
                "terminal_shutdown_systemd_unit_scope_unproved:{name}"
            ));
        }
        let (main, group) = if name.ends_with(".timer") {
            (None, String::new())
        } else {
            let pid: u32 = field("MainPID")
                .parse()
                .map_err(|_| format!("terminal_shutdown_systemd_main_pid_unproved:{name}"))?;
            let process = capture_process_identity(pid, None, None)
                .filter(|process| self.executable_generation(process).is_some())
                .ok_or_else(|| format!("terminal_shutdown_systemd_main_owner_unproved:{name}"))?;
            let group = field("ControlGroup");
            let expected_parent = format!(
                "/user.slice/user-{0}.slice/user@{0}.service/app.slice",
                uid()
            );
            if group != format!("{expected_parent}/{name}") || !instance_present(&process)? {
                return Err(format!(
                    "terminal_shutdown_systemd_control_group_unproved:{name}"
                ));
            }
            if name == "agent-browser-runtime-host.service" {
                // KillMode=process prevents systemd from closing preserved
                // browser children in the host cgroup during stop.
                if field("KillMode") != "process"
                    || !machinery.iter().any(|entry| {
                        entry.role == "runtime_host"
                            && (entry.process == process || kernel_child_of(entry.process.pid, pid))
                    })
                {
                    return Err("terminal_shutdown_supervised_browser_preservation_unproved".into());
                }
            } else if !unit_has_one_process(group, pid)? {
                return Err(format!(
                    "terminal_shutdown_systemd_service_has_unproved_members:{name}"
                ));
            }
            (Some(process), group.to_string())
        };
        let tcp_listener_inodes = main
            .as_ref()
            .map(|identity| process_tcp_listener_inodes(identity.pid, None))
            .transpose()?
            .unwrap_or_default()
            .into_iter()
            .collect();
        Ok(Some(UnitTarget {
            name: name.into(),
            invocation: field("InvocationID").into(),
            fragment,
            main,
            control_group: group,
            tcp_listener_inodes,
        }))
    }

    fn owns_unit_fragment(&self, fragment: &Path, name: &str) -> bool {
        if fragment == self.root.join(".config/systemd/user").join(name) {
            return true;
        }
        let Ok(suffix) =
            fragment.strip_prefix(self.root.join(".local/lib/agent-browser/generations"))
        else {
            return false;
        };
        suffix.components().next().is_some_and(|generation| {
            suffix == Path::new(generation.as_os_str()).join("units").join(name)
        })
    }
}

/// A systemd unit name is mutable. The manager's StopUnit request has no
/// expected InvocationID, so a preceding read cannot bind it to the review.
/// Keep the exact observation in the plan and refuse before any shutdown effects.
fn review_systemd_units(
    mut observe: impl FnMut(&str) -> Result<Option<UnitTarget>, String>,
    blockers: &mut Vec<String>,
) -> Vec<UnitTarget> {
    let mut units = Vec::new();
    for name in OWNED_UNITS {
        match observe(name) {
            Ok(Some(unit)) => {
                blockers.push(format!(
                    "terminal_shutdown_exact_systemd_stop_unavailable:{name}"
                ));
                units.push(unit);
            }
            Ok(None) => (),
            Err(error) => blockers.push(error),
        }
    }
    units
}

fn kernel_child_of(pid: u32, parent: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|record| {
            record
                .rsplit_once(") ")?
                .1
                .split_whitespace()
                .nth(1)?
                .parse::<u32>()
                .ok()
        })
        == Some(parent)
}

fn unit_has_one_process(group: &str, pid: u32) -> Result<bool, String> {
    let path = Path::new("/sys/fs/cgroup").join(group.trim_start_matches('/'));
    let members = fs::read_to_string(path.join("cgroup.procs")).map_err(|e| e.to_string())?;
    let mut pids = members.split_whitespace();
    let matches = pids.next().and_then(|member| member.parse::<u32>().ok()) == Some(pid)
        && pids.next().is_none();
    let entries = fs::read_dir(path).map_err(|e| e.to_string())?;
    for entry in entries {
        if entry
            .map_err(|e| e.to_string())?
            .file_type()
            .map_err(|e| e.to_string())?
            .is_dir()
        {
            return Ok(false);
        }
    }
    Ok(matches)
}

fn account_home() -> Result<PathBuf, String> {
    // SAFETY: synchronous caller copies the NUL-terminated passwd record
    // immediately. No call into libc occurs before reading the returned path.
    let account = unsafe { libc::getpwuid(uid()) };
    if account.is_null() {
        return Err("terminal_shutdown_account_home_unavailable".into());
    }
    // SAFETY: getpwuid returned a valid passwd record.
    let path = unsafe { std::ffi::CStr::from_ptr((*account).pw_dir) };
    Ok(PathBuf::from(
        path.to_str()
            .map_err(|_| "terminal_shutdown_account_home_invalid")?,
    ))
}

fn systemctl(args: &[&str], budget: Budget) -> Result<String, String> {
    budget.remaining()?;
    let mut child = Command::new("/usr/bin/systemctl")
        .args(["--user", "--no-pager"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("terminal_shutdown_systemd_unavailable:{e}"))?;
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            let output = child.wait_with_output().map_err(|e| e.to_string())?;
            if !output.status.success() {
                return Err("terminal_shutdown_systemd_command_unconfirmed".into());
            }
            return String::from_utf8(output.stdout)
                .map_err(|_| "terminal_shutdown_systemd_output_invalid".into());
        }
        let remaining = match budget.remaining() {
            Ok(remaining) => remaining,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        thread::sleep(POLL.min(remaining));
    }
}

/// A managed Chrome root can exist outside the durable inventory after an
/// interrupted publication. A descendant of an exact runtime host is neither
/// implicitly a close target nor implicitly safe to leave unaccounted for.
fn unaccounted_browser_children(
    machinery: &[MachineTarget],
    browsers: &[BrowserTarget],
    budget: Budget,
    blockers: &mut Vec<String>,
) -> Result<(), String> {
    let owners: BTreeSet<_> = machinery
        .iter()
        .filter(|machine| machine.role == "runtime_host")
        .map(|machine| machine.process.pid)
        .collect();
    let planned: BTreeSet<_> = browsers
        .iter()
        .filter_map(|browser| browser.process.as_ref())
        .map(|identity| identity.pid)
        .collect();
    if owners.is_empty() {
        return Ok(());
    }
    let mut parent_by_pid = BTreeMap::new();
    for entry in fs::read_dir("/proc").map_err(|e| e.to_string())? {
        budget.remaining()?;
        let entry = entry.map_err(|e| e.to_string())?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let stat = match fs::read_to_string(entry.path().join("stat")) {
            Ok(stat) => stat,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                ) =>
            {
                continue
            }
            Err(e) => return Err(e.to_string()),
        };
        if let Some(parent) = stat
            .rsplit_once(") ")
            .and_then(|(_, rest)| rest.split_whitespace().nth(1)?.parse::<u32>().ok())
        {
            parent_by_pid.insert(pid, parent);
        }
    }
    for &pid in parent_by_pid.keys() {
        budget.remaining()?;
        let mut ancestor = pid;
        // Kernel ancestry is acyclic. A depth bound additionally limits a
        // snapshot assembled while processes are being reparented.
        for _ in 0..128 {
            let Some(parent) = parent_by_pid.get(&ancestor).copied() else {
                break;
            };
            if planned.contains(&parent) {
                break;
            }
            if owners.contains(&parent) {
                if !planned.contains(&pid) {
                    match observe_process(pid) {
                        ProcessObservation::Observed(process)
                            if process.browser_family.is_some()
                                && process.command_line.as_ref().is_some_and(|argv| {
                                    argv.iter().any(|arg| {
                                        arg.starts_with("--user-data-dir=")
                                            || arg == "--user-data-dir"
                                    }) && !argv.iter().any(|arg| arg.starts_with("--type="))
                                }) =>
                        {
                            blockers.push(format!(
                                "terminal_shutdown_unaccounted_browser_process:{pid}"
                            ))
                        }
                        ProcessObservation::Failed { .. } => blockers.push(format!(
                            "terminal_shutdown_host_descendant_unobservable:{pid}"
                        )),
                        _ => {}
                    }
                }
                break;
            }
            ancestor = parent;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process_identity::ObservedProcessIdentity;

    #[test]
    fn terminal_shutdown_refuses_a_rebound_service_session() {
        let mut state = ServiceState::default();
        state.sessions.insert(
            "reviewed".into(),
            BrowserSession {
                id: "reviewed".into(),
                profile_id: Some("planned".into()),
                lease: LeaseState::Exclusive,
                ..Default::default()
            },
        );
        let browsers = vec![BrowserTarget {
            id: "browser".into(),
            profile_id: "planned".into(),
            session_ids: Vec::new(),
            tab_ids: Vec::new(),
            process: None,
            profile_path: None,
            cdp_port: None,
            cdp_identity: None,
            profile_lock: None,
            disposition: Disposition::Preserve,
            blocker: None,
        }];
        let authority = AuthorityTargets {
            service_session_fingerprints: active_service_targets(&state, &browsers).unwrap(),
            ..Default::default()
        };
        let plan = Plan::new(Targets {
            root: "/fixture".into(),
            boot: "linux:boot".into(),
            socket_directory: "/fixture/sockets".into(),
            browsers,
            machinery: Vec::new(),
            units: Vec::new(),
            coordination: Vec::new(),
            authority,
            blockers: Vec::new(),
        })
        .unwrap();

        let mut unchanged = state.clone();
        release_service_authority(&mut unchanged, &plan).unwrap();
        release_service_authority(&mut unchanged, &plan).unwrap();
        assert_eq!(unchanged.sessions["reviewed"].lease, LeaseState::Released);

        let replacement = state.sessions.get_mut("reviewed").unwrap();
        replacement.profile_id = Some("unrelated".into());
        let result = release_service_authority(&mut state, &plan);
        assert_eq!(state.sessions["reviewed"].lease, LeaseState::Exclusive);
        assert!(result
            .unwrap_err()
            .starts_with("terminal_shutdown_service_authority_changed"));
    }

    #[test]
    fn terminal_shutdown_discovers_owned_mcp_with_a_global_flag_before_the_command() {
        let root = std::env::temp_dir().join(format!("ab-terminal-mcp-{}", uuid::Uuid::new_v4()));
        let bin = root.join(".local/lib/agent-browser/generations/fixture/bin");
        fs::create_dir_all(&bin).unwrap();
        // A small stdio process with the installed executable path and the
        // same process argument shape as the Agent Browser global flag parser.
        let binary = bin.join("agent-browser");
        fs::copy("/bin/sh", &binary).unwrap();
        fs::write(
            root.join("mcp"),
            "#!/bin/sh
printf 'ready\n'
read input
",
        )
        .unwrap();
        let guard = crate::test_utils::EnvGuard::new(&[
            "HOME",
            "AGENT_BROWSER_HOME",
            "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
            "AGENT_BROWSER_SOCKET_DIR",
            "AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE",
            "XDG_RUNTIME_DIR",
        ]);
        guard.set("HOME", root.to_str().unwrap());
        guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
        guard.remove("AGENT_BROWSER_HOME");
        guard.remove("AGENT_BROWSER_SOCKET_DIR");
        guard.remove("AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE");
        guard.remove("XDG_RUNTIME_DIR");
        let adapter = LocalEffects::new(root.clone()).unwrap();
        let mut child = Command::new(binary)
            .args(["-v", "mcp", "serve"])
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(child.stdout.take().unwrap()),
            &mut line,
        )
        .unwrap();
        let mut blockers = Vec::new();
        let observed = adapter.observe_mcp_processes(Budget::new(), &mut blockers);
        let pid = child.id();
        drop(child.stdin.take());
        child.wait().unwrap();
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(line, "ready\n");
        assert!(blockers.is_empty(), "{blockers:?}");
        let discovered = observed.unwrap();
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].process.pid, pid);
        assert_eq!(discovered[0].role, "mcp_stdio");
    }

    #[test]
    fn terminal_shutdown_rejects_cdp_replies_delivered_after_deadline() {
        const BODY: &str = r#"{"webSocketDebuggerUrl":"ws://localhost/fixture"}"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{BODY}",
            BODY.len()
        );
        let read_reply = |buffer: &mut [u8]| {
            buffer[..reply.len()].copy_from_slice(reply.as_bytes());
            Ok(reply.len())
        };
        let fresh = read_cdp_version_response(Budget::new(), |buffer, _| read_reply(buffer));
        assert_eq!(fresh.unwrap(), "ws://localhost/fixture");

        let delayed = read_cdp_version_response(
            Budget(Instant::now() + Duration::from_millis(50)),
            |buffer, timeout| {
                thread::sleep(timeout + Duration::from_millis(1));
                read_reply(buffer)
            },
        );
        assert_eq!(delayed.unwrap_err(), "terminal_shutdown_deadline_exhausted");
    }

    #[test]
    fn terminal_shutdown_unit_name_cannot_authorize_stopping_an_invocation() {
        let name = "agent-browser-runtime-interlock.timer";
        let original = UnitTarget {
            name: name.into(),
            invocation: "a".repeat(32),
            fragment: "/fixture/agent-browser-runtime-interlock.timer".into(),
            main: None,
            control_group: String::new(),
            tcp_listener_inodes: Vec::new(),
        };
        let mut replacement = original.clone();
        replacement.invocation = "b".repeat(32);
        for snapshot in [original, replacement] {
            let mut blockers = Vec::new();
            let observed = review_systemd_units(
                |unit| Ok((unit == name).then(|| snapshot.clone())),
                &mut blockers,
            );
            assert_eq!(observed, vec![snapshot]);
            assert_eq!(
                blockers,
                ["terminal_shutdown_exact_systemd_stop_unavailable:agent-browser-runtime-interlock.timer"]
            );
        }
        let mut blockers = Vec::new();
        assert!(review_systemd_units(|_| Ok(None), &mut blockers).is_empty());
        assert!(blockers.is_empty());
    }

    #[test]
    fn terminal_shutdown_service_projection_releases_cleanup_and_keeps_external_occupancy() {
        let root =
            std::env::temp_dir().join(format!("ab-terminal-authority-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let profile_path = root.canonicalize().unwrap();
        let target = BrowserTarget {
            id: "browser".into(),
            profile_id: "profile".into(),
            session_ids: Vec::new(),
            tab_ids: Vec::new(),
            process: Some(RecordedProcessIdentity {
                pid: 42,
                start_token: "linux:fixture:42".into(),
                executable_path: Some("/fixture/browser".into()),
                browser_family: Some("chrome".into()),
            }),
            profile_path: Some(profile_path.clone()),
            cdp_port: Some(9123),
            cdp_identity: Some(digest(&"fixture-cdp").unwrap()),
            profile_lock: Some(PathBuf::from("fixture-42")),
            disposition: Disposition::Preserve,
            blocker: None,
        };
        let original = agent_browser_lease_authority::ProfileOwner {
            owner_id: "agent-browser-owner".into(),
            profile_identity_digest: canonical_profile_identity_digest(&profile_path).unwrap(),
            state: ProfileOwnerState::Ready,
            owner_generation: 7,
            browser_id: target.id.clone(),
            daemon_session_route: "fixture-runtime".into(),
            process_instance_digest: digest(target.process.as_ref().unwrap()).unwrap(),
            browser_family: "chrome".into(),
            cdp_endpoint_identity_digest: target.cdp_identity.clone().unwrap(),
            target_set_digest: digest(&"fixture-tab").unwrap(),
            pending_transfer: None,
            last_transition: None,
        };
        let mut state = ServiceState::default();
        state
            .runtime_owner_registry
            .register_current_owner(original.clone())
            .unwrap();
        state.browsers.insert(
            target.id.clone(),
            crate::native::service_model::BrowserProcess {
                id: target.id.clone(),
                profile_id: Some(target.profile_id.clone()),
                host: BrowserHost::LocalHeaded,
                health: BrowserHealth::Ready,
                pid: Some(42),
                ..Default::default()
            },
        );
        let mut blockers = Vec::new();
        let authority =
            authority_targets(&state, std::slice::from_ref(&target), &mut blockers).unwrap();
        assert_eq!(authority.profile_owners, [original.clone()]);
        assert!(blockers.is_empty());
        let plan = Plan::new(Targets {
            root: root.clone(),
            boot: "linux:boot".into(),
            socket_directory: root.join("sockets"),
            browsers: vec![target],
            machinery: Vec::new(),
            units: Vec::new(),
            coordination: Vec::new(),
            authority,
            blockers,
        })
        .unwrap();
        release_service_authority(&mut state, &plan).unwrap();
        validate_authority(&state, &plan).unwrap();
        let owner = state
            .runtime_owner_registry
            .owner(&original.profile_identity_digest)
            .unwrap();
        assert!(state
            .runtime_owner_registry
            .is_terminally_relinquished(owner));
        assert!(!state
            .runtime_owner_registry
            .authorizes(&OwnerAuthorityClaim::from_owner(&original)));
        assert_eq!(
            state.browsers["browser"].host,
            BrowserHost::AttachedExisting
        );
        assert_eq!(state.browsers["browser"].pid, Some(42));
        assert_eq!(state.browsers["browser"].health, BrowserHealth::Ready);
        let prior = state.runtime_owner_registry.clone();
        release_service_authority(&mut state, &plan).unwrap();
        assert_eq!(state.runtime_owner_registry, prior);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn terminal_shutdown_escalation_requires_a_fresh_exact_owner_and_remaining_budget() {
        use std::cell::{Cell, RefCell};
        for exact_after_grace in [true, false] {
            let checked = Cell::new(0);
            let alive = Cell::new(true);
            let signals = RefCell::new(Vec::new());
            let result = retire_verified(
                || {
                    let round = checked.replace(checked.get() + 1);
                    Ok(round == 0 || exact_after_grace)
                },
                || Ok(alive.get()),
                |signal| {
                    signals.borrow_mut().push(signal);
                    if signal == VerifiedProcessSignal::Kill {
                        alive.set(false);
                    }
                    Ok(())
                },
                Duration::ZERO,
                Budget(Instant::now() + Duration::from_secs(1)),
            );
            if exact_after_grace {
                assert!(result.is_ok());
                assert_eq!(
                    *signals.borrow(),
                    [
                        VerifiedProcessSignal::Terminate,
                        VerifiedProcessSignal::Kill
                    ]
                );
            } else {
                assert_eq!(
                    result.unwrap_err(),
                    "terminal_shutdown_process_exit_unproved"
                );
                assert_eq!(*signals.borrow(), [VerifiedProcessSignal::Terminate]);
            }
            assert_eq!(checked.get(), 2);
        }
    }

    fn fragmented_host_reply(timeout: Duration) -> Result<(), String> {
        use std::io::{BufRead, BufReader};
        use std::os::unix::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!("shutdown-{}.sock", uuid::Uuid::new_v4()));
        let token = path.with_extension("token");
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&token)
            .unwrap()
            .write_all(b"fixture")
            .unwrap();
        let (client, mut peer) = UnixStream::pair().unwrap();
        let pid = std::process::id();
        let responder = thread::spawn(move || {
            let mut command = String::new();
            BufReader::new(&peer).read_line(&mut command).unwrap();
            for _ in 0..10 {
                if peer.write_all(b" ").is_err() {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
            let _ = writeln!(
                peer,
                "{}",
                json!({"success": true, "pid": pid, "controlVersion": crate::native::daemon::TERMINAL_SHUTDOWN_CONTROL_VERSION})
            );
        });
        let result = control_host(
            client,
            &path,
            pid,
            "probe",
            None,
            Budget(Instant::now() + timeout),
        );
        responder.join().unwrap();
        fs::remove_file(token).unwrap();
        result
    }

    #[test]
    fn terminal_shutdown_fragmented_host_reply_cannot_extend_the_attempt_deadline() {
        let result = fragmented_host_reply(Duration::from_millis(250));
        assert_eq!(result.unwrap_err(), "terminal_shutdown_deadline_exhausted");
        fragmented_host_reply(DEADLINE).unwrap();
    }

    #[test]
    fn terminal_shutdown_unix_listener_and_peer_are_independent_of_pid_files() {
        let directory =
            std::env::temp_dir().join(format!("ab-terminal-listener-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join(HOST_SOCKET);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        assert!(unix_listeners().unwrap().contains(&path));
        let client = connect_unix(&path, Budget::new()).unwrap();
        assert_eq!(unix_peer(&client).unwrap(), std::process::id());
        drop(client);
        drop(listener);
        assert!(!unix_listeners().unwrap().contains(&path));
        assert!(
            path.exists(),
            "filesystem socket names are not live listening evidence"
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn terminal_shutdown_pid_reuse_proves_only_original_absence() {
        let original = RecordedProcessIdentity {
            pid: 31,
            start_token: "linux:boot:55".into(),
            executable_path: Some("/fixture/agent-browser".into()),
            browser_family: None,
        };
        let mut replacement = ObservedProcessIdentity {
            pid: 31,
            start_token: Some("linux:boot:72".into()),
            executable_path: original.executable_path.clone(),
            browser_family: None,
            command_line: None,
        };
        assert!(
            !classify_instance(&original, ProcessObservation::Observed(replacement.clone()))
                .unwrap()
        );
        replacement.start_token = Some(original.start_token.clone());
        assert!(
            classify_instance(&original, ProcessObservation::Observed(replacement.clone()))
                .unwrap()
        );
        replacement.executable_path = Some("/fixture/foreign".into());
        assert_eq!(
            classify_instance(&original, ProcessObservation::Observed(replacement)).unwrap_err(),
            "terminal_shutdown_process_identity_ambiguous:31"
        );
    }
}
