use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use crate::process_identity::{RecordedProcessIdentity, VerifiedProcessTermination};

pub(crate) mod latency;
pub(crate) mod stable_time;

#[cfg(unix)]
use std::os::unix::net::UnixStream;

const DAEMON_AUTH_TOKEN_ENV: &str = "AGENT_BROWSER_DAEMON_AUTH_TOKEN";
const DAEMON_AUTH_FIELD: &str = "_agentBrowserAuthToken";
const DAEMON_START_TIMEOUT: Duration = Duration::from_secs(60);
/// Longest a client waits for one owner reply.
pub(crate) const REPLY_TIMEOUT: Duration = Duration::from_secs(300);
const DAEMON_START_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Read-only recovery entry when a stale runtime has no browser to transfer.
/// The preserve transaction, not local browser absence, decides later effects.
pub(crate) const RUNTIME_HANDOFF_RECOVERY_COMMAND: &str =
    "agent-browser install workstation --dry-run --runtime-replacement-policy preserve --json";

pub(crate) fn runtime_handoff_recovery_command() -> Option<&'static str> {
    cfg!(target_os = "linux").then_some(RUNTIME_HANDOFF_RECOVERY_COMMAND)
}

#[derive(Serialize)]
#[allow(dead_code)]
pub struct Request {
    pub id: String,
    pub action: String,
    #[serde(flatten)]
    pub extra: Value,
}

#[derive(Deserialize, Serialize, Default)]
pub struct Response {
    pub success: bool,
    pub data: Option<Value>,
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Daemon correlation and recourse must survive socket decoding for MCP clients.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Value>,
    #[serde(
        default,
        rename = "terminalOutcome",
        skip_serializing_if = "Option::is_none"
    )]
    pub terminal_outcome: Option<Value>,
    /// Private to the client and host. The client projects it before replying.
    #[serde(default, rename = "taskOperation", skip_serializing)]
    pub task_operation: Option<Value>,
}

#[allow(dead_code)]
pub enum Connection {
    #[cfg(unix)]
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl Read for Connection {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            #[cfg(unix)]
            Connection::Unix(s) => s.read(buf),
            Connection::Tcp(s) => s.read(buf),
        }
    }
}

impl Write for Connection {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            #[cfg(unix)]
            Connection::Unix(s) => s.write(buf),
            Connection::Tcp(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            #[cfg(unix)]
            Connection::Unix(s) => s.flush(),
            Connection::Tcp(s) => s.flush(),
        }
    }
}

impl Connection {
    pub fn set_read_timeout(&self, dur: Option<Duration>) -> std::io::Result<()> {
        match self {
            #[cfg(unix)]
            Connection::Unix(s) => s.set_read_timeout(dur),
            Connection::Tcp(s) => s.set_read_timeout(dur),
        }
    }

    pub fn set_write_timeout(&self, dur: Option<Duration>) -> std::io::Result<()> {
        match self {
            #[cfg(unix)]
            Connection::Unix(s) => s.set_write_timeout(dur),
            Connection::Tcp(s) => s.set_write_timeout(dur),
        }
    }
}

/// Get the base directory for socket/pid files.
/// Priority: explicit socket override > selected runtime host ingress >
/// XDG_RUNTIME_DIR > ~/.agent-browser > tmpdir.
pub fn get_socket_dir() -> PathBuf {
    // 1. Explicit override (ignore empty string)
    if let Ok(dir) = env::var("AGENT_BROWSER_SOCKET_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }

    // 2. Transactionally selected runtime host. Candidate observation uses
    // the explicit override above and therefore cannot route through itself.
    if crate::runtime_host::admission_enabled() {
        if let Some(dir) = crate::runtime_host_ingress::selected_socket_dir() {
            return dir;
        }
    }

    // 3. XDG_RUNTIME_DIR (Linux standard, ignore empty string)
    if let Ok(runtime_dir) = env::var("XDG_RUNTIME_DIR") {
        if !runtime_dir.is_empty() {
            return PathBuf::from(runtime_dir).join("agent-browser");
        }
    }

    // 4. Home directory fallback (like Docker Desktop's ~/.docker/run/)
    if let Some(home) = dirs::home_dir() {
        return home.join(".agent-browser");
    }

    // 5. Last resort: temp dir
    env::temp_dir().join("agent-browser")
}

#[cfg(unix)]
pub(crate) fn get_socket_path(session: &str) -> PathBuf {
    get_socket_dir().join(format!(
        "{}.sock",
        crate::runtime_host::endpoint_key(session)
    ))
}

fn get_pid_path(session: &str) -> PathBuf {
    get_socket_dir().join(format!(
        "{}.pid",
        crate::runtime_host::endpoint_key(session)
    ))
}

fn get_version_path(session: &str) -> PathBuf {
    get_socket_dir().join(format!(
        "{}.version",
        crate::runtime_host::endpoint_key(session)
    ))
}

fn get_executable_sha_path(session: &str) -> PathBuf {
    get_socket_dir().join(format!(
        "{}.sha256",
        crate::runtime_host::endpoint_key(session)
    ))
}

fn get_auth_token_path(session: &str) -> PathBuf {
    get_socket_dir().join(format!(
        "{}.token",
        crate::runtime_host::endpoint_key(session)
    ))
}

fn get_daemon_identity_path(session: &str) -> PathBuf {
    get_socket_dir().join(format!(
        "{}.identity.json",
        crate::runtime_host::endpoint_key(session)
    ))
}

fn set_private_file_permissions(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn set_private_dir_permissions(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn ensure_socket_dir_exists() -> Result<PathBuf, String> {
    let socket_dir = get_socket_dir();
    if !socket_dir.exists() {
        fs::create_dir_all(&socket_dir)
            .map_err(|e| format!("Failed to create socket directory: {}", e))?;
    }
    set_private_dir_permissions(&socket_dir)
        .map_err(|e| format!("Failed to secure socket directory: {}", e))?;
    Ok(socket_dir)
}

pub(crate) fn generate_daemon_auth_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|e| format!("Failed to generate auth token: {}", e))?;
    Ok(hex::encode(bytes))
}

pub(crate) fn write_daemon_auth_token(session: &str, token: &str) -> Result<(), String> {
    // Direct supervisor startup bypasses ensure_daemon, including after reboot
    // has removed the volatile socket directory. Secure it before writing auth.
    ensure_socket_dir_exists()?;
    let path = get_auth_token_path(session);
    fs::write(&path, token).map_err(|e| format!("Failed to write daemon auth token: {}", e))?;
    set_private_file_permissions(&path)
        .map_err(|e| format!("Failed to secure daemon auth token: {}", e))
}

pub fn write_daemon_process_identity(
    session: &str,
    identity: &RecordedProcessIdentity,
) -> Result<(), String> {
    let path = get_daemon_identity_path(session);
    let bytes = serde_json::to_vec(identity)
        .map_err(|error| format!("Failed to encode daemon process identity: {error}"))?;
    fs::write(&path, bytes)
        .map_err(|error| format!("Failed to write daemon process identity: {error}"))?;
    set_private_file_permissions(&path)
        .map_err(|error| format!("Failed to secure daemon process identity: {error}"))
}

pub fn load_daemon_process_identity(session: &str) -> Result<RecordedProcessIdentity, String> {
    let path = get_daemon_identity_path(session);
    let bytes = fs::read(&path)
        .map_err(|error| format!("daemon process identity is unavailable: {error}"))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| format!("daemon process identity is invalid: {error}"))
}

fn load_daemon_auth_token(session: &str) -> Result<String, String> {
    let path = get_auth_token_path(session);
    fs::read_to_string(&path)
        .map(|s| s.trim().to_string())
        .map_err(|e| format!("Failed to read daemon auth token: {}", e))
}

pub(crate) fn attach_daemon_auth_token(cmd: &Value, session: &str) -> Result<Value, String> {
    let token = load_daemon_auth_token(session)?;
    let mut authenticated = crate::runtime_host::attach_lane(cmd.clone(), session);
    if let Some(config) = cached_runtime_lane_config(session) {
        authenticated = crate::runtime_host::attach_lane_config(authenticated, &config);
    }
    let obj = authenticated
        .as_object_mut()
        .ok_or("Command payload must be a JSON object")?;
    obj.insert(DAEMON_AUTH_FIELD.to_string(), Value::String(token));
    obj.insert(
        crate::runtime_host::RECORD_PROTOCOL_FIELD.to_string(),
        Value::from(crate::runtime_host::RECORD_PROTOCOL_VERSION),
    );
    Ok(authenticated)
}

fn cleanup_endpoint_control_files(session: &str) {
    let pid_path = get_pid_path(session);
    let _ = fs::remove_file(&pid_path);
    let version_path = get_version_path(session);
    let _ = fs::remove_file(&version_path);
    let executable_sha_path = get_executable_sha_path(session);
    let _ = fs::remove_file(&executable_sha_path);
    let token_path = get_auth_token_path(session);
    let _ = fs::remove_file(&token_path);
    let identity_path = get_daemon_identity_path(session);
    let _ = fs::remove_file(&identity_path);
    #[cfg(unix)]
    {
        let socket_path = get_socket_path(session);
        let _ = fs::remove_file(&socket_path);
    }

    #[cfg(windows)]
    {
        let port_path = get_port_path(session);
        let _ = fs::remove_file(&port_path);
    }
}

/// Clean up stale metadata owned by a logical session.
///
/// Under runtime-host admission, named sessions are lanes. Their lifecycle
/// must never delete the shared host's identity, authentication, executable,
/// or socket records.
pub fn cleanup_stale_files(session: &str) {
    let stream_path = get_socket_dir().join(format!("{}.stream", session));
    let _ = fs::remove_file(&stream_path);

    if crate::runtime_host::admission_enabled()
        && session != crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY
    {
        return;
    }
    cleanup_endpoint_control_files(session);
}

fn prepare_unreachable_endpoint_for_launch(session: &str) -> Result<(), String> {
    if !crate::runtime_host::admission_enabled() {
        cleanup_stale_files(session);
        return Ok(());
    }

    let identity_path = get_daemon_identity_path(session);
    if identity_path.is_file() {
        let identity = load_daemon_process_identity(session)?;
        if VerifiedProcessTermination::open(&identity)?.is_some() {
            return Err(format!(
                "Runtime host process {} is still live but its endpoint is unreachable; preserving shared host metadata and refusing a duplicate host",
                identity.pid
            ));
        }
        cleanup_endpoint_control_files(crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY);
        cleanup_stale_files(session);
        return Ok(());
    }

    let endpoint = crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY;
    let socket_dir = get_socket_dir();
    let incomplete_control_metadata = ["pid", "version", "sha256", "token"]
        .iter()
        .any(|suffix| socket_dir.join(format!("{endpoint}.{suffix}")).exists());
    #[cfg(unix)]
    let incomplete_control_metadata =
        incomplete_control_metadata || socket_dir.join(format!("{endpoint}.sock")).exists();
    #[cfg(windows)]
    let incomplete_control_metadata =
        incomplete_control_metadata || socket_dir.join(format!("{endpoint}.port")).exists();
    if incomplete_control_metadata {
        return Err(
            "Runtime host endpoint metadata is incomplete; preserving evidence and refusing a duplicate host"
                .to_string(),
        );
    }

    cleanup_stale_files(session);
    Ok(())
}

#[cfg(windows)]
fn get_port_path(session: &str) -> PathBuf {
    get_socket_dir().join(format!(
        "{}.port",
        crate::runtime_host::endpoint_key(session)
    ))
}

#[cfg(windows)]
pub fn get_port_for_session(session: &str) -> u16 {
    let mut hash: i32 = 0;
    for c in session.chars() {
        hash = ((hash << 5).wrapping_sub(hash)).wrapping_add(c as i32);
    }
    // Correct logic: first take absolute modulo, then cast to u16
    // Using unsigned_abs() to safely handle i32::MIN
    49152 + ((hash.unsigned_abs() as u32 % 16383) as u16)
}

