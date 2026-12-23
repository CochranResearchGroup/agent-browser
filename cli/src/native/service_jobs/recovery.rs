//! Recovery of interrupted Service jobs. All transitions use retained evidence
//! and never call the original dispatcher.

use agent_browser_service_model::{
    ServiceEffectState, ServiceFailureAxis, ServiceFailurePhase, ServiceFailureRecourse,
    ServiceJobWorker, ServiceRetryDisposition, SERVICE_FAILURE_RECOURSE_SCHEMA_VERSION,
    SERVICE_TERMINAL_OUTCOME_SCHEMA_VERSION,
};
use serde_json::{json, Value};

use crate::native::control_plane::lifecycle_timestamp_at_or_after;
use crate::process_identity::{
    current_boot_epoch, current_boot_host_id, observe_process, ProcessObservation,
};

use super::{
    terminal_event_for_job, JobState, ServiceEvent, ServiceEventKind, ServiceJob, ServiceState,
    ServiceTerminalOutcome, ServiceTerminalPhase, ServiceTerminalState,
};

pub fn current_service_job_worker(job: &ServiceJob) -> Option<ServiceJobWorker> {
    service_job_worker(std::process::id(), job)
}

fn service_job_worker(pid: u32, job: &ServiceJob) -> Option<ServiceJobWorker> {
    let ProcessObservation::Observed(process) = observe_process(pid) else {
        return None;
    };
    Some(ServiceJobWorker {
        provenance: job.provenance.clone(),
        started_at: job.started_at.clone()?,
        host_id: current_boot_host_id(),
        boot_epoch: current_boot_epoch()?,
        pid_namespace: current_pid_namespace()?,
        pid,
        start_token: process.start_token.filter(|token| !token.is_empty())?,
    })
}

/// A process observation applies only to the PID namespace observed at
/// dispatch. On platforms without that evidence a missing PID proves nothing.
fn current_pid_namespace() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let proc_self = std::fs::read_link("/proc/self").ok()?;
        if proc_self.to_str()?.parse::<u32>().ok()? != std::process::id() {
            return None;
        }
        std::fs::read_link("/proc/self/ns/pid")
            .ok()?
            .into_os_string()
            .into_string()
            .ok()
    }
    #[cfg(not(target_os = "linux"))]
    None
}

struct WorkerObserver {
    host_id: Option<String>,
    boot_epoch: Option<String>,
    pid_namespace: Option<String>,
}

impl WorkerObserver {
    fn current() -> Self {
        Self {
            host_id: current_boot_host_id(),
            boot_epoch: current_boot_epoch(),
            pid_namespace: current_pid_namespace(),
        }
    }

    fn proves_exit(&self, worker: &ServiceJobWorker) -> bool {
        if worker.boot_epoch.is_empty()
            || worker
                .start_token
                .strip_prefix(&worker.boot_epoch)
                .and_then(|suffix| suffix.strip_prefix(':'))
                .is_none_or(|ticks| ticks.parse::<u64>().is_err())
            || worker.pid == 0
        {
            return false;
        }
        let Some(boot) = self.boot_epoch.as_deref() else {
            return false;
        };
        if boot != worker.boot_epoch {
            return self
                .host_id
                .as_ref()
                .zip(worker.host_id.as_ref())
                .is_some_and(|(current, recorded)| current == recorded);
        }
        if self.pid_namespace.as_deref() != Some(worker.pid_namespace.as_str()) {
            return false;
        }
        match observe_process(worker.pid) {
            ProcessObservation::Missing => true,
            ProcessObservation::Observed(process) => process
                .start_token
                .as_deref()
                .is_some_and(|start| start != worker.start_token),
            ProcessObservation::Failed { .. } => false,
        }
    }
}

