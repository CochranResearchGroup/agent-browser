use serde_json::Value;
use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::signal;
use tokio::sync::{mpsc, watch, Mutex, Notify, RwLock};

use super::action_runtime::DaemonState;
use super::control_plane::{ControlPlaneHandle, ControlPlaneWorker};
use super::state;
use super::stream::StreamServer;
use crate::connection::write_daemon_process_identity;
use crate::process_identity::capture_process_identity;
use agent_browser_cdp::client::CdpClient;

const DAEMON_AUTH_TOKEN_ENV: &str = "AGENT_BROWSER_DAEMON_AUTH_TOKEN";
const DAEMON_AUTH_FIELD: &str = "_agentBrowserAuthToken";
const CONNECTION_READ_AHEAD_CAPACITY: usize = 8;
const DAEMON_EXIT_RESPONSE_TIMEOUT: Duration = Duration::from_secs(1);
pub(crate) const TERMINAL_SHUTDOWN_CONTROL: &str = "_terminal_shutdown_control";
pub(crate) const TERMINAL_SHUTDOWN_CONTROL_VERSION: u64 = 2;
const TERMINAL_PREPARATION_DEADLINE: &str = "terminal_shutdown_host_preparation_deadline_exhausted";

/// Build the runtime host on the same bounded stack used for Service State
/// serialization. Commands may own large parsed snapshots until dispatch
/// finishes, so both decoding and value destruction need this stack budget.
pub(crate) fn build_runtime(worker_threads: usize) -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads)
        .thread_stack_size(super::service_store::SERVICE_STATE_JSON_STACK_BYTES)
        .enable_all()
        .build()
        .map_err(|error| format!("could not start daemon runtime: {error}"))
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UnixSocketIdentity {
    device: u64,
    inode: u64,
}