/// Read the actual daemon port from the `.port` file written by the daemon.
/// Falls back to the hash-derived port if the file does not exist or is
/// unreadable (e.g. daemon has not started yet).
#[cfg(windows)]
pub fn resolve_port(session: &str) -> u16 {
    let port_path = get_port_path(session);
    fs::read_to_string(&port_path)
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .unwrap_or_else(|| get_port_for_session(session))
}

pub fn daemon_ready(session: &str) -> bool {
    #[cfg(unix)]
    {
        let socket_path = get_socket_path(session);
        UnixStream::connect(&socket_path).is_ok()
    }
    #[cfg(windows)]
    {
        let port = resolve_port(session);
        TcpStream::connect_timeout(
            &format!("127.0.0.1:{}", port).parse().unwrap(),
            Duration::from_millis(50),
        )
        .is_ok()
    }
}

/// Probe a named route through the transactionally selected runtime-host
/// ingress even while normal lane admission is temporarily drained.
///
/// Upgrade census runs with host admission disabled so no new work enters the
/// old generation. That must not make a reachable selected single host look
/// like an unreachable legacy per-session daemon.
pub(crate) fn daemon_ready_through_selected_ingress(session: &str) -> bool {
    let Some(socket_dir) = crate::runtime_host_ingress::selected_socket_dir() else {
        return daemon_ready(session);
    };

    #[cfg(unix)]
    {
        UnixStream::connect(socket_dir.join(format!(
            "{}.sock",
            crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY
        )))
        .is_ok()
    }
    #[cfg(windows)]
    {
        let port_path = socket_dir.join(format!(
            "{}.port",
            crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY
        ));
        fs::read_to_string(port_path)
            .ok()
            .and_then(|port| port.trim().parse::<u16>().ok())
            .and_then(|port| format!("127.0.0.1:{port}").parse().ok())
            .is_some_and(|address| {
                TcpStream::connect_timeout(&address, Duration::from_millis(50)).is_ok()
            })
    }
}

pub(crate) fn daemon_startup_ready(session: &str) -> bool {
    daemon_ready(session)
        && (!crate::runtime_host::admission_enabled()
            || get_socket_dir().join(format!("{session}.stream")).is_file())
}

/// Result of ensure_daemon indicating whether a new daemon was started
pub struct DaemonResult {
    /// True if we connected to an existing daemon, false if we started a new one
    pub already_running: bool,
}

fn reachable_daemon_result(session: &str) -> DaemonResult {
    let lane_exists = get_socket_dir().join(format!("{session}.stream")).is_file();
    DaemonResult {
        already_running: !crate::runtime_host::admission_enabled() || lane_exists,
    }
}

/// Options forwarded to the daemon process as environment variables.
/// Note: `confirm_interactive` is intentionally absent -- it is a CLI-side
/// UX concern (prompting the user on stdin) and not a daemon configuration.
/// The daemon only needs `confirm_actions` to gate action categories.
pub struct DaemonOptions<'a> {
    pub headed: bool,
    pub debug: bool,
    pub leave_open: bool,
    pub executable_path: Option<&'a str>,
    pub executable_path_source: Option<&'a str>,
    pub extensions: &'a [String],
    pub args: Option<&'a str>,
    pub user_agent: Option<&'a str>,
    pub runtime_profile: Option<&'a str>,
    pub proxy: Option<&'a str>,
    pub proxy_bypass: Option<&'a str>,
    pub proxy_username: Option<&'a str>,
    pub proxy_password: Option<&'a str>,
    pub ignore_https_errors: bool,
    pub allow_file_access: bool,
    pub profile: Option<&'a str>,
    pub state: Option<&'a str>,
    pub provider: Option<&'a str>,
    pub device: Option<&'a str>,
    pub session_name: Option<&'a str>,
    pub download_path: Option<&'a str>,
    pub allowed_domains: Option<&'a [String]>,
    pub action_policy: Option<&'a str>,
    pub confirm_actions: Option<&'a str>,
    pub engine: Option<&'a str>,
    pub use_real_keychain: bool,
    pub keychain_password: Option<&'a str>,
    pub auto_connect: bool,
    pub idle_timeout: Option<&'a str>,
    pub service_reconcile_interval_ms: Option<u64>,
    pub service_job_timeout_ms: Option<u64>,
    pub service_monitor_interval_ms: Option<u64>,
    pub service_recovery_retry_budget: u64,
    pub service_recovery_base_backoff_ms: u64,
    pub service_recovery_max_backoff_ms: u64,
    pub service_recovery_retry_budget_source: &'a str,
    pub service_recovery_base_backoff_ms_source: &'a str,
    pub service_recovery_max_backoff_ms_source: &'a str,
    pub default_timeout: Option<u64>,
    pub cdp: Option<&'a str>,
    pub runtime_attach_managed: bool,
    pub no_auto_dialog: bool,
    /// Permit only `handoff prepare` to reach an authenticated daemon whose
    /// executable metadata differs from the current client.
    pub allow_stale_daemon_handoff: bool,
}

impl<'a> DaemonOptions<'a> {
    /// Shared CLI/MCP configuration projection. Callers supply observed attachment
    /// and parsed credentials separately so transport setup does not invent them.
    pub(crate) fn from_flags(flags: &'a crate::flags::Flags) -> Self {
        Self {
            headed: flags.headed,
            debug: flags.debug,
            leave_open: flags.leave_open,
            executable_path: flags.executable_path.as_deref(),
            executable_path_source: flags.executable_path_source.as_deref(),
            extensions: &flags.extensions,
            args: flags.args.as_deref(),
            user_agent: flags.user_agent.as_deref(),
            runtime_profile: flags.runtime_profile.as_deref(),
            proxy: flags.proxy.as_deref(),
            proxy_bypass: flags.proxy_bypass.as_deref(),
            proxy_username: None,
            proxy_password: None,
            ignore_https_errors: flags.ignore_https_errors,
            allow_file_access: flags.allow_file_access,
            profile: flags.profile.as_deref(),
            state: flags.state.as_deref(),
            provider: flags.provider.as_deref(),
            device: flags.device.as_deref(),
            session_name: flags.session_name.as_deref(),
            download_path: flags.download_path.as_deref(),
            allowed_domains: flags.allowed_domains.as_deref(),
            action_policy: flags.action_policy.as_deref(),
            confirm_actions: flags.confirm_actions.as_deref(),
            engine: flags.engine.as_deref(),
            use_real_keychain: false,
            keychain_password: None,
            auto_connect: flags.auto_connect,
            idle_timeout: flags.idle_timeout.as_deref(),
            service_reconcile_interval_ms: flags.service_reconcile_interval_ms,
            service_job_timeout_ms: flags.service_job_timeout_ms,
            service_monitor_interval_ms: flags.service_monitor_interval_ms,
            service_recovery_retry_budget: flags.service_recovery_retry_budget,
            service_recovery_base_backoff_ms: flags.service_recovery_base_backoff_ms,
            service_recovery_max_backoff_ms: flags.service_recovery_max_backoff_ms,
            service_recovery_retry_budget_source: flags
                .service_recovery_retry_budget_source
                .as_str(),
            service_recovery_base_backoff_ms_source: flags
                .service_recovery_base_backoff_ms_source
                .as_str(),
            service_recovery_max_backoff_ms_source: flags
                .service_recovery_max_backoff_ms_source
                .as_str(),
            default_timeout: flags.default_timeout,
            cdp: flags.cdp.as_deref(),
            runtime_attach_managed: false,
            no_auto_dialog: flags.no_auto_dialog,
            allow_stale_daemon_handoff: false,
        }
    }
}

