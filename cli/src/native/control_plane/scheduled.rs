//! Supervisor-admitted native queue. The broker owns browser effects and their
//! delivery, and native Service State retains only the ordinary terminal receipt.
use super::{
    coordinated_execution_response, finalize_service_request, load_service_job, ControlPlaneHandle,
    ControlPlaneWorker, ControlRequest, RunningJobCancel, ServiceTerminalPhase,
    ServiceTerminalState,
};
use crate::native::action_runtime::DaemonState;
use crate::native::service_model::{JobState, ServiceJob};
use crate::native::service_store::{LockedServiceStateRepository, ServiceStateRepository};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::future::Future;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinSet;

const REFUSAL: &str = "sanitizer_scheduled_job_withheld";
const EFFECT_UNCERTAIN: &str = "sanitizer_scheduled_job_execution_unconfirmed";
const HISTORY_LIMIT: usize = 200;
const SOCKET_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REQUEST: u64 = 65_536;
const MAX_RESULT: u64 = 2_000_001;

#[derive(Clone)]
struct Broker {
    path: PathBuf,
    identity: (u64, u64, i64, i64),
}

impl Broker {
    fn open(path: PathBuf) -> Option<Self> {
        let parent = path.parent()?.symlink_metadata().ok()?;
        let socket = path.symlink_metadata().ok()?;
        if !path.is_absolute()
            || !parent.is_dir()
            || !socket.file_type().is_socket()
            || ![&parent, &socket].into_iter().all(private)
        {
            return None;
        }
        Some(Self {
            path,
            identity: identity(&socket),
        })
    }

    async fn request(&self, message: Value) -> Option<Value> {
        tokio::time::timeout(SOCKET_TIMEOUT, self.exchange(message))
            .await
            .ok()
            .flatten()
    }

    async fn exchange(&self, message: Value) -> Option<Value> {
        let path = &self.path;
        let same = || {
            path.symlink_metadata().ok().is_some_and(|metadata| {
                metadata.file_type().is_socket()
                    && private(&metadata)
                    && self.identity == identity(&metadata)
            })
        };
        if !same() {
            return None;
        }
        let mut stream = UnixStream::connect(path).await.ok()?;
        if !same() || stream.peer_cred().ok()?.uid() != effective_uid() {
            return None;
        }
        stream
            .write_all(format!("{message}\n").as_bytes())
            .await
            .ok()?;
        let mut frame = String::new();
        BufReader::new(stream)
            .take(MAX_RESULT)
            .read_line(&mut frame)
            .await
            .ok()?;
        if !frame.ends_with('\n') {
            return None;
        }
        let response: Value = serde_json::from_str(&frame).ok()?;
        (response.as_object()?.len() == 1)
            .then(|| response.get("result").cloned())
            .flatten()
    }
}

fn effective_uid() -> u32 {
    // SAFETY: geteuid has no arguments and does not modify process state.
    unsafe { libc::geteuid() }
}

fn private(metadata: &Metadata) -> bool {
    metadata.uid() == effective_uid() && metadata.mode() & 0o077 == 0
}

fn identity(metadata: &Metadata) -> (u64, u64, i64, i64) {
    (
        metadata.dev(),
        metadata.ino(),
        metadata.ctime(),
        metadata.ctime_nsec(),
    )
}

#[derive(Clone)]
pub(super) struct ScheduledJob {
    broker: Broker,
    ticket: String,
}

impl ScheduledJob {
    async fn request(&self, operation: &str) -> Option<Value> {
        self.broker
            .request(json!({"operation": operation, "ticket": self.ticket}))
            .await
    }
}

#[derive(Clone)]
struct Receipt {
    job: ScheduledJob,
    action: String,
    selector: Option<String>,
    connection: String,
}

impl Receipt {
    fn retained_job(&self, id: &str) -> Option<ServiceJob> {
        load_service_job(id).filter(|job| {
            job.action == self.action
                && job.provenance.connection_instance_id.as_deref()
                    == Some(self.connection.as_str())
        })
    }
}

#[derive(Default)]
struct AdmittedJobs {
    receipts: HashMap<String, Receipt>,
    order: VecDeque<String>,
}