#[cfg(unix)]
fn unix_socket_identity(path: &Path) -> Option<UnixSocketIdentity> {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::metadata(path).ok()?;
    Some(UnixSocketIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

#[cfg(unix)]
fn unix_socket_path_is_owned(path: &Path, identity: UnixSocketIdentity) -> bool {
    unix_socket_identity(path) == Some(identity)
}

/// Remove authentication metadata only for the endpoint and token this host
/// still owns. A replacement token or unreadable file remains evidence.
fn cleanup_owned_auth_token(
    socket_dir: &Path,
    endpoint_key: &str,
    expected_token: &str,
    owns_endpoint: bool,
) {
    if !owns_endpoint || expected_token.is_empty() {
        return;
    }
    let token_path = socket_dir.join(format!("{endpoint_key}.token"));
    if fs::read_to_string(&token_path).is_ok_and(|token| token.trim() == expected_token) {
        let _ = fs::remove_file(token_path);
    }
}

fn secure_daemon_dir(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
}

fn secure_daemon_file(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
}

fn file_sha256(path: &Path) -> Result<String, std::io::Error> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(unix)]
pub(crate) use super::control_plane::scheduled::run_client as run_scheduled_client;

pub async fn run_daemon(session: &str) {
    #[cfg(not(unix))]
    if env::var_os("AGENT_BROWSER_SANITIZER_JOB_SOCKET").is_some() {
        eprintln!("sanitizer_scheduled_job_withheld");
        process::exit(1);
    }
    #[cfg(unix)]
    if let Some(broker) = env::var_os("AGENT_BROWSER_SANITIZER_JOB_SOCKET") {
        if let Err(error) =
            super::control_plane::scheduled::run_daemon(session, broker, shutdown_signal()).await
        {
            eprintln!("{error}");
            process::exit(1);
        }
        return;
    }
    let startup_started = Instant::now();
    super::service_failure_journal::initialize_failure_journal();
    let socket_dir = get_daemon_socket_dir();
    let endpoint_key = crate::runtime_host::endpoint_key(session).to_string();
    if !socket_dir.exists() {
        let _ = fs::create_dir_all(&socket_dir);
    }
    secure_daemon_dir(&socket_dir);

    let daemon_auth_token = match env::var(DAEMON_AUTH_TOKEN_ENV) {
        Ok(token) if !token.is_empty() => Arc::new(token),
        _ => {
            let _ = writeln!(
                std::io::stderr(),
                "Missing {} for daemon session authentication",
                DAEMON_AUTH_TOKEN_ENV
            );
            process::exit(1);
        }
    };

    // Migrate before writing ownership metadata or binding the endpoint.
    // Unchanged hosts without a migrated store retain their existing wire contract.
    let requires_record_protocol = if crate::runtime_host::admission_enabled() {
        match super::browser_session_store::runtime_migration::prepare_host_startup(&socket_dir) {
            Ok(required) => required,
            Err(error) => {
                let _ = writeln!(std::io::stderr(), "{error}");
                process::exit(1);
            }
        }
    } else {
        false
    };

    // When debug mode is on, redirect stderr to a log file so daemon
    // output can be inspected (the daemon normally has stderr piped to its
    // parent which drops the read end after startup).
    #[cfg(unix)]
    if env::var("AGENT_BROWSER_DEBUG").is_ok() {
        let log_path = socket_dir.join(format!("{}.log", endpoint_key));
        if let Ok(file) = fs::File::create(&log_path) {
            use std::os::unix::io::IntoRawFd;
            let fd = file.into_raw_fd();
            unsafe {
                libc::dup2(fd, 2);
                libc::close(fd);
            }
            let _ = writeln!(
                std::io::stderr(),
                "[daemon] Debug logging started for session: {}",
                session
            );
            log_startup_milestone(startup_started, "debug-log-ready");
        }
    } else {
        // Redirect stderr to /dev/null to prevent daemon crash when the
        // parent CLI drops the piped stderr handle after startup.  Cloud
        // providers (AgentCore, Browserbase, etc.) may write to stderr
        // during connection setup; a broken pipe would kill the daemon.
        #[cfg(unix)]
        {
            use std::os::unix::io::IntoRawFd;
            if let Ok(devnull) = fs::File::create("/dev/null") {
                let fd = devnull.into_raw_fd();
                unsafe {
                    libc::dup2(fd, 2);
                    libc::close(fd);
                }
            }
        }
    }

    let pid_path = socket_dir.join(format!("{}.pid", endpoint_key));
    let _ = fs::write(&pid_path, process::id().to_string());
    secure_daemon_file(&pid_path);
    log_startup_milestone(startup_started, "pid-written");

    let daemon_executable = env::current_exe().ok();
    let daemon_identity = daemon_executable
        .as_deref()
        .and_then(|path| capture_process_identity(process::id(), Some(path), None));
    let Some(daemon_identity) = daemon_identity else {
        let _ = writeln!(
            std::io::stderr(),
            "Failed to capture daemon process identity"
        );
        process::exit(1);
    };
    if let Err(error) = write_daemon_process_identity(session, &daemon_identity) {
        let _ = writeln!(std::io::stderr(), "{error}");
        process::exit(1);
    }
    log_startup_milestone(startup_started, "process-identity-written");

    let version_path = socket_dir.join(format!("{}.version", endpoint_key));
    let _ = fs::write(&version_path, env!("CARGO_PKG_VERSION"));
    secure_daemon_file(&version_path);
    log_startup_milestone(startup_started, "version-written");

    let executable_sha_path = socket_dir.join(format!("{}.sha256", endpoint_key));
    let _ = fs::write(&executable_sha_path, "pending");
    secure_daemon_file(&executable_sha_path);
    log_startup_milestone(startup_started, "executable-sha-pending");

    // On Unix the daemon listens on a Unix domain socket; on Windows it uses
    // TCP, so there is no .sock file — only a .port file written by the server.
    let socket_path = socket_dir.join(format!("{}.sock", endpoint_key));

    #[cfg(unix)]
    if socket_path.exists() {
        let _ = fs::remove_file(&socket_path);
    }

    #[cfg(unix)]
    let socket_listener = match tokio::net::UnixListener::bind(&socket_path) {
        Ok(listener) => {
            secure_daemon_file(&socket_path);
            log_startup_milestone(startup_started, "socket-bound");
            write_executable_sha_in_background(executable_sha_path.clone(), startup_started);
            listener
        }
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "Failed to bind socket: {}", e);
            process::exit(1);
        }
    };
    #[cfg(unix)]
    let socket_identity = unix_socket_identity(&socket_path);

    #[cfg(windows)]
    {
        let _ = fs::remove_file(socket_dir.join(format!("{}.port", endpoint_key)));
    }

    let runtime_host_manifest_path = if crate::runtime_host::admission_enabled() {
        let executable_generation = env::current_exe()
            .map_err(std::io::Error::other)
            .and_then(|path| file_sha256(&path));
        match executable_generation.and_then(|generation| {
            crate::runtime_host::write_manifest(&socket_dir, generation)
                .map_err(std::io::Error::other)
        }) {
            Ok((path, manifest)) => Some((path, manifest)),
            Err(error) => {
                let _ = writeln!(std::io::stderr(), "Failed to publish runtime host: {error}");
                #[cfg(unix)]
                let _ = fs::remove_file(&socket_path);
                process::exit(1);
            }
        }
    } else {
        None
    };

    let stream_path = socket_dir.join(format!("{}.stream", session));
    let _ = fs::remove_file(&stream_path);
    let _ = fs::remove_file(socket_dir.join(format!("{}.engine", session)));
    let _ = fs::remove_file(socket_dir.join(format!("{}.provider", session)));
    let _ = fs::remove_file(socket_dir.join(format!("{}.extensions", session)));

    if let Ok(days_str) = env::var("AGENT_BROWSER_STATE_EXPIRE_DAYS") {
        if let Ok(days) = days_str.parse::<u64>() {
            if days > 0 {
                let _ = state::state_clean(days);
            }
        }
    }

    let mut stream_client: Option<Arc<RwLock<Option<Arc<CdpClient>>>>> = None;
    let mut stream_server_instance: Option<Arc<StreamServer>> = None;
    let preferred_port = env::var("AGENT_BROWSER_STREAM_PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let strict_stream_port = env::var("AGENT_BROWSER_STREAM_PORT_STRICT")
        .ok()
        .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes" | "on"));
    match StreamServer::start_without_client(
        preferred_port,
        session.to_string(),
        !strict_stream_port,
    )
    .await
    {
        Ok((stream_server, client_slot)) => {
            stream_client = Some(client_slot.clone());
            if let Err(e) = fs::write(&stream_path, stream_server.port().to_string()) {
                let _ = writeln!(std::io::stderr(), "Failed to write .stream file: {}", e);
            } else {
                secure_daemon_file(&stream_path);
            }
            stream_server_instance = Some(Arc::new(stream_server));
            log_startup_milestone(startup_started, "stream-server-ready");
        }
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "Stream server failed to start: {}", e);
            log_startup_milestone(startup_started, "stream-server-failed");
            if strict_stream_port {
                process::exit(1);
            }
        }
    }

    // Do not move stable ingress merely because the replacement control socket
    // exists. Publish it only after the host's stream surface is also ready.
    if let Some((_, manifest)) = runtime_host_manifest_path.as_ref() {
        let ingress_path =
            crate::runtime_host_ingress::RuntimeHostIngressRepository::default_path();
        if ingress_path.is_file() {
            let repository =
                crate::runtime_host_ingress::RuntimeHostIngressRepository::new(ingress_path);
            if let Err(error) = repository.adopt_current_process_replacement(
                socket_dir.clone(),
                manifest.executable_generation.clone(),
                manifest.host_id.clone(),
                manifest.socket_identity.clone(),
            ) {
                let _ = writeln!(
                    std::io::stderr(),
                    "Runtime host ingress reconciliation deferred: {error}"
                );
            }
        }
    }

    // Auto-shutdown the daemon after this many ms of inactivity (no commands received).
    // Disabled when unset or 0.
    let idle_timeout_ms = env::var("AGENT_BROWSER_IDLE_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&ms| ms > 0);
    let service_reconcile_interval_ms = env::var("AGENT_BROWSER_SERVICE_RECONCILE_INTERVAL_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&ms| ms > 0);
    let service_job_timeout_ms = env::var("AGENT_BROWSER_SERVICE_JOB_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&ms| ms > 0);
    let service_monitor_interval_ms = env::var("AGENT_BROWSER_SERVICE_MONITOR_INTERVAL_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&ms| ms > 0);

    if let Err(error) = super::service_health::reconcile_service_boot_at_startup().await {
        let _ = writeln!(
            std::io::stderr(),
            "Service boot reconciliation error: {error}"
        );
    }

    let result = run_socket_server(
        #[cfg(unix)]
        socket_listener,
        &socket_path,
        session,
        daemon_auth_token.clone(),
        requires_record_protocol,
        stream_client,
        stream_server_instance,
        idle_timeout_ms,
        service_reconcile_interval_ms,
        service_job_timeout_ms,
        service_monitor_interval_ms,
    )
    .await;

    // A retiring executable-handoff daemon must not delete artifacts written
    // by its replacement after the shared session path has been rebound.
    #[cfg(unix)]
    let owns_session_artifacts =
        socket_identity.is_some_and(|identity| unix_socket_path_is_owned(&socket_path, identity));
    #[cfg(windows)]
    let owns_session_artifacts = true;

    cleanup_owned_auth_token(
        &socket_dir,
        &endpoint_key,
        daemon_auth_token.as_str(),
        owns_session_artifacts,
    );

    #[cfg(unix)]
    if owns_session_artifacts {
        let _ = fs::remove_file(&socket_path);
    }
    #[cfg(windows)]
    {
        let _ = fs::remove_file(socket_dir.join(format!("{}.port", endpoint_key)));
    }
    if owns_session_artifacts {
        let _ = fs::remove_file(&pid_path);
        let _ = fs::remove_file(socket_dir.join(format!("{}.identity.json", endpoint_key)));
        let _ = fs::remove_file(&version_path);
        let _ = fs::remove_file(&executable_sha_path);
        let _ = fs::remove_file(&stream_path);
        let _ = fs::remove_file(socket_dir.join(format!("{}.engine", session)));
        let _ = fs::remove_file(socket_dir.join(format!("{}.provider", session)));
        let _ = fs::remove_file(socket_dir.join(format!("{}.extensions", session)));
        if let Some((path, _)) = runtime_host_manifest_path.as_ref() {
            crate::runtime_host::remove_manifest_if_owned(path);
        }
    }

    if let Err(e) = result {
        let _ = writeln!(std::io::stderr(), "Daemon error: {}", e);
        process::exit(1);
    }
}

fn log_startup_milestone(startup_started: Instant, label: &str) {
    if env::var("AGENT_BROWSER_DEBUG").is_ok() {
        let _ = writeln!(
            std::io::stderr(),
            "[daemon] startup {} at {}ms",
            label,
            startup_started.elapsed().as_millis()
        );
    }
}

fn write_executable_sha_in_background(executable_sha_path: PathBuf, startup_started: Instant) {
    tokio::task::spawn_blocking(move || {
        if let Ok(current_exe) = env::current_exe() {
            if let Ok(sha256) = file_sha256(&current_exe) {
                let _ = fs::write(&executable_sha_path, sha256);
                secure_daemon_file(&executable_sha_path);
                log_startup_milestone(startup_started, "executable-sha-written");
            }
        }
    });
}

#[derive(Clone)]
struct RuntimeLane {
    control_plane: ControlPlaneHandle,
    stream_client: Option<Arc<RwLock<Option<Arc<CdpClient>>>>>,
    stream_server: Option<Arc<StreamServer>>,
    stream_file: Option<PathBuf>,
    config: crate::runtime_host::RuntimeLaneConfig,
    configuration_committed: bool,
}

impl RuntimeLane {
    fn restore_stream_metadata(&self) -> Result<(), String> {
        let (Some(server), Some(path)) = (&self.stream_server, &self.stream_file) else {
            return Ok(());
        };
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(path);
        match file {
            Ok(mut file) => write!(file, "{}", server.port())
                .map_err(|error| format!("runtime_host_stream_metadata_write_failed: {error}")),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(format!(
                "runtime_host_stream_metadata_write_failed: {error}"
            )),
        }
    }
}

#[derive(Clone)]
struct RuntimeHostRouter {
    lanes: Arc<crate::runtime_host::RuntimeLaneRegistry<RuntimeLane>>,
    browser_sessions: super::browser_session_host::SharedBrowserSessionHost,
    creation_lock: Arc<Mutex<()>>,
    terminal_shutdown: Arc<RwLock<Option<(String, bool)>>>,
    requires_record_protocol: bool,
    socket_dir: PathBuf,
    service_reconcile_interval_ms: Option<u64>,
    service_job_timeout_ms: Option<u64>,
    service_monitor_interval_ms: Option<u64>,
    browser_session_reap_interval_ms: u64,
}

#[derive(Clone, Copy)]
struct RuntimeHostWorkerOptions {
    service_reconcile_interval_ms: Option<u64>,
    service_job_timeout_ms: Option<u64>,
    service_monitor_interval_ms: Option<u64>,
}

impl RuntimeHostRouter {
    fn new(
        socket_dir: PathBuf,
        initial_session: &str,
        stream_client: Option<Arc<RwLock<Option<Arc<CdpClient>>>>>,
        stream_server: Option<Arc<StreamServer>>,
        stream_file: Option<PathBuf>,
        options: RuntimeHostWorkerOptions,
    ) -> Result<Self, String> {
        let initial_config = crate::session_supervisor::runtime_host_supervised_lane_configs()
            .ok()
            .and_then(|configs| {
                configs
                    .into_iter()
                    .find(|(session, _)| session == initial_session)
                    .map(|(_, config)| config)
            });
        let lanes = Arc::new(crate::runtime_host::RuntimeLaneRegistry::new(
            crate::runtime_host::current_lane_capacity()?.0,
        ));
        let browser_sessions =
            Arc::new(super::browser_session_host::BrowserSessionHosts::default());
        let initial_state = match initial_config.as_ref() {
            Some(config) => DaemonState::new_for_runtime_lane_with_stream(
                initial_session,
                stream_client.clone(),
                stream_server.clone(),
                config,
            )?,
            None => DaemonState::new_for_session_with_stream(
                initial_session,
                stream_client.clone(),
                stream_server.clone(),
            ),
        };
        let control_plane = ControlPlaneWorker::start_with_options(
            initial_state.with_managed_session_host(browser_sessions.clone()),
            options.service_reconcile_interval_ms,
            options.service_job_timeout_ms,
            options.service_monitor_interval_ms,
        );
        lanes.insert(
            initial_session.to_string(),
            RuntimeLane {
                control_plane,
                stream_client,
                stream_server,
                stream_file,
                config: initial_config.clone().unwrap_or_default(),
                configuration_committed: initial_config.is_some(),
            },
        )?;
        Ok(Self {
            lanes,
            browser_sessions,
            creation_lock: Arc::new(Mutex::new(())),
            terminal_shutdown: Arc::new(RwLock::new(None)),
            requires_record_protocol: false,
            socket_dir,
            service_reconcile_interval_ms: options.service_reconcile_interval_ms,
            service_job_timeout_ms: options.service_job_timeout_ms,
            service_monitor_interval_ms: options.service_monitor_interval_ms,
            browser_session_reap_interval_ms: browser_session_reap_interval_ms(
                options.service_reconcile_interval_ms,
            ),
        })
    }

    async fn preload_supervised_lanes(&self, initial_session: &str) -> Result<(), String> {
        if !crate::runtime_host::admission_enabled() {
            return Ok(());
        }
        // Run before admitting requests. A failed observation preserves the
        // original tasks and must not block unrelated profiles at startup.
        #[cfg(target_os = "linux")]
        if !matches!(
            tokio::task::spawn_blocking(|| {
                use super::browser_session_store::BrowserSessionSqliteStore;
                if !BrowserSessionSqliteStore::default_sqlite_path()?
                    .try_exists()
                    .map_err(|_| "startup_inventory_unavailable")?
                {
                    return Ok::<(), String>(());
                }
                BrowserSessionSqliteStore::default_sqlite()?.reconcile_startup_tasks()
            })
            .await,
            Ok(Ok(()))
        ) {
            eprintln!("Browser startup could not verify retained task ownership. Inspect retained tasks before relaunch.");
        }
        for (session, config) in crate::session_supervisor::runtime_host_supervised_lane_configs()?
        {
            if session != initial_session {
                self.lane(&session, Some(config)).await?;
            }
        }
        Ok(())
    }

    async fn lane(
        &self,
        session: &str,
        config: Option<crate::runtime_host::RuntimeLaneConfig>,
    ) -> Result<RuntimeLane, String> {
        if let Some(lane) = self.lanes.get(session) {
            if lane.configuration_committed || config.is_none() {
                if config.is_some() {
                    lane.restore_stream_metadata()?;
                }
                return Ok(lane);
            }
        }
        if !crate::runtime_host::admission_enabled() {
            return Err(format!("runtime_host_lane_not_admitted: {session}"));
        }

        let _creation_guard = self.creation_lock.lock().await;
        if let Some(lane) = self.lanes.get(session) {
            if !lane.configuration_committed {
                if let Some(config) = config.as_ref() {
                    let admission = self.lanes.admit_existing_lane(session)?;
                    let old = self
                        .lanes
                        .remove(session)
                        .ok_or_else(|| "runtime_host_bootstrap_lane_disappeared".to_string())?;
                    old.control_plane.shutdown().await;
                    let control_plane = ControlPlaneWorker::start_with_options(
                        DaemonState::new_for_runtime_lane_with_stream(
                            session,
                            old.stream_client.clone(),
                            old.stream_server.clone(),
                            config,
                        )?
                        .with_managed_session_host(self.browser_sessions.clone()),
                        config.service_reconcile_interval_ms,
                        config.service_job_timeout_ms,
                        config.service_monitor_interval_ms,
                    );
                    return self.lanes.insert_admitted(
                        admission,
                        RuntimeLane {
                            control_plane,
                            stream_client: old.stream_client,
                            stream_server: old.stream_server,
                            stream_file: old.stream_file,
                            config: config.clone(),
                            configuration_committed: true,
                        },
                    );
                }
            }
            if config.is_some() {
                lane.restore_stream_metadata()?;
            }
            return Ok(lane);
        }

        // Creation is serialized. Read current system defaults before starting
        // a stream/control-plane; keep this admission through later lowering.
        let (limit, source) = crate::runtime_host::current_lane_capacity()?;
        let admission = self.lanes.admit_new_lane(session, limit, source)?;
        let configuration_committed = config.is_some();
        let config = config.unwrap_or_else(|| crate::runtime_host::RuntimeLaneConfig {
            service_reconcile_interval_ms: self.service_reconcile_interval_ms,
            service_job_timeout_ms: self.service_job_timeout_ms,
            service_monitor_interval_ms: self.service_monitor_interval_ms,
            ..Default::default()
        });
        let stream_port = config.stream_port.unwrap_or(0);
        let (stream_server, stream_client, stream_file) = match StreamServer::start_without_client(
            stream_port,
            session.to_string(),
            true,
        )
        .await
        {
            Ok((server, client)) => {
                let server = Arc::new(server);
                let path = self.socket_dir.join(format!("{session}.stream"));
                fs::write(&path, server.port().to_string()).map_err(|error| {
                    format!("runtime_host_stream_metadata_write_failed: {error}")
                })?;
                secure_daemon_file(&path);
                (Some(server), Some(client), Some(path))
            }
            Err(error) => {
                return Err(format!("runtime_host_stream_start_failed: {error}"));
            }
        };
        let lane = RuntimeLane {
            control_plane: ControlPlaneWorker::start_with_options(
                DaemonState::new_for_runtime_lane_with_stream(
                    session,
                    stream_client.clone(),
                    stream_server.clone(),
                    &config,
                )?
                .with_managed_session_host(self.browser_sessions.clone()),
                config.service_reconcile_interval_ms,
                config.service_job_timeout_ms,
                config.service_monitor_interval_ms,
            ),
            stream_client,
            stream_server,
            stream_file,
            config,
            configuration_committed,
        };
        self.lanes.insert_admitted(admission, lane)
    }

    async fn close_lane(&self, session: &str) {
        if let Some(lane) = self.lanes.remove(session) {
            lane.control_plane.shutdown().await;
            if let Some(server) = lane.stream_server {
                server.shutdown().await;
            }
            if let Some(path) = lane.stream_file {
                let _ = fs::remove_file(path);
            }
        }
    }

    async fn shutdown(&self) {
        let preserve = self
            .terminal_shutdown
            .try_read()
            .map_or(true, |gate| gate.is_some());
        let _ = self.shutdown_lanes(preserve, None).await;
    }

    /// Fence new user requests, wait for admitted requests, and drop every
    /// process handle without closing its browser. Keep the listener alive so
    /// the terminal executor can separately verify and release durable authority.
    async fn prepare_terminal_shutdown(
        &self,
        digest: &str,
        peer: u32,
        deadline: Instant,
    ) -> Result<(), String> {
        let mut gate = tokio::time::timeout_at(deadline.into(), self.terminal_shutdown.write())
            .await
            .map_err(|_| TERMINAL_PREPARATION_DEADLINE)?;
        if Instant::now() >= deadline {
            return Err(TERMINAL_PREPARATION_DEADLINE.into());
        }
        let socket_dir = self.socket_dir.clone();
        let reviewed_digest = digest.to_owned();
        let authorization = tokio::task::spawn_blocking(move || {
            crate::workstation_install::authorize_terminal_host_preparation(
                peer,
                &socket_dir,
                &reviewed_digest,
            )
        });
        tokio::time::timeout_at(deadline.into(), authorization)
            .await
            .map_err(|_| TERMINAL_PREPARATION_DEADLINE)?
            .map_err(|_| "terminal_shutdown_host_authority_unavailable")??;
        if Instant::now() >= deadline {
            return Err(TERMINAL_PREPARATION_DEADLINE.into());
        }
        if let Some((active, detached)) = gate.as_ref() {
            return if active != digest {
                Err("terminal_shutdown_host_bound_to_another_plan".into())
            } else if *detached {
                Ok(())
            } else {
                Err("terminal_shutdown_browser_handle_release_unconfirmed".into())
            };
        }
        // Fence before the first detach. A timeout, partial acknowledgement,
        // or cancelled waiter leaves this exact plan bound and unreplayable.
        *gate = Some((digest.to_string(), false));
        tokio::time::timeout_at(deadline.into(), self.shutdown_lanes(true, Some(deadline)))
            .await
            .map_err(|_| TERMINAL_PREPARATION_DEADLINE)??;
        if Instant::now() >= deadline {
            return Err(TERMINAL_PREPARATION_DEADLINE.into());
        }
        *gate = Some((digest.to_string(), true));
        Ok(())
    }

    async fn shutdown_lanes(
        &self,
        preserve_browsers: bool,
        deadline: Option<Instant>,
    ) -> Result<(), String> {
        let check_deadline = move || {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                Err(TERMINAL_PREPARATION_DEADLINE.to_owned())
            } else {
                Ok(())
            }
        };
        check_deadline()?;
        let lanes = if deadline.is_some() {
            // Retain owner handles until the terminal preparation is confirmed.
            self.lanes.lanes_for_shutdown()?
        } else {
            self.lanes.take_all()
        };
        let mut detached = true;
        for lane in lanes {
            check_deadline()?;
            if preserve_browsers {
                detached &= lane
                    .control_plane
                    .shutdown_preserving_browsers(deadline)
                    .await;
            } else {
                lane.control_plane.shutdown().await;
            }
            check_deadline()?;
            if let Some(server) = lane.stream_server {
                server.shutdown().await;
            }
            check_deadline()?;
            if let Some(path) = lane.stream_file {
                let _ = fs::remove_file(path);
            }
        }
        let browser_sessions = self.browser_sessions.clone();
        let adapters_detached = tokio::task::spawn_blocking(move || {
            // Drop each retained adapter independently; never hold both locks.
            let mut detached = true;
            for owner in [&browser_sessions.requests, &browser_sessions.maintenance] {
                let host = if deadline.is_some() {
                    owner.try_lock().ok()
                } else {
                    owner.lock().ok()
                };
                if check_deadline().is_err() {
                    return false;
                }
                if let Some(mut host) = host {
                    host.take();
                } else {
                    detached = false;
                }
            }
            detached
        })
        .await
        .unwrap_or(false);
        check_deadline()?;
        if detached && adapters_detached {
            if deadline.is_some() {
                self.lanes.take_all();
            }
            Ok(())
        } else {
            Err("terminal_shutdown_browser_handle_release_unconfirmed".into())
        }
    }

    async fn handle_browser_session_command(&self, command: Value) -> Value {
        let browser_sessions = self.browser_sessions.clone();
        match tokio::task::spawn_blocking(move || {
            let mut host = browser_sessions
                .requests
                .lock()
                .map_err(|_| "browser_session_host_lock_poisoned".to_string())?;
            if host.is_none() {
                *host = Some(super::browser_session_host::load_default_browser_session_host()?);
            }
            host.as_mut()
                .ok_or_else(|| "browser_session_host_missing".to_string())
                .map(|host| host.handle_command(&command))
        })
        .await
        {
            Ok(Ok(response)) => response,
            Ok(Err(error)) => serde_json::json!({ "success": false, "error": error }),
            Err(error) => serde_json::json!({
                "success": false,
                "error": format!("browser_session_host_join_failed:{error}"),
            }),
        }
    }
    async fn try_handle_browser_session_handoff(&self, command: Value) -> Option<Value> {
        let id = command.get("id").cloned().unwrap_or(Value::Null);
        if super::browser_session_host::existing_native_task_handoff(&command) {
            let mut focus = command.clone();
            focus["action"] = serde_json::json!("view_focus");
            let result = async {
                // The host rechecks the binding after acquiring both the display
                // queue and shared browser ownership.
                let _selection =
                    super::desktop_control_coordinator::reserve_service_operator_selection(&focus)
                        .await?;
                let name = command["sessionName"]
                    .as_str()
                    .ok_or("browser_session_field_missing:sessionName")?
                    .to_owned();
                let response = super::browser_session_host::execute_shared_remote_view_open(
                    self.browser_sessions.clone(),
                    name,
                    command,
                )
                .await?
                .ok_or("browser_session_managed_open_not_selected")?;
                super::remote_view::open::managed_remote_view_open_result(response)
            }
            .await;
            return Some(match result {
                Ok(data) => serde_json::json!({"id":id,"success":true,"data":data}),
                Err(error) => serde_json::json!({"id":id,"success":false,"error":error}),
            });
        }
        match super::browser_session_host::resolve_shared_handoff_command(
            self.browser_sessions.clone(),
            command,
        )
        .await
        {
            Ok(Some(data)) => Some(serde_json::json!({ "id":id, "success":true, "data":data })),
            Ok(None) => None,
            Err(error) => Some(serde_json::json!({ "id":id, "success":false, "error":error })),
        }
    }

    async fn try_handle_managed_browser_command(
        &self,
        session_name: &str,
        command: Value,
    ) -> Option<Value> {
        match super::browser_session_host::execute_shared_managed_command(
            self.browser_sessions.clone(),
            session_name.to_string(),
            command,
        )
        .await
        {
            Ok(response) => response,
            Err(error) => Some(serde_json::json!({ "success":false, "error":error })),
        }
    }

    async fn try_handle_browser_session_focus(&self, command: Value) -> Option<Value> {
        let started = std::time::Instant::now();
        let _selection = if command["operatorFocus"] == true
            && command["browserId"]
                .as_str()
                .is_some_and(|id| id.starts_with("browser:"))
        {
            match super::desktop_control_coordinator::reserve_service_operator_selection(&command)
                .await
            {
                Ok(guard) => Some(guard),
                Err(error) => {
                    return Some(
                        serde_json::json!({"id":command["id"],"success":false,"error":error}),
                    )
                }
            }
        } else {
            None
        };
        let reserved = started.elapsed();
        let browser_sessions = self.browser_sessions.clone();
        match tokio::task::spawn_blocking(move || -> Result<Option<Value>, String> {
            let scheduled = started.elapsed();
            let mut host = browser_sessions
                .requests
                .lock()
                .map_err(|_| "browser_session_host_lock_poisoned".to_string())?;
            let locked = started.elapsed();
            if host.is_none() {
                let Some(browser_id) = command["browserId"].as_str() else {
                    return Ok(None);
                };
                if !super::browser_session_store::BrowserSessionSqliteStore::default_has_focus_browser(browser_id)? {
                    return Ok(None);
                }
            } else if host
                .as_ref()
                .is_none_or(|host| browser_session_focus_command(&command, host.state()).is_none())
            {
                return Ok(None);
            }
            let owner_routed = started.elapsed();
            // Admit the signed scope before routing. The child rechecks the
            // live provider generation under its fence immediately before focus.
            if command.get("operatorFocus").and_then(Value::as_bool) == Some(true) {
                use super::service_store::LockedServiceStateRepository;
                let admission = LockedServiceStateRepository::default_json()
                    .and_then(|repository| repository.load_operator_focus_context(&command))
                    .and_then(|snapshot| super::stream::verify_operator_focus_scope(&snapshot, &command));
                if let Err(error) = admission {
                    return Ok(Some(serde_json::json!({
                        "id": command["id"].as_str().unwrap_or(""),
                        "success": false,
                        "error": error,
                    })));
                }
            }
            let policy_verified = started.elapsed();
            if host.is_none() {
                *host = Some(super::browser_session_host::load_default_browser_session_host()?);
            }
            if command.get("operatorFocus").and_then(Value::as_bool) == Some(true) {
                let admitted = started.elapsed();
                let mut response = host
                    .as_mut()
                    .ok_or("browser_session_host_missing")?
                    .execute_operator_focus(&command)?;
                if command["focusTiming"] == true {
                    response["focusStagesMs"]["reserve"] = serde_json::json!(reserved.as_millis());
                    response["focusStagesMs"]["schedule"] =
                        serde_json::json!((scheduled - reserved).as_millis());
                    response["focusStagesMs"]["hostLock"] =
                        serde_json::json!((locked - scheduled).as_millis());
                    response["focusStagesMs"]["ownerRouting"] = serde_json::json!((owner_routed - locked).as_millis());
                    response["focusStagesMs"]["verifyOperator"] = serde_json::json!((policy_verified - owner_routed).as_millis());
                    response["focusStagesMs"]["initializeHost"] = serde_json::json!((admitted - policy_verified).as_millis());
                    response["focusStagesMs"]["admission"] =
                        serde_json::json!((admitted - locked).as_millis());
                }
                return Ok(Some(response));
            }
            let command = browser_session_focus_command(
                &command,
                host.as_ref()
                    .ok_or_else(|| "browser_session_host_missing".to_string())?
                    .state(),
            )
            .ok_or_else(|| "browser_session_focus_route_lost".to_string())?;
            Ok(host.as_mut().map(|host| host.handle_command(&command)))
        })
        .await
        {
            Ok(Ok(response)) => response,
            Ok(Err(error)) => Some(serde_json::json!({ "success": false, "error": error })),
            Err(error) => Some(serde_json::json!({
                "success": false,
                "error": format!("browser_session_host_join_failed:{error}"),
            })),
        }
    }

    async fn reap_browser_sessions(&self) -> Result<(), String> {
        let gate = self.terminal_shutdown.read().await;
        if gate.is_some() {
            return Ok(());
        }
        let browser_sessions = self.browser_sessions.clone();
        tokio::task::spawn_blocking(move || {
            let receipt = super::service_store::default_service_state_path()?
                .with_file_name("browser-session-reaper.json");
            let started_at_ms = super::browser_session_reaper::now_ms();
            let reaped = super::browser_session_reaper::run_pass(&receipt, started_at_ms, || {
                super::browser_session_host::reap_shared_browser_sessions(browser_sessions)
            });
            // Provider provisioning runs after the maintenance owner lock is released.
            // Even a failed reap must not suppress independent spare maintenance.
            let replenished =
                super::browser_session_remote_view::replenish_configured_remote_view_pool();
            reaped.map(|_| ()).and(replenished)
        })
        .await
        .map_err(|error| format!("browser_session_reap_join_failed:{error}"))?
    }
}

fn browser_session_focus_command(
    command: &Value,
    state: &agent_browser_service_model::BrowserSessionState,
) -> Option<Value> {
    if command.get("action").and_then(Value::as_str) != Some("view_focus") {
        return None;
    }
    let browser_id = command.get("browserId").and_then(Value::as_str)?;
    if !state.browsers.contains_key(browser_id) {
        return None;
    }
    let mut routed = command.clone();
    routed["action"] = Value::String("browser_session_focus".to_string());
    Some(routed)
}

fn browser_session_reap_interval_ms(service_reconcile_interval_ms: Option<u64>) -> u64 {
    const DEFAULT_REAP_INTERVAL_MS: u64 = 30_000;
    service_reconcile_interval_ms
        .unwrap_or(DEFAULT_REAP_INTERVAL_MS)
        .max(1)
}

fn spawn_browser_session_reaper(router: RuntimeHostRouter) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(
            router.browser_session_reap_interval_ms,
        ));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            tokio::select! {
                _ = interval.tick() => {},
                _ = super::browser_session_remote_view::pool_maintenance_requested() => {},
            }
            if let Err(error) = router.reap_browser_sessions().await {
                let _ = writeln!(std::io::stderr(), "Browser session reaper error: {error}");
            }
        }
    })
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
async fn run_socket_server(
    listener: tokio::net::UnixListener,
    socket_path: &Path,
    session: &str,
    daemon_auth_token: Arc<String>,
    requires_record_protocol: bool,
    stream_client: Option<Arc<RwLock<Option<Arc<CdpClient>>>>>,
    stream_server: Option<Arc<StreamServer>>,
    idle_timeout_ms: Option<u64>,
    service_reconcile_interval_ms: Option<u64>,
    service_job_timeout_ms: Option<u64>,
    service_monitor_interval_ms: Option<u64>,
) -> Result<(), String> {
    let stream_file: Option<PathBuf> = if stream_server.is_some() {
        let dir = socket_path.parent().unwrap_or(std::path::Path::new("."));
        Some(dir.join(format!("{}.stream", session)))
    } else {
        None
    };

    let mut router = RuntimeHostRouter::new(
        socket_path
            .parent()
            .unwrap_or(std::path::Path::new("."))
            .to_path_buf(),
        session,
        stream_client,
        stream_server,
        stream_file.clone(),
        RuntimeHostWorkerOptions {
            service_reconcile_interval_ms,
            service_job_timeout_ms,
            service_monitor_interval_ms,
        },
    )?;
    router.requires_record_protocol = requires_record_protocol;
    router.preload_supervised_lanes(session).await?;
    let browser_session_reaper = spawn_browser_session_reaper(router.clone());
    let history_retention = super::browser_diagnostic_retention::spawn_worker();

    let (reset_tx, mut reset_rx) = mpsc::channel::<()>(64);
    let reset_tx = idle_timeout_ms.map(|_| Arc::new(reset_tx));

    // Notifier used by handle_connection to signal the daemon loop to exit
    // after a "close" command, instead of calling process::exit() which skips
    // destructors and can leave Chrome processes orphaned (issue #1113).
    let close_notify = Arc::new(Notify::new());

    let idle_sleep = idle_timeout_ms.map(|ms| tokio::time::sleep(Duration::from_millis(ms)));
    let mut idle_sleep_pin = idle_sleep.map(Box::pin);

    loop {
        tokio::select! {
            accept_result = listener.accept() => {
                match accept_result {
                    Ok((stream, _)) => {
                        let router = router.clone();
                        let reset_tx = reset_tx.clone();
                        let sf = stream_file.clone();
                        let cn = close_notify.clone();
                        let auth = daemon_auth_token.clone();
                        let fallback_session = session.to_string();
                        tokio::spawn(async move {
                            #[cfg(target_os = "linux")]
                            let terminal_admin_peer = stream.peer_cred().ok().and_then(|credentials| {
                                // SAFETY: geteuid only returns the current effective UID.
                                (credentials.uid() == unsafe { libc::geteuid() })
                                    .then(|| credentials.pid()?.try_into().ok()).flatten()
                            });
                            #[cfg(not(target_os = "linux"))]
                            let terminal_admin_peer = None;
                            handle_connection(stream, router, &fallback_session, reset_tx, sf, cn, auth, terminal_admin_peer).await;
                        });
                    }
                    Err(e) => {
                        let _ = writeln!(std::io::stderr(), "Accept error: {}", e);
                    }
                }
            }
            _ = async {
                match idle_sleep_pin {
                    Some(ref mut s) => s.as_mut().await,
                    None => std::future::pending::<()>().await,
                }
            }, if idle_timeout_ms.is_some() => {
                router.shutdown().await;
                break;
            }
            _ = reset_rx.recv(), if idle_timeout_ms.is_some() => {
                idle_sleep_pin = idle_timeout_ms
                    .map(|ms| Box::pin(tokio::time::sleep(Duration::from_millis(ms))));
                continue;
            }
            _ = close_notify.notified() => {
                // "close" command was handled; browser already closed by
                // handle_close(). Break to run cleanup and exit gracefully
                // so destructors fire.
                router.shutdown().await;
                break;
            }
            _ = shutdown_signal() => {
                router.shutdown().await;
                break;
            }
        }
    }

    browser_session_reaper.abort();
    history_retention.abort();
    let _ = browser_session_reaper.await;

    Ok(())
}