// Only this read-only query runs in the service host with no separate
// browser effect to reconcile. Never replace a recorded worker's evidence.
fn legacy_lookup_interrupted(job: &ServiceJob, events: &[ServiceEvent]) -> bool {
    let provenance = &job.provenance;
    job.action == "service_profile_lookup"
        && job.control_plane_mode == agent_browser_service_model::JobControlPlaneMode::Service
        && !job.id.is_empty()
        && job.id != "unknown"
        && provenance.schema_version
            == agent_browser_service_model::SERVICE_REQUEST_PROVENANCE_SCHEMA_VERSION
        && provenance.request_id == job.id
        && provenance.job_id == job.id
        && provenance.action == job.action
        && job.started_at.is_some()
        && job.completed_at.is_none()
        && job.result.is_none()
        && job.failure.is_none()
        && job.error.is_none()
        && !events.iter().any(|event| {
            event.kind == ServiceEventKind::JobTerminal
                && (event.provenance.as_ref() == Some(provenance)
                    || event
                        .details
                        .as_ref()
                        .and_then(|d| d.get("jobId"))
                        .and_then(Value::as_str)
                        == Some(job.id.as_str()))
        })
        && provenance
            .connection_instance_id
            .as_deref()
            .is_some_and(crate::native::service_connection_lifetime::lookup_host_ended)
}

/// Resolve running jobs using the exact original receipt or current proof
/// that the worker exited. A retained wall time is never proof of an exit.
pub fn reconcile_stale_running_service_jobs(state: &mut ServiceState, now: &str) -> Vec<String> {
    let mut worker_observer = None;
    let mut recovered = Vec::new();
    let mut recovery_events = Vec::new();

    for (id, job) in &mut state.jobs {
        if job.state != JobState::Running || id != &job.id {
            continue;
        }
        if let Some(receipt) = original_terminal_receipt(job, &state.events) {
            apply_terminal_outcome(job, receipt);
        } else if job.terminal_outcome.is_none()
            && match state.job_execution_workers.get(id) {
                None => legacy_lookup_interrupted(job, &state.events),
                Some(worker) => {
                    worker.provenance == job.provenance
                        && job.started_at.as_deref() == Some(worker.started_at.as_str())
                        && worker_observer
                            .get_or_insert_with(WorkerObserver::current)
                            .proves_exit(worker)
                }
            }
        {
            let outcome = interrupted_outcome(job, now);
            let failure = outcome
                .failure
                .as_ref()
                .expect("interruption always supplies failure recourse");
            let message = format!("{}: {}", failure.code, failure.recommended_action);
            let mut event = terminal_event_for_job(job, outcome.clone(), &message);
            if let Some(details) = event.details.as_mut() {
                details["recovery"] = if state.job_execution_workers.contains_key(id) {
                    json!("interrupted_worker")
                } else {
                    json!("interrupted_lookup_host")
                };
            }
            recovery_events.push(event);
            if job.error.is_none() {
                job.error = Some(message);
            }
            apply_terminal_outcome(job, outcome);
        } else {
            continue;
        }
        recovered.push(id.clone());
    }

    state.events.extend(recovery_events);
    recovered
}

fn original_terminal_receipt(
    job: &ServiceJob,
    events: &[ServiceEvent],
) -> Option<ServiceTerminalOutcome> {
    let provenance = &job.provenance;
    if provenance.job_id != job.id
        || provenance.action != job.action
        || provenance.request_id.is_empty()
        || provenance.request_id == "unknown"
    {
        return None;
    }
    let lifecycle_floor = job.started_at.as_deref().or(job.submitted_at.as_deref());
    let qualifies = |outcome: &&ServiceTerminalOutcome| {
        outcome.schema_version == SERVICE_TERMINAL_OUTCOME_SCHEMA_VERSION
            && outcome.provenance == *provenance
            && chrono::DateTime::parse_from_rfc3339(&outcome.completed_at).is_ok_and(|ended| {
                lifecycle_floor.is_none_or(|started| {
                    chrono::DateTime::parse_from_rfc3339(started)
                        .is_ok_and(|started| started <= ended)
                })
            })
    };
    let mut receipts =
        job.terminal_outcome
            .iter()
            .filter(qualifies)
            .chain(events.iter().filter_map(|event| {
                let details = event.details.as_ref()?;
                if event.kind != ServiceEventKind::JobTerminal
                    || event.provenance.as_ref() != Some(provenance)
                    || details.get("jobId").and_then(Value::as_str) != Some(job.id.as_str())
                    || details.get("action").and_then(Value::as_str) != Some(job.action.as_str())
                {
                    return None;
                }
                event
                    .terminal_outcome
                    .as_ref()
                    .filter(qualifies)
                    .filter(|outcome| event.timestamp == outcome.completed_at)
            }));
    let first = receipts.next()?;
    receipts
        .all(|receipt| receipt == first)
        .then(|| first.clone())
}