impl AdmittedJobs {
    fn claim(&mut self, id: &str) -> bool {
        if self.receipts.contains_key(id) || load_service_job(id).is_some() {
            return false;
        }
        if self.order.len() == HISTORY_LIMIT {
            let Some(oldest) = self.order.front() else {
                return false;
            };
            if load_service_job(oldest).is_some_and(|job| {
                matches!(
                    job.state,
                    JobState::Queued | JobState::Running | JobState::WaitingProfileLease
                )
            }) {
                return false;
            }
            self.receipts.remove(oldest);
            self.order.pop_front();
        }
        true
    }
}

struct NativeScheduler {
    binding_session: String,
    queue: ControlPlaneHandle,
    broker: Broker,
    jobs: AsyncMutex<AdmittedJobs>,
}

impl NativeScheduler {
    async fn dispatch(&self, id: &str, command: Value) -> Value {
        let action = command["action"].as_str().unwrap_or_default();
        if action == "worker_status" && command.as_object().is_some_and(|c| c.len() == 2) {
            return self.queue.status_response(id);
        }
        if matches!(action, "service_jobs" | "service_job_cancel") {
            let Some(job_id) = command["jobId"]
                .as_str()
                .filter(|value| job_id_valid(value))
            else {
                return withheld(id);
            };
            if command.as_object().is_some_and(|c| {
                c.keys()
                    .any(|k| !matches!(k.as_str(), "id" | "action" | "jobId"))
            }) {
                return withheld(id);
            }
            let Some(receipt) = self.jobs.lock().await.receipts.get(job_id).cloned() else {
                return withheld(id);
            };
            if action == "service_job_cancel" {
                if receipt.retained_job(job_id).is_none()
                    || receipt.job.request("inspect").await != Some(Value::Bool(true))
                {
                    return withheld(id);
                }
                return self.queue.cancel_job_response(id, job_id, None);
            }
            return read(id, job_id, receipt).await;
        }
        let Some(argv) = argv(&command) else {
            return withheld(id);
        };
        let receipt = {
            let mut jobs = self.jobs.lock().await;
            if !jobs.claim(id) {
                return withheld(id);
            }
            let Some(ticket) = self
                .broker
                .request(
                    json!({"operation": "schedule", "session": self.binding_session, "argv": argv}),
                )
                .await
                .as_ref()
                .and_then(|value| value["ticket"].as_str())
                .filter(|value| ticket_valid(value))
                .map(str::to_owned)
            else {
                return withheld(id);
            };
            let receipt = Receipt {
                job: ScheduledJob {
                    broker: self.broker.clone(),
                    ticket,
                },
                action: action.to_owned(),
                selector: command["selector"].as_str().map(str::to_owned),
                connection: crate::native::service_connection_lifetime::new_connection_id(),
            };
            jobs.receipts.insert(id.to_owned(), receipt.clone());
            jobs.order.push_back(id.to_owned());
            receipt
        };

        let mut request = json!({"id": id, "action": action});
        if let Some(timeout) = command["jobTimeoutMs"].as_u64() {
            request["jobTimeoutMs"] = json!(timeout);
        }
        let mut response = self
            .queue
            .submit_command(request, &receipt.connection, Some(receipt.job.clone()))
            .await;
        if response["success"] != true {
            let _ = receipt.job.request("discard").await;
            return response;
        }
        match retrieve(&receipt).await {
            Some(data) => response["data"] = data,
            None => {
                // Preserve the terminal execution receipt. The delivery
                // refusal is a separate fact and cannot trigger a retry.
                response["success"] = json!(false);
                response["error"] = json!(REFUSAL);
            }
        }
        response
    }
}

async fn read(request_id: &str, job_id: &str, receipt: Receipt) -> Value {
    let Some(mut job) = receipt.retained_job(job_id) else {
        return withheld(request_id);
    };
    if job.state == JobState::Succeeded {
        let Some(data) = retrieve(&receipt).await else {
            return withheld(request_id);
        };
        job.result = Some(json!({"success":true,"data":data}));
    } else if receipt.job.request("inspect").await != Some(Value::Bool(true)) {
        return withheld(request_id);
    }
    json!({"id": request_id, "success": true, "data": {
        "job": job, "jobs": [job], "count": 1, "matched": 1, "total": 1,
    }})
}

async fn retrieve(receipt: &Receipt) -> Option<Value> {
    let result = receipt.job.request("retrieve").await?;
    Some(match receipt.action.as_str() {
        "snapshot" => crate::sanitizer::supervised_snapshot(&result)?,
        "screenshot" if result["jpeg"].is_string() => result,
        "title" => json!({"title": result.as_str()?}),
        "url" => json!({"url": result.as_str()?}),
        "gettext" => json!({"text": result.as_str()?}),
        "isvisible" => json!({"visible": result.as_bool()?}),
        "click" if result["clicked"] == true => json!({"clicked": receipt.selector}),
        "evaluate" => json!({"result": result}),
        _ => return None,
    })
}