#[cfg(windows)]
async fn run_socket_server(
    socket_path: &PathBuf,
    session: &str,
    daemon_auth_token: Arc<String>,
    requires_record_protocol: bool,
    stream_client: Option<Arc<RwLock<Option<Arc<CdpClient>>>>>,
    stream_server: Option<Arc<StreamServer>>,
    idle_timeout_ms: Option<u64>,
    service_reconcile_interval_ms: Option<u64>,
    service_job_timeout_ms: Option<u64>,
    service_monitor_interval_ms: Option<u64>,
) -> Result<(), String> {
    use tokio::net::TcpListener;

    let endpoint_key = crate::runtime_host::endpoint_key(session);
    let preferred_port = get_port_for_session(endpoint_key);
    // Try the hash-derived port first; if it is blocked (e.g. Windows Hyper-V
    // excluded port range), fall back to an OS-assigned ephemeral port.
    let listener = match TcpListener::bind(format!("127.0.0.1:{}", preferred_port)).await {
        Ok(l) => l,
        Err(_) => TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("Failed to bind TCP: {}", e))?,
    };
    let actual_port = listener
        .local_addr()
        .map_err(|e| format!("Failed to get local address: {}", e))?
        .port();

    let socket_dir = socket_path.parent().unwrap_or(std::path::Path::new("."));
    let port_path = socket_dir.join(format!("{}.port", endpoint_key));
    let _ = fs::write(&port_path, actual_port.to_string());
    secure_daemon_file(&port_path);

    let stream_file: Option<PathBuf> = if stream_server.is_some() {
        Some(socket_dir.join(format!("{}.stream", session)))
    } else {
        None
    };

    let mut router = RuntimeHostRouter::new(
        socket_dir.to_path_buf(),
        session,
        stream_client,
        stream_server,
        stream_file.clone(),
        RuntimeHostWorkerOptions {
            service_reconcile_interval_ms,
            service_job_timeout_ms,
            service_monitor_interval_ms,
        },
    )?;
    router.requires_record_protocol = requires_record_protocol;
    router.preload_supervised_lanes(session).await?;
    let browser_session_reaper = spawn_browser_session_reaper(router.clone());
    let history_retention = super::browser_diagnostic_retention::spawn_worker();

    let (reset_tx, mut reset_rx) = mpsc::channel::<()>(64);
    let reset_tx = idle_timeout_ms.map(|_| Arc::new(reset_tx));

    let close_notify = Arc::new(Notify::new());

    let idle_sleep = idle_timeout_ms.map(|ms| tokio::time::sleep(Duration::from_millis(ms)));
    let mut idle_sleep_pin = idle_sleep.map(Box::pin);

    loop {
        tokio::select! {
            accept_result = listener.accept() => {
                match accept_result {
                    Ok((stream, _)) => {
                        let router = router.clone();
                        let reset_tx = reset_tx.clone();
                        let sf = stream_file.clone();
                        let cn = close_notify.clone();
                        let auth = daemon_auth_token.clone();
                        let fallback_session = session.to_string();
                        tokio::spawn(async move {
                            handle_connection(stream, router, &fallback_session, reset_tx, sf, cn, auth, None).await;
                        });
                    }
                    Err(e) => {
                        let _ = writeln!(std::io::stderr(), "Accept error: {}", e);
                    }
                }
            }
            _ = async {
                match idle_sleep_pin {
                    Some(ref mut s) => s.as_mut().await,
                    None => std::future::pending::<()>().await,
                }
            }, if idle_timeout_ms.is_some() => {
                router.shutdown().await;
                let _ = fs::remove_file(&port_path);
                break;
            }
            _ = reset_rx.recv(), if idle_timeout_ms.is_some() => {
                idle_sleep_pin = idle_timeout_ms
                    .map(|ms| Box::pin(tokio::time::sleep(Duration::from_millis(ms))));
                continue;
            }
            _ = close_notify.notified() => {
                router.shutdown().await;
                let _ = fs::remove_file(&port_path);
                break;
            }
            _ = shutdown_signal() => {
                router.shutdown().await;
                let _ = fs::remove_file(&port_path);
                break;
            }
        }
    }

    browser_session_reaper.abort();
    history_retention.abort();
    let _ = browser_session_reaper.await;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handle_connection<S>(
    stream: S,
    router: RuntimeHostRouter,
    fallback_session: &str,
    idle_reset_tx: Option<Arc<mpsc::Sender<()>>>,
    stream_file_cleanup: Option<PathBuf>,
    close_notify: Arc<Notify>,
    daemon_auth_token: Arc<String>,
    terminal_admin_peer: Option<u32>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (reader, mut writer) = tokio::io::split(stream);
    let (line_tx, mut line_rx) = mpsc::channel(CONNECTION_READ_AHEAD_CAPACITY);
    let (disconnect_tx, mut disconnect_rx) = watch::channel(false);
    // Read independently from command execution so EOF can revoke this exact
    // transport's profile ownership while its queued work reaches a terminal
    // state in the control-plane worker.
    let reader_task = tokio::spawn(async move {
        let mut buf_reader = BufReader::new(reader);
        loop {
            let mut line = String::new();
            match buf_reader.read_line(&mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) if line_tx.send(line).await.is_err() => return,
                Ok(_) => {}
            }
        }
        let _ = disconnect_tx.send(true);
    });
    let mut profile_connection = ProfileConnectionDisconnectGuard(None);

    'connection: loop {
        match line_rx.recv().await {
            None => break,
            Some(line) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }

                if looks_like_http(trimmed) {
                    break;
                }

                let mut cmd: Value = match serde_json::from_str(trimmed) {
                    Ok(v) => v,
                    Err(e) => {
                        let err = serde_json::json!({
                            "success": false,
                            "error": format!("Invalid JSON: {}", e),
                        });
                        let mut resp = serde_json::to_string(&err).unwrap_or_default();
                        resp.push('\n');
                        let _ = writer.write_all(resp.as_bytes()).await;
                        continue;
                    }
                };

                let authenticated = cmd
                    .get(DAEMON_AUTH_FIELD)
                    .and_then(|v| v.as_str())
                    .is_some_and(|token| token == daemon_auth_token.as_str());
                if !authenticated {
                    let err = serde_json::json!({
                        "success": false,
                        "error": "Unauthorized daemon command",
                    });
                    let mut resp = serde_json::to_string(&err).unwrap_or_default();
                    resp.push('\n');
                    let _ = writer.write_all(resp.as_bytes()).await;
                    continue;
                }
                if let Some(obj) = cmd.as_object_mut() {
                    obj.remove(DAEMON_AUTH_FIELD);
                    let version = obj.remove(crate::runtime_host::RECORD_PROTOCOL_FIELD);
                    // The separate peer-verified terminal control contract still
                    // needs to inspect or stop this process during recovery.
                    if router.requires_record_protocol
                        && obj.get("action").and_then(Value::as_str)
                            != Some(TERMINAL_SHUTDOWN_CONTROL)
                        && version.as_ref().and_then(Value::as_u64)
                            != Some(crate::runtime_host::RECORD_PROTOCOL_VERSION)
                    {
                        let response = serde_json::json!({
                            "id": obj.get("id"),
                            "success": false,
                            "error": "browser_runtime_reconnect_required: reconnect the MCP client using the current agent-browser executable; inspect original action outcomes before retrying"
                        });
                        if writer
                            .write_all(format!("{response}\n").as_bytes())
                            .await
                            .is_err()
                        {
                            break;
                        }
                        continue;
                    }
                }

                if cmd["action"] == TERMINAL_SHUTDOWN_CONTROL {
                    let digest = cmd["planDigest"].as_str().filter(|digest| {
                        digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
                    });
                    let is_runtime_host = crate::runtime_host::endpoint_key(fallback_session)
                        == crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY;
                    let result = match (
                        terminal_admin_peer,
                        cmd["expectedPid"].as_u64(),
                        cmd["operation"].as_str(),
                        digest,
                    ) {
                        (Some(_), Some(pid), Some("probe"), None)
                            if is_runtime_host && pid == u64::from(process::id()) =>
                        {
                            Ok(())
                        }
                        (Some(peer), Some(pid), Some("prepare"), Some(digest))
                            if is_runtime_host && pid == u64::from(process::id()) =>
                        {
                            match crate::workstation_install::terminal_host_deadline(
                                peer,
                                cmd["deadlineMonotonicNanos"].as_u64(),
                            ) {
                                Ok(deadline) => {
                                    router
                                        .prepare_terminal_shutdown(digest, peer, deadline)
                                        .await
                                }
                                Err(error) => Err(error),
                            }
                        }
                        _ => Err("terminal_shutdown_host_authority_unavailable".into()),
                    };
                    let response = match result {
                        Ok(()) => serde_json::json!({
                            "success": true,
                            "pid": process::id(),
                            "controlVersion": TERMINAL_SHUTDOWN_CONTROL_VERSION,
                        }),
                        Err(error) => serde_json::json!({"success":false,"error":error}),
                    };
                    let serialized = format!("{response}\n");
                    if writer.write_all(serialized.as_bytes()).await.is_err() {
                        break;
                    }
                    continue;
                }
                let gate = router.terminal_shutdown.read().await;
                if gate.is_some() {
                    drop(gate);
                    let response = serde_json::json!({
                        "id": cmd["id"],
                        "success": false,
                        "error": "runtime_host_terminal_shutdown_in_progress"
                    });
                    if writer
                        .write_all(format!("{response}\n").as_bytes())
                        .await
                        .is_err()
                    {
                        break;
                    }
                    continue;
                }

                if let Some(response) = super::service_store::sqlite_maintenance_refusal(
                    cmd["action"].as_str().unwrap_or_default(),
                    cmd["id"].as_str(),
                    false,
                ) {
                    drop(gate);
                    let mut serialized =
                        serialize_daemon_response(serde_json::json!(response)).await;
                    serialized.push('\n');
                    if writer.write_all(serialized.as_bytes()).await.is_err() {
                        break;
                    }
                    continue;
                }

                let lane_session = match crate::runtime_host::take_lane(&mut cmd, fallback_session)
                {
                    Ok(session) => session,
                    Err(error) => {
                        drop(gate);
                        let mut response = serde_json::to_string(&serde_json::json!({
                            "success": false,
                            "error": error,
                        }))
                        .unwrap_or_default();
                        response.push('\n');
                        let _ = writer.write_all(response.as_bytes()).await;
                        continue;
                    }
                };
                let lane_config = match crate::runtime_host::take_lane_config(&mut cmd) {
                    Ok(config) => config,
                    Err(error) => {
                        drop(gate);
                        let mut response = serde_json::to_string(&serde_json::json!({
                            "success": false,
                            "error": error,
                        }))
                        .unwrap_or_default();
                        response.push('\n');
                        let _ = writer.write_all(response.as_bytes()).await;
                        continue;
                    }
                };
                let action = cmd
                    .get("action")
                    .and_then(|value| value.as_str())
                    .map(str::to_owned);
                // Record a requested page action before it can wait behind other
                // work, and before anything changes the command it describes.
                let admitted = tokio::task::spawn_blocking(move || {
                    let admitted = super::browser_task_operations::admit_on_receipt(&mut cmd);
                    (cmd, admitted)
                })
                .await;
                let owned_action = match admitted {
                    Ok((command, Ok(owned))) => {
                        cmd = command;
                        owned
                    }
                    refused => {
                        drop(gate);
                        let response = match refused {
                            Ok((_, Err(response))) => response,
                            _ => {
                                serde_json::json!({"success":false,"error":"browser_task_operation_admission_failed"})
                            }
                        };
                        let mut serialized = serialize_daemon_response(response).await;
                        serialized.push('\n');
                        if writer.write_all(serialized.as_bytes()).await.is_err() {
                            break;
                        }
                        continue;
                    }
                };
                // Managed routing needs the same native caller attribution as
                // the fallback lane before it evaluates an installer claim.
                if action
                    .as_deref()
                    .is_some_and(|action| action.starts_with("browser_session_"))
                    || !super::actions::action_skips_browser_launch(
                        cmd["action"].as_str().unwrap_or(""),
                    )
                    || matches!(
                        cmd["action"].as_str(),
                        Some("close" | "tab_close" | "tab_handle_release" | "tab_handle_refresh")
                    )
                {
                    super::service_request_provenance::attribute_native_session(
                        &mut cmd,
                        &lane_session,
                    );
                }
                if action.as_deref() == Some("service_remote_view_handoff_resolve")
                    || super::browser_session_host::existing_native_task_handoff(&cmd)
                {
                    if let Some(ref tx) = idle_reset_tx {
                        let _ = tx.try_send(());
                    }
                    if let Some(response) =
                        router.try_handle_browser_session_handoff(cmd.clone()).await
                    {
                        drop(gate);
                        let mut serialized = serialize_daemon_response(response).await;
                        serialized.push('\n');
                        if writer.write_all(serialized.as_bytes()).await.is_err() {
                            break;
                        }
                        continue;
                    }
                }
                if action.as_deref() == Some("view_focus") {
                    if let Some(response) =
                        router.try_handle_browser_session_focus(cmd.clone()).await
                    {
                        if let Some(ref tx) = idle_reset_tx {
                            let _ = tx.try_send(());
                        }
                        drop(gate);
                        let mut serialized = serialize_daemon_response(response).await;
                        serialized.push('\n');
                        if writer.write_all(serialized.as_bytes()).await.is_err() {
                            break;
                        }
                        continue;
                    }
                }
                if action.as_deref() == Some("tab_close") && cmd["operatorClose"] == true {
                    let id = cmd["id"].clone();
                    let response = match super::browser_session_host::close_shared_operator_tab(
                        router.browser_sessions.clone(),
                        cmd,
                    )
                    .await
                    {
                        Ok(data) => serde_json::json!({"id":id,"success":true,"data":data}),
                        Err(error) => serde_json::json!({"id":id,"success":false,"error":error}),
                    };
                    drop(gate);
                    let mut serialized = serialize_daemon_response(response).await;
                    serialized.push('\n');
                    if writer.write_all(serialized.as_bytes()).await.is_err() {
                        break;
                    }
                    continue;
                }
                if action
                    .as_deref()
                    .is_some_and(|action| action.starts_with("browser_session_"))
                {
                    if let Some(ref tx) = idle_reset_tx {
                        let _ = tx.try_send(());
                    }
                    let response = router.handle_browser_session_command(cmd).await;
                    drop(gate);
                    let mut serialized = serialize_daemon_response(response).await;
                    serialized.push('\n');
                    if writer.write_all(serialized.as_bytes()).await.is_err() {
                        break;
                    }
                    continue;
                }
                if action.as_deref().is_some_and(|action| {
                    super::browser_session_host::ordinary_managed_action(action)
                }) {
                    if let Some(response) = router
                        .try_handle_managed_browser_command(&lane_session, cmd.clone())
                        .await
                    {
                        if let Some(ref tx) = idle_reset_tx {
                            let _ = tx.try_send(());
                        }
                        drop(gate);
                        let mut serialized = serialize_owned_response(owned_action, response).await;
                        serialized.push('\n');
                        if writer.write_all(serialized.as_bytes()).await.is_err() {
                            break;
                        }
                        continue;
                    }
                }
                let lane = match router.lane(&lane_session, lane_config).await {
                    Ok(lane) => lane,
                    Err(error) => {
                        drop(gate);
                        let mut response = serde_json::to_string(&serde_json::json!({
                            "success": false,
                            "error": error,
                        }))
                        .unwrap_or_default();
                        response.push('\n');
                        let _ = writer.write_all(response.as_bytes()).await;
                        continue;
                    }
                };
                let control_plane = lane.control_plane.clone();
                crate::runtime_host::reconcile_lane_profile_defaults(&mut cmd, &lane.config);

                if let Some(ref tx) = idle_reset_tx {
                    let _ = tx.try_send(());
                }

                let exits_daemon = matches!(
                    action.as_deref(),
                    Some("close" | "runtime_handoff_finalize" | "runtime_handoff_rollback")
                );

                let response_future = async {
                    if action.as_deref() == Some("worker_status") {
                        let id = cmd.get("id").and_then(|v| v.as_str()).unwrap_or("");
                        control_plane.status_response(id)
                    } else if action.as_deref() == Some("service_job_cancel") {
                        let id = cmd.get("id").and_then(|v| v.as_str()).unwrap_or("");
                        let job_id = cmd.get("jobId").and_then(|v| v.as_str()).unwrap_or("");
                        let reason = cmd.get("reason").and_then(|v| v.as_str());
                        control_plane.cancel_job_response(id, job_id, reason)
                    } else if action.as_deref() == Some("service_status") {
                        let id = cmd.get("id").and_then(|v| v.as_str()).unwrap_or("");
                        let service_state = cmd
                            .get("serviceState")
                            .cloned()
                            .unwrap_or(serde_json::Value::Null);
                        let launch_config =
                            super::service_status_projection::launch_configuration_from_status_command(
                                &cmd,
                            );
                        let full_tab_history = cmd
                            .get("fullTabHistory")
                            .and_then(|value| value.as_bool())
                            .unwrap_or(false);
                        let service_state_projection =
                            super::service_status_projection::service_state_projection_from_status_command(
                                &cmd,
                            );
                        control_plane
                            .service_status_response(
                                id,
                                service_state,
                                launch_config,
                                full_tab_history,
                                service_state_projection,
                            )
                            .await
                    } else {
                        control_plane
                            .submit_from_connection(cmd, profile_connection.id_for_submission())
                            .await
                    }
                };
                tokio::pin!(response_future);
                let response = if exits_daemon {
                    response_future.await
                } else {
                    tokio::select! {
                        biased;
                        response = &mut response_future => response,
                        _ = async {
                            if !*disconnect_rx.borrow() {
                                let _ = disconnect_rx.changed().await;
                            }
                        } => break 'connection,
                    }
                };

                if exits_daemon {
                    if !crate::runtime_host::admission_enabled() {
                        if let Some(ref path) = stream_file_cleanup {
                            let _ = fs::remove_file(path);
                        }
                    }
                    router.close_lane(&lane_session).await;
                }
                // Shutdown preparation waits for admitted effects to settle.
                // A client may stall or disconnect while reading their reply.
                drop(gate);

                let mut resp = serialize_owned_response(owned_action, response).await;
                resp.push('\n');
                if exits_daemon {
                    // Legacy daemons exit after a final bounded reply attempt.
                    let _ = tokio::time::timeout(
                        DAEMON_EXIT_RESPONSE_TIMEOUT,
                        writer.write_all(resp.as_bytes()),
                    )
                    .await;
                    if !crate::runtime_host::admission_enabled() {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        close_notify.notify_one();
                    }
                    break;
                }
                if writer.write_all(resp.as_bytes()).await.is_err() {
                    break;
                }
            }
        }
    }
    reader_task.abort();
}