fn runtime_lane_configs() -> &'static Mutex<BTreeMap<String, crate::runtime_host::RuntimeLaneConfig>>
{
    static CONFIGS: OnceLock<Mutex<BTreeMap<String, crate::runtime_host::RuntimeLaneConfig>>> =
        OnceLock::new();
    CONFIGS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn cache_runtime_lane_config(session: &str, opts: &DaemonOptions<'_>) {
    if !crate::runtime_host::admission_enabled() {
        return;
    }
    let stream_port = env::var("AGENT_BROWSER_STREAM_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|port| *port > 0);
    let config = crate::runtime_host::RuntimeLaneConfig {
        runtime_profile: opts.runtime_profile.map(str::to_string),
        profile: opts.profile.map(str::to_string),
        session_name: opts.session_name.map(str::to_string),
        allowed_domains: opts.allowed_domains.map(|domains| domains.join(",")),
        action_policy: opts.action_policy.map(str::to_string),
        confirm_actions: opts.confirm_actions.map(str::to_string),
        no_auto_dialog: opts.no_auto_dialog,
        engine: opts.engine.map(str::to_string),
        default_timeout_ms: opts.default_timeout,
        stream_port,
        service_reconcile_interval_ms: opts.service_reconcile_interval_ms,
        service_job_timeout_ms: opts.service_job_timeout_ms,
        service_monitor_interval_ms: opts.service_monitor_interval_ms,
        recovery_retry_budget: opts.service_recovery_retry_budget,
        recovery_base_backoff_ms: opts.service_recovery_base_backoff_ms,
        recovery_max_backoff_ms: opts.service_recovery_max_backoff_ms,
        recovery_retry_budget_source: opts.service_recovery_retry_budget_source.to_string(),
        recovery_base_backoff_ms_source: opts.service_recovery_base_backoff_ms_source.to_string(),
        recovery_max_backoff_ms_source: opts.service_recovery_max_backoff_ms_source.to_string(),
    };
    if let Ok(mut configs) = runtime_lane_configs().lock() {
        configs.insert(session.to_string(), config);
    }
}

fn cached_runtime_lane_config(session: &str) -> Option<crate::runtime_host::RuntimeLaneConfig> {
    runtime_lane_configs().lock().ok()?.get(session).cloned()
}

pub(crate) fn register_runtime_lane_config(
    session: &str,
    config: crate::runtime_host::RuntimeLaneConfig,
) {
    if let Ok(mut configs) = runtime_lane_configs().lock() {
        configs.insert(session.to_string(), config);
    }
}

fn apply_runtime_host_env(cmd: &mut Command, session: &str, opts: &DaemonOptions) {
    cmd.env(crate::runtime_host::RUNTIME_HOST_PROCESS_ENV, "1")
        .env(crate::runtime_host::RUNTIME_HOST_ENV, "1")
        .env("AGENT_BROWSER_SOCKET_DIR", get_socket_dir())
        .env("AGENT_BROWSER_SESSION", session);

    if opts.headed {
        cmd.env("AGENT_BROWSER_HEADED", "1");
    }
    if opts.debug {
        cmd.env("AGENT_BROWSER_DEBUG", "1");
    }
    if opts.leave_open {
        cmd.env("AGENT_BROWSER_LEAVE_OPEN", "1");
    }
    if let Some(path) = opts.executable_path {
        cmd.env("AGENT_BROWSER_EXECUTABLE_PATH", path);
    }
    if let Some(source) = opts.executable_path_source {
        cmd.env("AGENT_BROWSER_EXECUTABLE_PATH_SOURCE", source);
    }
    if !opts.extensions.is_empty() {
        cmd.env("AGENT_BROWSER_EXTENSIONS", opts.extensions.join(","));
    }
    if let Some(a) = opts.args {
        cmd.env("AGENT_BROWSER_ARGS", a);
    }
    if let Some(ua) = opts.user_agent {
        cmd.env("AGENT_BROWSER_USER_AGENT", ua);
    }
    if let Some(runtime_profile) = opts.runtime_profile {
        cmd.env("AGENT_BROWSER_RUNTIME_PROFILE", runtime_profile);
    }
    if let Some(p) = opts.proxy {
        cmd.env("AGENT_BROWSER_PROXY", p);
    }
    if let Some(pb) = opts.proxy_bypass {
        cmd.env("AGENT_BROWSER_PROXY_BYPASS", pb);
    }
    if let Some(pu) = opts.proxy_username {
        cmd.env("AGENT_BROWSER_PROXY_USERNAME", pu);
    }
    if let Some(pp) = opts.proxy_password {
        cmd.env("AGENT_BROWSER_PROXY_PASSWORD", pp);
    }
    if opts.ignore_https_errors {
        cmd.env("AGENT_BROWSER_IGNORE_HTTPS_ERRORS", "1");
    }
    if opts.allow_file_access {
        cmd.env("AGENT_BROWSER_ALLOW_FILE_ACCESS", "1");
    }
    if let Some(prof) = opts.profile {
        cmd.env("AGENT_BROWSER_PROFILE", prof);
    }
    if let Some(st) = opts.state {
        cmd.env("AGENT_BROWSER_STATE", st);
    }
    if let Some(p) = opts.provider {
        cmd.env("AGENT_BROWSER_PROVIDER", p);
    }
    if let Some(d) = opts.device {
        cmd.env("AGENT_BROWSER_IOS_DEVICE", d);
    }
    if let Some(sn) = opts.session_name {
        cmd.env("AGENT_BROWSER_SESSION_NAME", sn);
    }
    if let Some(dp) = opts.download_path {
        cmd.env("AGENT_BROWSER_DOWNLOAD_PATH", dp);
    }
    if let Some(ad) = opts.allowed_domains {
        cmd.env("AGENT_BROWSER_ALLOWED_DOMAINS", ad.join(","));
    }
    if let Some(ap) = opts.action_policy {
        cmd.env("AGENT_BROWSER_ACTION_POLICY", ap);
    }
    if let Some(ca) = opts.confirm_actions {
        cmd.env("AGENT_BROWSER_CONFIRM_ACTIONS", ca);
    }
    if let Some(engine) = opts.engine {
        cmd.env("AGENT_BROWSER_ENGINE", engine);
    }
    if opts.use_real_keychain {
        cmd.env("AGENT_BROWSER_USE_REAL_KEYCHAIN", "1");
    }
    if let Some(password) = opts.keychain_password {
        cmd.env("AGENT_BROWSER_KEYCHAIN_PASSWORD", password);
    }
    if opts.auto_connect {
        cmd.env("AGENT_BROWSER_AUTO_CONNECT", "1");
    }
    if let Some(idle) = opts.idle_timeout {
        cmd.env("AGENT_BROWSER_IDLE_TIMEOUT_MS", idle);
    }
    if let Some(ms) = opts.service_reconcile_interval_ms {
        cmd.env(
            "AGENT_BROWSER_SERVICE_RECONCILE_INTERVAL_MS",
            ms.to_string(),
        );
    }
    if let Some(ms) = opts.service_job_timeout_ms {
        cmd.env("AGENT_BROWSER_SERVICE_JOB_TIMEOUT_MS", ms.to_string());
    }
    if let Some(ms) = opts.service_monitor_interval_ms {
        cmd.env("AGENT_BROWSER_SERVICE_MONITOR_INTERVAL_MS", ms.to_string());
    }
    cmd.env(
        "AGENT_BROWSER_SERVICE_RECOVERY_RETRY_BUDGET",
        opts.service_recovery_retry_budget.to_string(),
    );
    cmd.env(
        "AGENT_BROWSER_SERVICE_RECOVERY_BASE_BACKOFF_MS",
        opts.service_recovery_base_backoff_ms.to_string(),
    );
    cmd.env(
        "AGENT_BROWSER_SERVICE_RECOVERY_MAX_BACKOFF_MS",
        opts.service_recovery_max_backoff_ms.to_string(),
    );
    cmd.env(
        "AGENT_BROWSER_SERVICE_RECOVERY_RETRY_BUDGET_SOURCE",
        opts.service_recovery_retry_budget_source,
    );
    cmd.env(
        "AGENT_BROWSER_SERVICE_RECOVERY_BASE_BACKOFF_MS_SOURCE",
        opts.service_recovery_base_backoff_ms_source,
    );
    cmd.env(
        "AGENT_BROWSER_SERVICE_RECOVERY_MAX_BACKOFF_MS_SOURCE",
        opts.service_recovery_max_backoff_ms_source,
    );
    if let Some(timeout) = opts.default_timeout {
        cmd.env("AGENT_BROWSER_DEFAULT_TIMEOUT", timeout.to_string());
    }
    if let Some(cdp) = opts.cdp {
        cmd.env("AGENT_BROWSER_CDP", cdp);
    }
    if opts.runtime_attach_managed {
        cmd.env("AGENT_BROWSER_RUNTIME_ATTACH_MANAGED", "1");
    }
    if opts.no_auto_dialog {
        cmd.env("AGENT_BROWSER_NO_AUTO_DIALOG", "1");
    }

    for key in [
        "AGENT_BROWSER_REMOTE_VIEW_PROVIDER",
        "AGENT_BROWSER_REMOTE_VIEW_URL",
        "AGENT_BROWSER_REMOTE_VIEW_FRAME_URL",
        "AGENT_BROWSER_REMOTE_VIEW_EXTERNAL_URL",
        "AGENT_BROWSER_REMOTE_VIEW_ROUTE_ID",
        "AGENT_BROWSER_GUACAMOLE_CONNECTION_ID",
        "AGENT_BROWSER_GUACAMOLE_CONNECTION_NAME",
        "AGENT_BROWSER_REMOTE_CONTROL_INPUT_PROVIDER",
        "AGENT_BROWSER_REMOTE_HEADED_DISPLAY",
    ] {
        if let Ok(value) = env::var(key) {
            if !value.is_empty() {
                cmd.env(key, value);
            }
        }
    }
}

/// Check if the running daemon's version matches this CLI binary.
/// Returns false when the version file is missing — an unversioned daemon
/// is most likely a stale leftover from before version tracking was added
/// (or from the Node.js era), and silently reusing it is the exact bug
/// this check exists to prevent. The one-time cost of an unnecessary
/// restart on the first upgrade is preferable to silent failures.
fn daemon_version_matches(session: &str) -> bool {
    let version_path = get_version_path(session);
    match fs::read_to_string(&version_path) {
        Ok(v) => v.trim() == env!("CARGO_PKG_VERSION"),
        Err(_) => false,
    }
}

fn file_sha256(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    Ok(format!("{:x}", hasher.finalize()))
}

fn current_executable_sha256() -> Result<String, String> {
    let path =
        env::current_exe().map_err(|e| format!("Failed to resolve current executable: {}", e))?;
    file_sha256(&path)
}

#[cfg(target_os = "linux")]
fn daemon_process_uses_executable(
    pid_path: &Path,
    current_executable: &Path,
    proc_root: &Path,
) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;

    let pid = fs::read_to_string(pid_path).ok()?;
    let pid = pid.trim().parse::<u32>().ok()?;
    if pid == 0 {
        return None;
    }
    let current_metadata = fs::metadata(current_executable).ok()?;
    let daemon_metadata = fs::metadata(proc_root.join(pid.to_string()).join("exe")).ok()?;
    Some(
        current_metadata.dev() == daemon_metadata.dev()
            && current_metadata.ino() == daemon_metadata.ino(),
    )
}

#[cfg(target_os = "linux")]
fn running_daemon_uses_current_executable(session: &str) -> Option<bool> {
    let current_executable = env::current_exe().ok()?;
    daemon_process_uses_executable(
        &get_pid_path(session),
        &current_executable,
        Path::new("/proc"),
    )
}

#[cfg(not(target_os = "linux"))]
fn running_daemon_uses_current_executable(_session: &str) -> Option<bool> {
    None
}

fn allow_legacy_daemon_sha_reuse() -> bool {
    matches!(
        env::var("AGENT_BROWSER_ALLOW_LEGACY_DAEMON_SHA_REUSE")
            .unwrap_or_default()
            .as_str(),
        "1" | "true" | "TRUE" | "yes" | "YES"
    )
}

fn daemon_executable_sha_matches(session: &str, expected_sha256: &str) -> bool {
    let sha_path = get_executable_sha_path(session);
    match fs::read_to_string(&sha_path) {
        Ok(value) => {
            let value = value.trim();
            value == expected_sha256 || daemon_executable_sha_pending_within_grace(&sha_path, value)
        }
        Err(_) => allow_legacy_daemon_sha_reuse(),
    }
}

fn daemon_executable_sha_pending_within_grace(path: &Path, value: &str) -> bool {
    if value != "pending" {
        return false;
    }
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|elapsed| elapsed < Duration::from_secs(60))
}

fn daemon_auth_token_available(session: &str) -> bool {
    load_daemon_auth_token(session)
        .map(|token| !token.is_empty())
        .unwrap_or(false)
}

/// The kernel owns this admission for the lifetime of this non-inherited file
/// handle. The permanent inode is never removed, including after owner death.
pub(crate) struct DaemonStartupLock {
    _file: fs::File,
}

/// Legacy markers are evidence only. A positively absent PID permits current
/// v2 writers to proceed without changing legacy bytes. A live/unqualified
/// marker defers only cold startup, not verified reuse or independent reads.
/// Uncontrolled mixed-generation cold writers do not share this protocol.
fn qualify_legacy_startup_marker(path: &Path) -> Result<(), String> {
    let unqualified = |cause: &str| {
        format!("runtime_host_legacy_startup_owner_unqualified:{cause}; retain the marker and inspect the selected-runtime preserve transaction before retrying cold startup")
    };
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(unqualified("legacy marker is not a regular file")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(unqualified("legacy marker metadata unavailable")),
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => {
            return Err(unqualified(
                "legacy marker cannot be read as a regular owner record",
            ))
        }
    };
    let original = file
        .metadata()
        .map_err(|_| unqualified("legacy marker metadata unavailable"))?;
    if !original.is_file() {
        return Err(unqualified("legacy marker is not a regular file"));
    }
    let mut token = String::new();
    (&file)
        .take(129)
        .read_to_string(&mut token)
        .map_err(|_| unqualified("legacy marker is unreadable or malformed"))?;
    if token.len() > 128 {
        return Err(unqualified(
            "legacy marker exceeds its bounded owner format",
        ));
    }
    let (pid, stamp) = token
        .trim()
        .split_once(':')
        .ok_or_else(|| unqualified("legacy marker has no original PID"))?;
    let pid = pid
        .parse::<u32>()
        .ok()
        .filter(|pid| *pid != 0)
        .ok_or_else(|| unqualified("legacy marker PID is invalid"))?;
    // The old timestamp is format only, never age or ownership evidence.
    if stamp.is_empty() || !stamp.bytes().all(|value| value.is_ascii_digit()) {
        return Err(unqualified("legacy marker format is unqualified"));
    }
    let observation = crate::process_identity::observe_process(pid);
    // Observe the current name again: a concurrent legacy publication is not
    // proof of the owner we just inspected. This does not claim exclusion of
    // future old-version writers, which never participate in the v2 lock.
    let current = match fs::symlink_metadata(path) {
        Ok(current) => current,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(unqualified("legacy marker name cannot be revalidated")),
    };
    if !current.is_file() {
        return Err(unqualified("legacy marker name changed during inspection"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (original.dev(), original.ino()) != (current.dev(), current.ino()) {
            return Err(unqualified(
                "legacy marker identity changed during inspection",
            ));
        }
    }
    match observation {
        crate::process_identity::ProcessObservation::Missing => Ok(()),
        crate::process_identity::ProcessObservation::Observed(_) => Err("runtime_host_legacy_startup_owner_live:legacy marker names a currently live PID; retain the marker and inspect the selected-runtime preserve transaction before retrying cold startup".to_string()),
        crate::process_identity::ProcessObservation::Failed { .. } =>
            Err(unqualified("original legacy PID observation is unavailable")),
    }
}

fn acquire_runtime_host_startup_lock(session: &str) -> Result<Option<DaemonStartupLock>, String> {
    if !crate::runtime_host::admission_enabled() {
        return Ok(None);
    }
    let socket_dir = ensure_socket_dir_exists()?;
    let endpoint = crate::runtime_host::endpoint_key(session);
    let file = open_runtime_host_startup_guard(&socket_dir, endpoint)?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => {
                qualify_legacy_startup_marker(
                    &socket_dir.join(format!("{endpoint}.startup.lock")),
                )?;
                return Ok(Some(DaemonStartupLock { _file: file }));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                // This is an ordinary bounded OS wait, never ownership expiry.
                if started.elapsed() >= DAEMON_START_TIMEOUT {
                    return Err("runtime_host_startup_guard_busy:another current startup writer still holds kernel admission; inspect the original startup or selected-runtime preserve transaction; verified warm tasks remain independent".to_string());
                }
                thread::sleep(DAEMON_START_POLL_INTERVAL);
            }
            Err(std::fs::TryLockError::Error(error)) => {
                return Err(format!(
                    "runtime_host_startup_guard_unavailable:kernel locking failed: {error}"
                ))
            }
        }
    }
}