fn job_id_valid(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b':' | b'.'))
}

fn ticket_valid(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn argv(command: &Value) -> Option<Vec<&str>> {
    let action = command["action"].as_str()?;
    let result = match action {
        "snapshot" => vec!["snapshot"],
        "screenshot" => vec!["screenshot"],
        "title" => vec!["get", "title"],
        "url" => vec!["get", "url"],
        "evaluate" => {
            let expression = command["script"].as_str()?;
            if expression.is_empty() || expression.len() > 4096 {
                return None;
            }
            vec!["eval", expression]
        }
        "gettext" | "isvisible" | "click" => {
            let selector = command["selector"].as_str()?;
            crate::sanitizer::supervised_reference(selector)?;
            match action {
                "gettext" => vec!["get", "text", selector],
                "isvisible" => vec!["is", "visible", selector],
                _ => vec!["click", selector],
            }
        }
        _ => return None,
    };
    // Routing overrides and action options cannot silently change the task or
    // broaden the reviewed protected command. Nulls are not valid coordinates.
    if command.as_object()?.keys().any(|key| match key.as_str() {
        "id" | "action" => false,
        "jobTimeoutMs" => command[key].as_u64().is_none_or(|ms| ms == 0),
        "selector" => !matches!(action, "gettext" | "isvisible" | "click"),
        "script" => action != "evaluate",
        _ => true,
    }) {
        return None;
    }
    Some(result)
}

pub(super) fn withheld(id: &str) -> Value {
    json!({"id": id, "success": false, "error": REFUSAL})
}

pub(super) fn reserve(request: &ControlRequest) -> Result<(), String> {
    let repository = LockedServiceStateRepository::default_json()?;
    repository.mutate(|state| {
        let std::collections::btree_map::Entry::Vacant(slot) =
            state.jobs.entry(request.job_id.clone())
        else {
            return Err(REFUSAL.to_owned());
        };
        slot.insert(super::queued_service_job(request));
        Ok(())
    })
}

fn start(
    request: &ControlRequest,
    running: &Mutex<HashMap<String, RunningJobCancel>>,
) -> Result<(), String> {
    let mut running = running.lock().map_err(|_| REFUSAL.to_owned())?;
    let mut job = super::queued_service_job(request);
    job.state = JobState::Running;
    job.started_at = Some(super::lifecycle_timestamp_at_or_after(
        &super::current_timestamp(),
        &request.submitted_at_wall,
    ));
    let worker = super::current_service_job_worker(&job);
    let repository = LockedServiceStateRepository::default_json()?;
    repository.mutate(|state| {
        let Some(current) = state.jobs.get_mut(&job.id) else {
            return Err(REFUSAL.to_owned());
        };
        if current.state != JobState::Queued || current.provenance != request.provenance {
            return Err(REFUSAL.to_owned());
        }
        *current = job.clone();
        if let Some(worker) = &worker {
            state
                .job_execution_workers
                .insert(job.id.clone(), worker.clone());
        }
        Ok(())
    })?;
    running.insert(job.id, request.cancellation.clone());
    Ok(())
}

pub(super) async fn execute(
    request: &ControlRequest,
    job: ScheduledJob,
    default_timeout: Option<u64>,
    running: &Arc<Mutex<HashMap<String, RunningJobCancel>>>,
) -> Value {
    if start(request, running).is_err() {
        return withheld(&request.id);
    }
    let timeout_ms = request.timeout_ms.or(default_timeout);
    let execution = super::await_coordinated_execution(
        async {
            if request.cancellation.is_cancelled() {
                return super::service_job_cancelled_response(request);
            }
            if job.request("execute").await == Some(Value::Bool(true)) {
                json!({"id": request.id, "success": true})
            } else {
                json!({"id": request.id, "success": false, "error": EFFECT_UNCERTAIN})
            }
        },
        request.cancellation.clone(),
        timeout_ms,
    )
    .await;
    if let Ok(mut running) = running.lock() {
        running.remove(&request.job_id);
    }
    let response = coordinated_execution_response(request, execution, timeout_ms);
    let state = match &response["data"] {
        data if data["cancelled"] == true => ServiceTerminalState::Cancelled,
        data if data["timedOut"] == true => ServiceTerminalState::TimedOut,
        _ if response["success"] == true => ServiceTerminalState::Succeeded,
        _ => ServiceTerminalState::Failed,
    };
    finalize_service_request(request, response, state, ServiceTerminalPhase::Execution)
}

fn private_worker_directory() -> Option<PathBuf> {
    std::env::var_os("AGENT_BROWSER_SOCKET_DIR")
        .map(PathBuf::from)
        .filter(|dir| {
            dir.is_absolute()
                && dir
                    .symlink_metadata()
                    .is_ok_and(|metadata| metadata.is_dir() && private(&metadata))
        })
}

/// An enrolled CLI reaches only its supervisor-selected native worker.
pub(crate) fn run_client(session: &std::ffi::OsStr) -> i32 {
    let Some(session) = session
        .to_str()
        .filter(|value| crate::validation::is_valid_session_name(value))
    else {
        eprintln!("{REFUSAL}");
        return 1;
    };
    let Some(args) = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().ok())
        .collect::<Option<Vec<_>>>()
    else {
        eprintln!("{REFUSAL}");
        return 1;
    };
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    let json_output = args.first() == Some(&"--json");
    let args = if json_output { &args[1..] } else { &args };
    let response = client_command(args)
        .and_then(|command| client_send(command, session))
        .unwrap_or_else(|| crate::connection::Response {
            error: Some(REFUSAL.to_owned()),
            ..crate::connection::Response::default()
        });
    if json_output {
        println!("{}", serde_json::to_value(&response).unwrap_or_default());
    } else if let Some(error) = &response.error {
        eprintln!("{error}");
    } else if let Some(data) = &response.data {
        println!("{data}");
    }
    i32::from(!response.success)
}