async fn serialize_daemon_response(response: Value) -> String {
    tokio::task::spawn_blocking(move || serde_json::to_string(&response))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_else(|| {
            r#"{"success":false,"error":"Daemon response serialization failed"}"#.to_string()
        })
}

/// Attach the recorded outcome of an action this host admitted.
async fn serialize_owned_response(
    action: Option<super::browser_task_operations::OwnedAction>,
    response: Value,
) -> String {
    let Some(action) = action else {
        return serialize_daemon_response(response).await;
    };
    let fallback = response.clone();
    let response = tokio::task::spawn_blocking(move || {
        super::browser_task_operations::attach_receipt(&action, response)
    })
    .await
    .unwrap_or(fallback);
    serialize_daemon_response(response).await
}

// Only commands submitted to the control plane can bind profile children to
// this transport. Empty readiness probes and direct focus requests own none.
struct ProfileConnectionDisconnectGuard(Option<String>);

impl ProfileConnectionDisconnectGuard {
    fn id_for_submission(&mut self) -> &str {
        self.0
            .get_or_insert_with(super::service_connection_lifetime::new_connection_id)
    }
}

impl Drop for ProfileConnectionDisconnectGuard {
    fn drop(&mut self) {
        let Some(id) = self.0.as_deref() else { return };
        if let Err(error) = super::control_plane::persist_profile_connection_disconnected(id) {
            let _ = writeln!(
                std::io::stderr(),
                "Could not mark service connection {id} disconnected: {error}"
            );
        }
    }
}

