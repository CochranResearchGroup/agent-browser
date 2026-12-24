//! Fresh identity-only batch observation. Arguments remain in the caller's
//! local process census; no profile data or command lines cross this transport.
use super::super::{linux_process_identity, ProcessObservation};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MAX_PIDS: usize = 8192;
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(4);

type Census = Vec<(u32, ProcessObservation)>;

fn requested(pids: &[u32]) -> Result<(), String> {
    if pids.is_empty()
        || pids.len() > MAX_PIDS
        || pids.contains(&0)
        || pids.iter().copied().collect::<BTreeSet<_>>().len() != pids.len()
    {
        return Err("process_observer_census_request_invalid".into());
    }
    Ok(())
}

fn local_observation(pid: u32) -> ProcessObservation {
    let mut observation = linux_process_identity(pid, false);
    if let ProcessObservation::Observed(value) = &mut observation {
        value.command_line = None;
    }
    if observation == ProcessObservation::Missing && start(pid) != CurrentStart::Absent {
        return ProcessObservation::Failed {
            reason: "process_observer_absence_unproven".into(),
        };
    }
    observation
}

pub(super) fn run_entry() -> Result<(), String> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(128 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "process_observer_census_input_failed")?;
    if bytes.len() > 128 * 1024 {
        return Err("process_observer_census_input_too_large".into());
    }
    let pids: Vec<u32> =
        serde_json::from_slice(&bytes).map_err(|_| "process_observer_census_request_invalid")?;
    requested(&pids)?;
    let observations = pids
        .into_iter()
        .map(|pid| {
            let observation = match std::fs::metadata(format!("/proc/{pid}")) {
                Ok(metadata) if metadata.uid() != unsafe { libc::geteuid() } => {
                    ProcessObservation::Failed {
                        reason: "process_observer_foreign_uid".into(),
                    }
                }
                _ => local_observation(pid),
            };
            (pid, observation)
        })
        .collect::<Census>();
    let encoded =
        serde_json::to_vec(&observations).map_err(|_| "process_observer_census_encode_failed")?;
    if encoded.len() as u64 > MAX_BYTES {
        return Err("process_observer_census_output_too_large".into());
    }
    std::io::stdout()
        .write_all(&encoded)
        .map_err(|_| "process_observer_census_output_failed".into())
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CurrentStart {
    Present(String),
    Absent,
    Unproven,
}

fn start(pid: u32) -> CurrentStart {
    start_at(std::path::Path::new(&format!("/proc/{pid}")))
}

fn start_at(process: &std::path::Path) -> CurrentStart {
    let stat = match std::fs::read_to_string(process.join("stat")) {
        Ok(stat) => stat,
        Err(_) => {
            return match std::fs::symlink_metadata(process) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => CurrentStart::Absent,
                _ => CurrentStart::Unproven,
            };
        }
    };
    // A zombie, unreadable stat, or malformed identity is not positive proof
    // that the original process directory has disappeared.
    if super::super::linux_process_state(&stat) == Some("Z") {
        return CurrentStart::Unproven;
    }
    match (
        super::super::linux_start_ticks(&stat),
        super::super::current_boot_epoch(),
    ) {
        (Some(ticks), Some(boot)) => CurrentStart::Present(format!("{boot}:{ticks}")),
        _ => CurrentStart::Unproven,
    }
}

fn validate(
    expected: &BTreeMap<u32, String>,
    observations: Census,
    mut current_start: impl FnMut(u32) -> CurrentStart,
) -> Result<BTreeMap<u32, ProcessObservation>, String> {
    if observations.len() != expected.len() {
        return Err("process_observer_census_response_incomplete".into());
    }
    let mut result = BTreeMap::new();
    for (pid, observation) in observations {
        let before = expected
            .get(&pid)
            .ok_or("process_observer_census_response_unexpected_pid")?;
        if result.contains_key(&pid) {
            return Err("process_observer_census_response_duplicate_pid".into());
        }
        let after = current_start(pid);
        let observation = match observation {
            ProcessObservation::Observed(value)
                if value.pid == pid
                    && value.start_token.as_ref() == Some(before)
                    && value.command_line.is_none()
                    && value
                        .executable_path
                        .as_ref()
                        .is_some_and(|p| std::path::Path::new(p).is_absolute()) =>
            {
                match after {
                    CurrentStart::Present(token) if &token == before => {
                        ProcessObservation::Observed(value)
                    }
                    CurrentStart::Absent => ProcessObservation::Missing,
                    _ => return Err("process_observer_identity_changed_or_unproven".into()),
                }
            }
            ProcessObservation::Missing if after == CurrentStart::Absent => {
                ProcessObservation::Missing
            }
            ProcessObservation::Failed { reason } => ProcessObservation::Failed { reason },
            _ => return Err("process_observer_identity_changed_or_unproven".into()),
        };
        result.insert(pid, observation);
    }
    Ok(result)
}