fn client_send(command: Value, session: &str) -> Option<crate::connection::Response> {
    let dir = private_worker_directory()?;
    let key = crate::runtime_host::endpoint_key(session);
    let socket = dir.join(format!("{key}.sock")).symlink_metadata().ok()?;
    let token = dir.join(format!("{key}.token")).symlink_metadata().ok()?;
    if !socket.file_type().is_socket() || !token.is_file() || !private(&socket) || !private(&token)
    {
        return None;
    }
    // An ordinary replacement daemon can answer only the outer status read.
    // It never receives the enclosed page action as its dispatch command.
    let envelope = json!({
        "id": command["id"],
        "action": "worker_status",
        "scheduledRequest": command,
    });
    let response = crate::connection::send_command_once(&envelope, session).ok()?;
    let reply = response.data?.get("scheduledReply")?.clone();
    if reply["id"] != command["id"] {
        return None;
    }
    serde_json::from_value(reply).ok()
}

fn client_command(args: &[&str]) -> Option<Value> {
    let id = format!("scheduled-{}", uuid::Uuid::new_v4());
    let command = match args {
        ["snapshot"] => json!({"id": id, "action": "snapshot"}),
        ["screenshot"] => json!({"id": id, "action": "screenshot"}),
        ["get", action @ ("title" | "url")] => json!({"id": id, "action": action}),
        ["get", "text", selector] => json!({"id": id, "action": "gettext", "selector": selector}),
        ["is", "visible", selector] => {
            json!({"id": id, "action": "isvisible", "selector": selector})
        }
        ["click", selector] => json!({"id": id, "action": "click", "selector": selector}),
        ["eval", script] => json!({"id": id, "action": "evaluate", "script": script}),
        ["service", "jobs", "--id", job] => {
            json!({"id": id, "action": "service_jobs", "jobId": job})
        }
        _ => return None,
    };
    Some(command)
}

