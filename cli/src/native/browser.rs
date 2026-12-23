use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::env;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, Mutex};

use super::cdp::chrome::{
    auto_connect_cdp, launch_chrome, ChromeProcess, LaunchOptions, ProcessShutdownOutcome,
};
use super::cdp::discovery::discover_cdp_url;
use super::cdp::lightpanda::{launch_lightpanda, LightpandaLaunchOptions, LightpandaProcess};
use super::element::{resolve_element_object_id, RefMap};
use super::service_failure_journal::{
    append_service_failure_best_effort, ServiceFailureCategory, ServiceFailureRecord,
};
use agent_browser_cdp::client::CdpClient;
use agent_browser_cdp::types::*;
use std::path::Path;

pub use super::cdp::chrome::ProcessExitObservation;

// ---------------------------------------------------------------------------
// Launch validation
// ---------------------------------------------------------------------------

/// Validates launch/connect options for incompatible combinations.
/// Returns `Ok(())` if valid, or `Err(msg)` with a user-friendly error.
pub fn validate_launch_options(
    extensions: Option<&[String]>,
    has_cdp: bool,
    profile: Option<&str>,
    storage_state: Option<&str>,
    allow_file_access: bool,
    executable_path: Option<&str>,
) -> Result<(), String> {
    let has_extensions = extensions.map(|e| !e.is_empty()).unwrap_or(false);

    if has_extensions && has_cdp {
        return Err(
            "Cannot use extensions with cdp_url (extensions require local browser launch)"
                .to_string(),
        );
    }
    if profile.is_some() && has_cdp {
        return Err(
            "Cannot use profile with cdp_url (profile requires local browser launch)".to_string(),
        );
    }
    if storage_state.is_some() && profile.is_some() {
        return Err("Cannot use storage_state with profile".to_string());
    }
    if storage_state.is_some() && has_extensions {
        return Err("Cannot use storage_state with extensions".to_string());
    }
    if allow_file_access {
        if let Some(path) = executable_path {
            let lower = path.to_lowercase();
            if lower.contains("firefox") || lower.contains("webkit") || lower.contains("safari") {
                return Err(
                    "allow_file_access is not supported with non-Chromium browsers".to_string(),
                );
            }
        }
    }
    Ok(())
}

/// Validates that Chrome-only options are not used with Lightpanda.
fn validate_lightpanda_options(options: &LaunchOptions) -> Result<(), String> {
    if options
        .extensions
        .as_ref()
        .map(|e| !e.is_empty())
        .unwrap_or(false)
    {
        return Err("Extensions are not supported with Lightpanda".to_string());
    }
    if options.profile.is_some() {
        return Err("Profiles are not supported with Lightpanda".to_string());
    }
    if options.storage_state.is_some() {
        return Err("Storage state is not supported with Lightpanda".to_string());
    }
    if options.allow_file_access {
        return Err("File access is not supported with Lightpanda".to_string());
    }
    if !options.headless {
        return Err("Headed mode is not supported with Lightpanda (headless only)".to_string());
    }
    if !options.args.is_empty() {
        return Err(
            "Custom Chrome arguments (--args) are not supported with Lightpanda".to_string(),
        );
    }
    Ok(())
}

/// Returns true for Chrome internal targets that should not be selected
/// during auto-connect (e.g. chrome://, chrome-extension://, devtools://).
fn is_internal_chrome_target(url: &str) -> bool {
    url.starts_with("chrome://")
        || url.starts_with("chrome-extension://")
        || url.starts_with("devtools://")
}

pub(crate) fn should_track_target(target: &TargetInfo) -> bool {
    (target.target_type == "page" || target.target_type == "webview")
        && (target.url.is_empty() || !is_internal_chrome_target(&target.url))
}

fn update_page_target_info_in_pages(pages: &mut [PageInfo], target: &TargetInfo) -> bool {
    if let Some(page) = pages.iter_mut().find(|p| p.target_id == target.target_id) {
        page.url = target.url.clone();
        page.title = target.title.clone();
        page.target_type = target.target_type.clone();
        return true;
    }
    false
}

fn navigation_metadata(target: &TargetInfo, requested_url: &str) -> (String, String) {
    let url = if target.url.is_empty() {
        requested_url.to_string()
    } else {
        target.url.clone()
    };
    (url, target.title.clone())
}

const RUNTIME_EVALUATION_RESPONSE_GRACE_MS: u64 = 250;

fn runtime_evaluation_timeout_ms(caller_timeout_ms: u64) -> u64 {
    caller_timeout_ms
        .saturating_sub(RUNTIME_EVALUATION_RESPONSE_GRACE_MS)
        .max(1)
}

fn bounded_evaluate_params(script: &str, caller_timeout_ms: u64) -> Value {
    json!({
        "expression": script,
        "returnByValue": true,
        "awaitPromise": true,
        // Finish inside the caller deadline so Chromium has time to return the
        // renderer result over CDP.
        "timeout": runtime_evaluation_timeout_ms(caller_timeout_ms),
    })
}

struct BoundedEvaluationRequest {
    params: Value,
    transport_timeout: Duration,
}

fn bounded_evaluation_request(script: &str, caller_timeout_ms: u64) -> BoundedEvaluationRequest {
    BoundedEvaluationRequest {
        params: bounded_evaluate_params(script, caller_timeout_ms),
        transport_timeout: Duration::from_millis(caller_timeout_ms),
    }
}

fn page_index_for_target_id(pages: &[PageInfo], target_id: &str) -> Option<usize> {
    pages.iter().position(|p| p.target_id == target_id)
}

fn runtime_handoff_candidate_indices(
    pages: &[PageInfo],
    preferred_target_id: Option<&str>,
) -> Vec<usize> {
    let mut indices = Vec::with_capacity(pages.len());
    if let Some(preferred_target_id) = preferred_target_id {
        if let Some(index) = page_index_for_target_id(pages, preferred_target_id) {
            indices.push(index);
        }
    }
    for (index, page) in pages.iter().enumerate() {
        if !indices.contains(&index) && page.url != "about:blank" && !page.url.is_empty() {
            indices.push(index);
        }
    }
    for index in 0..pages.len() {
        if !indices.contains(&index) {
            indices.push(index);
        }
    }
    indices
}