/// Use the same cold-start inode as ordinary callers without interpreting
/// legacy marker contents as authority over the terminal operation.
#[cfg(target_os = "linux")]
pub(crate) fn acquire_terminal_startup_guard(
    socket_dir: &Path,
) -> Result<DaemonStartupLock, String> {
    let file = open_runtime_host_startup_guard(
        socket_dir,
        crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY,
    )?;
    file.try_lock()
        .map_err(|e| format!("terminal_shutdown_runtime_start_admission_busy:{e}"))?;
    Ok(DaemonStartupLock { _file: file })
}

fn open_runtime_host_startup_guard(socket_dir: &Path, endpoint: &str) -> Result<fs::File, String> {
    let path = socket_dir.join(format!("{endpoint}.startup.v2.lock"));
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = options.open(&path).map_err(|error| {
        format!(
            "runtime_host_startup_guard_unavailable:cannot open the private kernel guard: {error}"
        )
    })?;
    if !file
        .metadata()
        .map_err(|error| {
            format!(
        "runtime_host_startup_guard_unavailable:cannot inspect the open kernel guard: {error}"
    )
        })?
        .is_file()
    {
        return Err(
            "runtime_host_startup_guard_unavailable:kernel guard is not a regular file".into(),
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|error| {
                format!(
            "runtime_host_startup_guard_unavailable:cannot secure the open kernel guard: {error}"
        )
            })?;
    }
    Ok(file)
}

fn require_runtime_host_admission_for_launch() -> Result<(), String> {
    if crate::runtime_host::admission_enabled() {
        return Ok(());
    }
    Err(
        "runtime_host_admission_required: new legacy per-session daemon creation is retired; run `agent-browser install workstation --apply --json` to select the single runtime host"
            .to_string(),
    )
}

fn unsafe_claim_any_allows_daemon_reuse(auth_token_available: bool) -> bool {
    auth_token_available
        && matches!(
            crate::native::service_lease_mode::profile_lease_mode_from_env(),
            Ok(crate::native::service_lease_mode::ProfileLeaseMode::UnsafeClaimAny)
        )
}

/// Give a retained host a bounded opportunity to finish publishing its endpoint.
/// A supervisor restart may expose metadata before the socket and token are ready.
fn wait_for_runtime_host_publication(session: &str, timeout: Duration) {
    if !crate::runtime_host::admission_enabled() {
        return;
    }
    let endpoint = crate::runtime_host::RUNTIME_HOST_ENDPOINT_KEY;
    let socket_dir = get_socket_dir();
    if !["pid", "version", "sha256", "token", "identity.json"]
        .iter()
        .any(|suffix| socket_dir.join(format!("{endpoint}.{suffix}")).exists())
    {
        return;
    }
    let started = Instant::now();
    while started.elapsed() < timeout {
        if daemon_ready(session) && daemon_auth_token_available(session) {
            break;
        }
        thread::sleep(DAEMON_START_POLL_INTERVAL);
    }
}

fn existing_daemon_is_ready_with(
    shared_runtime_host: bool,
    mut reachable: impl FnMut() -> bool,
    settle_legacy_shutdown: impl FnOnce(),
) -> bool {
    if !reachable() {
        return false;
    }
    // Only legacy per-session daemons exit after a lane's 100ms close grace.
    // Shared hosts retain future lanes, so warm reuse needs no timed settle.
    if !shared_runtime_host {
        settle_legacy_shutdown();
    }
    reachable()
}

/// Reuse a reachable compatible owner without joining unrelated startup work.
/// No compatibility or authentication decision is cached between commands.
fn reuse_existing_daemon(
    session: &str,
    opts: &DaemonOptions,
) -> Result<Option<DaemonResult>, String> {
    if existing_daemon_is_ready_with(
        crate::runtime_host::admission_enabled(),
        || daemon_ready(session),
        || thread::sleep(Duration::from_millis(150)),
    ) {
        // Reuse retains the executable, version and authentication checks.
        // An incompatible owner still requires explicit handoff or recovery.
        let sha_matches = if running_daemon_uses_current_executable(session) == Some(true) {
            true
        } else {
            current_executable_sha256()
                .ok()
                .as_deref()
                .map(|sha| daemon_executable_sha_matches(session, sha))
                .unwrap_or(true)
        };
        let version_matches = daemon_version_matches(session);
        let auth_token_available = daemon_auth_token_available(session);
        if unsafe_claim_any_allows_daemon_reuse(auth_token_available) {
            return Ok(Some(reachable_daemon_result(session)));
        }
        if opts.allow_stale_daemon_handoff && auth_token_available {
            return Ok(Some(reachable_daemon_result(session)));
        }
        if opts.allow_stale_daemon_handoff && !auth_token_available {
            return Err(format!(
                    "Cannot prepare executable handoff for session '{}': daemon authentication metadata is unavailable",
                    session
                ));
        }
        if !auth_token_available {
            return Err(format!(
                    "Cannot refresh daemon session '{}': daemon authentication metadata is unavailable, so active browser ownership cannot be handed off safely",
                    session
                ));
        }
        if !version_matches || !sha_matches {
            let browserless_recovery = runtime_handoff_recovery_command()
                    .map(|command| format!("run `{command}` and follow the returned transaction plan before retrying"))
                    .unwrap_or_else(|| "automatic runtime replacement is unavailable on this platform; retain the runtime for operator-directed replacement".to_string());
            return Err(format!(
                    "Cannot refresh stale daemon session '{session}' implicitly. Run `agent-browser --session {session} handoff prepare`. If prepared=true, attach its candidate session and finalize the old owner only after candidate commit. If prepared=false and browserPresent=false, no browser transfer candidate exists: {browserless_recovery}. Retain profile data and unresolved effect custody."
                ));
        } else {
            return Ok(Some(reachable_daemon_result(session)));
        }
    }
    Ok(None)
}

pub fn ensure_daemon(session: &str, opts: &DaemonOptions) -> Result<DaemonResult, String> {
    ensure_daemon_with_latency(session, opts).0
}

/// Return optional phase evidence separately from the operation result, including
/// failure paths. Consumers must retain its uncertainty and delivery semantics.
pub(crate) fn ensure_daemon_with_latency(
    session: &str,
    opts: &DaemonOptions,
) -> (Result<DaemonResult, String>, Vec<Value>) {
    let readiness = latency::PhaseCapture::start("readiness");
    let mut samples = Vec::new();
    let result = ensure_daemon_inner(session, opts, &mut samples);
    latency::finish(
        readiness,
        "ensure runtime owner transport readiness including cold startup when required",
        &mut samples,
    );
    (result, samples)
}

fn ensure_daemon_inner(
    session: &str,
    opts: &DaemonOptions,
    samples: &mut Vec<Value>,
) -> Result<DaemonResult, String> {
    cache_runtime_lane_config(session, opts);
    wait_for_runtime_host_publication(session, Duration::from_secs(5));
    if let Some(existing) = reuse_existing_daemon(session, opts)? {
        return Ok(existing);
    }
    // Only new-host demand joins startup admission. Recheck after the lock:
    // another caller may have published a compatible owner while we waited.
    let admission = latency::PhaseCapture::start("startup_lock");
    let lock = acquire_runtime_host_startup_lock(session);
    latency::finish(admission, "runtime host startup lock acquisition", samples);
    let _startup_lock = lock?;
    if let Some(existing) = reuse_existing_daemon(session, opts)? {
        return Ok(existing);
    }

    require_runtime_host_admission_for_launch()?;

    // Remove only identity-proven stale host metadata. A temporarily
    // unreachable live host must never be replaced by a duplicate process.
    prepare_unreachable_endpoint_for_launch(session)?;

    // Ensure socket directory exists
    let socket_dir = ensure_socket_dir_exists()?;

    // Pre-flight check: Validate socket path length (Unix limit is 104 bytes including null terminator)
    #[cfg(unix)]
    {
        let socket_path = get_socket_path(session);
        let path_len = socket_path.as_os_str().len();
        if path_len > 103 {
            return Err(format!(
                "Session name '{}' is too long. Socket path would be {} bytes (max 103).\n\
                 Use a shorter session name or set AGENT_BROWSER_SOCKET_DIR to a shorter path.",
                session, path_len
            ));
        }
    }

    // Pre-flight check: Verify socket directory is writable
    {
        let test_file = socket_dir.join(".write_test");
        match fs::write(&test_file, b"") {
            Ok(_) => {
                let _ = fs::remove_file(&test_file);
            }
            Err(e) => {
                return Err(format!(
                    "Socket directory '{}' is not writable: {}",
                    socket_dir.display(),
                    e
                ));
            }
        }
    }

    let exe_path = env::current_exe().map_err(|e| e.to_string())?;
    let exe_path = exe_path.canonicalize().unwrap_or(exe_path);
    let daemon_auth_token = generate_daemon_auth_token()?;
    write_daemon_auth_token(session, &daemon_auth_token)?;

    #[allow(unused_assignments)]
    let mut daemon_child: Option<std::process::Child> = None;

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;

        let mut cmd = Command::new(&exe_path);
        apply_runtime_host_env(&mut cmd, session, opts);
        cmd.env(DAEMON_AUTH_TOKEN_ENV, &daemon_auth_token);

        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }

        daemon_child = Some(
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("Failed to start daemon: {}", e))?,
        );
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        let mut cmd = Command::new(&exe_path);
        apply_runtime_host_env(&mut cmd, session, opts);
        cmd.env(DAEMON_AUTH_TOKEN_ENV, &daemon_auth_token);

        const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;
        const DETACHED_PROCESS: u32 = 0x00000008;

        daemon_child = Some(
            cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("Failed to start daemon: {}", e))?,
        );
    }

    let startup_started = Instant::now();
    while startup_started.elapsed() < DAEMON_START_TIMEOUT {
        if daemon_startup_ready(session) {
            return Ok(DaemonResult {
                already_running: false,
            });
        }

        // Detect early daemon exit and surface the real error from stderr
        if let Some(ref mut child) = daemon_child {
            if let Ok(Some(_)) = child.try_wait() {
                let mut stderr_output = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = stderr.read_to_string(&mut stderr_output);
                }
                let stderr_trimmed = stderr_output.trim();

                // If the daemon failed because another instance won the bind
                // race ("Address already in use"), check whether that winner is
                // now accepting connections and piggyback on it.
                if stderr_trimmed.contains("Address already in use")
                    || stderr_trimmed.contains("Failed to bind")
                {
                    thread::sleep(Duration::from_millis(200));
                    if daemon_startup_ready(session) {
                        return Ok(reachable_daemon_result(session));
                    }
                }

                if !stderr_trimmed.is_empty() {
                    let msg = if stderr_trimmed.len() > 500 {
                        let mut end = 500;
                        while !stderr_trimmed.is_char_boundary(end) {
                            end -= 1;
                        }
                        &stderr_trimmed[..end]
                    } else {
                        stderr_trimmed
                    };
                    return Err(format!("Daemon process exited during startup:\n{}", msg));
                }
                return Err(
                    "Daemon process exited during startup with no error output. \
                     Re-run with --debug for more details."
                        .to_string(),
                );
            }
        }

        thread::sleep(DAEMON_START_POLL_INTERVAL);
    }

    #[cfg(unix)]
    let endpoint_info = {
        let socket_dir = get_socket_dir();
        let endpoint_key = crate::runtime_host::endpoint_key(session);
        let socket_path = socket_dir.join(format!("{}.sock", endpoint_key));
        let pid_path = socket_dir.join(format!("{}.pid", endpoint_key));
        let log_path = socket_dir.join(format!("{}.log", endpoint_key));
        let pid_detail = fs::read_to_string(&pid_path)
            .ok()
            .map(|value| format!(", pid: {}", value.trim()))
            .unwrap_or_default();
        let log_detail = if log_path.exists() {
            format!(", log: {}", log_path.display())
        } else {
            String::new()
        };
        format!(
            "socket: {}, waited: {}ms{}{}",
            socket_path.display(),
            startup_started.elapsed().as_millis(),
            pid_detail,
            log_detail
        )
    };
    #[cfg(windows)]
    let endpoint_info = format!(
        "port: 127.0.0.1:{}, waited: {}ms",
        resolve_port(session),
        startup_started.elapsed().as_millis()
    );

    Err(format!("Daemon failed to start ({})", endpoint_info))
}