fn apply_terminal_outcome(job: &mut ServiceJob, outcome: ServiceTerminalOutcome) {
    job.state = match outcome.state {
        ServiceTerminalState::Succeeded => JobState::Succeeded,
        ServiceTerminalState::Failed | ServiceTerminalState::Rejected => JobState::Failed,
        ServiceTerminalState::Cancelled => JobState::Cancelled,
        ServiceTerminalState::TimedOut => JobState::TimedOut,
    };
    job.completed_at = Some(outcome.completed_at.clone());
    job.failure = outcome.failure.clone();
    job.terminal_outcome = Some(outcome);
}

fn interrupted_outcome(job: &ServiceJob, now: &str) -> ServiceTerminalOutcome {
    let lookup = job.action == "service_profile_lookup";
    let (code, effect_state, retry_disposition, recommended_action, next_action) = if lookup {
        (
            "service_job_lookup_interrupted",
            ServiceEffectState::NoEffect,
            ServiceRetryDisposition::RetrySameRequest,
            "Submit a new profile lookup with the original query and current authorization.",
            json!({
                "interface": "original_public_request",
                "action": "service_profile_lookup",
                "requiredInput": "original_query",
                "executable": false
            }),
        )
    } else {
        (
            "service_job_outcome_unknown",
            ServiceEffectState::EffectUncertain,
            ServiceRetryDisposition::InspectBeforeRetry,
            "Verify the original outcome with the owning service using the retained job and request IDs before repeating the action.",
            json!({
                "interface": "original_effect_owner",
                "action": "verify_original_outcome",
                "jobId": job.id,
                "requestId": job.provenance.request_id,
                "executable": false
            }),
        )
    };
    let lifecycle_floor = job
        .started_at
        .as_deref()
        .or(job.submitted_at.as_deref())
        .unwrap_or(now);
    ServiceTerminalOutcome {
        schema_version: SERVICE_TERMINAL_OUTCOME_SCHEMA_VERSION.into(),
        state: ServiceTerminalState::Failed,
        phase: ServiceTerminalPhase::Execution,
        effect_state,
        retry_disposition,
        failure: Some(ServiceFailureRecourse {
            schema_version: SERVICE_FAILURE_RECOURSE_SCHEMA_VERSION.into(),
            code: code.into(),
            axis: ServiceFailureAxis::ServiceState,
            phase: ServiceFailurePhase::Finalize,
            effect_state,
            retry_disposition,
            recommended_action: recommended_action.into(),
            reuse_allowed: false,
            executable_next_action: Some(next_action),
            job_id: Some(job.id.clone()),
            trace_id: job.provenance.trace_id.clone(),
            ..ServiceFailureRecourse::default()
        }),
        provenance: job.provenance.clone(),
        completed_at: lifecycle_timestamp_at_or_after(now, lifecycle_floor),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::collections::BTreeMap;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    use agent_browser_service_model::BrowserProfile;

    use crate::native::{
        action_runtime::runtime::DaemonState,
        actions::execute_command,
        service_health::reconcile_service_state_in_repository,
        service_store::{
            JsonServiceStateStore, LockedServiceStateRepository, ServiceStateRepository,
            ServiceStateStore,
        },
    };

    use super::*;

    fn running_job(id: &str, action: &str) -> ServiceJob {
        let mut job = ServiceJob {
            id: id.into(),
            action: action.into(),
            state: JobState::Running,
            started_at: Some("2026-08-30T12:00:00Z".into()),
            ..ServiceJob::default()
        };
        job.provenance.job_id = id.into();
        job.provenance.request_id = format!("request-{id}");
        job.provenance.action = action.into();
        job
    }

    #[test]
    fn legacy_lookup_requires_an_exact_ended_service_connection() {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
        let boot = format!("linux:{}", uuid::Uuid::new_v4());
        let connection = format!(
            "connection-v2-{}",
            URL_SAFE_NO_PAD.encode(
                json!({
                    "host": {"boot":boot,"namespace":current_pid_namespace().unwrap(),
                             "pid":25417,"start":format!("{boot}:25063")},
                    "nonce":uuid::Uuid::new_v4().to_string()
                })
                .to_string()
            )
        );
        let lookup = |id: &str| {
            let mut job = running_job(id, "service_profile_lookup");
            job.control_plane_mode = agent_browser_service_model::JobControlPlaneMode::Service;
            job.provenance.request_id = id.into();
            job.provenance.connection_instance_id = Some(connection.clone());
            job
        };
        let mut live = lookup("live");
        live.provenance.connection_instance_id =
            Some(crate::native::service_connection_lifetime::new_connection_id());
        let mut mismatched = lookup("mismatch");
        mismatched.provenance.job_id = "other".into();
        let mut effect = lookup("effect");
        effect.action = "navigate".into();
        effect.provenance.action = effect.action.clone();
        let mut missing = lookup("missing");
        missing.provenance.connection_instance_id = None;
        let mut conflicting = lookup("conflicting");
        conflicting.result = Some(json!({"success":true}));
        let mut malformed = lookup("malformed");
        malformed.provenance.connection_instance_id = Some("connection-v2-not-an-identity".into());
        let worker = lookup("worker");
        let mut state = ServiceState::default();
        state.job_execution_workers.insert(
            worker.id.clone(),
            current_service_job_worker(&worker).unwrap(),
        );
        for job in [
            lookup("ended"),
            live,
            mismatched,
            effect,
            missing,
            conflicting,
            malformed,
            worker,
        ] {
            state.jobs.insert(job.id.clone(), job);
        }
        let now = "2026-08-30T12:00:01Z";
        assert_eq!(
            reconcile_stale_running_service_jobs(&mut state, now),
            ["ended"]
        );
        assert_eq!(
            state.jobs["ended"].failure.as_ref().unwrap().code,
            "service_job_lookup_interrupted"
        );
        assert!(reconcile_stale_running_service_jobs(&mut state, now).is_empty());
        assert_eq!(state.events.len(), 1);
    }

    #[tokio::test]
    async fn interrupted_job_recovery_keeps_live_jobs_and_does_not_repeat_effects() {
        let directory = std::env::temp_dir().join(format!("job-recovery-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let counter = directory.join("dispatches");
        // Stand-in for a worker that reached an external service and received
        // no terminal receipt. Closing its stdin terminates the worker.
        let mut worker = Command::new("sh")
            .args([
                "-c",
                "printf 'dispatch\\n' >> \"$1\"; printf 'ready\\n'; read -r wait",
                "worker",
            ])
            .arg(&counter)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(worker.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready, "ready\n");
        let lookup = running_job("job-lookup", "service_profile_lookup");
        let mut unknown = running_job("job-unknown", "tab_new");
        unknown.result = Some(json!({"retainedObservation":"provider-request-issued"}));
        let live = running_job("job-live", "service_profile_lookup");
        let prior = running_job("job-reused-id", "service_profile_lookup");
        let mut replacement = prior.clone();
        replacement.started_at = Some("2026-08-30T12:01:00Z".into());
        let fixture = ServiceState {
            jobs: BTreeMap::from([
                (lookup.id.clone(), lookup.clone()),
                (unknown.id.clone(), unknown.clone()),
                (live.id.clone(), live.clone()),
                (replacement.id.clone(), replacement.clone()),
            ]),
            job_execution_workers: BTreeMap::from([
                (
                    lookup.id.clone(),
                    service_job_worker(worker.id(), &lookup).unwrap(),
                ),
                (
                    unknown.id.clone(),
                    service_job_worker(worker.id(), &unknown).unwrap(),
                ),
                (live.id.clone(), current_service_job_worker(&live).unwrap()),
                (
                    prior.id.clone(),
                    service_job_worker(worker.id(), &prior).unwrap(),
                ),
            ]),
            profiles: BTreeMap::from([(
                "work".into(),
                BrowserProfile {
                    id: "work".into(),
                    name: "Work".into(),
                    persistent: true,
                    target_service_ids: vec!["fixture".into()],
                    authenticated_service_ids: vec!["fixture".into()],
                    ..BrowserProfile::default()
                },
            )]),
            ..ServiceState::default()
        };
        let store = JsonServiceStateStore::new(directory.join("service-state.json"));
        store.save(&fixture).unwrap();
        drop(worker.stdin.take());
        worker.wait().unwrap();

        let mut daemon = DaemonState::new();
        for pass in 0..2 {
            let repository = LockedServiceStateRepository::new(store.clone());
            reconcile_service_state_in_repository(&repository)
                .await
                .unwrap();
            let snapshot = repository.load_snapshot().unwrap();
            assert_eq!(snapshot.jobs[&live.id], live);
            assert_eq!(snapshot.jobs[&replacement.id], replacement);
            assert_eq!(
                snapshot.job_execution_workers,
                fixture.job_execution_workers
            );
            assert_eq!(
                snapshot
                    .events
                    .iter()
                    .filter(|event| event.kind == ServiceEventKind::JobTerminal)
                    .count(),
                2,
                "recovery pass {pass}"
            );
            assert_eq!(std::fs::read_to_string(&counter).unwrap(), "dispatch\n");

            for (original, code, effect, retry) in [
                (
                    &lookup,
                    "service_job_lookup_interrupted",
                    "no_effect",
                    "retry_same_request",
                ),
                (
                    &unknown,
                    "service_job_outcome_unknown",
                    "effect_uncertain",
                    "inspect_before_retry",
                ),
            ] {
                let result = execute_command(
                    &json!({
                        "id":"lookup-job-status",
                        "action":"service_jobs",
                        "jobId":original.id,
                        "serviceState":snapshot
                    }),
                    &mut daemon,
                )
                .await;
                let job = &result["data"]["job"];
                assert_eq!(result["success"], true);
                assert_eq!(job["id"], original.id);
                assert_eq!(
                    job["provenance"]["requestId"],
                    original.provenance.request_id
                );
                assert_eq!(job["result"], json!(original.result));
                assert_eq!(job["state"], "failed");
                assert_eq!(job["failure"]["code"], code);
                assert_eq!(job["failure"]["effectState"], effect);
                assert_eq!(job["failure"]["retryDisposition"], retry);
            }

            let unrelated = execute_command(
                &json!({
                    "id":"unrelated-lookup", "action":"service_profile_lookup",
                    "targetServiceId":"fixture", "serviceState":snapshot,
                }),
                &mut daemon,
            )
            .await;
            assert_eq!(unrelated["success"], true);
            assert_eq!(unrelated["data"]["rankedProfiles"][0]["profileId"], "work");
            assert!(daemon.browser.is_none());
        }
        std::fs::remove_dir_all(directory).unwrap();
    }
}