/// Converts common error messages into AI-friendly, actionable descriptions.
pub fn to_ai_friendly_error(error: &str) -> String {
    let lower = error.to_lowercase();
    // Preserve owner provenance before applying legacy presentation heuristics.
    // Page exceptions and typed transport causes can contain selector/timeout
    // words without being selector, job or no-effect evidence.
    if lower.starts_with("evaluate requires ")
        || error.starts_with("Evaluation error: ")
        || [
            "CDP error (",
            "CDP command timed out: ",
            "Failed to serialize CDP command: ",
            "Failed to send CDP command: ",
            "Failed to deserialize CDP response for ",
            "CDP WebSocket connect failed: ",
            "Navigation failed: ",
            "Timeout waiting for Page.",
            "Timeout waiting for load state: ",
            "Timeout waiting for networkidle",
            "Auto-launch failed: ",
            "Failed to connect: ",
            "Failed to send: ",
            "Failed to read: ",
            "Invalid response: ",
            "Failed to start daemon: ",
            "Daemon process exited during startup",
            "Daemon failed to start (",
        ]
        .iter()
        .any(|prefix| error.starts_with(prefix))
        || error.split_once(':').is_some_and(|(code, _)| {
            !code.is_empty()
                && code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
    {
        return error.to_string();
    }
    if lower.starts_with("strict mode violation") {
        return "Element matched multiple results. Use a more specific selector.".to_string();
    }
    if lower.starts_with("element is not visible") {
        return "Element exists but is not visible. Wait for it to become visible or scroll it into view."
            .to_string();
    }
    if lower.starts_with("element intercepted") {
        return "Another element is covering the target element. Try scrolling or closing overlays."
            .to_string();
    }
    if lower.contains("display_access_grant_timeout")
        || lower.contains("service_state_lock_timeout")
        || lower.contains("display_access_grant_failed")
        || lower.contains("route_display_unavailable")
        || lower.contains("route_pool_unavailable")
        || lower.contains("browser_window_not_visible")
        || lower.contains("display_probe_unavailable")
        || lower.contains("operator_presentation_")
        || lower.contains("operator-visible")
    {
        return error.to_string();
    }
    if lower.starts_with("timeout waiting for ") {
        return "Operation timed out. The page may still be loading or the element may not exist."
            .to_string();
    }
    if lower == "element not found"
        || lower.starts_with("element not found: ")
        || lower.starts_with("no element found for ")
    {
        return "Element not found. Verify the selector is correct and the element exists in the DOM."
            .to_string();
    }
    error.to_string()
}

#[derive(Debug, Clone)]
pub struct PageInfo {
    pub target_id: String,
    pub session_id: String,
    pub url: String,
    pub title: String,
    pub target_type: String, // "page" or "webview"
}

fn reusable_cold_launch_blank_index(pages: &[PageInfo]) -> Option<usize> {
    pages.iter().rposition(|page| {
        page.target_type == "page" && page.url == "about:blank" && page.title.is_empty()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitUntil {
    Load,
    DomContentLoaded,
    NetworkIdle,
    None,
}

impl WaitUntil {
    pub fn from_str(s: &str) -> Self {
        match s {
            "domcontentloaded" => Self::DomContentLoaded,
            "networkidle" => Self::NetworkIdle,
            "none" => Self::None,
            _ => Self::Load,
        }
    }
}

fn navigation_requires_eager_bootstrap(wait_until: WaitUntil) -> bool {
    wait_until == WaitUntil::NetworkIdle
}

pub enum BrowserProcess {
    Chrome(ChromeProcess),
    Lightpanda(LightpandaProcess),
}

/// Selects how much CDP instrumentation a newly launched local Chrome target
/// receives before its first action. The default remains the historical eager
/// posture; `navigation_minimal` is an experimental, local-launch-only mode.
const CDP_BOOTSTRAP_MODE_ENV: &str = "AGENT_BROWSER_CDP_BOOTSTRAP_MODE";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum CdpBootstrapMode {
    #[default]
    Eager,
    NavigationMinimal,
}

impl CdpBootstrapMode {
    fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "eager" => Ok(Self::Eager),
            "navigation_minimal" => Ok(Self::NavigationMinimal),
            _ => Err(format!(
                "Invalid {CDP_BOOTSTRAP_MODE_ENV} value '{value}'. Expected eager or navigation_minimal."
            )),
        }
    }

    #[cfg(test)]
    fn initial_methods(self) -> &'static [&'static str] {
        match self {
            Self::Eager => &[
                "Page.enable",
                "Runtime.enable",
                "Runtime.runIfWaitingForDebugger",
                "Network.enable",
                "Target.setAutoAttach",
            ],
            Self::NavigationMinimal => &["Page.enable"],
        }
    }

    fn for_local_launch() -> Result<Self, String> {
        match std::env::var(CDP_BOOTSTRAP_MODE_ENV) {
            Ok(value) => Self::parse(&value),
            Err(std::env::VarError::NotPresent) => Ok(Self::Eager),
            Err(std::env::VarError::NotUnicode(_)) => Err(format!(
                "Invalid {CDP_BOOTSTRAP_MODE_ENV} value. Expected eager or navigation_minimal."
            )),
        }
    }
}

async fn apply_cdp_eager_extensions(client: &CdpClient, session_id: &str) -> Result<(), String> {
    client
        .send_command_no_params("Runtime.enable", Some(session_id))
        .await?;
    let _ = client
        .send_command_no_params("Runtime.runIfWaitingForDebugger", Some(session_id))
        .await;
    client
        .send_command_no_params("Network.enable", Some(session_id))
        .await?;
    let _ = client
        .send_command(
            "Target.setAutoAttach",
            Some(json!({
                "autoAttach": true,
                "waitForDebuggerOnStart": false,
                "flatten": true
            })),
            Some(session_id),
        )
        .await;
    Ok(())
}

async fn apply_cdp_bootstrap(
    client: &CdpClient,
    session_id: &str,
    mode: CdpBootstrapMode,
) -> Result<(), String> {
    client
        .send_command_no_params("Page.enable", Some(session_id))
        .await?;
    if mode == CdpBootstrapMode::NavigationMinimal {
        return Ok(());
    }
    apply_cdp_eager_extensions(client, session_id).await
}

/// Shutdown remedy outcome used to classify browser health after close.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowserShutdownOutcome {
    pub pid: Option<u32>,
    pub polite_close_attempted: bool,
    pub polite_close_succeeded: bool,
    pub polite_close_failed: bool,
    pub exact_process_exited: bool,
    pub profile_lock_released: bool,
    pub force_kill_attempted: bool,
    pub force_kill_succeeded: bool,
    pub force_kill_failed: bool,
    pub errors: Vec<String>,
}

impl BrowserShutdownOutcome {
    pub fn controlled_relaunch_ready(&self) -> bool {
        self.exact_process_exited && self.profile_lock_released
    }

    pub fn browser_degraded(&self) -> bool {
        self.polite_close_failed
    }

    pub fn os_degraded_possible(&self) -> bool {
        self.force_kill_failed
    }

    fn merge_process_outcome(&mut self, outcome: ProcessShutdownOutcome) {
        self.pid = outcome.pid;
        self.exact_process_exited |= outcome.exact_process_exited;
        self.profile_lock_released |= outcome.profile_lock_released;
        self.force_kill_attempted |= outcome.force_kill_attempted;
        if outcome.force_kill_succeeded {
            self.force_kill_succeeded = true;
        }
        if outcome.force_kill_attempted && !outcome.force_kill_succeeded {
            self.force_kill_failed = true;
        }
        self.errors.extend(outcome.errors);
    }
}

impl BrowserProcess {
    pub fn mark_lifecycle_managed(
        &mut self,
        reviewed_process_tree: Option<crate::native::runtime_reconciliation::ReviewedProcessTree>,
    ) {
        if let BrowserProcess::Chrome(process) = self {
            process.mark_lifecycle_managed(reviewed_process_tree);
        }
    }

    pub fn approve_lifecycle_close(&mut self) {
        if let BrowserProcess::Chrome(process) = self {
            process.approve_lifecycle_close();
        }
    }

    pub fn lifecycle_close_is_approved(&self) -> bool {
        match self {
            BrowserProcess::Chrome(process) => process.lifecycle_close_is_approved(),
            BrowserProcess::Lightpanda(_) => true,
        }
    }

    pub fn kill(&mut self) {
        let _ = self.kill_with_outcome();
    }

    pub fn kill_with_outcome(&mut self) -> BrowserShutdownOutcome {
        match self {
            BrowserProcess::Chrome(p) => {
                let mut outcome = BrowserShutdownOutcome::default();
                outcome.merge_process_outcome(p.kill_with_outcome());
                outcome
            }
            BrowserProcess::Lightpanda(p) => {
                p.kill();
                BrowserShutdownOutcome {
                    force_kill_attempted: true,
                    force_kill_succeeded: true,
                    ..BrowserShutdownOutcome::default()
                }
            }
        }
    }

    pub fn wait_or_kill(&mut self, timeout: std::time::Duration) -> BrowserShutdownOutcome {
        match self {
            BrowserProcess::Chrome(p) => {
                let mut outcome = BrowserShutdownOutcome::default();
                outcome.merge_process_outcome(p.wait_or_kill(timeout));
                outcome
            }
            BrowserProcess::Lightpanda(p) => {
                p.kill();
                BrowserShutdownOutcome {
                    force_kill_attempted: true,
                    force_kill_succeeded: true,
                    ..BrowserShutdownOutcome::default()
                }
            }
        }
    }

    /// Non-blocking check whether the browser process has exited.
    pub fn has_exited(&mut self) -> bool {
        match self {
            BrowserProcess::Chrome(p) => p.has_exited(),
            BrowserProcess::Lightpanda(_) => false,
        }
    }

    /// Non-blocking check whether the browser process has exited with process evidence.
    pub fn poll_exit(&mut self) -> Option<ProcessExitObservation> {
        match self {
            BrowserProcess::Chrome(p) => p.poll_exit(),
            BrowserProcess::Lightpanda(_) => None,
        }
    }

    pub fn pid(&self) -> Option<u32> {
        match self {
            BrowserProcess::Chrome(p) => Some(p.id()),
            BrowserProcess::Lightpanda(p) => Some(p.id()),
        }
    }

    pub fn relinquish_for_handoff(&mut self) {
        match self {
            BrowserProcess::Chrome(process) => process.relinquish_for_handoff(),
            BrowserProcess::Lightpanda(process) => process.relinquish_for_handoff(),
        }
    }

    pub fn runtime_profile(&self) -> Option<&str> {
        match self {
            BrowserProcess::Chrome(p) => p.runtime_profile(),
            BrowserProcess::Lightpanda(_) => None,
        }
    }

    pub fn user_data_dir(&self) -> Option<&Path> {
        match self {
            BrowserProcess::Chrome(p) => Some(p.user_data_dir()),
            BrowserProcess::Lightpanda(_) => None,
        }
    }

    pub fn stderr_log_path(&self) -> Option<&Path> {
        match self {
            BrowserProcess::Chrome(p) => p.stderr_log_path(),
            BrowserProcess::Lightpanda(_) => None,
        }
    }

    pub fn display_name(&self) -> Option<&str> {
        match self {
            BrowserProcess::Chrome(p) => p.display_name(),
            BrowserProcess::Lightpanda(_) => None,
        }
    }
}

struct VerifiedLocalDownloadSource {
    endpoint: String,
    process: crate::process_identity::RecordedProcessIdentity,
}

pub struct BrowserManager {
    pub client: Arc<CdpClient>,
    browser_process: Option<BrowserProcess>,
    /// Profile metadata authenticated by retained service-owner recovery.
    retained_profile: Option<crate::runtime_profile::ResolvedProfile>,
    /// Current local endpoint/process proof, without lifecycle ownership.
    verified_local_download_source: Option<VerifiedLocalDownloadSource>,
    ws_url: String,
    pages: Vec<PageInfo>,
    active_page_index: usize,
    default_timeout_ms: u64,
    /// Stored download path from launch options, re-applied to new contexts (e.g., recording)
    pub download_path: Option<String>,
    /// Whether to ignore HTTPS certificate errors, re-applied to new contexts (e.g., recording)
    pub ignore_https_errors: bool,
    /// Origins visited during this session, used by save_state to collect cross-origin localStorage.
    visited_origins: HashSet<String>,
    bootstrap_mode: CdpBootstrapMode,
    eager_session_ids: HashSet<String>,
}

const LIGHTPANDA_CDP_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const LIGHTPANDA_CDP_CONNECT_POLL_INTERVAL: Duration = Duration::from_millis(100);
const LIGHTPANDA_TARGET_INIT_TIMEOUT: Duration = Duration::from_secs(10);
const RUNTIME_HANDOFF_TARGET_INIT_TIMEOUT: Duration = Duration::from_secs(2);

impl BrowserManager {
    pub(crate) fn owns_launched_browser_process(&self) -> bool {
        self.browser_process.is_some()
    }
    /// Journal a fixed launch phase on failure; private error text stays redacted.
    pub async fn launch(options: LaunchOptions, engine: Option<&str>) -> Result<Self, String> {
        let engine_name = engine.unwrap_or("chrome").to_string();
        let profile_configured = options.profile.is_some();
        let headed = !options.headless;
        let private_launch = options.private_launch_environment.is_some();
        let phase = std::sync::Mutex::new("validation");
        let mut cause = None;
        let result = Self::launch_inner(options, engine, &phase, &mut cause)
            .await
            .map_err(|error| {
                if private_launch {
                    "browser_private_launch_outcome_unknown".to_string()
                } else {
                    error
                }
            });
        if let Err(error) = result.as_ref() {
            let record = ServiceFailureRecord::new(
                ServiceFailureCategory::BrowserLaunch,
                "browser_manager",
                "launch",
                "browser_launch_failed",
                error,
            )
            .with_action("open")
            .with_details(json!({
                "engine": engine_name,
                "phase": *phase.lock().expect("launch phase lock poisoned"),
                "causeCode": cause,
                "profileConfigured": profile_configured,
                "headed": headed,
            }));
            append_service_failure_best_effort(&record);
        }
        result
    }

    async fn launch_inner(
        options: LaunchOptions,
        engine: Option<&str>,
        phase: &std::sync::Mutex<&'static str>,
        cause: &mut Option<&'static str>,
    ) -> Result<Self, String> {
        let engine = engine.unwrap_or("chrome");
        let bootstrap_mode = if engine == "chrome" {
            CdpBootstrapMode::for_local_launch()?
        } else {
            CdpBootstrapMode::Eager
        };

        match engine {
            "chrome" => {
                validate_launch_options(
                    options.extensions.as_deref(),
                    false,
                    options.profile.as_deref(),
                    options.storage_state.as_deref(),
                    options.allow_file_access,
                    options.executable_path.as_deref(),
                )?;
            }
            "lightpanda" => {
                validate_lightpanda_options(&options)?;
            }
            _ => {
                return Err(format!(
                    "Unknown engine '{}'. Supported engines: chrome, lightpanda",
                    engine
                ));
            }
        }

        let ignore_https_errors = options.ignore_https_errors;
        let user_agent = options.user_agent.clone();
        let color_scheme = options.color_scheme.clone();
        let download_path = options.download_path.clone();

        *phase.lock().expect("launch phase lock poisoned") = "process_endpoint";
        let (ws_url, process) = match engine {
            "lightpanda" => {
                let lp_options = LightpandaLaunchOptions {
                    executable_path: options.executable_path.clone(),
                    proxy: options.proxy.clone(),
                    port: None,
                };
                let lp = launch_lightpanda(&lp_options).await?;
                let url = lp.ws_url.clone();
                (url, BrowserProcess::Lightpanda(lp))
            }
            _ => {
                let (launch, launch_cause) = tokio::task::spawn_blocking(move || {
                    let mut launch_cause = None;
                    let launch = launch_chrome(&options, &mut launch_cause);
                    (launch, launch_cause)
                })
                .await
                .map_err(|e| format!("Chrome launch task failed: {}", e))?;
                *cause = launch_cause;
                let chrome = launch?;
                let url = chrome.ws_url.clone();
                (url, BrowserProcess::Chrome(chrome))
            }
        };

        *phase.lock().expect("launch phase lock poisoned") = "protocol_initialization";
        let mut manager = if engine == "lightpanda" {
            initialize_lightpanda_manager(ws_url, process).await?
        } else {
            *phase.lock().expect("launch phase lock poisoned") = "cdp_connect";
            let client = Arc::new(CdpClient::connect(&ws_url).await?);
            let mut manager = Self {
                client,
                browser_process: Some(process),

                retained_profile: None,
                verified_local_download_source: None,
                ws_url,
                pages: Vec::new(),
                active_page_index: 0,
                default_timeout_ms: 25_000,
                download_path: download_path.clone(),
                ignore_https_errors,
                visited_origins: HashSet::new(),
                bootstrap_mode,
                eager_session_ids: HashSet::new(),
            };
            *phase.lock().expect("launch phase lock poisoned") = "target_discovery";
            manager.discover_and_attach_targets().await?;
            manager
        };

        *phase.lock().expect("launch phase lock poisoned") = "active_session";
        let session_id = manager.active_session_id()?.to_string();

        if ignore_https_errors {
            let _ = manager
                .client
                .send_command(
                    "Security.setIgnoreCertificateErrors",
                    Some(json!({ "ignore": true })),
                    Some(&session_id),
                )
                .await;
        }

        if let Some(ref ua) = user_agent {
            let _ = manager
                .client
                .send_command(
                    "Emulation.setUserAgentOverride",
                    Some(json!({ "userAgent": ua })),
                    Some(&session_id),
                )
                .await;
        }

        if let Some(ref scheme) = color_scheme {
            let _ = manager
                .client
                .send_command(
                    "Emulation.setEmulatedMedia",
                    Some(json!({ "features": [{ "name": "prefers-color-scheme", "value": scheme }] })),
                    Some(&session_id),
                )
                .await;
        }

        // Establish a stable download destination before exposing a newly owned
        // Chrome to clients. Individual captures must preserve the context policy.
        if engine != "lightpanda" {
            *phase.lock().expect("launch phase lock poisoned") = "download_policy";
            let path = download_path
                .map(std::path::PathBuf::from)
                .or_else(|| {
                    manager
                        .browser_user_data_dir()
                        .map(|root| root.join("agent-browser-downloads"))
                })
                .ok_or("download_launch_policy_unavailable: owned profile directory missing")?;
            std::fs::create_dir_all(&path)
                .map_err(|error| format!("download_launch_policy_unavailable: {error}"))?;
            let path = path
                .canonicalize()
                .map_err(|error| format!("download_launch_policy_unavailable: {error}"))?;
            manager.download_path = Some(path.to_string_lossy().into_owned());
            manager
                .client
                .send_command(
                    "Browser.setDownloadBehavior",
                    Some(
                        json!({ "behavior": "allow", "downloadPath": path, "eventsEnabled": true }),
                    ),
                    None,
                )
                .await
                .map_err(|error| format!("download_launch_policy_unavailable: {error}"))?;
        }

        Ok(manager)
    }

    /// Attach to a verified shared profile without selecting or activating a peer tab.
    pub(crate) async fn connect_cdp_background(
        ws_url: String,
        client: Arc<CdpClient>,
    ) -> Result<Self, String> {
        let mut manager = Self {
            client,
            browser_process: None,
            retained_profile: None,
            verified_local_download_source: None,
            ws_url,
            pages: Vec::new(),
            active_page_index: 0,
            default_timeout_ms: 25_000,
            download_path: None,
            ignore_https_errors: false,
            visited_origins: HashSet::new(),
            bootstrap_mode: CdpBootstrapMode::Eager,
            eager_session_ids: HashSet::new(),
        };
        manager
            .discover_and_attach_targets_with_activation(false)
            .await?;
        Ok(manager)
    }

    pub async fn connect_cdp(url: &str) -> Result<Self, String> {
        Self::connect_cdp_inner(url, false, None).await
    }

    /// Reconnect only the already-authorized retained target. Unlike ordinary
    /// discovery, this path never creates a tab or falls back to a peer target.
    pub(crate) async fn connect_retained_service_tab(
        url: &str,
        target_id: &str,
        verified_profile: crate::runtime_profile::ResolvedProfile,
    ) -> Result<Self, String> {
        let ws_url = resolve_cdp_url(url).await?;
        let client = Arc::new(CdpClient::connect(&ws_url).await?);
        let result: GetTargetsResult = client
            .send_command_typed("Target.getTargets", &json!({}), None)
            .await?;
        let target = result
            .target_infos
            .into_iter()
            .find(|target| target.target_id == target_id && should_track_target(target))
            .ok_or_else(|| {
                "service_tab_recovery_target_missing: original target is absent".to_string()
            })?;
        let attached: AttachToTargetResult = client
            .send_command_typed(
                "Target.attachToTarget",
                &AttachToTargetParams {
                    target_id: target.target_id.clone(),
                    flatten: true,
                },
                None,
            )
            .await?;
        let manager = Self {
            client,
            browser_process: None,

            retained_profile: Some(verified_profile),
            verified_local_download_source: None,
            ws_url,
            pages: vec![PageInfo {
                target_id: target.target_id,
                session_id: attached.session_id.clone(),
                url: target.url,
                title: target.title,
                target_type: target.target_type,
            }],
            active_page_index: 0,
            default_timeout_ms: 25_000,
            download_path: None,
            ignore_https_errors: false,
            visited_origins: HashSet::new(),
            bootstrap_mode: CdpBootstrapMode::Eager,
            eager_session_ids: HashSet::new(),
        };
        manager.enable_domains(&attached.session_id).await?;
        Ok(manager)
    }

    pub async fn connect_cdp_for_handoff(
        url: &str,
        preferred_target_id: Option<&str>,
    ) -> Result<Self, String> {
        let ws_url = resolve_cdp_url(url).await?;
        let client = Arc::new(CdpClient::connect(&ws_url).await?);
        let mut manager = Self {
            client,
            browser_process: None,

            retained_profile: None,
            verified_local_download_source: None,
            ws_url,
            pages: Vec::new(),
            active_page_index: 0,
            default_timeout_ms: 25_000,
            download_path: None,
            ignore_https_errors: false,
            visited_origins: HashSet::new(),
            bootstrap_mode: CdpBootstrapMode::Eager,
            eager_session_ids: HashSet::new(),
        };
        manager
            .discover_and_attach_retained_targets_for_handoff(preferred_target_id)
            .await?;
        Ok(manager)
    }

    /// Connect to a provider CDP proxy where the WebSocket IS the page session.
    /// Skips browser-level Target.* commands that most proxies don't support.
    pub async fn connect_cdp_direct(url: &str) -> Result<Self, String> {
        Self::connect_cdp_inner(url, true, None).await
    }

    pub async fn connect_cdp_with_headers(
        url: &str,
        headers: Option<Vec<(String, String)>>,
    ) -> Result<Self, String> {
        Self::connect_cdp_inner(url, false, headers).await
    }

    async fn connect_cdp_inner(
        url: &str,
        direct_page: bool,
        headers: Option<Vec<(String, String)>>,
    ) -> Result<Self, String> {
        let ws_url = resolve_cdp_url(url).await?;
        let client = Arc::new(CdpClient::connect_with_headers(&ws_url, headers).await?);
        let mut manager = Self {
            client,
            browser_process: None,

            retained_profile: None,
            verified_local_download_source: None,
            ws_url,
            pages: Vec::new(),
            active_page_index: 0,
            default_timeout_ms: 25_000,
            download_path: None,
            ignore_https_errors: false,
            visited_origins: HashSet::new(),
            bootstrap_mode: CdpBootstrapMode::Eager,
            eager_session_ids: HashSet::new(),
        };

        if direct_page {
            manager.pages.push(PageInfo {
                target_id: "provider-page".to_string(),
                session_id: String::new(),
                url: String::new(),
                title: String::new(),
                target_type: "page".to_string(),
            });
            manager.active_page_index = 0;
            manager.enable_domains_direct().await?;
        } else {
            manager.discover_and_attach_targets().await?;
        }
        Ok(manager)
    }

    pub async fn connect_auto() -> Result<Self, String> {
        let ws_url = auto_connect_cdp().await?;
        Self::connect_cdp(&ws_url).await
    }

    async fn discover_and_attach_targets(&mut self) -> Result<(), String> {
        self.discover_and_attach_targets_with_activation(true).await
    }

    async fn discover_and_attach_targets_with_activation(
        &mut self,
        activate: bool,
    ) -> Result<(), String> {
        self.client
            .send_command_typed::<_, Value>(
                "Target.setDiscoverTargets",
                &SetDiscoverTargetsParams { discover: true },
                None,
            )
            .await?;

        let result: GetTargetsResult = self
            .client
            .send_command_typed("Target.getTargets", &json!({}), None)
            .await?;

        let page_targets: Vec<TargetInfo> = result
            .target_infos
            .into_iter()
            .filter(should_track_target)
            .collect();

        if page_targets.is_empty() && !activate {
            return Ok(());
        }
        if page_targets.is_empty() {
            // Create a new tab
            let result: CreateTargetResult = self
                .client
                .send_command_typed(
                    "Target.createTarget",
                    &CreateTargetParams {
                        url: "about:blank".to_string(),
                    },
                    None,
                )
                .await?;

            let attach_result: AttachToTargetResult = self
                .client
                .send_command_typed(
                    "Target.attachToTarget",
                    &AttachToTargetParams {
                        target_id: result.target_id.clone(),
                        flatten: true,
                    },
                    None,
                )
                .await?;

            self.pages.push(PageInfo {
                target_id: result.target_id,
                session_id: attach_result.session_id.clone(),
                url: "about:blank".to_string(),
                title: String::new(),
                target_type: "page".to_string(),
            });
            self.active_page_index = 0;
            if activate {
                self.activate_page(self.active_page_index).await?;
            }
            self.enable_domains(&attach_result.session_id).await?;
        } else {
            for target in &page_targets {
                let attach_result: AttachToTargetResult = self
                    .client
                    .send_command_typed(
                        "Target.attachToTarget",
                        &AttachToTargetParams {
                            target_id: target.target_id.clone(),
                            flatten: true,
                        },
                        None,
                    )
                    .await?;

                self.pages.push(PageInfo {
                    target_id: target.target_id.clone(),
                    session_id: attach_result.session_id.clone(),
                    url: target.url.clone(),
                    title: target.title.clone(),
                    target_type: target.target_type.clone(),
                });
            }

            self.active_page_index = self
                .pages
                .iter()
                .position(|page| page.url != "about:blank" && !page.url.is_empty())
                .unwrap_or(0);
            let session_id = self.pages[self.active_page_index].session_id.clone();
            if activate {
                self.activate_page(self.active_page_index).await?;
            }
            self.enable_domains(&session_id).await?;
        }

        Ok(())
    }

    async fn discover_and_attach_retained_targets_for_handoff(
        &mut self,
        preferred_target_id: Option<&str>,
    ) -> Result<(), String> {
        self.client
            .send_command_typed::<_, Value>(
                "Target.setDiscoverTargets",
                &SetDiscoverTargetsParams { discover: true },
                None,
            )
            .await?;

        let result: GetTargetsResult = self
            .client
            .send_command_typed("Target.getTargets", &json!({}), None)
            .await?;
        let page_targets: Vec<TargetInfo> = result
            .target_infos
            .into_iter()
            .filter(should_track_target)
            .collect();
        if page_targets.is_empty() {
            return Err("Runtime handoff found no retained page targets".to_string());
        }

        for target in &page_targets {
            let attach_result: AttachToTargetResult = self
                .client
                .send_command_typed(
                    "Target.attachToTarget",
                    &AttachToTargetParams {
                        target_id: target.target_id.clone(),
                        flatten: true,
                    },
                    None,
                )
                .await?;
            self.pages.push(PageInfo {
                target_id: target.target_id.clone(),
                session_id: attach_result.session_id,
                url: target.url.clone(),
                title: target.title.clone(),
                target_type: target.target_type.clone(),
            });
        }

        let candidates = runtime_handoff_candidate_indices(&self.pages, preferred_target_id);
        let mut last_error = None;
        for index in candidates.iter().copied() {
            let session_id = self.pages[index].session_id.clone();
            match self
                .enable_domains_with_timeout(&session_id, RUNTIME_HANDOFF_TARGET_INIT_TIMEOUT)
                .await
            {
                Ok(()) => {
                    self.active_page_index = index;
                    self.activate_page(index).await?;
                    return Ok(());
                }
                Err(error) => last_error = Some(error),
            }
        }

        Err(format!(
            "Runtime handoff could not initialize any of {} retained page targets: {}",
            candidates.len(),
            last_error.unwrap_or_else(|| "no candidate was attempted".to_string())
        ))
    }

    pub async fn enable_domains_pub(&self, session_id: &str) -> Result<(), String> {
        self.enable_domains(session_id).await
    }

    async fn activate_target(&self, target_id: &str) -> Result<(), String> {
        self.client
            .send_command_typed::<_, Value>(
                "Target.activateTarget",
                &ActivateTargetParams {
                    target_id: target_id.to_string(),
                },
                None,
            )
            .await?;
        Ok(())
    }

    async fn activate_page(&self, index: usize) -> Result<(), String> {
        let target_id = self
            .pages
            .get(index)
            .map(|page| page.target_id.clone())
            .ok_or_else(|| format!("Tab index {index} out of range"))?;
        self.activate_target(&target_id).await
    }

    async fn enable_domains(&self, session_id: &str) -> Result<(), String> {
        apply_cdp_bootstrap(&self.client, session_id, self.bootstrap_mode).await
    }

    async fn ensure_eager_domains(&mut self, session_id: &str) -> Result<(), String> {
        if self.bootstrap_mode == CdpBootstrapMode::Eager
            || self.eager_session_ids.contains(session_id)
        {
            return Ok(());
        }
        apply_cdp_eager_extensions(&self.client, session_id).await?;
        self.eager_session_ids.insert(session_id.to_string());
        Ok(())
    }

    async fn enable_domains_with_timeout(
        &self,
        session_id: &str,
        timeout: Duration,
    ) -> Result<(), String> {
        self.client
            .send_command_with_timeout("Page.enable", None, Some(session_id), timeout)
            .await
            .map_err(|error| error.to_string())?;
        self.client
            .send_command_with_timeout("Runtime.enable", None, Some(session_id), timeout)
            .await
            .map_err(|error| error.to_string())?;
        let _ = self
            .client
            .send_command_with_timeout(
                "Runtime.runIfWaitingForDebugger",
                None,
                Some(session_id),
                timeout,
            )
            .await;
        self.client
            .send_command_with_timeout("Network.enable", None, Some(session_id), timeout)
            .await
            .map_err(|error| error.to_string())?;
        let _ = self
            .client
            .send_command_with_timeout(
                "Target.setAutoAttach",
                Some(json!({
                    "autoAttach": true,
                    "waitForDebuggerOnStart": false,
                    "flatten": true
                })),
                Some(session_id),
                timeout,
            )
            .await;
        Ok(())
    }

    /// Enable domains on a direct page connection (no session_id needed).
    async fn enable_domains_direct(&self) -> Result<(), String> {
        self.client
            .send_command_no_params("Page.enable", None)
            .await?;
        self.client
            .send_command_no_params("Runtime.enable", None)
            .await?;
        let _ = self
            .client
            .send_command_no_params("Runtime.runIfWaitingForDebugger", None)
            .await;
        self.client
            .send_command_no_params("Network.enable", None)
            .await?;
        Ok(())
    }

    pub fn active_session_id(&self) -> Result<&str, String> {
        self.pages
            .get(self.active_page_index)
            .map(|p| p.session_id.as_str())
            .ok_or_else(|| "No active page".to_string())
    }

    pub async fn navigate(&mut self, url: &str, wait_until: WaitUntil) -> Result<Value, String> {
        let mut session_id = self.active_session_id()?.to_string();
        if navigation_requires_eager_bootstrap(wait_until) {
            self.ensure_eager_domains(&session_id).await?;
        }
        let mut lifecycle_rx = self.client.subscribe();

        let nav_params = PageNavigateParams {
            url: url.to_string(),
            referrer: None,
        };

        let nav_result: PageNavigateResult = match self
            .client
            .send_command_typed("Page.navigate", &nav_params, Some(&session_id))
            .await
        {
            Ok(result) => result,
            Err(err)
                if err.contains("CDP response channel closed")
                    || err.contains("Session with given id not found")
                    || err.contains("No session with given id") =>
            {
                session_id = self.reattach_active_page_session().await?;
                self.client
                    .send_command_typed("Page.navigate", &nav_params, Some(&session_id))
                    .await?
            }
            Err(err) => return Err(err),
        };

        if let Some(ref error_text) = nav_result.error_text {
            return Err(format!("Navigation failed: {}", error_text));
        }

        // Only wait for lifecycle events if Chrome created a new loader (full navigation).
        // If loader_id is None, it was a same-document navigation (e.g., hash routing)
        // which does not fire Page.loadEventFired or Page.domContentEventFired.
        if nav_result.loader_id.is_some() && wait_until != WaitUntil::None {
            self.wait_for_lifecycle(wait_until, &session_id, &mut lifecycle_rx)
                .await?;
        }

        // Navigation metadata belongs to the browser-level Target domain. Do
        // not make an otherwise successful navigation depend on renderer-side
        // Runtime.evaluate calls for location.href and document.title. A busy
        // or wedged renderer can still have authoritative URL/title metadata in
        // Target.getTargetInfo.
        let (page_url, title) = self
            .refresh_active_target_metadata()
            .await
            .unwrap_or_else(|_| {
                let fallback = self.pages.get(self.active_page_index);
                (
                    fallback
                        .map(|page| page.url.clone())
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| url.to_string()),
                    fallback.map(|page| page.title.clone()).unwrap_or_default(),
                )
            });

        // Track visited origin for cross-origin localStorage collection in save_state
        if let Ok(parsed) = url::Url::parse(&page_url) {
            let origin = parsed.origin().ascii_serialization();
            if origin != "null" {
                self.visited_origins.insert(origin);
            }
        }

        if let Some(page) = self.pages.get_mut(self.active_page_index) {
            page.url = page_url.clone();
            page.title = title.clone();
        }

        Ok(json!({ "url": page_url, "title": title }))
    }

    async fn reattach_active_page_session(&mut self) -> Result<String, String> {
        let target_id = self.active_target_id()?.to_string();
        let attach_result: AttachToTargetResult = self
            .client
            .send_command_typed(
                "Target.attachToTarget",
                &AttachToTargetParams {
                    target_id: target_id.clone(),
                    flatten: true,
                },
                None,
            )
            .await?;
        self.update_page_session(&target_id, &attach_result.session_id);
        self.activate_target(&target_id).await?;
        self.enable_domains(&attach_result.session_id).await?;
        Ok(attach_result.session_id)
    }

    pub async fn refresh_active_page_session(&mut self) -> Result<String, String> {
        self.reattach_active_page_session().await
    }

    pub async fn reconnect_client(&mut self) -> Result<(), String> {
        let previous_active_target = self.active_target_id().ok().map(|s| s.to_string());
        let new_client = Arc::new(CdpClient::connect(&self.ws_url).await?);
        self.client = new_client;
        self.pages.clear();
        self.active_page_index = 0;

        self.discover_and_attach_targets().await?;

        if let Some(target_id) = previous_active_target {
            if let Some(index) = self.pages.iter().position(|p| p.target_id == target_id) {
                self.active_page_index = index;
                let session_id = self.pages[index].session_id.clone();
                self.activate_page(index).await?;
                self.enable_domains(&session_id).await?;
            }
        }

        Ok(())
    }

    async fn wait_for_lifecycle(
        &self,
        wait_until: WaitUntil,
        session_id: &str,
        rx: &mut broadcast::Receiver<CdpEvent>,
    ) -> Result<(), String> {
        let event_name = match wait_until {
            WaitUntil::Load => "Page.loadEventFired",
            WaitUntil::DomContentLoaded => "Page.domContentEventFired",
            WaitUntil::NetworkIdle => return self.wait_for_network_idle(session_id, rx).await,
            WaitUntil::None => return Ok(()),
        };

        let timeout = tokio::time::Duration::from_millis(self.default_timeout_ms);

        tokio::time::timeout(timeout, async {
            loop {
                match rx.recv().await {
                    Ok(event) => {
                        if event.method == event_name
                            && event.session_id.as_deref() == Some(session_id)
                        {
                            return Ok(());
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            Err("Event stream closed".to_string())
        })
        .await
        .map_err(|_| format!("Timeout waiting for {}", event_name))?
    }

    async fn wait_for_network_idle(
        &self,
        session_id: &str,
        rx: &mut broadcast::Receiver<CdpEvent>,
    ) -> Result<(), String> {
        let timeout = tokio::time::Duration::from_millis(self.default_timeout_ms);
        poll_network_idle(session_id, rx, timeout).await
    }

    pub async fn get_url(&self) -> Result<String, String> {
        let result = self.evaluate_simple("location.href").await?;
        Ok(result.as_str().unwrap_or("").to_string())
    }

    pub async fn get_title(&self) -> Result<String, String> {
        let result = self.evaluate_simple("document.title").await?;
        Ok(result.as_str().unwrap_or("").to_string())
    }

    pub async fn get_content(&self) -> Result<String, String> {
        let result = self
            .evaluate_simple("document.documentElement.outerHTML")
            .await?;
        Ok(result.as_str().unwrap_or("").to_string())
    }

    pub async fn evaluate(&self, script: &str, _args: Option<Value>) -> Result<Value, String> {
        self.evaluate_with_timeout(script, self.default_timeout_ms)
            .await
    }

    pub async fn evaluate_with_timeout(
        &self,
        script: &str,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        self.evaluate_impl(script, timeout_ms, None).await
    }

    /// Sample only the Runtime.evaluate transport round trip when selected.
    pub(crate) async fn evaluate_with_latency(
        &self,
        script: &str,
        timeout_ms: u64,
        samples: &mut Vec<Value>,
    ) -> Result<Value, String> {
        self.evaluate_impl(script, timeout_ms, Some(samples)).await
    }

    async fn evaluate_impl(
        &self,
        script: &str,
        timeout_ms: u64,
        samples: Option<&mut Vec<Value>>,
    ) -> Result<Value, String> {
        let session_id = self.active_session_id()?.to_string();
        let request = bounded_evaluation_request(script, timeout_ms);
        let capture = samples
            .as_ref()
            .map(|_| crate::connection::latency::PhaseCapture::start("cdp"));
        let result = self
            .client
            .send_command_with_timeout(
                "Runtime.evaluate",
                Some(request.params),
                Some(&session_id),
                request.transport_timeout,
            )
            .await;
        if let (Some(capture), Some(samples)) = (capture, samples) {
            crate::connection::latency::finish(
                capture,
                "Runtime.evaluate CDP command round trip",
                samples,
            );
        }
        let result = result.map_err(|error| error.to_string())?;
        let result: EvaluateResult = serde_json::from_value(result).map_err(|error| {
            format!("Failed to deserialize CDP response for Runtime.evaluate: {error}")
        })?;

        if let Some(ref details) = result.exception_details {
            let msg = details
                .exception
                .as_ref()
                .and_then(|e| e.description.as_deref())
                .unwrap_or(&details.text);
            return Err(format!("Evaluation error: {}", msg));
        }

        Ok(result.result.value.unwrap_or(Value::Null))
    }

    pub async fn refresh_active_target_metadata(&mut self) -> Result<(String, String), String> {
        let target_id = self.active_target_id()?.to_string();
        let result: GetTargetInfoResult = self
            .client
            .send_command_typed(
                "Target.getTargetInfo",
                &GetTargetInfoParams {
                    target_id: target_id.clone(),
                },
                None,
            )
            .await?;
        let metadata = navigation_metadata(&result.target_info, "");
        self.update_page_target_info(&result.target_info);
        Ok(metadata)
    }

    async fn evaluate_simple(&self, expression: &str) -> Result<Value, String> {
        self.evaluate(expression, None).await
    }

    pub async fn wait_for_lifecycle_external(
        &self,
        wait_until: WaitUntil,
        session_id: &str,
    ) -> Result<(), String> {
        let mut rx = self.client.subscribe();
        self.wait_for_lifecycle(wait_until, session_id, &mut rx)
            .await
    }

    pub async fn close_with_outcome(&mut self) -> Result<BrowserShutdownOutcome, String> {
        let mut outcome = BrowserShutdownOutcome::default();
        if self
            .browser_process
            .as_ref()
            .is_some_and(|process| !process.lifecycle_close_is_approved())
        {
            return Err("runtime_lifecycle_close_not_approved".to_string());
        }
        if self.browser_process.is_some() {
            // Only send Browser.close when we launched the browser ourselves.
            // For external connections (--auto-connect, --cdp) we just disconnect
            // without shutting down the user's browser.
            outcome.polite_close_attempted = true;
            if std::env::var_os("AGENT_BROWSER_TEST_FORCE_POLITE_CLOSE_FAILURE").is_some() {
                outcome.polite_close_failed = true;
                outcome
                    .errors
                    .push("Polite browser close failed: forced by smoke test".to_string());
            } else {
                match self
                    .client
                    .send_command_no_params("Browser.close", None)
                    .await
                {
                    Ok(_) => outcome.polite_close_succeeded = true,
                    Err(err) => {
                        outcome.polite_close_failed = true;
                        outcome
                            .errors
                            .push(format!("Polite browser close failed: {}", err));
                    }
                }
            }
        }

        if let Some(mut process) = self.browser_process.take() {
            let timeout = std::time::Duration::from_secs(5);
            let process_outcome =
                tokio::task::spawn_blocking(move || process.wait_or_kill(timeout))
                    .await
                    .map_err(|err| format!("Failed to join browser shutdown task: {}", err))?;
            outcome.pid = process_outcome.pid;
            outcome.exact_process_exited |= process_outcome.exact_process_exited;
            outcome.profile_lock_released |= process_outcome.profile_lock_released;
            outcome.force_kill_attempted |= process_outcome.force_kill_attempted;
            if process_outcome.force_kill_succeeded {
                outcome.force_kill_succeeded = true;
            }
            if process_outcome.force_kill_failed {
                outcome.force_kill_failed = true;
            }
            outcome.errors.extend(process_outcome.errors);
        }

        Ok(outcome)
    }

    pub async fn close(&mut self) -> Result<(), String> {
        self.close_with_outcome().await.map(|_| ())
    }

    pub fn mark_lifecycle_managed(
        &mut self,
        reviewed_process_tree: Option<crate::native::runtime_reconciliation::ReviewedProcessTree>,
    ) {
        if let Some(process) = self.browser_process.as_mut() {
            process.mark_lifecycle_managed(reviewed_process_tree);
        }
    }

    pub fn approve_lifecycle_close(&mut self) {
        if let Some(process) = self.browser_process.as_mut() {
            process.approve_lifecycle_close();
        }
    }

    /// Disconnect from a launched persistent runtime-profile browser without
    /// shutting it down. This intentionally relinquishes process ownership so
    /// the daemon can end while Chrome keeps running for later reuse.
    pub fn detach_runtime_browser(&mut self) -> Result<(), String> {
        let runtime_profile = self
            .browser_process
            .as_ref()
            .and_then(BrowserProcess::runtime_profile);
        if runtime_profile.is_none() {
            return Err("Can only leave open a launched managed runtime profile".to_string());
        }
        self.relinquish_browser_for_handoff();
        Ok(())
    }

    /// Relinquish an owned local browser, or disconnect from an already
    /// attached browser, without closing the browser process.
    pub fn relinquish_browser_for_handoff(&mut self) {
        if let Some(mut process) = self.browser_process.take() {
            process.relinquish_for_handoff();
        }
    }

    pub fn has_pages(&self) -> bool {
        !self.pages.is_empty()
    }

    pub fn default_timeout_ms(&self) -> u64 {
        self.default_timeout_ms
    }

    /// Checks if the CDP connection is alive by sending a simple command.
    /// Returns false if the command times out or fails.
    pub async fn is_connection_alive(&self) -> bool {
        let timeout = tokio::time::Duration::from_secs(3);
        let result = tokio::time::timeout(
            timeout,
            self.client
                .send_command_no_params("Browser.getVersion", None),
        )
        .await;

        match result {
            Ok(Ok(_)) => true,
            Ok(Err(_)) | Err(_) => false,
        }
    }

    /// Non-blocking check whether the locally-launched browser process has exited
    /// (crashed or terminated). Also reaps the zombie if it has exited.
    /// Returns false for external CDP connections (no child process to monitor).
    pub fn has_process_exited(&mut self) -> bool {
        if let Some(ref mut process) = self.browser_process {
            process.has_exited()
        } else {
            false
        }
    }

    /// Non-blocking process-exit observation for locally launched browsers.
    pub fn poll_process_exit(&mut self) -> Option<ProcessExitObservation> {
        self.browser_process
            .as_mut()
            .and_then(|process| process.poll_exit())
    }

    pub fn get_cdp_url(&self) -> &str {
        &self.ws_url
    }

    /// Returns the Chrome debug server address as "host:port".
    pub fn chrome_host_port(&self) -> &str {
        let stripped = self
            .ws_url
            .strip_prefix("ws://")
            .or_else(|| self.ws_url.strip_prefix("wss://"))
            .unwrap_or(&self.ws_url);
        stripped.split('/').next().unwrap_or(stripped)
    }

    pub fn active_target_id(&self) -> Result<&str, String> {
        self.pages
            .get(self.active_page_index)
            .map(|p| p.target_id.as_str())
            .ok_or_else(|| "No active page".to_string())
    }

    pub fn active_page_url(&self) -> Option<&str> {
        self.pages
            .get(self.active_page_index)
            .map(|p| p.url.as_str())
    }

    pub fn active_page_title(&self) -> Option<&str> {
        self.pages
            .get(self.active_page_index)
            .map(|p| p.title.as_str())
    }

    pub fn set_active_page_url(&mut self, url: &str) {
        if let Some(page) = self.pages.get_mut(self.active_page_index) {
            page.url = url.to_string();
        }
    }

    pub fn set_active_page_metadata(&mut self, url: Option<&str>, title: Option<&str>) {
        if let Some(page) = self.pages.get_mut(self.active_page_index) {
            if let Some(url) = url {
                page.url = url.to_string();
            }
            if let Some(title) = title {
                page.title = title.to_string();
            }
        }
    }

    pub fn set_page_metadata_for_target(
        &mut self,
        target_id: &str,
        url: Option<&str>,
        title: Option<&str>,
    ) -> bool {
        if let Some(page) = self
            .pages
            .iter_mut()
            .find(|page| page.target_id == target_id)
        {
            if let Some(url) = url {
                page.url = url.to_string();
            }
            if let Some(title) = title {
                page.title = title.to_string();
            }
            return true;
        }
        false
    }

    /// Returns true if this manager was connected via CDP (as opposed to local launch).
    pub fn is_cdp_connection(&self) -> bool {
        self.browser_process.is_none()
    }

    /// Ensures the browser has at least one page. If `pages` is empty, creates a new
    /// about:blank page and attaches to it.
    pub async fn ensure_page(&mut self) -> Result<(), String> {
        if !self.pages.is_empty() {
            return Ok(());
        }

        let result: CreateTargetResult = self
            .client
            .send_command_typed(
                "Target.createTarget",
                &CreateTargetParams {
                    url: "about:blank".to_string(),
                },
                None,
            )
            .await?;

        let attach_result: AttachToTargetResult = self
            .client
            .send_command_typed(
                "Target.attachToTarget",
                &AttachToTargetParams {
                    target_id: result.target_id.clone(),
                    flatten: true,
                },
                None,
            )
            .await?;

        self.pages.push(PageInfo {
            target_id: result.target_id,
            session_id: attach_result.session_id.clone(),
            url: "about:blank".to_string(),
            title: String::new(),
            target_type: "page".to_string(),
        });
        self.active_page_index = 0;
        self.enable_domains(&attach_result.session_id).await?;

        Ok(())
    }

    // -----------------------------------------------------------------------
    // Tab management
    // -----------------------------------------------------------------------

    /// Checks if `active_page_index` is still valid and adjusts it if not
    /// (e.g., after a tab was closed).
    pub fn update_active_page_if_needed(&mut self) {
        if self.pages.is_empty() {
            self.active_page_index = 0;
            return;
        }
        if self.active_page_index >= self.pages.len() {
            self.active_page_index = self.pages.len() - 1;
        }
    }

    pub fn tab_list(&self, verbose: bool) -> Vec<Value> {
        self.pages
            .iter()
            .enumerate()
            .map(|(i, p)| {
                if verbose {
                    json!({
                        "index": i,
                        "title": p.title,
                        "url": p.url,
                        "type": p.target_type,
                        "active": i == self.active_page_index,
                        "targetId": p.target_id,
                        "sessionId": p.session_id,
                    })
                } else {
                    json!({
                        "index": i,
                        "title": p.title,
                        "url": p.url,
                        "type": p.target_type,
                        "active": i == self.active_page_index,
                    })
                }
            })
            .collect()
    }

    pub async fn tab_new(&mut self, url: Option<&str>) -> Result<Value, String> {
        self.tab_new_with_activation(url, true).await
    }

    /// Create a task tab while leaving the current desktop's foreground selection alone.
    pub(crate) async fn tab_new_background(&mut self, url: Option<&str>) -> Result<Value, String> {
        self.tab_new_with_activation(url, false).await
    }

    async fn tab_new_with_activation(
        &mut self,
        url: Option<&str>,
        activate: bool,
    ) -> Result<Value, String> {
        let target_url = url.unwrap_or("about:blank");

        let result: CreateTargetResult = self
            .client
            .send_command_typed(
                "Target.createTarget",
                &json!({ "url": target_url, "background": !activate }),
                None,
            )
            .await?;

        let attach: AttachToTargetResult = self
            .client
            .send_command_typed(
                "Target.attachToTarget",
                &AttachToTargetParams {
                    target_id: result.target_id.clone(),
                    flatten: true,
                },
                None,
            )
            .await?;

        self.enable_domains(&attach.session_id).await?;

        let index = self.pages.len();
        self.pages.push(PageInfo {
            target_id: result.target_id,
            session_id: attach.session_id,
            url: target_url.to_string(),
            title: String::new(),
            target_type: "page".to_string(),
        });
        self.active_page_index = index;
        if activate {
            self.activate_page(index).await?;
        }

        Ok(json!({
            "index": index,
            "url": target_url,
            "targetId": self.pages[index].target_id.clone(),
            "pageSessionId": self.pages[index].session_id.clone(),
        }))
    }

    pub async fn acquire_cold_launch_tab(&mut self, url: Option<&str>) -> Result<Value, String> {
        let target_url = url.unwrap_or("about:blank");
        let initial_target_count = self.pages.len();
        let Some(index) = reusable_cold_launch_blank_index(&self.pages) else {
            let mut opened = self.tab_new(url).await?;
            if let Some(object) = opened.as_object_mut() {
                object.insert("coldLaunch".to_string(), json!(true));
                object.insert(
                    "tabAcquisitionDecision".to_string(),
                    json!("opened_new_target"),
                );
                object.insert(
                    "initialTargetCount".to_string(),
                    json!(initial_target_count),
                );
                object.insert(
                    "restoredTargetCount".to_string(),
                    json!(initial_target_count),
                );
            }
            return Ok(opened);
        };

        self.active_page_index = index;
        self.activate_page(index).await?;
        if target_url != "about:blank" {
            self.navigate(target_url, WaitUntil::None).await?;
        }
        let page = self
            .pages
            .get(index)
            .ok_or_else(|| "Cold-launch blank target disappeared during acquisition".to_string())?;
        Ok(json!({
            "index": index,
            "url": page.url,
            "targetId": page.target_id,
            "pageSessionId": page.session_id,
            "coldLaunch": true,
            "tabAcquisitionDecision": "reused_initial_blank_target",
            "initialTargetCount": initial_target_count,
            "restoredTargetCount": initial_target_count.saturating_sub(1),
        }))
    }

    pub async fn tab_switch(&mut self, index: usize) -> Result<Value, String> {
        if index >= self.pages.len() {
            return Err(format!(
                "Tab index {} out of range (0-{})",
                index,
                self.pages.len().saturating_sub(1)
            ));
        }

        self.active_page_index = index;
        self.activate_page(index).await?;
        let session_id = self.pages[index].session_id.clone();
        self.enable_domains(&session_id).await?;

        // Bring tab to front
        let _ = self
            .client
            .send_command("Page.bringToFront", None, Some(&session_id))
            .await;

        let url = self.get_url().await.unwrap_or_default();
        let title = self.get_title().await.unwrap_or_default();

        if let Some(page) = self.pages.get_mut(index) {
            page.url = url.clone();
            page.title = title.clone();
        }

        Ok(json!({ "index": index, "url": url, "title": title }))
    }

    /// The manager's selected page can differ from Chrome's foreground tab after
    /// a human switch. Always activate this exact target, even at the same index.
    pub(crate) async fn activate_attached_view_target(
        &mut self,
        target_id: &str,
    ) -> Result<(), String> {
        let index = page_index_for_target_id(&self.pages, target_id).ok_or_else(|| {
            format!("Target ID {target_id} was not found in the attached tab list")
        })?;
        self.activate_page(index).await?;
        self.active_page_index = index;
        Ok(())
    }

    pub async fn tab_switch_target_id(&mut self, target_id: &str) -> Result<Value, String> {
        let index = page_index_for_target_id(&self.pages, target_id).ok_or_else(|| {
            format!("Target ID {target_id} was not found in the attached tab list")
        })?;
        let mut result = self.tab_switch(index).await?;
        result["targetId"] = json!(target_id);
        Ok(result)
    }

    /// Bind an already attached target for observation without activating its
    /// native tab or raising the browser. Authority is checked by the caller.
    pub(crate) async fn bind_observation_target(&mut self, target_id: &str) -> Result<(), String> {
        let index = page_index_for_target_id(&self.pages, target_id).ok_or_else(|| {
            format!("Target ID {target_id} was not found in the attached tab list")
        })?;
        let session_id = self.pages[index].session_id.clone();
        self.enable_domains(&session_id).await?;
        self.active_page_index = index;
        Ok(())
    }

    /// Remove only an owned initial blank-page marker. Compare in the live
    /// document and retain history state so concurrent operator work survives.
    pub(crate) async fn clear_initial_task_marker(
        &mut self,
        target_id: &str,
        marker_url: &str,
    ) -> Result<(), String> {
        let session = self
            .page_session_for_target(target_id)
            .ok_or("browser_session_tab_target_missing")?
            .to_owned();
        let marker = serde_json::to_string(marker_url).map_err(|error| error.to_string())?;
        let result = self.client.send_command("Runtime.evaluate", Some(json!({
            "expression": format!("(() => {{ if (location.href !== {marker}) return false; history.replaceState(history.state, '', 'about:blank'); return true; }})()"),
            "returnByValue": true,
        })), Some(&session)).await?;
        if result["result"]["value"] == true {
            if let Some(page) = self
                .pages
                .iter_mut()
                .find(|page| page.target_id == target_id)
            {
                page.url = "about:blank".into();
            }
        }
        Ok(())
    }

    /// Close the selected attached target, verifying its disappearance before
    /// changing local state. Do not initialize or navigate an unrelated peer.
    pub async fn tab_close(&mut self, index: Option<usize>) -> Result<Value, String> {
        let target_index = index.unwrap_or(self.active_page_index);
        let target_id = self
            .pages
            .get(target_index)
            .ok_or_else(|| format!("Tab index {target_index} out of range"))?
            .target_id
            .clone();
        self.tab_close_target_id_for_release(&target_id).await
    }

    pub async fn tab_close_target_id(&mut self, target_id: &str) -> Result<Value, String> {
        self.tab_close_target_id_for_release(target_id).await
    }

    async fn physical_page_target_ids(&self) -> Result<HashSet<String>, String> {
        let result: GetTargetsResult = tokio::time::timeout(
            Duration::from_secs(2),
            self.client
                .send_command_typed("Target.getTargets", &json!({}), None),
        )
        .await
        .map_err(|_| "target inventory timed out".to_string())??;
        Ok(result
            .target_infos
            .into_iter()
            .filter(|target| matches!(target.target_type.as_str(), "page" | "webview"))
            .map(|target| target.target_id)
            .collect())
    }

    /// Close one attached, authorized target using a fresh browser-wide census.
    /// A retained manager may attach just one of several physical tabs. CDP
    /// acknowledgement alone is insufficient: verify removal and peer survival.
    /// Failures leave the local page projection intact for diagnosis/recovery.
    pub async fn tab_close_target_id_for_release(
        &mut self,
        target_id: &str,
    ) -> Result<Value, String> {
        self.close_target_with_readback(target_id, false).await
    }

    pub(super) async fn close_operator_owned_target(
        &mut self,
        target_id: &str,
    ) -> Result<Value, String> {
        self.close_target_with_readback(target_id, true).await
    }

    pub(super) async fn expire_owned_target(&mut self, target_id: &str) -> Result<(), String> {
        self.close_target_with_readback(target_id, true)
            .await
            .map(|_| ())
    }

    async fn close_target_with_readback(
        &mut self,
        target_id: &str,
        allow_last_owned_target: bool,
    ) -> Result<Value, String> {
        let target_index = page_index_for_target_id(&self.pages, target_id);
        if target_index.is_none() && !allow_last_owned_target {
            return Err(format!(
                "Target ID {target_id} was not found in the attached tab list"
            ));
        }
        let before = self
            .physical_page_target_ids()
            .await
            .map_err(|error| format!("tab_close_preflight_failed: {error}"))?;
        if !before.contains(target_id) {
            return Err(
                "tab_close_target_missing: requested target is absent; no close sent".to_string(),
            );
        }
        if before.len() <= 1 && !allow_last_owned_target {
            return Err("Cannot close the last tab".to_string());
        }
        let acknowledgement: Value = tokio::time::timeout(
            Duration::from_secs(2),
            self.client.send_command_typed(
                "Target.closeTarget",
                &CloseTargetParams {
                    target_id: target_id.to_string(),
                },
                None,
            ),
        )
        .await
        .map_err(|_| "tab_close_effect_uncertain: close acknowledgement timed out".to_string())?
        .map_err(|error| format!("tab_close_effect_uncertain: {error}"))?;
        if acknowledgement.get("success").and_then(Value::as_bool) != Some(true) {
            return Err(
                "tab_close_effect_uncertain: browser did not acknowledge target closure"
                    .to_string(),
            );
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let after = tokio::time::timeout_at(deadline, self.physical_page_target_ids())
                .await
                .map_err(|_| {
                    "tab_close_effect_uncertain: target removal verification timed out".to_string()
                })?
                .map_err(|error| {
                    format!("tab_close_effect_uncertain: verification failed: {error}")
                })?;
            if before
                .iter()
                .any(|id| id != target_id && !after.contains(id))
            {
                return Err(
                    "tab_close_effect_uncertain: an unrelated target also disappeared".to_string(),
                );
            }
            if !after.contains(target_id) {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(
                    "tab_close_effect_uncertain: intended target remains after acknowledgement"
                        .to_string(),
                );
            }
            // Chrome acknowledges before asynchronous target destruction. Only
            // observe here: never resend the close command or select a peer.
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        if let Some(index) = target_index {
            self.pages.remove(index);
            if index < self.active_page_index {
                self.active_page_index -= 1;
            }
            self.active_page_index = self
                .active_page_index
                .min(self.pages.len().saturating_sub(1));
        }
        Ok(json!({
            "targetId": target_id,
            "closed": target_index,
            "activeIndex": self.active_page_index,
            "closeCommandAcknowledged": true,
            "closeCommandError": Value::Null,
            "physicalTabClosed": true,
            "targetRemovalVerified": true,
            "unrelatedTargetsPreserved": true,
        }))
    }

    // -----------------------------------------------------------------------
    // Emulation
    // -----------------------------------------------------------------------

    pub async fn set_viewport(
        &self,
        width: i32,
        height: i32,
        device_scale_factor: f64,
        mobile: bool,
    ) -> Result<(), String> {
        let session_id = self.active_session_id()?;
        self.client
            .send_command(
                "Emulation.setDeviceMetricsOverride",
                Some(json!({
                    "width": width,
                    "height": height,
                    "deviceScaleFactor": device_scale_factor,
                    "mobile": mobile,
                })),
                Some(session_id),
            )
            .await?;

        // Screencast captures the actual content area, not the emulated CSS
        // viewport, so resize the content area to match.
        if let Ok(target_id) = self.active_target_id() {
            if let Ok(window_info) = self
                .client
                .send_command(
                    "Browser.getWindowForTarget",
                    Some(json!({ "targetId": target_id })),
                    None,
                )
                .await
            {
                if let Some(window_id) = window_info.get("windowId").and_then(|v| v.as_i64()) {
                    if let Err(e) = self
                        .client
                        .send_command(
                            "Browser.setContentsSize",
                            Some(json!({
                                "windowId": window_id,
                                "width": width,
                                "height": height,
                            })),
                            None,
                        )
                        .await
                    {
                        eprintln!("Browser.setContentsSize failed (experimental CDP): {e}");
                    }
                }
            }
        }

        Ok(())
    }

    pub async fn set_user_agent(&self, user_agent: &str) -> Result<(), String> {
        let session_id = self.active_session_id()?;
        self.client
            .send_command(
                "Emulation.setUserAgentOverride",
                Some(json!({ "userAgent": user_agent })),
                Some(session_id),
            )
            .await?;
        Ok(())
    }

    pub async fn set_emulated_media(
        &self,
        media: Option<&str>,
        features: Option<Vec<(String, String)>>,
    ) -> Result<(), String> {
        let session_id = self.active_session_id()?;
        let mut params = json!({});
        if let Some(m) = media {
            params["media"] = Value::String(m.to_string());
        }
        if let Some(feats) = features {
            let features_arr: Vec<Value> = feats
                .iter()
                .map(|(name, value)| json!({ "name": name, "value": value }))
                .collect();
            params["features"] = Value::Array(features_arr);
        }
        self.client
            .send_command("Emulation.setEmulatedMedia", Some(params), Some(session_id))
            .await?;
        Ok(())
    }

    pub async fn bring_to_front(&self) -> Result<(), String> {
        let session_id = self.active_session_id()?;
        self.client
            .send_command("Page.bringToFront", None, Some(session_id))
            .await?;
        Ok(())
    }

    /// Bring the active page forward and ask Chrome to maximize the containing
    /// native window for operator remote-view inspection.
    pub async fn focus_for_view(&self, maximize: bool) -> Result<Value, String> {
        self.focus_for_view_with_policy(maximize, false).await
    }

    pub async fn focus_for_view_allowing_bring_to_front_failure(
        &self,
        maximize: bool,
    ) -> Result<Value, String> {
        self.focus_for_view_with_policy(maximize, true).await
    }

    /// Focus the native browser window without issuing CDP window commands.
    /// Route-bound handoff uses this after exact-target navigation because its
    /// independent visible-window proof is the authority for operator display.
    pub fn focus_native_window_for_view_only(&self, maximize: bool) -> Value {
        let native_window_focus = self.focus_native_window_for_view();
        let mut result = json!({
            "broughtToFront": false,
            "maximizeRequested": maximize,
            "maximized": false,
            "cdpFocusSkipped": true,
        });
        if let Some(native_window_focus) = native_window_focus {
            result["nativeWindowFocus"] = native_window_focus;
        }
        result
    }

    async fn focus_for_view_with_policy(
        &self,
        maximize: bool,
        allow_bring_to_front_failure: bool,
    ) -> Result<Value, String> {
        let started = std::time::Instant::now();
        let bring_to_front_error = match self.bring_to_front().await {
            Ok(()) => None,
            Err(error) if allow_bring_to_front_failure => Some(error),
            Err(error) => return Err(error),
        };
        let brought = started.elapsed();
        let native_window_focus = self.focus_native_window_for_view();
        let native = started.elapsed();
        let mut result = json!({
            "broughtToFront": bring_to_front_error.is_none(),
            "maximizeRequested": maximize,
            "maximized": false,
        });
        if let Some(focus) = native_window_focus {
            result["nativeWindowFocus"] = focus;
        }
        if let Some(error) = bring_to_front_error {
            result["bringToFrontError"] = json!(error);
        }
        let mut read_bounds = std::time::Duration::ZERO;
        let mut set_bounds = std::time::Duration::ZERO;
        let mut already_maximized = None;
        if maximize {
            let target_id = self.active_target_id()?;
            let window_info = self
                .client
                .send_command(
                    "Browser.getWindowForTarget",
                    Some(json!({ "targetId": target_id })),
                    None,
                )
                .await?;
            let window_id = window_info
                .get("windowId")
                .and_then(Value::as_i64)
                .ok_or_else(|| "Browser.getWindowForTarget did not return windowId".to_string())?;
            let read = started.elapsed();
            read_bounds = read - native;
            result["windowId"] = json!(window_id);
            result["maximized"] = json!(true);
            let was_maximized = window_info["bounds"]["windowState"] == "maximized";
            already_maximized = Some(was_maximized);
            if !was_maximized {
                let reply = self.client.send_command(
                    "Browser.setWindowBounds",
                    Some(json!({ "windowId": window_id, "bounds": { "windowState": "maximized" } })),
                    None,
                ).await;
                set_bounds = started.elapsed() - read;
                if let Err(error) = reply {
                    result["maximized"] = json!(false);
                    result["maximizeError"] = json!(error);
                }
            }
        }
        if std::env::var_os("AGENT_BROWSER_DEBUG").is_some() {
            result["windowFocusUs"] = json!({
                "bringToFront": brought.as_micros(),
                "nativeWindow": (native - brought).as_micros(),
                "readBounds": read_bounds.as_micros(),
                "setBounds": set_bounds.as_micros(),
                "alreadyMaximized": already_maximized,
            });
        }
        Ok(result)
    }

    fn focus_native_window_for_view(&self) -> Option<Value> {
        let pid = self.browser_pid()?;
        // A service process can own browsers on distinct desktops. The
        // launched process retains its assignment; ambient DISPLAY describes
        // this daemon process and must not override that browser identity.
        let display = match self.browser_process.as_ref() {
            Some(BrowserProcess::Chrome(process)) => process.display_name().map(str::to_owned),
            _ => None,
        }
        .or_else(|| {
            env::var("DISPLAY")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .or_else(|| {
            env::var("AGENT_BROWSER_REMOTE_HEADED_DISPLAY")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })?;

        #[cfg(target_os = "linux")]
        {
            Some(match focus_x11_browser_window(pid, &display) {
                Ok(value) => value,
                Err(error) => json!({
                    "attempted": true,
                    "focused": false,
                    "display": display,
                    "pid": pid,
                    "error": error,
                }),
            })
        }

        #[cfg(not(target_os = "linux"))]
        {
            Some(json!({
                "attempted": false,
                "focused": false,
                "display": display,
                "pid": pid,
                "reason": "native_window_focus_unsupported",
            }))
        }
    }

    pub async fn set_timezone(&self, timezone_id: &str) -> Result<(), String> {
        let session_id = self.active_session_id()?;
        self.client
            .send_command(
                "Emulation.setTimezoneOverride",
                Some(json!({ "timezoneId": timezone_id })),
                Some(session_id),
            )
            .await?;
        Ok(())
    }

    pub async fn set_locale(&self, locale: &str) -> Result<(), String> {
        let session_id = self.active_session_id()?;
        self.client
            .send_command(
                "Emulation.setLocaleOverride",
                Some(json!({ "locale": locale })),
                Some(session_id),
            )
            .await?;
        Ok(())
    }

    pub async fn set_geolocation(
        &self,
        latitude: f64,
        longitude: f64,
        accuracy: Option<f64>,
    ) -> Result<(), String> {
        let session_id = self.active_session_id()?;
        self.client
            .send_command(
                "Emulation.setGeolocationOverride",
                Some(json!({
                    "latitude": latitude,
                    "longitude": longitude,
                    "accuracy": accuracy.unwrap_or(1.0),
                })),
                Some(session_id),
            )
            .await?;
        Ok(())
    }

    pub async fn grant_permissions(&self, permissions: &[String]) -> Result<(), String> {
        self.client
            .send_command(
                "Browser.grantPermissions",
                Some(json!({ "permissions": permissions })),
                None,
            )
            .await?;
        Ok(())
    }

    pub async fn handle_dialog(
        &self,
        accept: bool,
        prompt_text: Option<&str>,
    ) -> Result<(), String> {
        let session_id = self.active_session_id()?;
        let mut params = json!({ "accept": accept });
        if let Some(text) = prompt_text {
            params["promptText"] = Value::String(text.to_string());
        }
        self.client
            .send_command(
                "Page.handleJavaScriptDialog",
                Some(params),
                Some(session_id),
            )
            .await?;
        Ok(())
    }

    pub async fn upload_files(
        &self,
        selector: &str,
        files: &[String],
        ref_map: &RefMap,
        iframe_sessions: &HashMap<String, String>,
    ) -> Result<(), String> {
        let session_id = self.active_session_id()?;

        let (object_id, effective_session_id) =
            resolve_element_object_id(&self.client, session_id, ref_map, selector, iframe_sessions)
                .await?;

        let describe: Value = self
            .client
            .send_command(
                "DOM.describeNode",
                Some(json!({ "objectId": object_id })),
                Some(&effective_session_id),
            )
            .await?;

        let backend_node_id = describe
            .get("node")
            .and_then(|n| n.get("backendNodeId"))
            .and_then(|v| v.as_i64())
            .ok_or("Could not get backendNodeId for file input")?;

        self.client
            .send_command(
                "DOM.setFileInputFiles",
                Some(json!({
                    "files": files,
                    "backendNodeId": backend_node_id,
                })),
                Some(&effective_session_id),
            )
            .await?;

        Ok(())
    }

    pub async fn add_script_to_evaluate(&self, source: &str) -> Result<String, String> {
        let session_id = self.active_session_id()?;
        let result = self
            .client
            .send_command(
                "Page.addScriptToEvaluateOnNewDocument",
                Some(json!({ "source": source })),
                Some(session_id),
            )
            .await?;
        Ok(result
            .get("identifier")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string())
    }

    pub fn add_page(&mut self, page: PageInfo) {
        self.add_page_with_activation(page, true);
    }

    pub fn add_page_with_activation(&mut self, page: PageInfo, make_active: bool) {
        let index = self.pages.len();
        self.pages.push(page);
        if make_active {
            self.active_page_index = index;
        }
    }

    pub fn update_page_target_info(&mut self, target: &TargetInfo) -> bool {
        update_page_target_info_in_pages(&mut self.pages, target)
    }

    pub fn update_page_session(&mut self, target_id: &str, session_id: &str) -> bool {
        if let Some(page) = self.pages.iter_mut().find(|p| p.target_id == target_id) {
            page.session_id = session_id.to_string();
            return true;
        }
        false
    }

    pub fn page_session_for_target(&self, target_id: &str) -> Option<&str> {
        self.pages
            .iter()
            .find(|p| p.target_id == target_id)
            .map(|p| p.session_id.as_str())
    }

    pub fn remove_page_by_target_id(&mut self, target_id: &str) {
        if let Some(pos) = self.pages.iter().position(|p| p.target_id == target_id) {
            self.pages.remove(pos);
            self.update_active_page_if_needed();
        }
    }

    pub fn has_target(&self, target_id: &str) -> bool {
        self.pages.iter().any(|p| p.target_id == target_id)
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub fn pages_list(&self) -> Vec<PageInfo> {
        self.pages.clone()
    }

    /// Returns the local browser child PID when agent-browser launched Chrome
    /// itself. Remote CDP and provider-backed sessions do not expose a
    /// meaningful local browser PID here.
    pub fn browser_pid(&self) -> Option<u32> {
        self.browser_process.as_ref().and_then(|p| p.pid())
    }

    /// Called only after the existing local endpoint/kernel attachment checks.
    /// This does not turn an attached browser into an owned child.
    pub(super) fn retain_verified_local_download_source(
        &mut self,
        process: crate::process_identity::RecordedProcessIdentity,
    ) {
        self.verified_local_download_source = Some(VerifiedLocalDownloadSource {
            endpoint: self.ws_url.clone(),
            process,
        });
    }

    /// A changed connection cannot fall back to another PID's authority.
    /// The download adapter must also revalidate this original process live.
    pub(super) fn verified_local_download_source(
        &self,
    ) -> Result<Option<crate::process_identity::RecordedProcessIdentity>, String> {
        match &self.verified_local_download_source {
            Some(source) if source.endpoint != self.ws_url => Err(
                "download_source_identity_unproven: verified attachment endpoint changed".into(),
            ),
            Some(source) => Ok(Some(source.process.clone())),
            None => Ok(None),
        }
    }

    pub fn runtime_profile_name(&self) -> Option<&str> {
        self.browser_process
            .as_ref()
            .and_then(|p| p.runtime_profile())
            .or_else(|| {
                self.retained_profile
                    .as_ref()
                    .and_then(|profile| profile.runtime_profile.as_deref())
            })
    }

    pub fn browser_user_data_dir(&self) -> Option<&Path> {
        self.browser_process
            .as_ref()
            .and_then(|p| p.user_data_dir())
            .or_else(|| {
                self.retained_profile
                    .as_ref()
                    .map(|profile| profile.user_data_dir.as_path())
            })
    }

    pub fn browser_stderr_log_path(&self) -> Option<&Path> {
        self.browser_process
            .as_ref()
            .and_then(|p| p.stderr_log_path())
    }

    pub fn browser_display_name(&self) -> Option<&str> {
        self.browser_process.as_ref().and_then(|p| p.display_name())
    }

    pub fn visited_origins(&self) -> &HashSet<String> {
        &self.visited_origins
    }

    pub async fn set_download_behavior(&self, download_path: &str) -> Result<(), String> {
        let session_id = self.active_session_id()?;
        self.client
            .send_command(
                "Browser.setDownloadBehavior",
                Some(json!({
                    "behavior": "allowAndName",
                    "downloadPath": download_path,
                    "eventsEnabled": true,
                })),
                Some(session_id),
            )
            .await?;
        Ok(())
    }
}

/// Core network-idle polling loop, extracted so it can be unit-tested without a
/// full `BrowserManager` / CDP connection.
///
/// Returns `Ok(())` once no network requests have been in-flight for at least
/// 500 ms, or `Err` if `overall_timeout` elapses first.
async fn poll_network_idle(
    session_id: &str,
    rx: &mut broadcast::Receiver<CdpEvent>,
    overall_timeout: tokio::time::Duration,
) -> Result<(), String> {
    let pending = Arc::new(Mutex::new(HashSet::<String>::new()));

    tokio::time::timeout(overall_timeout, async {
        let mut idle_start: Option<tokio::time::Instant> = None;

        loop {
            let recv_result =
                tokio::time::timeout(tokio::time::Duration::from_millis(600), rx.recv()).await;

            match recv_result {
                Ok(Ok(event)) if event.session_id.as_deref() == Some(session_id) => {
                    let mut p = pending.lock().await;
                    match event.method.as_str() {
                        "Network.requestWillBeSent" => {
                            if let Some(id) = event.params.get("requestId").and_then(|v| v.as_str())
                            {
                                p.insert(id.to_string());
                                idle_start = None;
                            }
                        }
                        "Network.loadingFinished" | "Network.loadingFailed" => {
                            if let Some(id) = event.params.get("requestId").and_then(|v| v.as_str())
                            {
                                p.remove(id);
                                if p.is_empty() {
                                    idle_start = Some(tokio::time::Instant::now());
                                }
                            }
                        }
                        "Page.loadEventFired" if p.is_empty() => {
                            idle_start = Some(tokio::time::Instant::now());
                        }
                        _ => {}
                    }
                }
                Ok(Ok(_)) => {}
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(_)) => break,
                Err(_) => {
                    // Timeout on recv -- if no pending requests, start (or
                    // continue) the idle timer instead of returning
                    // immediately.  This prevents false-positive idle
                    // detection when the subscription starts after the page
                    // has already loaded (e.g. cached pages).
                    let p = pending.lock().await;
                    if p.is_empty() && idle_start.is_none() {
                        idle_start = Some(tokio::time::Instant::now());
                    }
                }
            }

            if let Some(start) = idle_start {
                if start.elapsed() >= tokio::time::Duration::from_millis(500) {
                    return Ok(());
                }
            }
        }

        Ok(())
    })
    .await
    .map_err(|_| "Timeout waiting for networkidle".to_string())?
}

async fn connect_cdp_with_retry(
    ws_url: &str,
    total_timeout: Duration,
    poll_interval: Duration,
) -> Result<CdpClient, String> {
    let deadline = Instant::now() + total_timeout;

    loop {
        match CdpClient::connect(ws_url).await {
            Ok(client) => return Ok(client),
            Err(err) => {
                if Instant::now() >= deadline {
                    return Err(err);
                }
            }
        }

        tokio::time::sleep(poll_interval).await;
    }
}

async fn initialize_lightpanda_manager(
    ws_url: String,
    process: BrowserProcess,
) -> Result<BrowserManager, String> {
    let deadline = Instant::now() + LIGHTPANDA_TARGET_INIT_TIMEOUT;
    let mut process = Some(process);

    loop {
        let client = match connect_cdp_with_retry(
            &ws_url,
            LIGHTPANDA_CDP_CONNECT_TIMEOUT,
            LIGHTPANDA_CDP_CONNECT_POLL_INTERVAL,
        )
        .await
        {
            Ok(client) => client,
            Err(err) => {
                if Instant::now() >= deadline {
                    return Err(lightpanda_target_init_timeout(Some(&err)));
                }
                tokio::time::sleep(LIGHTPANDA_CDP_CONNECT_POLL_INTERVAL).await;
                continue;
            }
        };

        let mut manager = BrowserManager {
            client: Arc::new(client),
            browser_process: None,

            retained_profile: None,
            verified_local_download_source: None,
            ws_url: ws_url.clone(),
            pages: Vec::new(),
            active_page_index: 0,
            default_timeout_ms: 25_000,
            download_path: None,
            ignore_https_errors: false,
            visited_origins: HashSet::new(),
            bootstrap_mode: CdpBootstrapMode::Eager,
            eager_session_ids: HashSet::new(),
        };

        match discover_and_attach_lightpanda_targets(&mut manager, deadline).await {
            Ok(()) => {
                manager.browser_process = process.take();
                return Ok(manager);
            }
            Err(err) => {
                if Instant::now() >= deadline {
                    return Err(lightpanda_target_init_timeout(Some(&err)));
                }
                tokio::time::sleep(LIGHTPANDA_CDP_CONNECT_POLL_INTERVAL).await;
            }
        }
    }
}

async fn discover_and_attach_lightpanda_targets(
    manager: &mut BrowserManager,
    deadline: Instant,
) -> Result<(), String> {
    run_with_lightpanda_deadline(
        deadline,
        manager.discover_and_attach_targets(),
        "Target domain initialization attempt exceeded the remaining startup deadline",
    )
    .await
}

fn remaining_until(deadline: Instant) -> Option<Duration> {
    deadline.checked_duration_since(Instant::now())
}

async fn run_with_lightpanda_deadline<F, T>(
    deadline: Instant,
    operation: F,
    timeout_context: &'static str,
) -> Result<T, String>
where
    F: Future<Output = Result<T, String>>,
{
    let remaining = remaining_until(deadline)
        .ok_or_else(|| lightpanda_target_init_timeout(Some("deadline expired before retry")))?;

    match tokio::time::timeout(remaining, operation).await {
        Ok(result) => result,
        Err(_) => Err(lightpanda_target_init_timeout(Some(timeout_context))),
    }
}

fn lightpanda_target_init_timeout(last_error: Option<&str>) -> String {
    let mut message = format!(
        "Timed out after {}ms waiting for Lightpanda Target domain to initialize",
        LIGHTPANDA_TARGET_INIT_TIMEOUT.as_millis(),
    );
    if let Some(last_error) = last_error {
        message.push_str(&format!("\nLast error: {}", last_error));
    }
    message
}

pub(crate) async fn resolve_cdp_url(input: &str) -> Result<String, String> {
    if input.starts_with("ws://") || input.starts_with("wss://") {
        return Ok(input.to_string());
    }

    if input.starts_with("http://") || input.starts_with("https://") {
        let parsed = url::Url::parse(input).map_err(|e| format!("Invalid CDP URL: {}", e))?;
        // If no explicit port and path is empty/root, this is likely a provider
        // WebSocket endpoint (e.g. https://xxx.cdp0.browser-use.com). Convert
        // the scheme to ws/wss and connect directly instead of probing :9222.
        if parsed.port().is_none() && (parsed.path().is_empty() || parsed.path() == "/") {
            let ws_scheme = if input.starts_with("https://") {
                "wss"
            } else {
                "ws"
            };
            let mut ws_url = parsed.clone();
            let _ = ws_url.set_scheme(ws_scheme);
            return Ok(ws_url.to_string());
        }
        let host = parsed
            .host_str()
            .ok_or_else(|| format!("No host in CDP URL: {}", input))?;
        let port = parsed.port().unwrap_or(9222);
        let query = parsed.query().map(|q| q.to_string());
        return discover_cdp_url(host, port, query.as_deref()).await;
    }

    // Try as numeric port
    if let Ok(port) = input.parse::<u16>() {
        return discover_cdp_url("127.0.0.1", port, None).await;
    }

    Err(format!(
        "Invalid CDP target: {}. Use ws://, http://, or a port number.",
        input
    ))
}

#[cfg(target_os = "linux")]
fn focus_x11_browser_window(pid: u32, display_name: &str) -> Result<Value, String> {
    x11_focus::focus_window_for_pid(pid, display_name, false, None)
}

#[cfg(target_os = "linux")]
pub(crate) fn focus_viewable_x11_browser_window(
    pid: u32,
    display_name: &str,
    authority: &std::path::Path,
) -> Result<Value, String> {
    x11_focus::focus_window_for_pid(pid, display_name, true, Some(authority))
}

#[cfg(target_os = "linux")]
pub(crate) fn close_x11_browser_windows(
    pid: u32,
    display_name: &str,
    authority: &std::path::Path,
) -> Result<(), String> {
    x11_focus::close_windows_for_pid(pid, display_name, Some(authority))
}

#[cfg(target_os = "linux")]
mod x11_focus {
    use serde_json::{json, Value};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        Atom, AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, EventMask,
        InputFocus, MapState, PropMode, StackMode, Window, WindowClass,
    };
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;
    use x11rb::CURRENT_TIME;

    // Every request is bound to this connection. A vanished XID returns checked
    // protocol readback instead of invoking Xlib's process-wide fatal handler.
    fn connect(
        display: &str,
        authority: Option<&std::path::Path>,
    ) -> Result<(RustConnection, Window), String> {
        let unavailable = || "X11 browser display unavailable".to_string();
        let Some(authority) = authority else {
            let (connection, screen) = x11rb::connect(Some(display)).map_err(|_| unavailable())?;
            let root = connection.setup().roots[screen].root;
            return Ok((connection, root));
        };
        // Explicit provider context never falls back to this process's HOME or
        // XAUTHORITY. The same private file is read afresh for each connection.
        let parsed = x11rb::reexports::x11rb_protocol::parse_display::parse_display(Some(display))
            .map_err(|_| unavailable())?;
        let screen = usize::from(parsed.screen);
        for address in parsed.connect_instruction() {
            if let Ok((stream, (family, peer))) =
                x11rb::rust_connection::DefaultStream::connect(&address)
            {
                let (name, data) = authority_for_peer(authority, family, &peer, parsed.display)
                    .map_err(|_| unavailable())?;
                let connection =
                    RustConnection::connect_to_stream_with_auth_info(stream, screen, name, data)
                        .map_err(|_| unavailable())?;
                let root = connection.setup().roots[screen].root;
                return Ok((connection, root));
            }
        }
        Err(unavailable())
    }

    /// Bounded, read-only Xauthority selection. These bytes are connection-local
    /// credentials: never format, serialize or include them in an error.
    fn authority_for_peer(
        path: &std::path::Path,
        peer_family: x11rb::reexports::x11rb_protocol::xauth::Family,
        peer: &[u8],
        display: u16,
    ) -> Result<(Vec<u8>, Vec<u8>), ()> {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        use x11rb::reexports::x11rb_protocol::xauth::Family;
        if !path.is_absolute() {
            return Err(());
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)
            .map_err(|_| ())?;
        if !file.metadata().map_err(|_| ())?.is_file() {
            return Err(());
        }
        let mut bytes = Vec::new();
        file.take(65537).read_to_end(&mut bytes).map_err(|_| ())?;
        if bytes.len() > 65536 {
            return Err(());
        }
        fn number(bytes: &mut &[u8]) -> Result<u16, ()> {
            let value = bytes.get(..2).ok_or(())?;
            let result = u16::from_be_bytes([value[0], value[1]]);
            *bytes = &bytes[2..];
            Ok(result)
        }
        fn field<'a>(bytes: &mut &'a [u8]) -> Result<&'a [u8], ()> {
            let length = usize::from(number(bytes)?);
            let value = bytes.get(..length).ok_or(())?;
            *bytes = &bytes[length..];
            Ok(value)
        }
        let display = display.to_string();
        let mut remaining = bytes.as_slice();
        let mut selected: Option<(Vec<u8>, Vec<u8>)> = None;
        while !remaining.is_empty() {
            let family = Family::from(number(&mut remaining)?);
            let address = field(&mut remaining)?;
            let number = field(&mut remaining)?;
            let name = field(&mut remaining)?;
            let data = field(&mut remaining)?;
            if (family == Family::WILD || (family == peer_family && address == peer))
                && (number.is_empty() || number == display.as_bytes())
                && name == b"MIT-MAGIC-COOKIE-1"
            {
                if data.len() != 16 {
                    return Err(());
                }
                if selected
                    .as_ref()
                    .is_some_and(|(_, previous)| previous != data)
                {
                    return Err(());
                }
                selected = Some((name.to_vec(), data.to_vec()));
            }
        }
        selected.ok_or(())
    }

    fn atom(connection: &RustConnection, name: &[u8]) -> Result<Atom, String> {
        connection
            .intern_atom(false, name)
            .map_err(|_| "X11 browser atom readback required")?
            .reply()
            .map(|reply| reply.atom)
            .map_err(|_| "X11 browser atom readback required".to_string())
    }

    fn property(
        connection: &RustConnection,
        window: Window,
        atom: Atom,
        kind: AtomEnum,
    ) -> Result<Option<Vec<u32>>, String> {
        let reply = connection
            .get_property(false, window, atom, kind, 0, 4096)
            .map_err(|_| "X11 browser property readback required")?
            .reply()
            .map_err(|_| "X11 browser property readback required")?;
        if reply.type_ == u32::from(AtomEnum::NONE) {
            return Ok(None);
        }
        reply
            .value32()
            .map(|values| Some(values.collect()))
            .ok_or_else(|| "X11 browser property format changed".to_string())
    }

    fn clients(connection: &RustConnection, root: Window) -> Result<Vec<Window>, String> {
        let stacking = atom(connection, b"_NET_CLIENT_LIST_STACKING")?;
        let clients = atom(connection, b"_NET_CLIENT_LIST")?;
        let windows = property(connection, root, stacking, AtomEnum::WINDOW)?
            .filter(|windows| !windows.is_empty());
        Ok(windows
            .or(property(connection, root, clients, AtomEnum::WINDOW)?)
            .unwrap_or_default())
    }

    fn window_pid(
        connection: &RustConnection,
        window: Window,
        pid_atom: Atom,
    ) -> Result<Option<u32>, String> {
        Ok(property(connection, window, pid_atom, AtomEnum::CARDINAL)?
            .and_then(|values| values.first().copied()))
    }

    /// Request normal application closure, allowing Chrome's cookie store to
    /// flush. Only this process's WM-managed top-level windows receive it.
    pub(super) fn close_windows_for_pid(
        pid: u32,
        display: &str,
        authority: Option<&std::path::Path>,
    ) -> Result<(), String> {
        let (connection, root) = connect(display, authority)?;
        let pid_atom = atom(&connection, b"_NET_WM_PID")?;
        let protocols = atom(&connection, b"WM_PROTOCOLS")?;
        let delete = atom(&connection, b"WM_DELETE_WINDOW")?;
        let mut windows = Vec::new();
        for window in clients(&connection, root)? {
            if window_pid(&connection, window, pid_atom)? == Some(pid) {
                windows.push(window);
            }
        }
        if windows.is_empty() {
            return Err("No managed X11 window found for browser close".into());
        }
        for window in windows {
            let event =
                ClientMessageEvent::new(32, window, protocols, [delete, CURRENT_TIME, 0, 0, 0]);
            connection
                .send_event(false, window, EventMask::NO_EVENT, event)
                .map_err(|_| "X11 browser close readback required")?
                .check()
                .map_err(|_| "X11 browser close readback required")?;
        }
        connection
            .flush()
            .map_err(|_| "X11 browser close readback required".into())
    }

    pub(super) fn focus_window_for_pid(
        pid: u32,
        display: &str,
        viewable_only: bool,
        authority: Option<&std::path::Path>,
    ) -> Result<Value, String> {
        let (connection, root) = connect(display, authority)?;
        let unavailable =
            || format!("No X11 window found for browser PID {pid}: read current window state");
        let pid_atom = atom(&connection, b"_NET_WM_PID")?;
        let active_atom = atom(&connection, b"_NET_ACTIVE_WINDOW")?;
        let mut candidates = clients(&connection, root)?;
        if candidates.is_empty() {
            // A display without EWMH may still have a browser. Each tree reply
            // remains checked because children can disappear after enumeration.
            let mut pending = vec![root];
            while let Some(parent) = pending.pop() {
                let children = connection
                    .query_tree(parent)
                    .map_err(|_| unavailable())?
                    .reply()
                    .map_err(|_| unavailable())?
                    .children;
                pending.extend(children.iter().copied());
                candidates.extend(children);
            }
        }
        let mut target = None;
        for window in candidates.into_iter().rev() {
            if window_pid(&connection, window, pid_atom).map_err(|_| unavailable())? != Some(pid) {
                continue;
            }
            if viewable_only {
                let attributes = connection
                    .get_window_attributes(window)
                    .map_err(|_| unavailable())?
                    .reply()
                    .map_err(|_| unavailable())?;
                if attributes.map_state != MapState::VIEWABLE
                    || attributes.class != WindowClass::INPUT_OUTPUT
                    || attributes.override_redirect
                {
                    continue;
                }
            }
            target = Some(window);
            break;
        }
        let target = target.ok_or_else(unavailable)?;
        let parent = connection
            .query_tree(target)
            .map_err(|_| unavailable())?
            .reply()
            .map_err(|_| unavailable())?
            .parent;
        let parent = if parent != 0 && parent != root {
            parent
        } else {
            target
        };
        for window in [parent, target] {
            connection
                .map_window(window)
                .map_err(|_| unavailable())?
                .check()
                .map_err(|_| unavailable())?;
            connection
                .configure_window(
                    window,
                    &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                )
                .map_err(|_| unavailable())?
                .check()
                .map_err(|_| unavailable())?;
        }
        connection
            .set_input_focus(InputFocus::PARENT, target, CURRENT_TIME)
            .map_err(|_| unavailable())?
            .check()
            .map_err(|_| unavailable())?;
        connection
            .change_property32(
                PropMode::REPLACE,
                root,
                active_atom,
                AtomEnum::WINDOW,
                &[target],
            )
            .map_err(|_| unavailable())?
            .check()
            .map_err(|_| unavailable())?;
        connection.flush().map_err(|_| unavailable())?;
        Ok(
            json!({"attempted":true,"focused":true,"display":display,"pid":pid,
            "window":format!("0x{target:x}"),"parentWindow":format!("0x{parent:x}")}),
        )
    }
    #[cfg(test)]
    mod protocol_tests {
        use super::*;
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::*;

        #[test]
        #[ignore = "requires an explicitly admitted disposable Xvfb server"]
        fn vanished_window_does_not_terminate_browser_owner() {
            const CHILD: &str = "AGENT_BROWSER_X11_RACE_FIXTURE_DISPLAY";
            if let Ok(display) = std::env::var(CHILD) {
                let authority = std::path::PathBuf::from(
                    std::env::var_os("AGENT_BROWSER_X11_FIXTURE_AUTHORITY").unwrap(),
                );
                let data = std::fs::read(&authority).unwrap();
                let parsed =
                    x11rb::reexports::x11rb_protocol::parse_display::parse_display(Some(&display))
                        .unwrap();
                let (stream, _) = x11rb::rust_connection::DefaultStream::connect(
                    &parsed.connect_instruction().next().unwrap(),
                )
                .unwrap();
                let screen = usize::from(parsed.screen);
                let connection = RustConnection::connect_to_stream_with_auth_info(
                    stream,
                    screen,
                    b"MIT-MAGIC-COOKIE-1".to_vec(),
                    data[data.len() - 16..].to_vec(),
                )
                .unwrap();
                let parent_env = [std::env::var_os("DISPLAY"), std::env::var_os("XAUTHORITY")];
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&authority, std::fs::Permissions::from_mode(0o400))
                    .unwrap();
                // A second server in the same private namespaces has an
                // independent cookie. Neither context can authenticate to its peer.
                let second_authority = authority.with_file_name("second-authority");
                let mut second_data = data.clone();
                let tail = second_data.len() - 16;
                getrandom::getrandom(&mut second_data[tail..]).unwrap();
                std::fs::write(&second_authority, &second_data).unwrap();
                std::fs::set_permissions(&second_authority, std::fs::Permissions::from_mode(0o400))
                    .unwrap();
                struct Server(std::process::Child);
                impl Drop for Server {
                    fn drop(&mut self) {
                        let _ = self.0.kill();
                        let _ = self.0.wait();
                    }
                }
                let mut second_server = Server(
                    Command::new("Xvfb")
                        .args([
                            "-displayfd",
                            "1",
                            "-screen",
                            "0",
                            "320x240x24",
                            "-nolisten",
                            "tcp",
                            "-auth",
                        ])
                        .arg(&second_authority)
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .spawn()
                        .unwrap(),
                );
                let stdout = second_server.0.stdout.take().unwrap();
                let (sender, receiver) = std::sync::mpsc::channel();
                let reader = std::thread::spawn(move || {
                    let mut line = String::new();
                    BufReader::new(stdout).read_line(&mut line).unwrap();
                    let _ = sender.send(line);
                });
                let second_display = format!(
                    ":{}",
                    receiver
                        .recv_timeout(std::time::Duration::from_secs(10))
                        .unwrap()
                        .trim()
                );
                reader.join().unwrap();
                let parsed = x11rb::reexports::x11rb_protocol::parse_display::parse_display(Some(
                    &second_display,
                ))
                .unwrap();
                let (stream, _) = x11rb::rust_connection::DefaultStream::connect(
                    &parsed.connect_instruction().next().unwrap(),
                )
                .unwrap();
                let second = RustConnection::connect_to_stream_with_auth_info(
                    stream,
                    usize::from(parsed.screen),
                    b"MIT-MAGIC-COOKIE-1".to_vec(),
                    second_data[tail..].to_vec(),
                )
                .unwrap();
                let second_root = second.setup().roots[usize::from(parsed.screen)].root;
                let peer_window = second.generate_id().unwrap();
                second
                    .create_window(
                        0,
                        peer_window,
                        second_root,
                        0,
                        0,
                        100,
                        100,
                        0,
                        WindowClass::INPUT_OUTPUT,
                        0,
                        &CreateWindowAux::new(),
                    )
                    .unwrap()
                    .check()
                    .unwrap();
                let second_atom = |name: &[u8]| {
                    second
                        .intern_atom(false, name)
                        .unwrap()
                        .reply()
                        .unwrap()
                        .atom
                };
                second
                    .change_property32(
                        PropMode::REPLACE,
                        peer_window,
                        second_atom(b"_NET_WM_PID"),
                        AtomEnum::CARDINAL,
                        &[std::process::id()],
                    )
                    .unwrap()
                    .check()
                    .unwrap();
                second
                    .change_property32(
                        PropMode::REPLACE,
                        second_root,
                        second_atom(b"_NET_CLIENT_LIST_STACKING"),
                        AtomEnum::WINDOW,
                        &[peer_window],
                    )
                    .unwrap()
                    .check()
                    .unwrap();
                second.map_window(peer_window).unwrap().check().unwrap();
                assert!(focus_window_for_pid(
                    std::process::id(),
                    &display,
                    true,
                    Some(&authority.with_file_name("missing-authority"))
                )
                .is_err());
                assert!(focus_window_for_pid(
                    std::process::id(),
                    &display,
                    true,
                    Some(&second_authority)
                )
                .is_err());
                assert!(focus_window_for_pid(
                    std::process::id(),
                    &second_display,
                    true,
                    Some(&authority)
                )
                .is_err());

                let root = connection.setup().roots[screen].root;
                let atom = |name: &[u8]| {
                    connection
                        .intern_atom(false, name)
                        .unwrap()
                        .reply()
                        .unwrap()
                        .atom
                };
                let clients = atom(b"_NET_CLIENT_LIST_STACKING");
                let window = connection.generate_id().unwrap();
                connection
                    .create_window(
                        0,
                        window,
                        root,
                        0,
                        0,
                        100,
                        100,
                        0,
                        WindowClass::INPUT_OUTPUT,
                        0,
                        &CreateWindowAux::new(),
                    )
                    .unwrap()
                    .check()
                    .unwrap();
                connection.destroy_window(window).unwrap().check().unwrap();
                connection
                    .change_property32(
                        PropMode::REPLACE,
                        root,
                        clients,
                        AtomEnum::WINDOW,
                        &[window],
                    )
                    .unwrap()
                    .check()
                    .unwrap();
                // The WM list is a snapshot: the selected window may disappear
                // before its PID/geometry read. X protocol errors are readback,
                // never permission to terminate the owner or claim focus.
                assert!(
                    focus_window_for_pid(std::process::id(), &display, true, Some(&authority))
                        .is_err()
                );
                // The same owner must remain usable for a subsequent live target.
                let live = connection.generate_id().unwrap();
                connection
                    .create_window(
                        0,
                        live,
                        root,
                        0,
                        0,
                        100,
                        100,
                        0,
                        WindowClass::INPUT_OUTPUT,
                        0,
                        &CreateWindowAux::new(),
                    )
                    .unwrap()
                    .check()
                    .unwrap();
                connection
                    .change_property32(
                        PropMode::REPLACE,
                        live,
                        atom(b"_NET_WM_PID"),
                        AtomEnum::CARDINAL,
                        &[std::process::id()],
                    )
                    .unwrap()
                    .check()
                    .unwrap();
                connection.map_window(live).unwrap().check().unwrap();
                connection
                    .change_property32(PropMode::REPLACE, root, clients, AtomEnum::WINDOW, &[live])
                    .unwrap()
                    .check()
                    .unwrap();
                assert_eq!(
                    focus_window_for_pid(std::process::id(), &display, true, Some(&authority))
                        .unwrap()["focused"],
                    true
                );
                close_windows_for_pid(std::process::id(), &display, Some(&authority)).unwrap();
                assert_eq!(
                    parent_env,
                    [std::env::var_os("DISPLAY"), std::env::var_os("XAUTHORITY")]
                );
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
                loop {
                    if let Some(x11rb::protocol::Event::ClientMessage(event)) =
                        connection.poll_for_event().unwrap()
                    {
                        assert_eq!(event.window, live);
                        assert_eq!(event.type_, atom(b"WM_PROTOCOLS"));
                        assert_eq!(event.data.as_data32()[0], atom(b"WM_DELETE_WINDOW"));
                        break;
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "polite close was not delivered"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                assert_eq!(
                    focus_window_for_pid(
                        std::process::id(),
                        &second_display,
                        true,
                        Some(&second_authority)
                    )
                    .unwrap()["focused"],
                    true
                );
                close_windows_for_pid(std::process::id(), &second_display, Some(&second_authority))
                    .unwrap();
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
                loop {
                    if let Some(x11rb::protocol::Event::ClientMessage(event)) =
                        second.poll_for_event().unwrap()
                    {
                        assert_eq!(event.window, peer_window);
                        assert_eq!(event.type_, second_atom(b"WM_PROTOCOLS"));
                        assert_eq!(event.data.as_data32()[0], second_atom(b"WM_DELETE_WINDOW"));
                        break;
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "peer polite close not delivered"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                assert_eq!(std::fs::read(&authority).unwrap(), data);
                assert_eq!(std::fs::read(&second_authority).unwrap(), second_data);
                assert_eq!(
                    std::fs::metadata(&authority).unwrap().permissions().mode() & 0o777,
                    0o400
                );
                assert_eq!(
                    std::fs::metadata(&second_authority)
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777,
                    0o400
                );
                assert_eq!(
                    parent_env,
                    [std::env::var_os("DISPLAY"), std::env::var_os("XAUTHORITY")]
                );
                return;
            }
            const PRIVATE: &str = "AGENT_BROWSER_X11_RACE_FIXTURE_NAMESPACES";
            let namespace_names = ["user", "mnt", "net"];
            if std::env::var(PRIVATE).is_err() {
                let proof = namespace_names
                    .into_iter()
                    .map(|name| {
                        (
                            name,
                            std::fs::read_link(format!("/proc/self/ns/{name}"))
                                .unwrap()
                                .to_string_lossy()
                                .into_owned(),
                        )
                    })
                    .collect::<std::collections::BTreeMap<_, _>>();
                let outcome = Command::new("unshare").args(["--user", "--map-current-user", "--keep-caps", "--mount", "--net", "--propagation", "private"])
                    .arg(std::env::current_exe().unwrap()).args(["--exact", "native::browser::x11_focus::protocol_tests::vanished_window_does_not_terminate_browser_owner", "--ignored", "--nocapture", "--test-threads=1"])
                    .env(PRIVATE, serde_json::to_string(&proof).unwrap()).status().unwrap();
                assert!(outcome.success());
                return;
            }
            let previous: std::collections::BTreeMap<String, String> =
                serde_json::from_str(&std::env::var(PRIVATE).unwrap()).unwrap();
            for name in namespace_names {
                assert_ne!(
                    std::fs::read_link(format!("/proc/self/ns/{name}"))
                        .unwrap()
                        .to_string_lossy(),
                    previous[name]
                );
            }
            let fixture =
                std::env::temp_dir().join(format!("x11-owner-race-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&fixture).unwrap();
            assert!(Command::new("mount")
                .args(["--bind"])
                .arg(&fixture)
                .arg("/tmp/.X11-unix")
                .status()
                .unwrap()
                .success());
            let authority = fixture.join("authority");
            let mut cookie = [0u8; 16];
            getrandom::getrandom(&mut cookie).unwrap();
            let mut bytes = 65535u16.to_be_bytes().to_vec();
            for value in [&b""[..], &b""[..], &b"MIT-MAGIC-COOKIE-1"[..], &cookie[..]] {
                bytes.extend_from_slice(&(value.len() as u16).to_be_bytes());
                bytes.extend_from_slice(value);
            }
            std::fs::write(&authority, bytes).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&authority, std::fs::Permissions::from_mode(0o600)).unwrap();
            let diagnostics = std::fs::File::create(fixture.join("xvfb.log")).unwrap();
            let mut server = Command::new("Xvfb")
                .args([
                    "-displayfd",
                    "1",
                    "-screen",
                    "0",
                    "320x240x24",
                    "-nolisten",
                    "tcp",
                    "-auth",
                ])
                .arg(&authority)
                .stdout(Stdio::piped())
                .stderr(diagnostics)
                .env_remove("XAUTHORITY")
                .spawn()
                .unwrap();
            let (sender, receiver) = std::sync::mpsc::channel();
            let stdout = server.stdout.take().unwrap();
            let reader = std::thread::spawn(move || {
                let mut number = String::new();
                let result = BufReader::new(stdout)
                    .read_line(&mut number)
                    .map(|_| number);
                let _ = sender.send(result);
            });
            let number = receiver.recv_timeout(std::time::Duration::from_secs(10));
            let outcome = if let Ok(Ok(number)) = number {
                Command::new(std::env::current_exe().unwrap()).args([
                    "--exact", "native::browser::x11_focus::protocol_tests::vanished_window_does_not_terminate_browser_owner",
                    "--ignored", "--nocapture", "--test-threads=1"])
                    .env(CHILD, format!(":{}", number.trim())).env("AGENT_BROWSER_X11_FIXTURE_AUTHORITY", &authority).env("HOME", &fixture).env_remove("DISPLAY").env_remove("XAUTHORITY").status()
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "Xvfb readiness deadline",
                ))
            };
            let _ = server.kill();
            let _ = server.wait();
            reader.join().unwrap();
            let diagnostics = std::fs::read_to_string(fixture.join("xvfb.log")).unwrap();
            assert!(Command::new("umount")
                .arg("/tmp/.X11-unix")
                .status()
                .unwrap()
                .success());
            std::fs::remove_dir_all(fixture).unwrap();
            assert!(
                outcome.unwrap().success(),
                "stale X window killed owner instead of returning readback: {diagnostics}"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::EnvGuard;
    use futures_util::{SinkExt, StreamExt};
    use std::sync::{Arc as StdArc, Mutex as StdMutex};
    use tokio::net::TcpListener;
    use tokio::time::sleep;
    use tokio_tungstenite::tungstenite::Message;

    #[cfg(unix)]
    fn private_launch_record_at(root: &Path) -> ServiceFailureRecord {
        // The process-wide projector retains its original home. Each test has
        // fresh durable custody, which may still be pending under its own home.
        let readback = super::super::service_failure_journal::read_service_failures(10).unwrap();
        if let Some(record) = readback
            .records
            .into_iter()
            .find(|r| r.source == "browser_manager")
        {
            return record;
        }
        let pending = root.join(".agent-browser/service/failure-journal.pending");
        for entry in std::fs::read_dir(pending).unwrap() {
            let path = entry.unwrap().path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                let record: ServiceFailureRecord =
                    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
                if record.source == "browser_manager" {
                    return record;
                }
            }
        }
        panic!("private launch failure has neither projected nor pending custody");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn private_launch_failure_journals_phase_without_private_values() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("ab-private-phase-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_HOME"]);
        guard.set("HOME", root.to_str().unwrap());
        guard.set(
            "AGENT_BROWSER_HOME",
            root.join(".agent-browser").to_str().unwrap(),
        );
        let executable = root.join("fixture-chrome");
        std::fs::write(
            &executable,
            "#!/bin/sh\nprintf '%s' \"$PRIVATE_FIXTURE_INPUT\" >&2\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = BrowserManager::launch(
            LaunchOptions {
                executable_path: Some(executable.to_string_lossy().into_owned()),
                profile: Some(root.join("profile").to_string_lossy().into_owned()),
                private_launch_environment: Some(std::collections::BTreeMap::from([
                    ("DISPLAY".into(), ":41".into()),
                    ("XAUTHORITY".into(), "/synthetic/private-authority".into()),
                    (
                        "PRIVATE_FIXTURE_INPUT".into(),
                        "synthetic-secret-value".into(),
                    ),
                ])),
                ..LaunchOptions::default()
            },
            Some("chrome"),
        )
        .await;
        assert_eq!(
            result.err().unwrap(),
            "browser_private_launch_outcome_unknown"
        );
        let record = private_launch_record_at(&root);
        assert_eq!(
            record.details.as_ref().unwrap()["phase"],
            "process_endpoint"
        );
        assert_eq!(
            record.details.as_ref().unwrap()["causeCode"],
            "chrome_exited_before_devtools"
        );
        let serialized = serde_json::to_string(&record).unwrap();
        assert!(!serialized.contains("synthetic-secret-value"));
        assert!(!serialized.contains("/synthetic/private-authority"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn private_launch_target_failure_journals_phase_without_remote_error() {
        use std::os::unix::fs::PermissionsExt;
        let root =
            std::env::temp_dir().join(format!("ab-private-target-phase-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_HOME"]);
        guard.set("HOME", root.to_str().unwrap());
        guard.set(
            "AGENT_BROWSER_HOME",
            root.join(".agent-browser").to_str().unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!(
            "ws://{}/devtools/browser/fixture",
            listener.local_addr().unwrap()
        );
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(text))) = socket.next().await {
                let request: Value = serde_json::from_str(&text).unwrap();
                let response = if request["method"] == "Target.getTargets" {
                    json!({"id":request["id"],"error":{"code":-32000,"message":"synthetic-private-remote-error"}})
                } else {
                    json!({"id":request["id"],"result":{}})
                };
                if socket
                    .send(Message::Text(response.to_string().into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        let executable = root.join("fixture-chrome");
        std::fs::write(
            &executable,
            format!(
                "#!/bin/sh\nprintf 'DevTools listening on {endpoint}\\n' >&2\nexec /bin/sleep 2\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = BrowserManager::launch(
            LaunchOptions {
                executable_path: Some(executable.to_string_lossy().into_owned()),
                profile: Some(root.join("profile").to_string_lossy().into_owned()),
                private_launch_environment: Some(std::collections::BTreeMap::new()),
                ..LaunchOptions::default()
            },
            Some("chrome"),
        )
        .await;
        server.abort();
        let _ = server.await;
        assert_eq!(
            result.err().unwrap(),
            "browser_private_launch_outcome_unknown"
        );
        let record = private_launch_record_at(&root);
        assert_eq!(
            record.details.as_ref().unwrap()["phase"],
            "target_discovery"
        );
        assert!(!serde_json::to_string(&record)
            .unwrap()
            .contains("synthetic-private-remote-error"));
    }

    #[tokio::test]
    async fn focusing_a_maximized_window_preserves_foreground_without_reapplying_bounds() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("ws://{}", listener.local_addr().unwrap());
        let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
        let calls = recorded.clone();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let mut window_state = "normal";
            while let Some(Ok(Message::Text(text))) = socket.next().await {
                let request: Value = serde_json::from_str(&text).unwrap();
                let method = request["method"].as_str().unwrap();
                let result = match method {
                    "Browser.getWindowForTarget" => {
                        json!({"windowId": 7, "bounds": {"windowState": window_state}})
                    }
                    "Browser.setWindowBounds" => {
                        assert_eq!(request["params"]["windowId"], 7);
                        window_state = "maximized";
                        json!({})
                    }
                    _ => json!({}),
                };
                if matches!(
                    method,
                    "Browser.getWindowForTarget" | "Browser.setWindowBounds" | "Page.bringToFront"
                ) {
                    calls.lock().unwrap().push(method.to_owned());
                }
                socket
                    .send(Message::Text(
                        json!({"id":request["id"],"result":result})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
            }
        });
        let manager = BrowserManager::connect_cdp_direct(&endpoint).await.unwrap();
        for _ in 0..2 {
            let result = manager.focus_for_view(true).await.unwrap();
            assert_eq!(result["broughtToFront"], true);
            assert_eq!(result["maximized"], true);
        }
        server.abort();
        assert_eq!(
            *recorded.lock().unwrap(),
            [
                "Page.bringToFront",
                "Browser.getWindowForTarget",
                "Browser.setWindowBounds",
                "Page.bringToFront",
                "Browser.getWindowForTarget"
            ]
        );
    }

    /// Opt-in physical oracle on a fresh task-owned Xvfb/Openbox desktop.
    /// The private namespace driver owns the display and process cleanup.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires the isolated P237 native-selection driver"]
    async fn physical_selection_activates_exact_target_window_and_maximizes() {
        let root = std::path::PathBuf::from(std::env::var("P237_NATIVE_SELECTION_ROOT").unwrap());
        let display = std::env::var("DISPLAY").unwrap();
        let executable = std::env::var("P237_NATIVE_SELECTION_CHROME").unwrap();
        assert!(root.is_absolute() && root.is_dir());
        assert!(std::path::Path::new(&executable).is_absolute());
        let profile = root.join("browser-profile");
        assert!(!profile.exists());
        let mut manager = BrowserManager::launch(
            LaunchOptions {
                headless: false,
                executable_path: Some(executable),
                profile: Some(profile.to_string_lossy().into_owned()),
                display: Some(display.clone()),
                args: vec![
                    "--no-sandbox".into(),
                    "--no-proxy-server".into(),
                    "--disable-background-networking".into(),
                ],
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
        let pid = manager.browser_pid().unwrap();
        std::fs::write(
            root.join("browser-identity.json"),
            json!({"pid":pid,"display":display,"profile":profile}).to_string(),
        )
        .unwrap();
        let run = async {
            let alice = manager.active_target_id()?.to_owned();
            let bob = manager.client.send_command("Target.createTarget", Some(json!({
                "url":"about:blank", "newWindow":true
            })), None).await.map_err(|e|format!("create second native window: {e}"))?["targetId"].as_str().ok_or("new window target missing")?.to_owned();
            manager.discover_and_attach_targets().await.map_err(|e|format!("attach both native targets: {e}"))?;
            for (target, title) in [(&alice,"P237 Alice physical"),(&bob,"P237 Bob physical")] {
                manager.tab_switch_target_id(target).await.map_err(|e|format!("switch exact physical target {target}: {e}"))?;
                let session = manager.active_session_id()?.to_owned();
                let expression = format!("document.title={}",serde_json::to_string(title).unwrap());
                manager.client.send_command("Runtime.evaluate",Some(json!({"expression":expression,"returnByValue":true})),Some(&session)).await.map_err(|e|format!("set synthetic title for {target}: {e}"))?;
            }
            for (target, title) in [(&alice,"P237 Alice physical"),(&bob,"P237 Bob physical"),(&alice,"P237 Alice physical")] {
                manager.activate_attached_view_target(target).await.map_err(|e|format!("activate exact physical target {target}: {e}"))?;
                let focused = manager.focus_for_view(true).await.map_err(|e|format!("focus exact physical target {target}: {e}"))?;
                let window = manager.client.send_command("Browser.getWindowForTarget",Some(json!({"targetId":target})),None).await?;
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
                let evidence = loop {
                    let active = std::process::Command::new("xdotool").args(["getactivewindow"]).output().map_err(|e|e.to_string())?;
                    let active_id = String::from_utf8_lossy(&active.stdout).trim().to_owned();
                    let name = std::process::Command::new("xdotool").args(["getwindowname",&active_id]).output().map_err(|e|e.to_string())?;
                    let native_name = String::from_utf8_lossy(&name.stdout).trim().to_owned();
                    let states = std::process::Command::new("xprop").args(["-id",&active_id,"_NET_WM_STATE","_NET_WM_PID"]).output().map_err(|e|e.to_string())?;
                    let states = String::from_utf8_lossy(&states.stdout).into_owned();
                    let maximized = states.contains("_NET_WM_STATE_MAXIMIZED_HORZ") && states.contains("_NET_WM_STATE_MAXIMIZED_VERT");
                    let input = std::process::Command::new("xdotool").args(["getwindowfocus"]).output().map_err(|e|e.to_string())?;
                    let input_id = String::from_utf8_lossy(&input.stdout).trim().to_owned();
                    let stacking = std::process::Command::new("xprop").args(["-root","_NET_CLIENT_LIST_STACKING"]).output().map_err(|e|e.to_string())?;
                    let stacking = String::from_utf8_lossy(&stacking.stdout).trim().to_owned();
                    let topmost = active_id.parse::<u64>().ok().is_some_and(|id| stacking.split(',').next_back().is_some_and(|last|last.trim().ends_with(&format!("0x{id:x}"))));
                    let owned = states.lines().any(|line|line==format!("_NET_WM_PID(CARDINAL) = {pid}"));
                    if active.status.success() && name.status.success() && input.status.success() && native_name.contains(title) && maximized && owned && input_id==active_id && topmost {
                        break json!({"targetId":target,"title":native_name,"activeWindow":active_id,"inputWindow":input_id,"topmost":topmost,"maximized":maximized,"cdpWindow":window,"focusReply":focused});
                    }
                    if std::time::Instant::now() >= deadline {
                        return Err(format!("exact native selection failed: expected={title}, active={active_id}, name={native_name}, properties={states}, input={input_id}, stacking={stacking}, reply={focused}, cdpWindow={window}"));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                };
                println!("physical-selection: {evidence}");
            }
            let foreground = std::process::Command::new("xdotool").args(["getactivewindow"]).output().map_err(|e|e.to_string())?;
            let foreground = String::from_utf8_lossy(&foreground.stdout).trim().to_owned();
            manager.bind_observation_target(&bob).await?;
            let observed_title = manager.get_title().await?;
            let observed_url = manager.get_url().await?;
            if observed_title != "P237 Bob physical" || observed_url != "about:blank" {
                return Err(format!("background target metadata differed: title={observed_title}, url={observed_url}"));
            }
            let after = std::process::Command::new("xdotool").args(["getactivewindow"]).output().map_err(|e|e.to_string())?;
            let after = String::from_utf8_lossy(&after.stdout).trim().to_owned();
            let input = std::process::Command::new("xdotool").args(["getwindowfocus"]).output().map_err(|e|e.to_string())?;
            let input = String::from_utf8_lossy(&input.stdout).trim().to_owned();
            if after != foreground || input != foreground {
                return Err(format!("background observation changed physical selection: before={foreground}, after={after}, input={input}"));
            }
            println!("physical-background-observation: {}",json!({"targetId":bob,"title":observed_title,"url":observed_url,"beforeWindow":foreground,"afterWindow":after,"inputWindow":input}));
            // Logical observation binding must not suppress explicit native
            // activation of that now-already-bound target.
            manager.activate_attached_view_target(&bob).await?;
            manager.focus_for_view(true).await?;
            let active = std::process::Command::new("xdotool").args(["getactivewindow"]).output().map_err(|e|e.to_string())?;
            let active = String::from_utf8_lossy(&active.stdout).trim().to_owned();
            let name = std::process::Command::new("xdotool").args(["getwindowname",&active]).output().map_err(|e|e.to_string())?;
            if !String::from_utf8_lossy(&name.stdout).contains("P237 Bob physical") {
                return Err("explicit selection did not activate the background-bound target".into());
            }
            let targets = manager.client.send_command("Target.getTargets",None,None).await?;
            if ![&alice,&bob].iter().all(|id| targets["targetInfos"].as_array().unwrap().iter().any(|t|t["targetId"].as_str()==Some(id.as_str()))) {
                return Err("physical selection removed a peer target".into());
            }
            Ok::<(),String>(())
        }.await;
        if let Err(error) = &run {
            let proc_stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok();
            let state = proc_stat
                .as_ref()
                .and_then(|raw| {
                    raw.rsplit_once(") ")
                        .map(|(_, fields)| fields.split_whitespace().next().unwrap_or("unknown"))
                })
                .unwrap_or("absent");
            std::fs::write(
                root.join("physical-failure.json"),
                json!({"error":error,"browserPid":pid,"browserStateBeforeClose":state}).to_string(),
            )
            .unwrap();
        }
        manager.close().await.unwrap();
        run.unwrap();
    }

    #[tokio::test]
    async fn exact_tab_close_requires_acknowledged_target_removal_and_preserves_peers() {
        // Exercise real CDP transport with only the owned target attached, as
        // happens after retained-handle recovery. Physical peers stay unattached.
        let peers = ["peer-a", "owned", "peer-b"];
        for (expiry, attached, before_ids, close_ok, delayed, after_ids, expected_ok) in [
            (
                false,
                true,
                peers.as_slice(),
                true,
                false,
                vec!["peer-a", "peer-b"],
                true,
            ),
            (
                false,
                true,
                peers.as_slice(),
                true,
                true,
                vec!["peer-a", "peer-b"],
                true,
            ),
            (
                false,
                true,
                peers.as_slice(),
                false,
                false,
                peers.to_vec(),
                false,
            ),
            (
                false,
                true,
                peers.as_slice(),
                true,
                false,
                peers.to_vec(),
                false,
            ),
            (
                false,
                true,
                peers.as_slice(),
                true,
                false,
                vec!["peer-b"],
                false,
            ),
            (true, false, ["owned"].as_slice(), true, false, vec![], true),
            (
                true,
                false,
                peers.as_slice(),
                true,
                false,
                vec!["peer-a", "peer-b"],
                true,
            ),
        ] {
            let before_ids = before_ids.to_vec();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let commands = StdArc::new(StdMutex::new(Vec::<Value>::new()));
            let recorded = commands.clone();
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let mut inventories = 0;
                while let Some(Ok(message)) = ws.next().await {
                    let Ok(text) = message.to_text() else { break };
                    let Ok(command) = serde_json::from_str::<Value>(text) else {
                        break;
                    };
                    recorded.lock().unwrap().push(command.clone());
                    let result = match command["method"].as_str().unwrap() {
                        "Target.getTargets" => {
                            inventories += 1;
                            let ids = if inventories == 1 || (delayed && inventories == 2) {
                                before_ids.clone()
                            } else {
                                after_ids.clone()
                            };
                            json!({"targetInfos": ids.iter().map(|id| json!({
                                "targetId":id,"type":"page","title":"","url":"about:blank",
                                "attached": attached && *id == "owned"
                            })).collect::<Vec<_>>()})
                        }
                        "Target.closeTarget" => {
                            assert_eq!(command["params"]["targetId"], "owned");
                            json!({"success":close_ok})
                        }
                        other => panic!("unexpected peer command: {other}"),
                    };
                    ws.send(Message::Text(
                        json!({"id":command["id"],"result":result}).to_string(),
                    ))
                    .await
                    .unwrap();
                }
            });
            let client = CdpClient::connect(&format!("ws://{address}"))
                .await
                .unwrap();
            let mut manager = BrowserManager {
                client: Arc::new(client),
                browser_process: None,

                retained_profile: None,
                verified_local_download_source: None,
                ws_url: format!("ws://{address}"),
                pages: attached
                    .then(|| PageInfo {
                        target_id: "owned".into(),
                        session_id: "owned-session".into(),
                        url: "about:blank".into(),
                        title: String::new(),
                        target_type: "page".into(),
                    })
                    .into_iter()
                    .collect(),
                active_page_index: 0,
                default_timeout_ms: 1000,
                download_path: None,
                ignore_https_errors: false,
                visited_origins: HashSet::new(),
                bootstrap_mode: CdpBootstrapMode::Eager,
                eager_session_ids: HashSet::new(),
            };
            let result = manager.close_target_with_readback("owned", expiry).await;
            assert_eq!(result.is_ok(), expected_ok, "{result:?}");
            assert_eq!(manager.pages.is_empty(), expected_ok || !attached);
            assert_eq!(
                commands
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|c| c["method"] == "Target.closeTarget")
                    .count(),
                1
            );
            if let Ok(result) = result {
                assert_eq!(result["physicalTabClosed"], true);
            }
            server.abort();
        }
    }

    async fn recording_cdp_client(
        expected_commands: usize,
    ) -> (
        CdpClient,
        StdArc<StdMutex<Vec<String>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let methods = StdArc::new(StdMutex::new(Vec::new()));
        let recorded = methods.clone();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut websocket = tokio_tungstenite::accept_async(stream).await.unwrap();
            for _ in 0..expected_commands {
                let command = websocket.next().await.unwrap().unwrap();
                let command: Value = serde_json::from_str(command.to_text().unwrap()).unwrap();
                recorded
                    .lock()
                    .unwrap()
                    .push(command["method"].as_str().unwrap().to_string());
                websocket
                    .send(Message::Text(
                        json!({"id": command["id"], "result": {}}).to_string(),
                    ))
                    .await
                    .unwrap();
            }
        });
        let client = CdpClient::connect(&format!("ws://{address}"))
            .await
            .unwrap();
        (client, methods, server)
    }

    #[test]
    fn navigation_minimal_bootstrap_enables_page_only() {
        let mode = CdpBootstrapMode::parse("navigation_minimal").unwrap();

        assert_eq!(mode.initial_methods(), &["Page.enable"]);
    }

    #[test]
    fn eager_bootstrap_remains_the_default() {
        let guard = EnvGuard::new(&[CDP_BOOTSTRAP_MODE_ENV]);
        guard.remove(CDP_BOOTSTRAP_MODE_ENV);

        assert_eq!(
            CdpBootstrapMode::for_local_launch().unwrap(),
            CdpBootstrapMode::Eager
        );
    }

    #[tokio::test]
    async fn navigation_minimal_bootstrap_sends_only_page_enable() {
        let (client, methods, server) = recording_cdp_client(1).await;

        apply_cdp_bootstrap(&client, "session-1", CdpBootstrapMode::NavigationMinimal)
            .await
            .unwrap();
        server.await.unwrap();

        assert_eq!(methods.lock().unwrap().as_slice(), ["Page.enable"]);
    }

    #[tokio::test]
    async fn eager_bootstrap_preserves_the_existing_command_sequence() {
        let (client, methods, server) = recording_cdp_client(5).await;

        apply_cdp_bootstrap(&client, "session-1", CdpBootstrapMode::Eager)
            .await
            .unwrap();
        server.await.unwrap();

        assert_eq!(
            methods.lock().unwrap().as_slice(),
            [
                "Page.enable",
                "Runtime.enable",
                "Runtime.runIfWaitingForDebugger",
                "Network.enable",
                "Target.setAutoAttach",
            ]
        );
    }

    #[tokio::test]
    async fn minimal_bootstrap_promotion_is_session_scoped() {
        let (client, methods, server) = recording_cdp_client(8).await;
        let mut manager = BrowserManager {
            client: Arc::new(client),
            browser_process: None,

            retained_profile: None,
            verified_local_download_source: None,
            ws_url: "ws://fixture".to_string(),
            pages: Vec::new(),
            active_page_index: 0,
            default_timeout_ms: 25_000,
            download_path: None,
            ignore_https_errors: false,
            visited_origins: HashSet::new(),
            bootstrap_mode: CdpBootstrapMode::NavigationMinimal,
            eager_session_ids: HashSet::new(),
        };

        manager.ensure_eager_domains("session-1").await.unwrap();
        manager.ensure_eager_domains("session-1").await.unwrap();
        manager.ensure_eager_domains("session-2").await.unwrap();
        server.await.unwrap();

        assert_eq!(manager.bootstrap_mode, CdpBootstrapMode::NavigationMinimal);
        assert!(manager.eager_session_ids.contains("session-1"));
        assert!(manager.eager_session_ids.contains("session-2"));
        assert_eq!(
            methods.lock().unwrap().as_slice(),
            [
                "Runtime.enable",
                "Runtime.runIfWaitingForDebugger",
                "Network.enable",
                "Target.setAutoAttach",
                "Runtime.enable",
                "Runtime.runIfWaitingForDebugger",
                "Network.enable",
                "Target.setAutoAttach",
            ]
        );
    }

    #[test]
    fn network_idle_navigation_requires_eager_bootstrap() {
        assert!(navigation_requires_eager_bootstrap(WaitUntil::NetworkIdle));
        assert!(!navigation_requires_eager_bootstrap(WaitUntil::Load));
        assert!(!navigation_requires_eager_bootstrap(
            WaitUntil::DomContentLoaded
        ));
        assert!(!navigation_requires_eager_bootstrap(WaitUntil::None));
    }

    #[test]
    fn invalid_bootstrap_mode_fails_closed() {
        let guard = EnvGuard::new(&[CDP_BOOTSTRAP_MODE_ENV]);
        guard.set(CDP_BOOTSTRAP_MODE_ENV, "stealth");
        let error = CdpBootstrapMode::for_local_launch().unwrap_err();

        assert!(error.contains(CDP_BOOTSTRAP_MODE_ENV));
        assert!(error.contains("Expected eager or navigation_minimal"));
    }

    #[test]
    fn test_should_track_popup_target_with_empty_url() {
        let target = TargetInfo {
            target_id: "popup-1".to_string(),
            target_type: "page".to_string(),
            title: String::new(),
            url: String::new(),
            attached: None,
            browser_context_id: None,
        };

        assert!(should_track_target(&target));
    }

    #[test]
    fn test_should_not_track_internal_chrome_target() {
        let target = TargetInfo {
            target_id: "chrome-tab".to_string(),
            target_type: "page".to_string(),
            title: "New Tab".to_string(),
            url: "chrome://newtab/".to_string(),
            attached: None,
            browser_context_id: None,
        };

        assert!(!should_track_target(&target));
    }

    #[test]
    fn test_update_page_target_info_in_pages_updates_existing_page() {
        let mut pages = vec![PageInfo {
            target_id: "popup-1".to_string(),
            session_id: "session-1".to_string(),
            url: String::new(),
            title: String::new(),
            target_type: "page".to_string(),
        }];
        let target = TargetInfo {
            target_id: "popup-1".to_string(),
            target_type: "page".to_string(),
            title: "Popup".to_string(),
            url: "https://example.com/popup".to_string(),
            attached: None,
            browser_context_id: None,
        };

        assert!(update_page_target_info_in_pages(&mut pages, &target));
        assert_eq!(pages[0].url, "https://example.com/popup");
        assert_eq!(pages[0].title, "Popup");
    }

    #[test]
    fn test_navigation_metadata_uses_browser_level_target_info() {
        let target = TargetInfo {
            target_id: "facebook-search".to_string(),
            target_type: "page".to_string(),
            title: "OpenAI - Search Results".to_string(),
            url: "https://www.facebook.com/search/posts/?q=OpenAI".to_string(),
            attached: Some(true),
            browser_context_id: None,
        };

        assert_eq!(
            navigation_metadata(&target, "https://www.facebook.com/"),
            (
                "https://www.facebook.com/search/posts/?q=OpenAI".to_string(),
                "OpenAI - Search Results".to_string(),
            )
        );
    }

    #[test]
    fn test_bounded_evaluate_params_carry_renderer_deadline() {
        let params = bounded_evaluate_params("1 + 1", 45_000);

        assert_eq!(params["expression"], "1 + 1");
        assert_eq!(params["returnByValue"], true);
        assert_eq!(params["awaitPromise"], true);
        assert_eq!(params["timeout"], 44_750);
    }

    #[test]
    fn test_bounded_evaluate_params_finish_before_short_caller_deadline() {
        let params = bounded_evaluate_params("document.body.textContent", 6_000);

        assert_eq!(params["timeout"], 5_750);
    }

    #[test]
    fn test_bounded_evaluation_request_carries_caller_deadlines() {
        let request = bounded_evaluation_request("Promise.resolve(42)", 45_000);

        assert_eq!(request.params["timeout"], 44_750);
        assert_eq!(request.transport_timeout, Duration::from_millis(45_000));
    }

    #[tokio::test]
    async fn evaluate_with_timeout_sends_renderer_deadline_to_chromium() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut websocket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let command = websocket.next().await.unwrap().unwrap();
            let command: Value = serde_json::from_str(command.to_text().unwrap()).unwrap();
            assert_eq!(command["method"], "Runtime.evaluate");
            assert_eq!(command["sessionId"], "session-1");
            assert_eq!(command["params"]["timeout"], 2_750);
            websocket
                .send(Message::Text(
                    json!({
                        "id": command["id"],
                        "error": {"code": -32603, "message": "Internal error"}
                    })
                    .to_string(),
                ))
                .await
                .unwrap();
        });

        let client = CdpClient::connect(&format!("ws://{address}"))
            .await
            .unwrap();
        let manager = BrowserManager {
            client: Arc::new(client),
            browser_process: None,

            retained_profile: None,
            verified_local_download_source: None,
            ws_url: format!("ws://{address}"),
            pages: vec![PageInfo {
                target_id: "target-1".to_string(),
                session_id: "session-1".to_string(),
                url: "data:text/html,ready".to_string(),
                title: "ready".to_string(),
                target_type: "page".to_string(),
            }],
            active_page_index: 0,
            default_timeout_ms: 25_000,
            download_path: None,
            ignore_https_errors: false,
            visited_origins: HashSet::new(),
            bootstrap_mode: CdpBootstrapMode::Eager,
            eager_session_ids: HashSet::new(),
        };

        let error = manager
            .evaluate_with_timeout("while (true) {}", 3_000)
            .await
            .unwrap_err();
        assert!(error.contains("CDP error (Runtime.evaluate): Internal error"));
        server.await.unwrap();
    }

    #[test]
    fn test_page_index_for_target_id_finds_attached_page() {
        let pages = vec![
            PageInfo {
                target_id: "blank-target".to_string(),
                session_id: "session-1".to_string(),
                url: "about:blank".to_string(),
                title: "about:blank".to_string(),
                target_type: "page".to_string(),
            },
            PageInfo {
                target_id: "visible-target".to_string(),
                session_id: "session-2".to_string(),
                url: "https://example.com/".to_string(),
                title: "Example Domain".to_string(),
                target_type: "page".to_string(),
            },
        ];

        assert_eq!(page_index_for_target_id(&pages, "visible-target"), Some(1));
        assert_eq!(page_index_for_target_id(&pages, "missing-target"), None);
    }

    #[test]
    fn test_runtime_handoff_candidate_order_preserves_preferred_then_fallbacks() {
        let pages = vec![
            PageInfo {
                target_id: "frozen-first".to_string(),
                session_id: "session-1".to_string(),
                url: "https://example.com/frozen".to_string(),
                title: "Frozen".to_string(),
                target_type: "page".to_string(),
            },
            PageInfo {
                target_id: "preferred".to_string(),
                session_id: "session-2".to_string(),
                url: "https://example.com/preferred".to_string(),
                title: "Preferred".to_string(),
                target_type: "page".to_string(),
            },
            PageInfo {
                target_id: "blank".to_string(),
                session_id: "session-3".to_string(),
                url: "about:blank".to_string(),
                title: String::new(),
                target_type: "page".to_string(),
            },
        ];

        assert_eq!(
            runtime_handoff_candidate_indices(&pages, Some("preferred")),
            vec![1, 0, 2]
        );
        assert_eq!(
            runtime_handoff_candidate_indices(&pages, Some("missing")),
            vec![0, 1, 2]
        );
    }

    #[test]
    fn test_validate_launch_options_extensions_and_cdp() {
        let ext = vec!["/path/to/ext".to_string()];
        assert!(validate_launch_options(Some(&ext), true, None, None, false, None,).is_err());
    }

    #[test]
    fn test_validate_launch_options_profile_and_cdp() {
        assert!(validate_launch_options(None, true, Some("/path"), None, false, None,).is_err());
    }

    #[test]
    fn test_validate_launch_options_storage_state_and_profile() {
        assert!(validate_launch_options(
            None,
            false,
            Some("/profile"),
            Some("/state.json"),
            false,
            None,
        )
        .is_err());
    }

    #[test]
    fn test_validate_launch_options_storage_state_and_extensions() {
        let ext = vec!["/ext".to_string()];
        assert!(
            validate_launch_options(Some(&ext), false, None, Some("/state.json"), false, None,)
                .is_err()
        );
    }

    #[test]
    fn test_validate_launch_options_allow_file_access_firefox() {
        assert!(
            validate_launch_options(None, false, None, None, true, Some("/usr/bin/firefox"),)
                .is_err()
        );
    }

    #[test]
    fn test_validate_launch_options_valid() {
        assert!(validate_launch_options(None, false, None, None, false, None,).is_ok());
    }

    #[test]
    fn test_to_ai_friendly_error_strict_mode() {
        assert_eq!(
            to_ai_friendly_error("Strict mode violation: multiple elements"),
            "Element matched multiple results. Use a more specific selector."
        );
    }

    #[test]
    fn test_to_ai_friendly_error_not_visible() {
        assert_eq!(
            to_ai_friendly_error("element is not visible"),
            "Element exists but is not visible. Wait for it to become visible or scroll it into view."
        );
    }

    #[test]
    fn test_to_ai_friendly_error_intercept() {
        assert_eq!(
            to_ai_friendly_error("element intercepted by another element"),
            "Another element is covering the target element. Try scrolling or closing overlays."
        );
    }

    #[test]
    fn test_to_ai_friendly_error_timeout() {
        assert_eq!(
            to_ai_friendly_error("Timeout waiting for element"),
            "Operation timed out. The page may still be loading or the element may not exist."
        );
        let validation = "evaluate requires positive timeoutMs";
        assert_eq!(to_ai_friendly_error(validation), validation);
        assert_ne!(
            crate::native::service_failure::classify_service_failure(&to_ai_friendly_error(
                validation
            ))
            .code,
            "service_job_timed_out"
        );
    }

    #[test]
    fn test_to_ai_friendly_error_preserves_service_state_lock_timeout() {
        let error = "service_state_lock_timeout: /tmp/state.json.lock";
        assert_eq!(to_ai_friendly_error(error), error);
    }

    #[test]
    fn test_to_ai_friendly_error_preserves_remote_view_timeout_codes() {
        let error =
            "display_access_grant_timeout: route 'guacamole:1' display ':11' helper exceeded 2s";
        assert_eq!(to_ai_friendly_error(error), error);
    }

    #[test]
    fn test_to_ai_friendly_error_preserves_visible_window_probe_failure() {
        let error = "browser_window_not_visible: route 'guacamole:2' display ':11' state is 'display_probe_unavailable'; probe_error='xwininfo probe failed'; visible_window_proof_attempts=21; timeoutMs=10000";
        assert_eq!(to_ai_friendly_error(error), error);
    }

    #[test]
    fn test_to_ai_friendly_error_preserves_operator_presentation_timeout() {
        let error = "operator_presentation_not_ready: route 'development-route-1' display ':13' blockers=active_window_owned; visible_window_proof_attempts=21; timeoutMs=10000";
        assert_eq!(to_ai_friendly_error(error), error);
    }

    #[test]
    fn test_to_ai_friendly_error_not_found() {
        assert_eq!(
            to_ai_friendly_error("Element not found"),
            "Element not found. Verify the selector is correct and the element exists in the DOM."
        );
    }

    #[test]
    fn test_to_ai_friendly_error_preserves_owner_and_page_provenance() {
        for error in [
            "Evaluation error: Error: element not found timeout cancelled before dispatch",
            "CDP error (Runtime.evaluate): page reported element is not visible",
            "CDP command timed out: Page.navigate",
            "Navigation failed: net::ERR_CONNECTION_TIMED_OUT",
            "Timeout waiting for Page.loadEventFired",
            "Failed to read: timeout on original response",
            "browser_control_human_active: wait timeout metadata",
            "arbitrary provider prose contains timeout and element not found",
            "custom intercept message from unrelated service",
        ] {
            assert_eq!(to_ai_friendly_error(error), error, "{error}");
        }
        let error = "Evaluation error: Error: Service job was cancelled before dispatch";
        let failure =
            crate::native::service_failure::classify_service_failure(&to_ai_friendly_error(error));
        assert_eq!(failure.code, "browser_action_evaluation_exception");
        assert_eq!(
            failure.effect_state,
            crate::native::service_failure::ServiceEffectState::EffectUncertain
        );
    }

    #[test]
    fn test_to_ai_friendly_error_unknown() {
        let msg = "Some custom error message";
        assert_eq!(to_ai_friendly_error(msg), msg);
    }

    /// Errors containing "not found" but NOT "element" should pass through unchanged.
    #[test]
    fn test_to_ai_friendly_error_ignores_non_element_not_found() {
        let err = "Chrome not found. Install Chrome or use --executable-path.";
        assert_eq!(to_ai_friendly_error(err), err);
    }

    #[test]
    fn test_to_ai_friendly_error_catches_no_element() {
        let mapped =
            "Element not found. Verify the selector is correct and the element exists in the DOM.";
        assert_eq!(to_ai_friendly_error("No element found for css 'x'"), mapped);
    }

    #[test]
    fn test_remaining_until_returns_none_for_past_deadline() {
        let deadline = Instant::now()
            .checked_sub(Duration::from_millis(1))
            .expect("past instant should be representable");
        assert!(remaining_until(deadline).is_none());
    }

    #[tokio::test]
    async fn test_run_with_lightpanda_deadline_enforces_timeout() {
        let deadline = Instant::now() + Duration::from_millis(25);
        let err = tokio::time::timeout(
            Duration::from_secs(1),
            run_with_lightpanda_deadline(
                deadline,
                async {
                    sleep(Duration::from_millis(100)).await;
                    Ok::<(), String>(())
                },
                "Target domain initialization attempt exceeded the remaining startup deadline",
            ),
        )
        .await
        .expect("outer timeout should not fire")
        .unwrap_err();

        assert!(err.contains(
            "Timed out after 10000ms waiting for Lightpanda Target domain to initialize"
        ));
        assert!(err.contains("remaining startup deadline"));
    }

    #[tokio::test]
    async fn test_run_with_lightpanda_deadline_returns_operation_error() {
        let deadline = Instant::now() + Duration::from_secs(1);
        let err = run_with_lightpanda_deadline(
            deadline,
            async { Err::<(), String>("Target.getTargets failed".to_string()) },
            "unused timeout context",
        )
        .await
        .unwrap_err();

        assert_eq!(err, "Target.getTargets failed");
    }

    #[test]
    fn test_lightpanda_target_init_timeout_includes_last_error() {
        let err = lightpanda_target_init_timeout(Some("Target.setDiscoverTargets failed"));
        assert!(err.contains(
            "Timed out after 10000ms waiting for Lightpanda Target domain to initialize"
        ));
        assert!(err.contains("Target.setDiscoverTargets failed"));
    }

    #[test]
    fn test_is_internal_chrome_target() {
        assert!(is_internal_chrome_target("chrome://newtab/"));
        assert!(is_internal_chrome_target(
            "chrome://omnibox-popup.top-chrome/"
        ));
        assert!(is_internal_chrome_target(
            "chrome-extension://abc123/popup.html"
        ));
        assert!(is_internal_chrome_target(
            "devtools://devtools/bundled/inspector.html"
        ));
        assert!(!is_internal_chrome_target("https://example.com"));
        assert!(!is_internal_chrome_target("http://localhost:3000"));
        assert!(!is_internal_chrome_target("about:blank"));
    }

    // -----------------------------------------------------------------------
    // poll_network_idle tests
    // -----------------------------------------------------------------------

    fn cdp_event(method: &str, session_id: &str, params: Value) -> CdpEvent {
        CdpEvent {
            method: method.to_string(),
            params,
            session_id: Some(session_id.to_string()),
        }
    }

    #[test]
    fn cold_launch_tab_acquisition_reuses_only_an_empty_blank_target() {
        let pages = vec![
            PageInfo {
                target_id: "restored-login".to_string(),
                session_id: "session-restored".to_string(),
                url: "https://example.test/login".to_string(),
                title: "Login".to_string(),
                target_type: "page".to_string(),
            },
            PageInfo {
                target_id: "bootstrap-blank".to_string(),
                session_id: "session-blank".to_string(),
                url: "about:blank".to_string(),
                title: String::new(),
                target_type: "page".to_string(),
            },
        ];

        assert_eq!(reusable_cold_launch_blank_index(&pages), Some(1));
        assert_eq!(reusable_cold_launch_blank_index(&pages[..1]), None);
    }

    /// Regression test for #846: when no network events arrive at all (e.g.
    /// page fully served from cache), poll_network_idle must NOT return
    /// instantly.  It should observe at least 500 ms of idle before resolving.
    #[tokio::test]
    async fn test_network_idle_no_events_does_not_return_instantly() {
        let (tx, mut rx) = broadcast::channel::<CdpEvent>(16);
        let session = "s1";

        let start = tokio::time::Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            poll_network_idle(session, &mut rx, Duration::from_secs(5)),
        )
        .await
        .expect("outer timeout should not fire");

        assert!(result.is_ok());
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(500),
            "network idle returned in {:?}, expected >= 500ms",
            elapsed
        );

        drop(tx);
    }

    /// Normal flow: requests start and finish, idle is detected after the last
    /// request completes and 500 ms of silence passes.
    #[tokio::test]
    async fn test_network_idle_after_requests_complete() {
        let (tx, mut rx) = broadcast::channel::<CdpEvent>(16);
        let session = "s1";

        let _keep_alive = tx.clone();
        tokio::spawn(async move {
            sleep(Duration::from_millis(50)).await;
            let _ = tx.send(cdp_event(
                "Network.requestWillBeSent",
                session,
                json!({ "requestId": "r1" }),
            ));
            sleep(Duration::from_millis(100)).await;
            let _ = tx.send(cdp_event(
                "Network.loadingFinished",
                session,
                json!({ "requestId": "r1" }),
            ));
        });

        let start = tokio::time::Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            poll_network_idle(session, &mut rx, Duration::from_secs(5)),
        )
        .await
        .expect("outer timeout should not fire");

        assert!(result.is_ok());
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(500),
            "should wait >= 500ms after last request finishes, got {:?}",
            elapsed
        );
    }

    /// A new request arriving during the idle window resets the timer.
    #[tokio::test]
    async fn test_network_idle_resets_on_new_request() {
        let (tx, mut rx) = broadcast::channel::<CdpEvent>(16);
        let session = "s1";

        let _keep_alive = tx.clone();
        tokio::spawn(async move {
            sleep(Duration::from_millis(50)).await;
            let _ = tx.send(cdp_event(
                "Network.requestWillBeSent",
                session,
                json!({ "requestId": "r1" }),
            ));
            sleep(Duration::from_millis(50)).await;
            let _ = tx.send(cdp_event(
                "Network.loadingFinished",
                session,
                json!({ "requestId": "r1" }),
            ));
            // Wait 200ms (< 500ms idle window), then fire another request
            sleep(Duration::from_millis(200)).await;
            let _ = tx.send(cdp_event(
                "Network.requestWillBeSent",
                session,
                json!({ "requestId": "r2" }),
            ));
            sleep(Duration::from_millis(100)).await;
            let _ = tx.send(cdp_event(
                "Network.loadingFinished",
                session,
                json!({ "requestId": "r2" }),
            ));
        });

        let start = tokio::time::Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            poll_network_idle(session, &mut rx, Duration::from_secs(5)),
        )
        .await
        .expect("outer timeout should not fire");

        assert!(result.is_ok());
        let elapsed = start.elapsed();
        // r2 finishes at ~400ms; idle should be detected at ~900ms
        assert!(
            elapsed >= Duration::from_millis(800),
            "should wait for idle after second request, got {:?}",
            elapsed
        );
    }

    /// When the overall timeout expires before idle is reached, the function
    /// returns an error.
    #[tokio::test]
    async fn test_network_idle_overall_timeout() {
        let (tx, mut rx) = broadcast::channel::<CdpEvent>(16);
        let session = "s1";

        // Keep sending requests so idle is never reached
        tokio::spawn(async move {
            for i in 0u64.. {
                let _ = tx.send(cdp_event(
                    "Network.requestWillBeSent",
                    session,
                    json!({ "requestId": format!("r{}", i) }),
                ));
                sleep(Duration::from_millis(100)).await;
            }
        });

        let result = poll_network_idle(session, &mut rx, Duration::from_millis(800)).await;
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .contains("Timeout waiting for networkidle"));
    }
}