fn connect(session: &str) -> std::io::Result<Connection> {
    #[cfg(unix)]
    {
        let socket_path = get_socket_path(session);
        UnixStream::connect(&socket_path).map(Connection::Unix)
    }
    #[cfg(windows)]
    {
        let port = resolve_port(session);
        TcpStream::connect(format!("127.0.0.1:{}", port)).map(Connection::Tcp)
    }
}

pub fn send_command(cmd: Value, session: &str) -> Result<Response, String> {
    // A journaled task effect may already have reached the application when a
    // reply is lost. Original-operation readback owns recovery, never resend.
    if cmd["noTransportReplay"] == true {
        return send_command_once(&cmd, session);
    }
    // Retry logic for transient errors (EAGAIN/EWOULDBLOCK/connection issues)
    const MAX_RETRIES: u32 = 5;
    const RETRY_DELAY_MS: u64 = 200;

    let mut last_error = String::new();

    for attempt in 0..MAX_RETRIES {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(RETRY_DELAY_MS * (attempt as u64)));
        }

        match send_command_once(&cmd, session) {
            Ok(response) => return Ok(response),
            Err(e) => {
                if is_command_response_read_timeout(&e) {
                    return Err(e);
                }
                if is_transient_error(&e) {
                    last_error = e;
                    continue;
                }
                // Non-transient error, fail immediately
                return Err(e);
            }
        }
    }

    Err(format!(
        "{} (after {} retries - daemon may be busy or unresponsive)",
        last_error, MAX_RETRIES
    ))
}

/// Check if an error is transient and worth retrying.
/// Transient errors include:
/// - EAGAIN/EWOULDBLOCK (os error 35 on macOS, 11 on Linux)
/// - EOF errors (daemon closed connection before responding)
/// - Connection reset/broken pipe (daemon crashed or restarting)
/// - Connection refused/socket not found (daemon still starting)
fn is_transient_error(error: &str) -> bool {
    error.contains("os error 35") // EAGAIN on macOS
        || error.contains("os error 11") // EAGAIN on Linux
        || error.contains("WouldBlock")
        || error.contains("Resource temporarily unavailable")
        || error.contains("EOF")
        || error.contains("line 1 column 0") // Empty JSON response
        || error.contains("Connection reset")
        || error.contains("Broken pipe")
        || error.contains("os error 54") // Connection reset by peer (macOS)
        || error.contains("os error 104") // Connection reset by peer (Linux)
        || error.contains("os error 2") // No such file or directory (socket gone)
        || error.contains("os error 61") // Connection refused (macOS)
        || error.contains("os error 111") // Connection refused (Linux)
        || error.contains("os error 10061") // Connection refused (Windows)
        || error.contains("os error 10054") // Connection reset by peer (Windows)
}

fn is_command_response_read_timeout(error: &str) -> bool {
    error.starts_with("Failed to read:")
        && (error.contains("os error 11")
            || error.contains("os error 35")
            || error.contains("WouldBlock")
            || error.contains("Resource temporarily unavailable"))
}

/// An absent owner socket guarantees that no command bytes reached the
/// receiver. Recover only that pre-send condition; a write or reply error
/// leaves the original receipt in charge of the outcome.
pub(crate) fn send_addressed_page_command(
    command: Value,
    session: &str,
    start_missing_owner: impl FnOnce() -> Result<(), String>,
) -> Result<Response, String> {
    if command["noTransportReplay"] != true {
        return send_command(command, session);
    }
    let stream = match connect(session) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            start_missing_owner()?;
            connect(session).map_err(|error| format!("Failed to connect: {error}"))?
        }
        Err(error) => return Err(format!("Failed to connect: {error}")),
    };
    send_connected_command(&command, session, stream)
}

pub(crate) fn send_command_once(cmd: &Value, session: &str) -> Result<Response, String> {
    let stream = connect(session).map_err(|error| format!("Failed to connect: {error}"))?;
    send_connected_command(cmd, session, stream)
}