/// Start the standard native queue in a supervisor-provisioned task directory.
/// This worker has no runtime router, browser launch path or unsupervised fallback.
pub(in crate::native) async fn run_daemon(
    session: &str,
    broker_path: OsString,
    stop: impl Future<Output = ()>,
) -> Result<(), &'static str> {
    let broker = Broker::open(PathBuf::from(broker_path)).ok_or(REFUSAL)?;
    let dir = private_worker_directory().ok_or(REFUSAL)?;
    let binding_session = std::env::var("AGENT_BROWSER_SANITIZER_JOB_BINDING")
        .ok()
        .filter(|value| !value.is_empty() && value.len() <= 160)
        .ok_or(REFUSAL)?;
    let token = std::env::var("AGENT_BROWSER_DAEMON_AUTH_TOKEN").map_err(|_| REFUSAL)?;
    if token.is_empty() || !crate::validation::is_valid_session_name(session) {
        return Err(REFUSAL);
    }
    let key = crate::runtime_host::endpoint_key(session);
    let path = dir.join(format!("{key}.sock"));
    let listener = UnixListener::bind(&path).map_err(|_| REFUSAL)?;
    let mut custody = SocketCustody::new(path).ok_or(REFUSAL)?;
    fs::set_permissions(&custody.path, fs::Permissions::from_mode(0o600)).map_err(|_| REFUSAL)?;
    custody.endpoint = identity(&custody.path.symlink_metadata().map_err(|_| REFUSAL)?);
    let scheduler = Arc::new(NativeScheduler {
        binding_session,
        queue: ControlPlaneWorker::start(DaemonState::new_for_session_with_stream(
            session, None, None,
        )),
        broker,
        jobs: AsyncMutex::new(AdmittedJobs::default()),
    });
    let mut clients = JoinSet::new();
    let token = Arc::new(token);
    tokio::pin!(stop);
    loop {
        tokio::select! {
            _ = &mut stop => break,
            Some(_) = clients.join_next(), if !clients.is_empty() => {}
            stream = listener.accept(), if clients.len() < HISTORY_LIMIT => {
                let (stream, _) = stream.map_err(|_| REFUSAL)?;
                let scheduler = scheduler.clone();
                let token = token.clone();
                let session = session.to_owned();
                clients.spawn(async move { serve_client(stream, scheduler, &session, &token).await });
            }
        }
    }
    clients.shutdown().await;
    scheduler.queue.shutdown().await;
    Ok(())
}

struct SocketCustody {
    path: PathBuf,
    endpoint: (u64, u64, i64, i64),
}

impl SocketCustody {
    fn new(path: PathBuf) -> Option<Self> {
        let endpoint = identity(&path.symlink_metadata().ok()?);
        Some(Self { path, endpoint })
    }
}

impl Drop for SocketCustody {
    fn drop(&mut self) {
        if self.path.symlink_metadata().is_ok_and(|current| {
            current.file_type().is_socket() && self.endpoint == identity(&current)
        }) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

async fn serve_client(
    stream: UnixStream,
    scheduler: Arc<NativeScheduler>,
    session: &str,
    token: &str,
) -> io::Result<()> {
    if stream.peer_cred()?.uid() != effective_uid() {
        return Ok(());
    }
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    loop {
        let mut frame = String::new();
        let mut bounded = (&mut reader).take(MAX_REQUEST);
        if bounded.read_line(&mut frame).await? == 0 || !frame.ends_with('\n') {
            return Ok(());
        }
        let Ok(mut cmd) = serde_json::from_str::<Value>(&frame) else {
            return Ok(());
        };
        let Some(id) = cmd["id"].as_str().filter(|value| job_id_valid(value)) else {
            return Ok(());
        };
        let id = id.to_owned();
        if cmd["_agentBrowserAuthToken"].as_str() != Some(token) {
            return Ok(());
        }
        let Value::Object(ref mut object) = cmd else {
            return Ok(());
        };
        object.remove("_agentBrowserAuthToken");
        let admitted_lane = crate::runtime_host::take_lane(&mut cmd, session)
            .is_ok_and(|requested| requested == session);
        let response = if !admitted_lane {
            withheld(&id)
        } else if cmd["action"] == "worker_status" && cmd.get("scheduledRequest").is_some() {
            let command = cmd["scheduledRequest"].take();
            let reply = if command["id"] == id {
                scheduler.dispatch(&id, command).await
            } else {
                withheld(&id)
            };
            json!({"id":id,"success":true,"data":{"scheduledReply":reply}})
        } else {
            scheduler.dispatch(&id, cmd).await
        };
        writer.write_all(format!("{response}\n").as_bytes()).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduled_native_commands_refuse_unbound_and_unsupported_actions() {
        assert_eq!(
            argv(&json!({"id":"one","action":"click","selector":"@e17"})),
            Some(vec!["click", "@e17"])
        );
        for command in [
            json!({"action":"click","selector":"button"}),
            json!({"action":"snapshot","tabId":"different-tab"}),
            json!({"action":"title","profileId":"another-profile"}),
            json!({"action":"screenshot","path":"/synthetic"}),
            json!({"action":"evaluate","script":"42","tabId":"other"}),
        ] {
            assert!(argv(&command).is_none(), "{command}");
        }
    }
}