/// One fresh bounded observation for the complete requested set. A malformed or
/// incomplete transport cannot establish absence or grant a cleanup exemption.
pub(crate) fn observe(
    expected: &BTreeMap<u32, String>,
) -> Result<BTreeMap<u32, ProcessObservation>, String> {
    observe_with_deadline(expected, None)
}

pub(crate) fn observe_until(
    expected: &BTreeMap<u32, String>,
    deadline: Instant,
) -> Result<BTreeMap<u32, ProcessObservation>, String> {
    observe_with_deadline(expected, Some(deadline))
}

fn observe_with_deadline(
    expected: &BTreeMap<u32, String>,
    deadline: Option<Instant>,
) -> Result<BTreeMap<u32, ProcessObservation>, String> {
    requested(&expected.keys().copied().collect::<Vec<_>>())?;
    let mut observations = Vec::new();
    let mut delegated = BTreeMap::new();
    for (&pid, before) in expected {
        check_deadline(deadline)?;
        let observation = local_observation(pid);
        if matches!(&observation, ProcessObservation::Failed { reason } if reason == "linux_proc_exe_permission_denied")
            && std::fs::metadata(format!("/proc/{pid}"))
                .ok()
                .map(|m| m.uid())
                == Some(unsafe { libc::geteuid() })
        {
            delegated.insert(pid, before.clone());
        } else {
            observations.push((pid, observation));
        }
    }
    if !delegated.is_empty() {
        let bytes = transport(&delegated.keys().copied().collect::<Vec<_>>(), deadline)?;
        let remote: Census = serde_json::from_slice(&bytes)
            .map_err(|_| "process_observer_census_response_invalid")?;
        observations.extend(validate(&delegated, remote, start)?);
    }
    let observations = validate(expected, observations, start)?;
    check_deadline(deadline)?;
    Ok(observations)
}

fn check_deadline(deadline: Option<Instant>) -> Result<(), String> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err("process_observer_timeout".into());
    }
    Ok(())
}