fn looks_like_http(line: &str) -> bool {
    let prefixes = [
        "GET ", "POST ", "PUT ", "DELETE ", "PATCH ", "HEAD ", "OPTIONS ", "CONNECT ", "TRACE ",
    ];
    prefixes.iter().any(|p| line.starts_with(p))
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut sigint = match signal::unix::signal(signal::unix::SignalKind::interrupt()) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "Failed to install SIGINT handler: {}", e);
                process::exit(1);
            }
        };
        let mut sigterm = match signal::unix::signal(signal::unix::SignalKind::terminate()) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(
                    std::io::stderr(),
                    "Failed to install SIGTERM handler: {}",
                    e
                );
                process::exit(1);
            }
        };
        let mut sighup = match signal::unix::signal(signal::unix::SignalKind::hangup()) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "Failed to install SIGHUP handler: {}", e);
                process::exit(1);
            }
        };

        tokio::select! {
            _ = sigint.recv() => {}
            _ = sigterm.recv() => {}
            _ = sighup.recv() => {}
        }
    }

    #[cfg(windows)]
    {
        if let Err(e) = signal::ctrl_c().await {
            let _ = writeln!(std::io::stderr(), "Failed to install Ctrl+C handler: {}", e);
            process::exit(1);
        }
    }
}

fn get_daemon_socket_dir() -> PathBuf {
    if let Ok(dir) = env::var("AGENT_BROWSER_SOCKET_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }

    if let Ok(xdg) = env::var("XDG_RUNTIME_DIR") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("agent-browser");
        }
    }

    if let Some(home) = dirs::home_dir() {
        return home.join(".agent-browser");
    }

    std::env::temp_dir().join("agent-browser")
}