fn send_connected_command(
    cmd: &Value,
    session: &str,
    mut stream: Connection,
) -> Result<Response, String> {
    stream.set_read_timeout(Some(REPLY_TIMEOUT)).ok();
    stream.set_write_timeout(Some(Duration::from_secs(5))).ok();

    let authenticated_cmd = attach_daemon_auth_token(cmd, session)?;
    let mut json_str = serde_json::to_string(&authenticated_cmd).map_err(|e| e.to_string())?;
    json_str.push('\n');

    stream
        .write_all(json_str.as_bytes())
        .map_err(|e| format!("Failed to send: {}", e))?;

    let mut reader = BufReader::new(stream);
    let mut response_line = String::new();
    reader
        .read_line(&mut response_line)
        .map_err(|e| format!("Failed to read: {}", e))?;

    serde_json::from_str(&response_line).map_err(|e| format!("Invalid response: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::EnvGuard;

    #[cfg(unix)]
    #[test]
    fn retry_window_page_send_recovers_before_writing_and_never_after_a_lost_reply() {
        use std::os::unix::net::UnixListener;
        let root = std::env::temp_dir().join(format!("ab-page-socket-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        guard.set("AGENT_BROWSER_SOCKET_DIR", root.to_str().unwrap());
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "1");
        let session = "fixture-lane";
        write_daemon_auth_token(session, "fixture-token").unwrap();
        let socket = get_socket_path(session);
        let mut receiver = None;
        let command = serde_json::json!({"id":"fixture","action":"click","noTransportReplay":true});
        let receipt = send_addressed_page_command(command.clone(), session, || {
            let listener = UnixListener::bind(&socket).unwrap();
            receiver = Some(thread::spawn(move || {
                for acknowledged in [true, false] {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut request = String::new();
                    BufReader::new(&stream).read_line(&mut request).unwrap();
                    assert_eq!(
                        serde_json::from_str::<Value>(&request).unwrap()["action"],
                        "click"
                    );
                    if acknowledged {
                        stream.write_all(b"{\"success\":true}\n").unwrap();
                    }
                }
            }));
            Ok(())
        })
        .unwrap();
        assert!(receipt.success);
        let lost = send_addressed_page_command(command, session, || {
            panic!("a lost reply cannot start another owner or repeat the click")
        });
        assert!(lost.is_err());
        receiver.unwrap().join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn aged_startup_marker_cannot_reclaim_a_live_owner() {
        use std::os::unix::fs::MetadataExt;

        let root = std::env::temp_dir().join(format!("ab-live-startup-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let environment = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        environment.set("AGENT_BROWSER_SOCKET_DIR", root.to_str().unwrap());
        environment.set(crate::runtime_host::RUNTIME_HOST_ENV, "1");
        let path = root.join("runtime-host.startup.lock");
        let token = format!("{}:1", std::process::id());
        let mut owner = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        owner.write_all(token.as_bytes()).unwrap();
        owner.try_lock().unwrap();
        // This is deliberately old fixture metadata, not elapsed-time evidence.
        owner
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        let original = owner.metadata().unwrap();

        let result = acquire_runtime_host_startup_lock("live-owner");
        let refused = result.is_err();
        let retained = fs::read_to_string(&path).ok().as_deref() == Some(token.as_str());
        let same_entry = fs::metadata(&path)
            .map(|current| (current.dev(), current.ino()) == (original.dev(), original.ino()))
            .unwrap_or(false);
        drop(result);
        drop(owner);
        fs::remove_dir_all(&root).unwrap();

        assert!(
            refused && retained && same_entry,
            "old marker metadata must not authorize reclaiming live startup ownership"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn startup_kernel_admission_releases_without_replacing_its_inode() {
        use std::os::unix::fs::MetadataExt;

        let root = std::env::temp_dir().join(format!("ab-kernel-startup-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let environment = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        environment.set("AGENT_BROWSER_SOCKET_DIR", root.to_str().unwrap());
        environment.set(crate::runtime_host::RUNTIME_HOST_ENV, "1");
        let owner = acquire_runtime_host_startup_lock("first").unwrap().unwrap();
        let path = root.join("runtime-host.startup.v2.lock");
        let probe = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let original = probe.metadata().unwrap();
        for modified in [
            std::time::SystemTime::UNIX_EPOCH,
            std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(4_102_444_800),
        ] {
            probe.set_modified(modified).unwrap();
            assert!(matches!(
                probe.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
        }
        let (finished, completion) = std::sync::mpsc::channel();
        let contender = thread::spawn(move || {
            assert!(finished
                .send(acquire_runtime_host_startup_lock("second"))
                .is_ok());
        });
        // Coordination bounds detect a leaked lease, not elapsed performance.
        let before_release = completion.recv_timeout(Duration::from_millis(200));
        let blocked = matches!(
            &before_release,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        );
        drop(owner);
        let after_release = match before_release {
            Ok(result) => Ok(result),
            Err(_) => completion.recv_timeout(Duration::from_secs(5)),
        };
        let admitted = matches!(&after_release, Ok(Ok(Some(_))));
        let current = fs::metadata(&path).unwrap();
        let same_entry = (original.dev(), original.ino()) == (current.dev(), current.ino());
        drop(after_release);
        drop(probe);
        contender.join().unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(
            blocked && admitted && same_entry,
            "kernel ownership must outlive metadata changes and release on the same inode"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn absent_legacy_owner_retains_bytes_and_failed_inspection_releases_guard() {
        let root = std::env::temp_dir().join(format!("ab-legacy-startup-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let environment = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        environment.set("AGENT_BROWSER_SOCKET_DIR", root.to_str().unwrap());
        environment.set(crate::runtime_host::RUNTIME_HOST_ENV, "1");
        let path = root.join("runtime-host.startup.lock");
        let mut legacy = Command::new("/bin/sh")
            .args([
                "-c",
                "printf '%s:1' \"$$\" > \"$1\"",
                "legacy-startup-owner",
            ])
            .arg(&path)
            .spawn()
            .unwrap();
        assert!(legacy.wait().unwrap().success());
        assert!(matches!(
            crate::process_identity::observe_process(legacy.id()),
            crate::process_identity::ProcessObservation::Missing
        ));
        let original = fs::read(&path).unwrap();
        let admission = acquire_runtime_host_startup_lock("after-death")
            .unwrap()
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
        drop(admission);

        fs::write(&path, b"unqualified-owner").unwrap();
        let failed = acquire_runtime_host_startup_lock("unknown-owner");
        let refused = failed.is_err();
        drop(failed);
        let probe = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join("runtime-host.startup.v2.lock"))
            .unwrap();
        let released = probe.try_lock().is_ok();
        let retained = fs::read(&path).unwrap() == b"unqualified-owner";
        drop(probe);
        fs::remove_dir_all(root).unwrap();
        assert!(
            refused && released && retained,
            "unqualified legacy evidence must retain its bytes without leaking v2 ownership"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn warm_shared_runtime_reuse_does_not_wait_for_another_lanes_startup_lock() {
        let root = std::env::temp_dir().join(format!("ab-warm-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
            crate::native::service_lease_mode::PROFILE_LEASE_MODE_ENV,
        ]);
        guard.set("AGENT_BROWSER_SOCKET_DIR", root.to_str().unwrap());
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "1");
        guard.remove(crate::native::service_lease_mode::PROFILE_LEASE_MODE_ENV);
        let session = "warm-reuse";
        let _listener = std::os::unix::net::UnixListener::bind(get_socket_path(session)).unwrap();
        fs::write(get_version_path(session), env!("CARGO_PKG_VERSION")).unwrap();
        fs::write(get_pid_path(session), std::process::id().to_string()).unwrap();
        write_daemon_auth_token(session, "fixture-token").unwrap();
        fs::write(root.join(format!("{session}.stream")), "{}").unwrap();
        let startup_lock = root.join("runtime-host.startup.v2.lock");
        let owner = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&startup_lock)
            .unwrap();
        owner.try_lock().unwrap();
        let (finished, completion) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let flags = crate::flags::parse_flags(&[]);
            let result = ensure_daemon(session, &DaemonOptions::from_flags(&flags));
            finished
                .send(result.map(|reply| reply.already_running))
                .unwrap();
        });
        // This is a bounded deadlock check, not a performance measurement.
        let before_release = completion.recv_timeout(Duration::from_secs(1));
        assert!(matches!(
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&startup_lock)
                .unwrap()
                .try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop(owner);
        worker.join().unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(
            matches!(before_release, Ok(Ok(true))),
            "ready owner reuse waited on unrelated startup admission: {before_release:?}"
        );
    }

    #[test]
    fn shared_runtime_reuse_does_not_wait_for_legacy_shutdown_grace() {
        let probes = std::cell::Cell::new(0);
        assert!(existing_daemon_is_ready_with(
            true,
            || {
                probes.set(probes.get() + 1);
                true
            },
            || panic!("shared runtime must not wait for legacy shutdown grace"),
        ));
        assert_eq!(probes.get(), 2);
    }

    #[test]
    fn legacy_runtime_reuse_waits_between_both_reachability_probes() {
        let order = std::cell::RefCell::new(Vec::new());
        assert!(existing_daemon_is_ready_with(
            false,
            || {
                order.borrow_mut().push("probe");
                true
            },
            || order.borrow_mut().push("legacy_grace"),
        ));
        assert_eq!(*order.borrow(), ["probe", "legacy_grace", "probe"]);
    }

    #[test]
    fn daemon_reuse_still_refuses_missing_or_lost_reachability() {
        for shared in [false, true] {
            let waits = std::cell::Cell::new(0);
            assert!(!existing_daemon_is_ready_with(
                shared,
                || false,
                || waits.set(waits.get() + 1),
            ));
            assert_eq!(waits.get(), 0);
            let mut probes = [true, false].into_iter();
            assert!(!existing_daemon_is_ready_with(
                shared,
                || probes.next().expect("exactly two reachability probes"),
                || waits.set(waits.get() + 1),
            ));
            assert_eq!(waits.get(), usize::from(!shared));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn browserless_handoff_stale_transport_keeps_refusal_and_exposes_recovery() {
        let root = std::env::temp_dir().join(format!("ab-stale-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
            crate::native::service_lease_mode::PROFILE_LEASE_MODE_ENV,
        ]);
        guard.set("AGENT_BROWSER_SOCKET_DIR", root.to_str().unwrap());
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "0");
        guard.remove(crate::native::service_lease_mode::PROFILE_LEASE_MODE_ENV);
        let session = "stale-workflow";
        let _listener = std::os::unix::net::UnixListener::bind(get_socket_path(session)).unwrap();
        fs::write(get_version_path(session), "0.0.0-old").unwrap();
        // Pin the same executable inode so this version-mismatch fixture does
        // not hash the large debug test executable on every readiness check.
        fs::write(get_pid_path(session), std::process::id().to_string()).unwrap();
        write_daemon_auth_token(session, "fixture-token").unwrap();
        let flags = crate::flags::parse_flags(&[]);
        let mut options = DaemonOptions::from_flags(&flags);

        // Ordinary workflow startup still refuses an incompatible executable;
        // it now explains the no-candidate branch even for an older daemon.
        let error = ensure_daemon(session, &options).err().unwrap();
        assert!(error.contains("Cannot refresh stale daemon session"));
        assert!(error.contains("prepared=false and browserPresent=false"));
        assert!(error.contains(RUNTIME_HANDOFF_RECOVERY_COMMAND));
        assert!(get_socket_path(session).exists());
        assert_eq!(
            fs::read_to_string(get_version_path(session)).unwrap(),
            "0.0.0-old"
        );

        // Explicit preparation remains the only stale-executable exception.
        options.allow_stale_daemon_handoff = true;
        assert!(ensure_daemon(session, &options).is_ok());
        assert!(get_socket_path(session).exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn test_get_socket_dir_explicit_override() {
        let _guard = EnvGuard::new(&["AGENT_BROWSER_SOCKET_DIR", "XDG_RUNTIME_DIR"]);

        _guard.set("AGENT_BROWSER_SOCKET_DIR", "/custom/socket/path");
        _guard.remove("XDG_RUNTIME_DIR");

        assert_eq!(get_socket_dir(), PathBuf::from("/custom/socket/path"));
    }

    #[test]
    fn test_get_socket_dir_ignores_empty_socket_dir() {
        let _guard = EnvGuard::new(&["AGENT_BROWSER_SOCKET_DIR", "XDG_RUNTIME_DIR"]);

        _guard.set("AGENT_BROWSER_SOCKET_DIR", "");
        _guard.remove("XDG_RUNTIME_DIR");

        assert!(get_socket_dir()
            .to_string_lossy()
            .ends_with(".agent-browser"));
    }

    #[test]
    fn test_get_socket_dir_xdg_runtime() {
        let _guard = EnvGuard::new(&["AGENT_BROWSER_SOCKET_DIR", "XDG_RUNTIME_DIR"]);

        _guard.remove("AGENT_BROWSER_SOCKET_DIR");
        _guard.set("XDG_RUNTIME_DIR", "/run/user/1000");

        assert_eq!(
            get_socket_dir(),
            PathBuf::from("/run/user/1000/agent-browser")
        );
    }

    #[test]
    fn test_get_socket_dir_ignores_empty_xdg_runtime() {
        let _guard = EnvGuard::new(&["AGENT_BROWSER_SOCKET_DIR", "XDG_RUNTIME_DIR"]);

        _guard.set("AGENT_BROWSER_SOCKET_DIR", "");
        _guard.set("XDG_RUNTIME_DIR", "");

        assert!(get_socket_dir()
            .to_string_lossy()
            .ends_with(".agent-browser"));
    }

    #[test]
    fn test_get_socket_dir_home_fallback() {
        let _guard = EnvGuard::new(&["AGENT_BROWSER_SOCKET_DIR", "XDG_RUNTIME_DIR"]);

        _guard.remove("AGENT_BROWSER_SOCKET_DIR");
        _guard.remove("XDG_RUNTIME_DIR");

        let result = get_socket_dir();
        assert!(result.to_string_lossy().ends_with(".agent-browser"));
        assert!(
            result.to_string_lossy().contains("home") || result.to_string_lossy().contains("Users")
        );
    }

    #[test]
    fn p117_named_sessions_resolve_to_one_runtime_host_socket_after_admission() {
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        guard.set(
            "AGENT_BROWSER_SOCKET_DIR",
            "/tmp/agent-browser-p117-runtime-sockets",
        );
        guard.remove("XDG_RUNTIME_DIR");
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "1");

        let sockets = [
            get_socket_path("fixture-session-a"),
            get_socket_path("fixture-session-b"),
            get_socket_path("fixture-session-c"),
        ]
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();

        assert_eq!(sockets.len(), 1);
        assert!(sockets
            .iter()
            .next()
            .is_some_and(|path| path.ends_with("runtime-host.sock")));
    }

    #[test]
    fn p117_selected_runtime_host_ingress_routes_normal_clients_after_commit() {
        let root = std::env::temp_dir().join(format!(
            "agent-browser-p117-selected-ingress-{}",
            uuid::Uuid::new_v4()
        ));
        let selected_socket_dir = root.join("candidate-host");
        let state_path = root.join("runtime-host-ingress.json");
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            "AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        guard.remove("AGENT_BROWSER_SOCKET_DIR");
        guard.set("XDG_RUNTIME_DIR", "/run/user/1000");
        guard.set(
            "AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE",
            state_path.to_str().unwrap(),
        );
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "1");
        let repository =
            crate::runtime_host_ingress::RuntimeHostIngressRepository::new(&state_path);
        repository
            .initialize(crate::runtime_host_ingress::RuntimeHostBackend {
                topology: crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
                generation_id: "candidate-generation".to_string(),
                socket_dir: selected_socket_dir.clone(),
                binary_sha256: "a".repeat(64),
                host_id: "candidate-host".to_string(),
                pid: 41001,
                socket_identity: "unix:1:2".to_string(),
            })
            .unwrap();

        assert_eq!(get_socket_dir(), selected_socket_dir);
        assert_eq!(
            get_socket_path("named-lane"),
            root.join("candidate-host/runtime-host.sock")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn selected_ingress_probe_remains_live_while_lane_admission_is_drained() {
        let fixture_id = uuid::Uuid::new_v4().simple().to_string();
        let root = std::env::temp_dir().join(format!("ab-ip-{}", &fixture_id[..8]));
        let selected_socket_dir = root.join("selected-host");
        let state_path = root.join("runtime-host-ingress.json");
        fs::create_dir_all(&selected_socket_dir).unwrap();
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            "AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        guard.remove("AGENT_BROWSER_SOCKET_DIR");
        guard.set("XDG_RUNTIME_DIR", root.join("legacy").to_str().unwrap());
        guard.set(
            "AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE",
            state_path.to_str().unwrap(),
        );
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "0");
        let repository =
            crate::runtime_host_ingress::RuntimeHostIngressRepository::new(&state_path);
        repository
            .initialize(crate::runtime_host_ingress::RuntimeHostBackend {
                topology: crate::runtime_host_ingress::RuntimeHostTopology::SingleHost,
                generation_id: "selected-generation".to_string(),
                socket_dir: selected_socket_dir.clone(),
                binary_sha256: "a".repeat(64),
                host_id: "selected-host".to_string(),
                pid: 41002,
                socket_identity: "unix:1:3".to_string(),
            })
            .unwrap();
        let _listener =
            std::os::unix::net::UnixListener::bind(selected_socket_dir.join("runtime-host.sock"))
                .unwrap();

        assert!(!daemon_ready("named-lane"));
        assert!(daemon_ready_through_selected_ingress("named-lane"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn p117_legacy_endpoint_adapter_remains_distinct_before_host_admission() {
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        guard.set(
            "AGENT_BROWSER_SOCKET_DIR",
            "/tmp/agent-browser-p117-legacy-runtime-sockets",
        );
        guard.remove("XDG_RUNTIME_DIR");
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "0");

        let sockets = [
            get_socket_path("fixture-session-a"),
            get_socket_path("fixture-session-b"),
        ]
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(sockets.len(), 2);
    }

    #[test]
    fn p117_new_legacy_daemon_launch_is_rejected_without_host_admission() {
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        let root = std::env::temp_dir().join(format!(
            "agent-browser-p117-legacy-launch-rejection-{}",
            uuid::Uuid::new_v4()
        ));
        guard.set("AGENT_BROWSER_SOCKET_DIR", root.to_str().unwrap());
        guard.remove("AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE");
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "0");

        let error = require_runtime_host_admission_for_launch().unwrap_err();

        assert!(error.starts_with("runtime_host_admission_required:"));
        assert!(!root.exists());
    }

    #[test]
    fn unsafe_claim_any_reuses_only_an_authenticated_reachable_daemon() {
        let guard = EnvGuard::new(&[crate::native::service_lease_mode::PROFILE_LEASE_MODE_ENV]);

        guard.remove(crate::native::service_lease_mode::PROFILE_LEASE_MODE_ENV);
        assert!(!unsafe_claim_any_allows_daemon_reuse(true));

        guard.set(
            crate::native::service_lease_mode::PROFILE_LEASE_MODE_ENV,
            crate::native::service_lease_mode::PROFILE_LEASE_UNSAFE_CLAIM_ANY,
        );
        assert!(unsafe_claim_any_allows_daemon_reuse(true));
        assert!(!unsafe_claim_any_allows_daemon_reuse(false));
    }

    #[test]
    fn p117_reachable_host_distinguishes_existing_and_new_logical_lanes() {
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        let root = std::env::temp_dir().join(format!(
            "agent-browser-runtime-lane-readiness-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        guard.set("AGENT_BROWSER_SOCKET_DIR", root.to_str().unwrap());
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "1");
        std::fs::write(root.join("alpha.stream"), "39001").unwrap();

        assert!(reachable_daemon_result("alpha").already_running);
        assert!(!reachable_daemon_result("beta").already_running);

        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn p117_cold_host_startup_waits_for_the_initial_lane() {
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        let root = std::env::temp_dir().join(format!(
            "agent-browser-runtime-host-startup-readiness-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        guard.set("AGENT_BROWSER_SOCKET_DIR", root.to_str().unwrap());
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "1");
        let _listener = std::os::unix::net::UnixListener::bind(root.join("runtime-host.sock"))
            .expect("fixture runtime host socket should bind");

        assert!(daemon_ready("alpha"));
        assert!(!daemon_startup_ready("alpha"));
        std::fs::write(root.join("alpha.stream"), "39001").unwrap();
        assert!(daemon_startup_ready("alpha"));

        let _ = std::fs::remove_dir_all(root);
    }

    // === Transient Error Detection Tests ===

    #[test]
    fn test_is_transient_error_eagain_macos() {
        assert!(is_transient_error(
            "Failed to read: Resource temporarily unavailable (os error 35)"
        ));
    }

    #[test]
    fn test_is_transient_error_eagain_linux() {
        assert!(is_transient_error(
            "Failed to read: Resource temporarily unavailable (os error 11)"
        ));
    }

    #[test]
    fn test_command_response_read_timeout_is_not_replayed() {
        assert!(is_command_response_read_timeout(
            "Failed to read: Resource temporarily unavailable (os error 11)"
        ));
        assert!(!is_command_response_read_timeout(
            "Failed to connect: Connection refused (os error 111)"
        ));
    }

    #[test]
    fn test_is_transient_error_would_block() {
        assert!(is_transient_error("operation WouldBlock"));
    }

    #[test]
    fn test_is_transient_error_resource_unavailable() {
        assert!(is_transient_error("Resource temporarily unavailable"));
    }

    #[test]
    fn test_is_transient_error_eof() {
        assert!(is_transient_error(
            "Invalid response: EOF while parsing a value at line 1 column 0"
        ));
    }

    #[test]
    fn test_is_transient_error_empty_json() {
        assert!(is_transient_error(
            "Invalid response: expected value at line 1 column 0"
        ));
    }

    #[test]
    fn test_is_transient_error_connection_reset() {
        assert!(is_transient_error("Connection reset by peer"));
    }

    #[test]
    fn test_is_transient_error_broken_pipe() {
        assert!(is_transient_error("Broken pipe"));
    }

    #[test]
    fn test_is_transient_error_connection_reset_macos() {
        assert!(is_transient_error(
            "Failed to send: Connection reset by peer (os error 54)"
        ));
    }

    #[test]
    fn test_is_transient_error_connection_reset_linux() {
        assert!(is_transient_error(
            "Failed to send: Connection reset by peer (os error 104)"
        ));
    }

    #[test]
    fn test_is_transient_error_socket_not_found() {
        assert!(is_transient_error(
            "Failed to connect: No such file or directory (os error 2)"
        ));
    }

    #[test]
    fn test_is_transient_error_connection_refused_macos() {
        assert!(is_transient_error(
            "Failed to connect: Connection refused (os error 61)"
        ));
    }

    #[test]
    fn test_is_transient_error_connection_refused_linux() {
        assert!(is_transient_error(
            "Failed to connect: Connection refused (os error 111)"
        ));
    }

    #[test]
    fn test_is_transient_error_connection_refused_windows() {
        assert!(is_transient_error(
            "Failed to connect: No connection could be made because the target machine actively refused it. (os error 10061)"
        ));
    }

    #[test]
    fn test_is_transient_error_connection_reset_windows() {
        assert!(is_transient_error(
            "Failed to send: An existing connection was forcibly closed by the remote host. (os error 10054)"
        ));
    }

    #[test]
    fn test_is_transient_error_non_transient() {
        // These should NOT be considered transient
        assert!(!is_transient_error("Unknown command: foo"));
        assert!(!is_transient_error("Invalid JSON syntax"));
        assert!(!is_transient_error("Permission denied"));
        assert!(!is_transient_error("Daemon not found"));
    }

    #[test]
    #[cfg(windows)]
    fn test_get_port_for_session() {
        assert_eq!(get_port_for_session("default"), 50838);
        assert_eq!(get_port_for_session("my-session"), 63105);
        assert_eq!(get_port_for_session("work"), 51184);
        assert_eq!(get_port_for_session(""), 49152);
    }

    // === Daemon Version Mismatch Detection Tests ===

    #[test]
    fn test_daemon_version_matches_same_version() {
        let dir = std::env::temp_dir().join("ab-test-version-match");
        let _ = fs::create_dir_all(&dir);
        let _guard = EnvGuard::new(&["AGENT_BROWSER_SOCKET_DIR", "XDG_RUNTIME_DIR"]);
        _guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());

        let version_path = dir.join("test-session.version");
        let _ = fs::write(&version_path, env!("CARGO_PKG_VERSION"));

        assert!(daemon_version_matches("test-session"));

        let _ = fs::remove_file(&version_path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn test_daemon_version_matches_different_version() {
        let dir = std::env::temp_dir().join("ab-test-version-mismatch");
        let _ = fs::create_dir_all(&dir);
        let _guard = EnvGuard::new(&["AGENT_BROWSER_SOCKET_DIR", "XDG_RUNTIME_DIR"]);
        _guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());

        let version_path = dir.join("test-session.version");
        let _ = fs::write(&version_path, "0.0.0-old");

        assert!(!daemon_version_matches("test-session"));

        let _ = fs::remove_file(&version_path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn test_daemon_version_matches_no_file() {
        let dir = std::env::temp_dir().join("ab-test-version-nofile");
        let _ = fs::create_dir_all(&dir);
        let _guard = EnvGuard::new(&["AGENT_BROWSER_SOCKET_DIR", "XDG_RUNTIME_DIR"]);
        _guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());

        // No version file: treated as mismatch so stale pre-version-tracking
        // daemons (including Node.js era) are always restarted.
        assert!(!daemon_version_matches("test-session"));

        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn test_daemon_executable_sha_matches_same_sha() {
        let dir = std::env::temp_dir().join("ab-test-sha-match");
        let _ = fs::create_dir_all(&dir);
        let _guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            "AGENT_BROWSER_ALLOW_LEGACY_DAEMON_SHA_REUSE",
        ]);
        _guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());

        let sha_path = dir.join("test-session.sha256");
        let _ = fs::write(&sha_path, "abc123");

        assert!(daemon_executable_sha_matches("test-session", "abc123"));

        let _ = fs::remove_file(&sha_path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn test_daemon_executable_sha_rejects_different_sha() {
        let dir = std::env::temp_dir().join("ab-test-sha-mismatch");
        let _ = fs::create_dir_all(&dir);
        let _guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            "AGENT_BROWSER_ALLOW_LEGACY_DAEMON_SHA_REUSE",
        ]);
        _guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());

        let sha_path = dir.join("test-session.sha256");
        let _ = fs::write(&sha_path, "old-sha");

        assert!(!daemon_executable_sha_matches("test-session", "new-sha"));

        let _ = fs::remove_file(&sha_path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn test_daemon_executable_sha_missing_is_stale_by_default() {
        let dir = std::env::temp_dir().join("ab-test-sha-missing");
        let _ = fs::create_dir_all(&dir);
        let _guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            "AGENT_BROWSER_ALLOW_LEGACY_DAEMON_SHA_REUSE",
        ]);
        _guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());

        assert!(!daemon_executable_sha_matches("test-session", "new-sha"));

        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn test_daemon_executable_sha_missing_can_allow_legacy_reuse() {
        let dir = std::env::temp_dir().join("ab-test-sha-missing-legacy");
        let _ = fs::create_dir_all(&dir);
        let _guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            "AGENT_BROWSER_ALLOW_LEGACY_DAEMON_SHA_REUSE",
        ]);
        _guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());
        _guard.set("AGENT_BROWSER_ALLOW_LEGACY_DAEMON_SHA_REUSE", "1");

        assert!(daemon_executable_sha_matches("test-session", "new-sha"));

        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn test_daemon_executable_sha_pending_is_startup_grace_only() {
        let dir = std::env::temp_dir().join("ab-test-sha-pending");
        let _ = fs::create_dir_all(&dir);
        let _guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            "AGENT_BROWSER_ALLOW_LEGACY_DAEMON_SHA_REUSE",
        ]);
        _guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());

        let sha_path = dir.join("test-session.sha256");
        let _ = fs::write(&sha_path, "pending");
        assert!(daemon_executable_sha_matches("test-session", "new-sha"));

        let _ = fs::write(&sha_path, "old-sha");
        assert!(!daemon_executable_sha_matches("test-session", "new-sha"));

        let _ = fs::remove_file(&sha_path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn test_cleanup_stale_files_removes_version_executable_sha_and_process_identity() {
        let dir = std::env::temp_dir().join("ab-test-cleanup-version");
        let _ = fs::create_dir_all(&dir);
        let _guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        _guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());
        _guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "0");

        let version_path = dir.join("test-session.version");
        let _ = fs::write(&version_path, "0.1.0");
        let sha_path = dir.join("test-session.sha256");
        let _ = fs::write(&sha_path, "old-sha");
        let identity_path = dir.join("test-session.identity.json");
        let _ = fs::write(&identity_path, "{}");
        assert!(version_path.exists());
        assert!(sha_path.exists());
        assert!(identity_path.exists());

        cleanup_stale_files("test-session");
        assert!(!version_path.exists());
        assert!(!sha_path.exists());
        assert!(!identity_path.exists());

        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn p117_runtime_lane_cleanup_preserves_shared_host_control_metadata() {
        let dir = std::env::temp_dir().join(format!(
            "ab-test-runtime-lane-cleanup-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());
        guard.remove("XDG_RUNTIME_DIR");
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "1");

        for suffix in ["pid", "version", "sha256", "token", "identity.json", "sock"] {
            fs::write(dir.join(format!("runtime-host.{suffix}")), "owned").unwrap();
        }
        fs::write(dir.join("logical-lane.stream"), "41001").unwrap();

        cleanup_stale_files("logical-lane");

        for suffix in ["pid", "version", "sha256", "token", "identity.json", "sock"] {
            assert!(dir.join(format!("runtime-host.{suffix}")).exists());
        }
        assert!(!dir.join("logical-lane.stream").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn p117_unreachable_live_runtime_host_refuses_duplicate_launch() {
        let dir = std::env::temp_dir().join(format!(
            "ab-test-runtime-host-live-fence-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());
        guard.remove("XDG_RUNTIME_DIR");
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "1");

        let executable = std::env::current_exe().unwrap();
        let identity = crate::process_identity::capture_process_identity(
            std::process::id(),
            Some(&executable),
            None,
        )
        .unwrap();
        write_daemon_process_identity("logical-lane", &identity).unwrap();
        fs::write(dir.join("runtime-host.pid"), identity.pid.to_string()).unwrap();
        fs::write(dir.join("runtime-host.sock"), "owned").unwrap();

        let error = prepare_unreachable_endpoint_for_launch("logical-lane").unwrap_err();
        assert!(error.contains("refusing a duplicate host"));
        assert!(dir.join("runtime-host.pid").exists());
        assert!(dir.join("runtime-host.identity.json").exists());
        assert!(dir.join("runtime-host.sock").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unreachable_exited_runtime_host_clears_only_exact_stale_metadata() {
        let dir = std::env::temp_dir().join(format!(
            "agent-browser-stale-runtime-host-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        let guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());
        guard.remove("XDG_RUNTIME_DIR");
        guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "1");

        let identity = RecordedProcessIdentity {
            pid: u32::MAX,
            start_token: "linux:missing-runtime-host".to_string(),
            executable_path: Some("/opt/agent-browser".to_string()),
            browser_family: None,
        };
        write_daemon_process_identity("logical-lane", &identity).unwrap();
        fs::write(dir.join("runtime-host.pid"), identity.pid.to_string()).unwrap();
        fs::write(dir.join("runtime-host.sock"), "stale").unwrap();

        prepare_unreachable_endpoint_for_launch("logical-lane").unwrap();

        assert!(!get_daemon_identity_path("logical-lane").exists());
        assert!(!dir.join("runtime-host.pid").exists());
        assert!(!dir.join("runtime-host.sock").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn test_apply_runtime_host_env_forwards_lane_and_keychain_settings() {
        let remote_env_guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "AGENT_BROWSER_REMOTE_VIEW_PROVIDER",
            "AGENT_BROWSER_REMOTE_VIEW_URL",
            "AGENT_BROWSER_REMOTE_VIEW_FRAME_URL",
            "AGENT_BROWSER_REMOTE_VIEW_EXTERNAL_URL",
            "AGENT_BROWSER_REMOTE_VIEW_ROUTE_ID",
            "AGENT_BROWSER_GUACAMOLE_CONNECTION_ID",
            "AGENT_BROWSER_GUACAMOLE_CONNECTION_NAME",
            "AGENT_BROWSER_REMOTE_CONTROL_INPUT_PROVIDER",
            "AGENT_BROWSER_REMOTE_HEADED_DISPLAY",
        ]);
        remote_env_guard.set(
            "AGENT_BROWSER_SOCKET_DIR",
            "/run/user/1000/agent-browser/runtime-hosts/selected",
        );
        remote_env_guard.set("AGENT_BROWSER_REMOTE_VIEW_PROVIDER", "rdp_gateway");
        remote_env_guard.set("AGENT_BROWSER_REMOTE_VIEW_URL", "/guacamole/#/client/test");
        remote_env_guard.set(
            "AGENT_BROWSER_REMOTE_VIEW_FRAME_URL",
            "/guacamole/#/client/test-frame",
        );
        remote_env_guard.set(
            "AGENT_BROWSER_REMOTE_VIEW_EXTERNAL_URL",
            "/guacamole/#/client/test-external",
        );
        remote_env_guard.set("AGENT_BROWSER_REMOTE_VIEW_ROUTE_ID", "route-test");
        remote_env_guard.set("AGENT_BROWSER_GUACAMOLE_CONNECTION_ID", "test");
        remote_env_guard.set("AGENT_BROWSER_GUACAMOLE_CONNECTION_NAME", "Test Browser");
        remote_env_guard.set(
            "AGENT_BROWSER_REMOTE_CONTROL_INPUT_PROVIDER",
            "manual_attached_desktop",
        );
        remote_env_guard.set("AGENT_BROWSER_REMOTE_HEADED_DISPLAY", ":10");
        let mut cmd = Command::new("env");
        let opts = DaemonOptions {
            headed: false,
            debug: false,
            leave_open: false,
            executable_path: Some("/opt/chromium-stealthcdp/chrome"),
            executable_path_source: Some("manifest"),
            extensions: &[],
            args: None,
            user_agent: None,
            runtime_profile: None,
            proxy: None,
            proxy_bypass: None,
            proxy_username: None,
            proxy_password: None,
            ignore_https_errors: false,
            allow_file_access: false,
            profile: None,
            state: None,
            provider: None,
            device: None,
            session_name: None,
            download_path: None,
            allowed_domains: None,
            action_policy: None,
            confirm_actions: None,
            engine: None,
            use_real_keychain: true,
            keychain_password: Some("secret"),
            auto_connect: false,
            idle_timeout: None,
            service_reconcile_interval_ms: Some(1234),
            service_job_timeout_ms: Some(5678),
            service_monitor_interval_ms: Some(9012),
            service_recovery_retry_budget: 9,
            service_recovery_base_backoff_ms: 250,
            service_recovery_max_backoff_ms: 10_000,
            service_recovery_retry_budget_source: "cli",
            service_recovery_base_backoff_ms_source: "cli",
            service_recovery_max_backoff_ms_source: "cli",
            default_timeout: None,
            cdp: None,
            runtime_attach_managed: false,
            no_auto_dialog: false,
            allow_stale_daemon_handoff: false,
        };

        apply_runtime_host_env(&mut cmd, "default", &opts);
        let envs: Vec<(String, Option<String>)> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|s| s.to_string_lossy().into_owned()),
                )
            })
            .collect();

        assert!(envs
            .iter()
            .any(|(k, v)| { k == "AGENT_BROWSER_USE_REAL_KEYCHAIN" && v.as_deref() == Some("1") }));
        assert!(envs.iter().any(|(k, v)| {
            k == crate::runtime_host::RUNTIME_HOST_PROCESS_ENV && v.as_deref() == Some("1")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_SOCKET_DIR"
                && v.as_deref() == Some("/run/user/1000/agent-browser/runtime-hosts/selected")
        }));
        assert!(!envs.iter().any(|(k, _)| k == "AGENT_BROWSER_DAEMON"));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_EXECUTABLE_PATH"
                && v.as_deref() == Some("/opt/chromium-stealthcdp/chrome")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_EXECUTABLE_PATH_SOURCE" && v.as_deref() == Some("manifest")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_KEYCHAIN_PASSWORD" && v.as_deref() == Some("secret")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_SERVICE_RECONCILE_INTERVAL_MS" && v.as_deref() == Some("1234")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_SERVICE_JOB_TIMEOUT_MS" && v.as_deref() == Some("5678")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_SERVICE_MONITOR_INTERVAL_MS" && v.as_deref() == Some("9012")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_SERVICE_RECOVERY_RETRY_BUDGET" && v.as_deref() == Some("9")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_SERVICE_RECOVERY_BASE_BACKOFF_MS" && v.as_deref() == Some("250")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_SERVICE_RECOVERY_MAX_BACKOFF_MS" && v.as_deref() == Some("10000")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_SERVICE_RECOVERY_RETRY_BUDGET_SOURCE" && v.as_deref() == Some("cli")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_SERVICE_RECOVERY_BASE_BACKOFF_MS_SOURCE"
                && v.as_deref() == Some("cli")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_SERVICE_RECOVERY_MAX_BACKOFF_MS_SOURCE"
                && v.as_deref() == Some("cli")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_REMOTE_VIEW_PROVIDER" && v.as_deref() == Some("rdp_gateway")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_REMOTE_VIEW_URL" && v.as_deref() == Some("/guacamole/#/client/test")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_REMOTE_VIEW_FRAME_URL"
                && v.as_deref() == Some("/guacamole/#/client/test-frame")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_REMOTE_VIEW_EXTERNAL_URL"
                && v.as_deref() == Some("/guacamole/#/client/test-external")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_REMOTE_VIEW_ROUTE_ID" && v.as_deref() == Some("route-test")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_GUACAMOLE_CONNECTION_ID" && v.as_deref() == Some("test")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_GUACAMOLE_CONNECTION_NAME" && v.as_deref() == Some("Test Browser")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_REMOTE_CONTROL_INPUT_PROVIDER"
                && v.as_deref() == Some("manual_attached_desktop")
        }));
        assert!(envs.iter().any(|(k, v)| {
            k == "AGENT_BROWSER_REMOTE_HEADED_DISPLAY" && v.as_deref() == Some(":10")
        }));
    }

    #[test]
    fn test_cleanup_stale_files_removes_auth_token() {
        let dir = std::env::temp_dir().join("ab-test-cleanup-token");
        let _ = fs::create_dir_all(&dir);
        let _guard = EnvGuard::new(&[
            "AGENT_BROWSER_SOCKET_DIR",
            "XDG_RUNTIME_DIR",
            crate::runtime_host::RUNTIME_HOST_ENV,
        ]);
        _guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());
        _guard.set(crate::runtime_host::RUNTIME_HOST_ENV, "0");

        let token_path = dir.join("test-session.token");
        let _ = fs::write(&token_path, "secret");
        assert!(token_path.exists());

        cleanup_stale_files("test-session");
        assert!(!token_path.exists());

        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn test_attach_daemon_auth_token_injects_reserved_field() {
        let dir = std::env::temp_dir().join("ab-test-auth-token");
        let _ = fs::create_dir_all(&dir);
        let _guard = EnvGuard::new(&["AGENT_BROWSER_SOCKET_DIR", "XDG_RUNTIME_DIR"]);
        _guard.set("AGENT_BROWSER_SOCKET_DIR", dir.to_str().unwrap());

        let token_path = dir.join("test-session.token");
        let _ = fs::write(&token_path, "secret-token");

        let cmd = serde_json::json!({ "id": "1", "action": "ping" });
        let authenticated = attach_daemon_auth_token(&cmd, "test-session").unwrap();

        assert_eq!(authenticated["id"], "1");
        assert_eq!(authenticated["action"], "ping");
        assert_eq!(authenticated[DAEMON_AUTH_FIELD], "secret-token");
        assert_eq!(
            authenticated[crate::runtime_host::RECORD_PROTOCOL_FIELD],
            crate::runtime_host::RECORD_PROTOCOL_VERSION
        );

        let _ = fs::remove_file(&token_path);
        let _ = fs::remove_dir(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn daemon_executable_identity_fast_path_detects_replaced_binary() {
        let dir = std::env::temp_dir().join(format!(
            "ab-test-daemon-executable-identity-{}",
            std::process::id()
        ));
        let proc_root = dir.join("proc");
        let pid_path = dir.join("session.pid");
        let current_executable = dir.join("agent-browser-current");
        let replacement_executable = dir.join("agent-browser-replacement");
        let daemon_executable = proc_root.join("42/exe");
        let _ = fs::create_dir_all(daemon_executable.parent().unwrap());
        fs::write(&pid_path, "42").unwrap();
        fs::write(&current_executable, "same bytes").unwrap();
        fs::write(&replacement_executable, "same bytes").unwrap();
        std::os::unix::fs::symlink(&current_executable, &daemon_executable).unwrap();

        assert_eq!(
            daemon_process_uses_executable(&pid_path, &current_executable, &proc_root),
            Some(true)
        );

        fs::remove_file(&daemon_executable).unwrap();
        std::os::unix::fs::symlink(&replacement_executable, &daemon_executable).unwrap();
        assert_eq!(
            daemon_process_uses_executable(&pid_path, &current_executable, &proc_root),
            Some(false)
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