struct ObserverChild(std::process::Child);
impl Drop for ObserverChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn transport(pids: &[u32], caller_deadline: Option<Instant>) -> Result<Vec<u8>, String> {
    if cfg!(test) {
        return Err("process_observer_transport_disabled_in_unit_tests".into());
    }
    requested(pids)?;
    check_deadline(caller_deadline)?;
    let deadline = caller_deadline.map_or_else(
        || Instant::now() + DEADLINE,
        |caller| caller.min(Instant::now() + DEADLINE),
    );
    let executable =
        std::env::current_exe().map_err(|_| "process_observer_executable_unavailable")?;
    let unit = format!("agent-browser-process-observe-{}", uuid::Uuid::new_v4());
    let child = Command::new("/usr/bin/systemd-run")
        .args([
            "--user",
            "--quiet",
            "--wait",
            "--pipe",
            "--collect",
            "--unit",
            &unit,
            "--property=NoNewPrivileges=true",
            "--property=PrivateTmp=false",
            "--property=RuntimeMaxSec=2s",
            "--property=TimeoutStopSec=1s",
        ])
        .arg(executable)
        .args([super::ENTRY, "census"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("process_observer_start_failed: {e}"))?;
    let input = serde_json::to_vec(pids).map_err(|_| "process_observer_census_encode_failed")?;
    exchange(child, input, deadline)
}

fn exchange(
    child: std::process::Child,
    input: Vec<u8>,
    deadline: Instant,
) -> Result<Vec<u8>, String> {
    let mut child = ObserverChild(child);
    let mut stdin = child
        .0
        .stdin
        .take()
        .ok_or("process_observer_input_missing")?;
    let stdout = child
        .0
        .stdout
        .take()
        .ok_or("process_observer_output_missing")?;
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    // Drain while the child runs: a complete census can exceed pipe capacity.
    let reader = std::thread::spawn(move || {
        let result = (|| {
            stdin
                .write_all(&input)
                .map_err(|_| "process_observer_census_input_failed")?;
            drop(stdin);
            let mut bytes = Vec::new();
            stdout
                .take(MAX_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "process_observer_read_failed")?;
            if bytes.len() as u64 > MAX_BYTES {
                return Err("process_observer_census_output_too_large");
            }
            Ok(bytes)
        })();
        let _ = sender.send(result);
    });
    let result = loop {
        if Instant::now() >= deadline {
            break Err("process_observer_timeout".into());
        }
        match receiver.try_recv() {
            Ok(result) => break result.map_err(str::to_owned),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                break Err("process_observer_read_failed".into())
            }
            _ => std::thread::sleep(
                Duration::from_millis(10).min(deadline.saturating_duration_since(Instant::now())),
            ),
        }
    };
    if result.is_err() {
        let _ = child.0.kill();
        let _ = child.0.wait();
        // The helper's RuntimeMaxSec bounds inherited pipes after runner kill.
        return result;
    }
    let _ = reader.join();
    loop {
        match child.0.try_wait() {
            Ok(Some(status)) if status.success() => return result,
            Ok(Some(status)) => return Err(format!("process_observer_exit_failed: {status}")),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(
                Duration::from_millis(10).min(deadline.saturating_duration_since(Instant::now())),
            ),
            _ => {
                let _ = child.0.kill();
                let _ = child.0.wait();
                return Err("process_observer_timeout".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process_identity::ObservedProcessIdentity;

    fn identity(pid: u32) -> ProcessObservation {
        ProcessObservation::Observed(ObservedProcessIdentity {
            pid,
            start_token: Some("linux:boot:100".into()),
            executable_path: Some("/opt/chrome".into()),
            browser_family: Some("chrome".into()),
            command_line: None,
        })
    }

    #[test]
    fn cleanup_census_requires_complete_exact_fresh_identity_only_response() {
        let expected = BTreeMap::from([(7, "linux:boot:100".into()), (8, "linux:boot:100".into())]);
        for (case, response) in [
            ("complete", vec![(7, identity(7)), (8, identity(8))]),
            ("missing", vec![(7, identity(7))]),
            ("duplicate", vec![(7, identity(7)), (7, identity(7))]),
            ("extra", vec![(7, identity(7)), (9, identity(9))]),
            ("wrong_identity", vec![(7, identity(8)), (8, identity(8))]),
        ] {
            assert_eq!(
                validate(&expected, response, |_| CurrentStart::Present(
                    "linux:boot:100".into()
                ))
                .is_ok(),
                case == "complete",
                "{case}"
            );
        }
        for after in [
            CurrentStart::Unproven,
            CurrentStart::Present("linux:boot:101".into()),
            CurrentStart::Present("linux:other:100".into()),
        ] {
            assert!(
                validate(&expected, vec![(7, identity(7)), (8, identity(8))], |_| {
                    after.clone()
                })
                .is_err()
            );
        }
        let denied = ProcessObservation::Failed {
            reason: "denied".into(),
        };
        let result = validate(
            &expected,
            vec![(7, denied.clone()), (8, ProcessObservation::Missing)],
            |pid| {
                if pid == 7 {
                    CurrentStart::Present("linux:boot:100".into())
                } else {
                    CurrentStart::Absent
                }
            },
        )
        .unwrap();
        assert_eq!(result[&7], denied);
        assert_eq!(result[&8], ProcessObservation::Missing);
        let mut private = identity(7);
        if let ProcessObservation::Observed(value) = &mut private {
            value.command_line = Some(vec!["private".into()]);
        }
        assert!(
            validate(&expected, vec![(7, private), (8, identity(8))], |_| {
                CurrentStart::Present("linux:boot:100".into())
            })
            .is_err()
        );
        for pids in [vec![], vec![0], vec![7, 7], vec![7; MAX_PIDS + 1]] {
            assert!(requested(&pids).is_err());
        }
    }

    #[test]
    fn cleanup_census_accepts_confirmed_exit_after_exact_observation() {
        let expected = BTreeMap::from([(7, "linux:boot:100".into())]);
        let absent = std::env::temp_dir().join(format!("census-absent-{}", uuid::Uuid::new_v4()));
        let result = validate(&expected, vec![(7, identity(7))], |_| {
            assert_eq!(
                std::fs::symlink_metadata(&absent).unwrap_err().kind(),
                std::io::ErrorKind::NotFound
            );
            start_at(&absent)
        });
        assert_eq!(result.unwrap()[&7], ProcessObservation::Missing);
    }

    #[test]
    fn cleanup_census_confirmed_exit_preserves_response_validation() {
        let expected = BTreeMap::from([(7, "linux:boot:100".into())]);
        let mut private = identity(7);
        if let ProcessObservation::Observed(value) = &mut private {
            value.command_line = Some(vec!["private".into()]);
        }
        let mut wrong_start = identity(7);
        if let ProcessObservation::Observed(value) = &mut wrong_start {
            value.start_token = Some("linux:boot:101".into());
        }
        let mut relative = identity(7);
        if let ProcessObservation::Observed(value) = &mut relative {
            value.executable_path = Some("relative/chrome".into());
        }
        for observation in [identity(8), private, wrong_start, relative] {
            assert!(validate(&expected, vec![(7, observation)], |_| CurrentStart::Absent).is_err());
        }
        for after in [
            CurrentStart::Unproven,
            CurrentStart::Present("linux:boot:101".into()),
        ] {
            assert!(
                validate(&expected, vec![(7, ProcessObservation::Missing)], |_| after
                    .clone())
                .is_err()
            );
        }
    }

    #[test]
    fn cleanup_census_start_requires_absent_directory_not_missing_identity() {
        let process = std::env::temp_dir().join(format!("census-proc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&process).unwrap();
        assert_eq!(start_at(&process), CurrentStart::Unproven);
        std::fs::write(process.join("stat"), "malformed").unwrap();
        assert_eq!(start_at(&process), CurrentStart::Unproven);
        std::fs::remove_file(process.join("stat")).unwrap();
        std::fs::create_dir(process.join("stat")).unwrap();
        assert_eq!(start_at(&process), CurrentStart::Unproven);
        std::fs::remove_dir(process.join("stat")).unwrap();
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
        let (head, tail) = stat.rsplit_once(')').unwrap();
        let mut fields = tail.split_whitespace().collect::<Vec<_>>();
        fields[0] = "Z";
        std::fs::write(
            process.join("stat"),
            format!("{head}) {}", fields.join(" ")),
        )
        .unwrap();
        assert_eq!(start_at(&process), CurrentStart::Unproven);
        std::fs::remove_file(process.join("stat")).unwrap();
        std::fs::remove_dir(&process).unwrap();
        assert_eq!(start_at(&process), CurrentStart::Absent);
    }

    #[test]
    fn observer_exchange_drains_large_output_and_reaps_failed_owned_child() {
        let spawn = |script: &str| {
            Command::new("/bin/sh")
                .args(["-c", script])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        };
        let bytes = exchange(
            spawn("cat >/dev/null; head -c 131072 /dev/zero"),
            b"request".to_vec(),
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(bytes.len(), 131072);
        let child = spawn("exec cat");
        let pid = child.id();
        let bytes = exchange(
            child,
            b"fresh".to_vec(),
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(bytes, b"fresh");
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
        let child = spawn("exec sleep 30");
        let pid = child.id();
        assert!(
            exchange(child, vec![], Instant::now() + Duration::from_millis(100))
                .unwrap_err()
                .contains("timeout")
        );
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
        let child = spawn("cat >/dev/null; head -c 4194305 /dev/zero");
        assert!(
            exchange(child, vec![], Instant::now() + Duration::from_secs(2))
                .unwrap_err()
                .contains("too_large")
        );
    }

    #[test]
    fn fresh_cleanup_census_observes_local_process_without_namespace_services() {
        let pid = std::process::id();
        let CurrentStart::Present(before) = start(pid) else {
            panic!("current process identity unavailable");
        };
        let expected = BTreeMap::from([(pid, before.clone())]);
        assert_eq!(
            observe_until(&expected, Instant::now()).unwrap_err(),
            "process_observer_timeout"
        );
        let values = observe_until(&expected, Instant::now() + Duration::from_secs(1)).unwrap();
        assert!(matches!(&values[&pid], ProcessObservation::Observed(value)
            if value.start_token.as_ref() == Some(&before) && value.command_line.is_none()));
        assert!(observe(&BTreeMap::from([(pid, "linux:wrong-boot:100".into())])).is_err());
        assert!(transport(&[pid], None)
            .unwrap_err()
            .contains("disabled_in_unit_tests"));
    }
}