#[cfg(windows)]
fn get_port_for_session(session: &str) -> u16 {
    let mut hash: i32 = 0;
    for c in session.chars() {
        hash = ((hash << 5).wrapping_sub(hash)).wrapping_add(c as i32);
    }
    49152 + ((hash.unsigned_abs() as u32 % 16383) as u16)
}

#[cfg(test)]
mod tests {
    use super::super::service_store::{LockedServiceStateRepository, ServiceStateRepository};
    #[allow(unused_imports)]
    use super::*;

    #[test]
    fn auth_token_cleanup_preserves_replacement_and_unknown_metadata() {
        let root = std::env::temp_dir().join(format!("ab-auth-cleanup-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let token_path = root.join("runtime-host.token");
        fs::write(&token_path, "replacement-token").unwrap();
        cleanup_owned_auth_token(&root, "runtime-host", "retiring-token", true);
        assert_eq!(
            fs::read_to_string(&token_path).unwrap(),
            "replacement-token"
        );

        fs::write(&token_path, "retiring-token").unwrap();
        cleanup_owned_auth_token(&root, "runtime-host", "retiring-token", false);
        assert!(token_path.is_file());
        cleanup_owned_auth_token(&root, "runtime-host", "", true);
        assert!(token_path.is_file());
        cleanup_owned_auth_token(&root, "runtime-host", "retiring-token", true);
        assert!(!token_path.exists());

        fs::write(&token_path, [0xff]).unwrap();
        cleanup_owned_auth_token(&root, "runtime-host", "retiring-token", true);
        assert_eq!(fs::read(&token_path).unwrap(), [0xff]);
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn runtime_host_migration_requires_an_old_mcp_client_to_reconnect_before_dispatch() {
        let guard = crate::test_utils::EnvGuard::new(&[
            "HOME",
            "AGENT_BROWSER_HOME",
            "AGENT_BROWSER_RUNTIME_HOST",
        ]);
        let home =
            std::env::temp_dir().join(format!("ab-record-protocol-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&home).unwrap();
        guard.set("HOME", home.to_str().unwrap());
        guard.set("AGENT_BROWSER_HOME", home.to_str().unwrap());
        guard.set("AGENT_BROWSER_RUNTIME_HOST", "1");
        let mut router = RuntimeHostRouter::new(
            home.clone(),
            "fixture-lane",
            None,
            None,
            None,
            RuntimeHostWorkerOptions {
                service_reconcile_interval_ms: None,
                service_job_timeout_ms: None,
                service_monitor_interval_ms: None,
            },
        )
        .unwrap();
        router.requires_record_protocol = true;
        for current in [false, true] {
            let (mut client, server) = tokio::io::duplex(8192);
            let task = tokio::spawn(handle_connection(
                server,
                router.clone(),
                "fixture-lane",
                None,
                None,
                Arc::new(Notify::new()),
                Arc::new("synthetic-token".into()),
                None,
            ));
            let mut command = serde_json::json!({
                "id": "mcp-command",
                "action": "worker_status",
                (DAEMON_AUTH_FIELD): "synthetic-token"
            });
            if current {
                command[crate::runtime_host::RECORD_PROTOCOL_FIELD] =
                    serde_json::json!(crate::runtime_host::RECORD_PROTOCOL_VERSION);
            }
            client
                .write_all(format!("{command}\n").as_bytes())
                .await
                .unwrap();
            let mut response = String::new();
            let mut reader = BufReader::new(client);
            tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut response))
                .await
                .unwrap()
                .unwrap();
            let reply: Value = serde_json::from_str(&response).unwrap();
            if current {
                assert_eq!(reply["success"], true, "{reply}");
            } else {
                assert_eq!(reply["success"], false, "{reply}");
                assert_eq!(reply["id"], "mcp-command");
                assert!(reply["error"]
                    .as_str()
                    .unwrap()
                    .starts_with("browser_runtime_reconnect_required: reconnect the MCP client"));
            }
            drop(reader);
            task.await.unwrap();
        }
        router.shutdown().await;
        fs::remove_dir_all(home).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn terminal_shutdown_preparation_does_not_wait_for_a_stalled_response_reader() {
        use tokio::io::AsyncReadExt;

        let guard = crate::test_utils::EnvGuard::new(&["HOME", "AGENT_BROWSER_RUNTIME_HOST"]);
        let home =
            std::env::temp_dir().join(format!("ab-terminal-response-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&home).unwrap();
        guard.set("HOME", home.to_str().unwrap());
        guard.set("AGENT_BROWSER_RUNTIME_HOST", "1");
        let router = RuntimeHostRouter::new(
            home.clone(),
            "fixture-lane",
            None,
            None,
            None,
            RuntimeHostWorkerOptions {
                service_reconcile_interval_ms: None,
                service_job_timeout_ms: None,
                service_monitor_interval_ms: None,
            },
        )
        .unwrap();
        let (mut client, server) = tokio::io::duplex(8);
        let task = tokio::spawn(handle_connection(
            server,
            router.clone(),
            "fixture-lane",
            None,
            None,
            Arc::new(Notify::new()),
            Arc::new("test-daemon-token".into()),
            Some(process::id()),
        ));
        client.write_all(b"{\"action\":\"worker_status\",\"_agentBrowserAuthToken\":\"test-daemon-token\"}\n")
            .await
            .unwrap();
        // The first byte proves dispatch settled. An eight-byte duplex buffer
        // keeps the response write blocked until the rest is read.
        let mut first = [0];
        tokio::time::timeout(Duration::from_secs(2), client.read_exact(&mut first))
            .await
            .unwrap()
            .unwrap();
        let preparation = tokio::time::timeout(
            Duration::from_secs(1),
            router.prepare_terminal_shutdown(
                &"a".repeat(64),
                process::id(),
                Instant::now() + Duration::from_secs(2),
            ),
        )
        .await;
        drop(client);
        task.await.unwrap();
        router.shutdown().await;
        fs::remove_dir_all(home).unwrap();
        assert_eq!(
            preparation
                .expect("settled command response blocked terminal preparation")
                .unwrap_err(),
            "terminal_shutdown_host_peer_has_no_workstation_writer_claim"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn terminal_shutdown_does_not_apply_a_queued_detach_after_host_deadline() {
        let guard = crate::test_utils::EnvGuard::new(&["HOME", "AGENT_BROWSER_RUNTIME_HOST"]);
        let home =
            std::env::temp_dir().join(format!("ab-terminal-deadline-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&home).unwrap();
        guard.set("HOME", home.to_str().unwrap());
        guard.set("AGENT_BROWSER_RUNTIME_HOST", "1");
        let router = RuntimeHostRouter::new(
            home.clone(),
            "fixture-lane",
            None,
            None,
            None,
            RuntimeHostWorkerOptions {
                service_reconcile_interval_ms: None,
                service_job_timeout_ms: None,
                service_monitor_interval_ms: None,
            },
        )
        .unwrap();
        let (digest, writer_claim) =
            crate::workstation_install::terminal_host_fixture_writer(&home, &home);
        let mut lane = router.lanes.remove("fixture-lane").unwrap();
        lane.control_plane.shutdown().await;
        let (resume, paused) = tokio::sync::oneshot::channel();
        let worker_drained = lane.control_plane.defer_worker_for_terminal_fixture(paused);
        let worker = lane.control_plane.clone();
        router.lanes.insert("fixture-lane".into(), lane).unwrap();

        let (client, server) = tokio::io::duplex(4096);
        let task = tokio::spawn(handle_connection(
            server,
            router.clone(),
            "fixture-lane",
            None,
            None,
            Arc::new(Notify::new()),
            Arc::new("test-daemon-token".into()),
            Some(process::id()),
        ));
        let (reader, mut writer) = tokio::io::split(client);
        let mut reader = BufReader::new(reader);
        for (budget_ms, expected) in [
            (250, "terminal_shutdown_host_preparation_deadline_exhausted"),
            (2000, "terminal_shutdown_browser_handle_release_unconfirmed"),
        ] {
            let now_ns = crate::workstation_install::terminal_host_monotonic_nanos().unwrap();
            let command = serde_json::json!({
                "action": TERMINAL_SHUTDOWN_CONTROL,
                "_agentBrowserAuthToken": "test-daemon-token",
                "operation": "prepare",
                "expectedPid": process::id(),
                "planDigest": digest,
                "deadlineMonotonicNanos": now_ns + budget_ms * 1_000_000,
            });
            writer
                .write_all(format!("{command}\n").as_bytes())
                .await
                .unwrap();
            let mut line = String::new();
            tokio::time::timeout(Duration::from_secs(3), reader.read_line(&mut line))
                .await
                .expect("authorized host preparation must answer within its deadline")
                .unwrap();
            let response: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(response["success"], false, "{response}");
            assert_eq!(response["error"], expected);
        }
        assert_eq!(
            router.terminal_shutdown.read().await.as_ref(),
            Some(&(digest, false))
        );
        assert!(
            !worker_drained(),
            "the deadline expired with a detach queued"
        );
        resume.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !worker_drained() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            worker.status_response("fixture")["data"]["worker_state"],
            "Ready"
        );
        worker.shutdown().await;
        drop(writer);
        drop(reader);
        task.await.unwrap();
        drop(writer_claim);
        fs::remove_dir_all(home).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn terminal_shutdown_prepare_requires_exact_writer_beyond_local_daemon_auth() {
        let guard = crate::test_utils::EnvGuard::new(&["HOME", "AGENT_BROWSER_RUNTIME_HOST"]);
        let home =
            std::env::temp_dir().join(format!("ab-terminal-control-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&home).unwrap();
        guard.set("HOME", home.to_str().unwrap());
        guard.set("AGENT_BROWSER_RUNTIME_HOST", "1");
        let router = RuntimeHostRouter::new(
            home.clone(),
            "fixture-lane",
            None,
            None,
            None,
            RuntimeHostWorkerOptions {
                service_reconcile_interval_ms: None,
                service_job_timeout_ms: None,
                service_monitor_interval_ms: None,
            },
        )
        .unwrap();
        let (client, server) = tokio::io::duplex(4096);
        let task = tokio::spawn(handle_connection(
            server,
            router.clone(),
            "fixture-lane",
            None,
            None,
            Arc::new(Notify::new()),
            Arc::new("test-daemon-token".into()),
            Some(process::id()),
        ));
        let (reader, mut writer) = tokio::io::split(client);
        let mut reader = BufReader::new(reader);
        for (operation, digest, expected) in [
            ("probe", None, true),
            ("prepare", Some("a".repeat(64)), false),
        ] {
            let command = serde_json::json!({
                "action": TERMINAL_SHUTDOWN_CONTROL,
                "_agentBrowserAuthToken": "test-daemon-token",
                "operation": operation,
                "expectedPid": process::id(),
                "planDigest": digest,
                "deadlineMonotonicNanos":
                    crate::workstation_install::terminal_host_monotonic_nanos().unwrap() + 2_000_000_000u64,
            });
            writer
                .write_all(format!("{command}\n").as_bytes())
                .await
                .unwrap();
            let mut line = String::new();
            tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
                .await
                .unwrap()
                .unwrap();
            let response: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(response["success"], expected);
            if !expected {
                assert_eq!(
                    response["error"],
                    "terminal_shutdown_host_peer_has_no_workstation_writer_claim"
                );
            }
        }
        assert!(router.terminal_shutdown.read().await.is_none());
        assert!(router.lanes.get("fixture-lane").is_some());
        drop(writer);
        drop(reader);
        task.await.unwrap();
        router.shutdown().await;
        fs::remove_dir_all(&home).unwrap();
    }

    #[tokio::test]
    async fn existing_native_task_selection_does_not_create_a_legacy_lane_or_job() {
        let guard = crate::test_utils::EnvGuard::new(&[
            "HOME",
            "AGENT_BROWSER_HOME",
            "AGENT_BROWSER_RUNTIME_HOST",
            "AGENT_BROWSER_SOCKET_DIR",
            "AGENT_BROWSER_SESSION_SUPERVISOR_ROOT",
        ]);
        let home =
            std::env::temp_dir().join(format!("ab-native-selection-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&home).unwrap();
        guard.set("HOME", home.to_str().unwrap());
        guard.set(
            "AGENT_BROWSER_HOME",
            home.join("agent-home").to_str().unwrap(),
        );
        guard.set("AGENT_BROWSER_SOCKET_DIR", home.to_str().unwrap());
        guard.set("AGENT_BROWSER_RUNTIME_HOST", "1");
        guard.set(
            "AGENT_BROWSER_SESSION_SUPERVISOR_ROOT",
            home.join("supervisor").to_str().unwrap(),
        );
        let router = RuntimeHostRouter::new(
            home.clone(),
            "dashboard",
            None,
            None,
            None,
            RuntimeHostWorkerOptions {
                service_reconcile_interval_ms: None,
                service_job_timeout_ms: None,
                service_monitor_interval_ms: None,
            },
        )
        .unwrap();
        // Warm immutable executable identity outside the request, as installed
        // processes do. The diagnostic executable can be much larger.
        let _ = super::super::service_failure_journal::ServiceFailureRecord::new(
            super::super::service_failure_journal::ServiceFailureCategory::ServiceAction,
            "p248_fixture",
            "setup",
            "identity_preparation",
            "synthetic fixture identity",
        );
        let (mut client, server) = tokio::io::duplex(8192);
        let server_router = router.clone();
        let task = tokio::spawn(async move {
            handle_connection(
                server,
                server_router,
                "dashboard",
                None,
                None,
                Arc::new(Notify::new()),
                Arc::new("fixture-auth".into()),
                None,
            )
            .await;
        });
        let command = serde_json::json!({"id":"existing-task-selection", "action":"remote_view_open",
            "browserId":"browser:owned", "sessionName":"selected-owner", "targetId":"owned-tab",
            "runtimeProfile":"profile-owned", "operatorFocus":true,
            "serviceName":"agent-browser-dashboard", "agentName":"operator", "taskName":"Select native browser task",
            "operatorFocusProofToken":"invalid-proof", "_agentBrowserAuthToken":"fixture-auth"});
        let command = crate::runtime_host::attach_lane(command, "selected-owner");
        client
            .write_all(format!("{command}\n").as_bytes())
            .await
            .unwrap();
        let mut response = String::new();
        let mut reader = BufReader::new(client);
        let read =
            tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut response)).await;
        drop(reader);
        task.await.unwrap();
        let created_lane = router.lanes.get("selected-owner").is_some();
        let created_stream = home.join("selected-owner.stream").exists();
        let jobs = LockedServiceStateRepository::default_json()
            .unwrap()
            .load_snapshot()
            .unwrap()
            .jobs;
        router.shutdown().await;
        fs::remove_dir_all(&home).unwrap();
        read.expect("existing task request must return").unwrap();
        assert!(
            !created_lane && !created_stream,
            "selecting an owned tab must not prepare a legacy launch/HTTP lane"
        );
        assert!(
            !jobs.contains_key("existing-task-selection"),
            "an operator selection must not enqueue an unrelated launch job"
        );
        let response: Value = serde_json::from_str(&response).unwrap();
        assert_eq!(response["success"], false);
        assert!(
            response["error"]
                .as_str()
                .unwrap()
                .starts_with("operator_focus_"),
            "the direct owner must still refuse an invalid signed focus: {response}"
        );
    }

    #[tokio::test]
    async fn existing_runtime_lane_republishes_missing_stream_metadata() {
        let guard = crate::test_utils::EnvGuard::new(&[
            "HOME",
            "AGENT_BROWSER_HOME",
            "AGENT_BROWSER_RUNTIME_HOST",
            "AGENT_BROWSER_SESSION_SUPERVISOR_ROOT",
        ]);
        let home =
            std::env::temp_dir().join(format!("ab-stream-recovery-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&home).unwrap();
        guard.set("HOME", home.to_str().unwrap());
        guard.set(
            "AGENT_BROWSER_HOME",
            home.join("agent-home").to_str().unwrap(),
        );
        guard.set("AGENT_BROWSER_RUNTIME_HOST", "1");
        guard.set(
            "AGENT_BROWSER_SESSION_SUPERVISOR_ROOT",
            home.join("supervisor").to_str().unwrap(),
        );
        let router = RuntimeHostRouter::new(
            home.clone(),
            "initial",
            None,
            None,
            None,
            RuntimeHostWorkerOptions {
                service_reconcile_interval_ms: None,
                service_job_timeout_ms: None,
                service_monitor_interval_ms: None,
            },
        )
        .unwrap();
        let config = crate::runtime_host::RuntimeLaneConfig::default();
        router.lane("stream", Some(config.clone())).await.unwrap();
        let metadata = home.join("stream.stream");
        let port = fs::read_to_string(&metadata).unwrap();
        fs::remove_file(&metadata).unwrap();

        router.lane("stream", Some(config)).await.unwrap();
        let restored = fs::read_to_string(&metadata).ok();
        router.shutdown().await;
        fs::remove_dir_all(home).unwrap();

        assert_eq!(restored.as_deref(), Some(port.as_str()));
    }

    #[tokio::test]
    async fn closing_last_runtime_lane_does_not_stop_shared_host() {
        let guard = crate::test_utils::EnvGuard::new(&[
            "HOME",
            "AGENT_BROWSER_HOME",
            "AGENT_BROWSER_RUNTIME_HOST",
            "AGENT_BROWSER_SESSION_SUPERVISOR_ROOT",
        ]);
        let home = std::env::temp_dir().join(format!("ab-last-lane-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&home).unwrap();
        guard.set("HOME", home.to_str().unwrap());
        guard.set(
            "AGENT_BROWSER_HOME",
            home.join("agent-home").to_str().unwrap(),
        );
        guard.set("AGENT_BROWSER_RUNTIME_HOST", "1");
        guard.set(
            "AGENT_BROWSER_SESSION_SUPERVISOR_ROOT",
            home.join("supervisor").to_str().unwrap(),
        );
        let router = RuntimeHostRouter::new(
            home.clone(),
            "cold",
            None,
            None,
            None,
            RuntimeHostWorkerOptions {
                service_reconcile_interval_ms: None,
                service_job_timeout_ms: None,
                service_monitor_interval_ms: None,
            },
        )
        .unwrap();
        let notify = Arc::new(Notify::new());
        let (client, server) = tokio::io::duplex(8192);
        let task = tokio::spawn(handle_connection(
            server,
            router.clone(),
            "cold",
            None,
            None,
            notify.clone(),
            Arc::new("fixture-auth".into()),
            None,
        ));
        let (reader, mut writer) = tokio::io::split(client);
        writer.write_all(b"{\"id\":\"close-last\",\"action\":\"close\",\"_agentBrowserAuthToken\":\"fixture-auth\"}\n").await.unwrap();
        let mut response = String::new();
        BufReader::new(reader)
            .read_line(&mut response)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&response).unwrap()["success"],
            true
        );
        task.await.unwrap();
        assert!(router.lanes.is_empty());
        assert!(
            tokio::time::timeout(Duration::from_millis(10), notify.notified())
                .await
                .is_err(),
            "closing the last lane must not stop the shared host"
        );
        router.shutdown().await;
        fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn disconnected_client_releases_connection_while_command_is_running() {
        let guard = crate::test_utils::EnvGuard::new(&[
            "HOME",
            "AGENT_BROWSER_HOME",
            "AGENT_BROWSER_RUNTIME_HOST",
            "AGENT_BROWSER_SESSION_SUPERVISOR_ROOT",
        ]);
        let home =
            std::env::temp_dir().join(format!("ab-disconnected-command-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&home).unwrap();
        guard.set("HOME", home.to_str().unwrap());
        guard.set(
            "AGENT_BROWSER_HOME",
            home.join("agent-home").to_str().unwrap(),
        );
        guard.set("AGENT_BROWSER_RUNTIME_HOST", "1");
        guard.set(
            "AGENT_BROWSER_SESSION_SUPERVISOR_ROOT",
            home.join("supervisor").to_str().unwrap(),
        );
        let router = RuntimeHostRouter::new(
            home.clone(),
            "disconnect-test",
            None,
            None,
            None,
            RuntimeHostWorkerOptions {
                service_reconcile_interval_ms: None,
                service_job_timeout_ms: Some(1_000),
                service_monitor_interval_ms: None,
            },
        )
        .unwrap();
        let notify = Arc::new(Notify::new());
        let (mut client, server) = tokio::io::duplex(8192);
        let task = tokio::spawn(handle_connection(
            server,
            router.clone(),
            "disconnect-test",
            None,
            None,
            notify,
            Arc::new("fixture-auth".into()),
            None,
        ));

        let command = serde_json::json!({
            "id": "pending-command",
            "action": "dependent_batch",
            "bail": true,
            "commands": [
                {"id": "step-1", "action": "__test_sleep", "ms": 250},
                {"id": "step-2", "action": "__test_sleep", "ms": 250}
            ],
            "_agentBrowserAuthToken": "fixture-auth"
        });
        let mut encoded = serde_json::to_vec(&command).unwrap();
        encoded.push(b'\n');
        client.write_all(&encoded).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(client);

        tokio::time::timeout(Duration::from_millis(150), task)
            .await
            .expect("client EOF must release its connection before the command finishes")
            .unwrap();

        router.shutdown().await;
        let snapshot = LockedServiceStateRepository::default_json()
            .unwrap()
            .load_snapshot()
            .unwrap();
        let job = snapshot
            .jobs
            .get("pending-command")
            .expect("disconnected command must still reach a terminal job state");
        assert_eq!(job.state, super::super::service_model::JobState::Succeeded);
        assert_eq!(
            job.result.as_ref().unwrap()["success"],
            serde_json::Value::Bool(true)
        );
        assert_eq!(
            job.terminal_outcome.as_ref().unwrap().state,
            super::super::service_terminal_outcome::ServiceTerminalState::Succeeded
        );
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn executable_hashing_streams_file_contents() {
        let path = std::env::temp_dir().join(format!(
            "agent-browser-daemon-hash-{}-{}",
            process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock should follow Unix epoch")
                .as_nanos()
        ));
        fs::write(&path, b"abc").expect("hash fixture should be written");

        let digest = file_sha256(&path).expect("hash fixture should be readable");

        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        fs::remove_file(path).expect("hash fixture should be removed");
    }

    #[cfg(unix)]
    #[test]
    fn retiring_daemon_does_not_own_replacement_socket_path() {
        use std::os::unix::net::UnixListener;

        let fixture_dir = PathBuf::from("/tmp").join(format!(
            "ab-daemon-socket-{}-{}",
            process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock should follow Unix epoch")
                .as_nanos()
        ));
        fs::create_dir_all(&fixture_dir).expect("fixture directory should be created");
        let socket_path = fixture_dir.join("handoff.sock");

        let retiring_listener =
            UnixListener::bind(&socket_path).expect("retiring daemon socket should bind");
        let retiring_identity =
            unix_socket_identity(&socket_path).expect("retiring socket should have an identity");
        assert!(unix_socket_path_is_owned(&socket_path, retiring_identity));
        let token_path = fixture_dir.join("handoff.token");
        fs::write(&token_path, "retiring-token").unwrap();
        cleanup_owned_auth_token(
            &fixture_dir,
            "handoff",
            "retiring-token",
            unix_socket_path_is_owned(&socket_path, retiring_identity),
        );
        assert!(!token_path.exists());

        fs::remove_file(&socket_path).expect("retiring socket path should be unlinked");
        let replacement_listener =
            UnixListener::bind(&socket_path).expect("replacement daemon socket should bind");
        assert!(
            !unix_socket_path_is_owned(&socket_path, retiring_identity),
            "retiring daemon must not own the replacement socket path"
        );
        fs::write(&token_path, "retiring-token").unwrap();
        cleanup_owned_auth_token(
            &fixture_dir,
            "handoff",
            "retiring-token",
            unix_socket_path_is_owned(&socket_path, retiring_identity),
        );
        assert!(
            token_path.is_file(),
            "replacement endpoint metadata must remain"
        );

        drop(retiring_listener);
        drop(replacement_listener);
        fs::remove_file(&socket_path).expect("replacement socket path should be removed");
        fs::remove_file(&token_path).unwrap();
        fs::remove_dir(&fixture_dir).expect("fixture directory should be removed");
    }

    #[cfg(windows)]
    #[test]
    fn test_port_matches_client_algorithm() {
        assert_eq!(get_port_for_session("default"), 50838);
        assert_eq!(get_port_for_session("my-session"), 63105);
        assert_eq!(get_port_for_session("work"), 51184);
        assert_eq!(get_port_for_session(""), 49152);
    }

    /// Guard against re-introducing `waitpid(-1)` in daemon code.
    ///
    /// Issue #1035: a SIGCHLD handler that called `waitpid(-1, WNOHANG)` was
    /// added in v0.22.3 to reap zombie Chrome processes. This races with
    /// Rust's `Child::try_wait()` / `Child::wait()` because `waitpid(-1)`
    /// reaps *any* child, stealing the exit status before Rust can collect
    /// it. The result is ECHILD errors in `BrowserManager::has_process_exited()`
    /// and `ChromeProcess::kill()`, which can leave the daemon in a broken
    /// state or cause hangs on certain Linux configurations.
    ///
    /// The fix uses the existing 500ms drain interval to call
    /// `has_process_exited()` (which delegates to `Child::try_wait()`)
    /// for targeted, race-free zombie detection.
    #[test]
    fn test_no_waitpid_minus_one_in_daemon() {
        let source = include_str!("daemon.rs");
        // Only check production code (everything before `#[cfg(test)]`)
        let production_code = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            !production_code.contains("waitpid(-1"),
            "daemon.rs production code must not call waitpid(-1, ...). \
             Use Child::try_wait() via has_process_exited() instead. \
             See issue #1035."
        );
    }

    /// Verify that `Child::try_wait()` correctly detects a crashed child
    /// without needing a global SIGCHLD handler or `waitpid(-1)`.
    /// This is what `has_process_exited()` uses in the fixed code.
    #[cfg(unix)]
    #[test]
    fn test_child_try_wait_detects_exit_without_sigchld_handler() {
        use std::process::{Command, Stdio};

        let mut child = Command::new("/bin/sh")
            .args(["-c", "exit 42"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("failed to spawn child");

        std::thread::sleep(std::time::Duration::from_millis(200));

        match child.try_wait() {
            Ok(Some(status)) => {
                assert!(
                    !status.success(),
                    "child exited with code 42, should not be success"
                );
            }
            Ok(None) => panic!("try_wait() returned None but child should have exited"),
            Err(e) => panic!("try_wait() should succeed without waitpid(-1): {}", e),
        }
    }

    /// Regression test for #1101: idle timeout must fire even while the
    /// drain interval ticks every 500 ms.  The bug was that `sleep_future`
    /// was created **inside** the loop, so each drain tick dropped the
    /// in-progress sleep and replaced it with a fresh one – the timer
    /// could never reach its deadline.
    #[tokio::test]
    async fn test_idle_timeout_fires_despite_drain_interval() {
        use tokio::sync::mpsc;

        let idle_timeout_ms: u64 = 1000;
        let mut drain_interval = tokio::time::interval(Duration::from_millis(500));
        drain_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let (_reset_tx, mut reset_rx) = mpsc::channel::<()>(64);

        let start = tokio::time::Instant::now();

        let exited = tokio::time::timeout(Duration::from_secs(5), async {
            let mut idle_sleep_pin = Some(Box::pin(tokio::time::sleep(Duration::from_millis(
                idle_timeout_ms,
            ))));

            loop {
                tokio::select! {
                    _ = drain_interval.tick() => {}
                    _ = async {
                        match idle_sleep_pin {
                            Some(ref mut s) => s.as_mut().await,
                            None => std::future::pending::<()>().await,
                        }
                    } => {
                        break;
                    }
                    _ = reset_rx.recv() => {
                        idle_sleep_pin = Some(Box::pin(
                            tokio::time::sleep(Duration::from_millis(idle_timeout_ms)),
                        ));
                        continue;
                    }
                }
            }
        })
        .await;

        let elapsed = start.elapsed();

        assert!(
            exited.is_ok(),
            "idle timeout never fired – loop ran for >5 s (bug #1101)"
        );
        assert!(
            elapsed < Duration::from_millis(idle_timeout_ms + 500),
            "idle timeout took too long: {:?} (expected ~{} ms)",
            elapsed,
            idle_timeout_ms,
        );
    }

    /// Verify that `ChromeProcess::has_exited()` (which uses `Child::try_wait()`)
    /// correctly detects a killed child, the same way the drain interval does
    /// in the fixed daemon code. This ensures crash detection works without
    /// a SIGCHLD handler.
    #[cfg(unix)]
    #[test]
    fn test_has_exited_detects_killed_process() {
        use std::process::{Command, Stdio};

        let mut child = Command::new("/bin/sh")
            .args(["-c", "sleep 60"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("failed to spawn child");

        // Process should be running
        match child.try_wait() {
            Ok(None) => {} // expected
            other => panic!("expected Ok(None) for running process, got {:?}", other),
        }

        // Kill it (simulates Chrome crash)
        child.kill().expect("failed to kill child");
        std::thread::sleep(std::time::Duration::from_millis(100));

        // try_wait should detect the exit
        match child.try_wait() {
            Ok(Some(_)) => {} // expected: detected the crash
            other => panic!(
                "expected Ok(Some(_)) after kill, got {:?}. \
                 Crash detection via try_wait() must work for the drain \
                 interval fix (issue #1035) to function correctly.",
                other
            ),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn daemon_serializes_two_clients_and_500_large_reads_without_starving_runtime() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::Arc;

        let running = Arc::new(AtomicBool::new(true));
        let heartbeat_count = Arc::new(AtomicUsize::new(0));
        let heartbeat_running = running.clone();
        let heartbeat_observations = heartbeat_count.clone();
        let heartbeat = tokio::spawn(async move {
            while heartbeat_running.load(Ordering::Relaxed) {
                heartbeat_observations.fetch_add(1, Ordering::Relaxed);
                tokio::task::yield_now().await;
            }
        });

        let client = |client_id: usize| async move {
            for ordinal in 0..250 {
                let response = serde_json::json!({
                    "success": true,
                    "clientId": client_id,
                    "ordinal": ordinal,
                    "data": "x".repeat(32 * 1024),
                });
                let serialized = serialize_daemon_response(response).await;
                assert!(serialized.starts_with("{\"clientId\":"));
                assert!(serialized.len() > 32 * 1024);
            }
        };
        tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(client(1), client(2));
        })
        .await
        .expect("two constrained-runtime clients must finish all 500 serializations");
        running.store(false, Ordering::Relaxed);
        heartbeat.await.unwrap();

        assert!(
            heartbeat_count.load(Ordering::Relaxed) > 100,
            "the two-worker runtime must continue scheduling unrelated work"
        );
    }
    #[test]
    fn browser_session_reaper_uses_service_reconcile_interval() {
        assert_eq!(browser_session_reap_interval_ms(None), 30_000);
        assert_eq!(browser_session_reap_interval_ms(Some(1_250)), 1_250);
        assert_eq!(browser_session_reap_interval_ms(Some(0)), 1);
    }

    #[test]
    fn view_focus_routes_only_manager_owned_browser_ids() {
        let mut state = agent_browser_service_model::BrowserSessionState::default();
        state.browsers.insert(
            "browser-work".to_string(),
            agent_browser_service_model::ManagedBrowserInstance {
                id: "browser-work".to_string(),
                profile_id: "work".to_string(),
                pid: 4242,
                cdp_endpoint: "ws://127.0.0.1:9422/devtools/browser/test".to_string(),
                desktop: None,
                active_session_ids: Vec::new(),
            },
        );
        let owned = serde_json::json!({
            "action": "view_focus",
            "browserId": "browser-work",
            "targetId": "target-1"
        });
        let foreign = serde_json::json!({
            "action": "view_focus",
            "browserId": "legacy-browser"
        });

        let routed = browser_session_focus_command(&owned, &state).unwrap();
        assert_eq!(routed["action"], "browser_session_focus");
        assert_eq!(routed["targetId"], "target-1");
        assert!(browser_session_focus_command(&foreign, &state).is_none());
    }
}

#[cfg(all(test, target_os = "linux"))]
include!("p237_dispatch_fixture.rs");
