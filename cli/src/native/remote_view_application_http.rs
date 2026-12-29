//! Revision 3 loopback HTTP transport. No provider installation or discovery.
use agent_browser_service_model::{
    RemoteViewApplicationEnvelope, RemoteViewApplicationTransport,
    RemoteViewApplicationTransportError as Error,
};
use serde_json::Value;
use std::time::Duration;

pub(crate) const AUTOMATION_INPUT_BLOCKED: &str = "automation_input_blocked: no input dispatched. The operator can enable agent input using the green arrow, or direct the agent to enable it and issue a fresh action.";

const RESPONSE_LIMIT: usize = 4 * 1024 * 1024;

/// Explicit local origin only. No proxy, redirects, URL credentials or replay.
/// Optional control authentication reads the private file named by
/// AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE; the bearer is never public metadata.
/// Synchronous callers may already own a Tokio runtime; each request performs
/// its async I/O on a joined worker, avoiding nested-runtime panics.
pub(crate) struct RemoteViewApplicationHttp {
    endpoint: reqwest::Url,
    timeout: Duration,
    deadline: Option<std::time::Instant>,
    allowance_diagnostics: Option<Value>,
    pub(super) pool_maintenance: bool,
    authorization: Option<reqwest::header::HeaderValue>,
}
/// Public Native owner allowance, independent of image freshness or input count.
pub(crate) fn native_owner_timeout_ms(command: &Value) -> Result<u64, Error> {
    let timeout = match command.get("ownerTimeoutMs") {
        None => 10_000,
        Some(value) => value
            .as_u64()
            .filter(|ms| (100..=300_000).contains(ms))
            .ok_or(Error::Rejected)?,
    };
    if let Some(value) = command.get("ownerDeadlineAtMs") {
        if command.get("ownerTimeoutMs").is_none()
            || !value
                .as_u64()
                .is_some_and(|v| (1..=9_007_199_254_740_991).contains(&v))
        {
            return Err(Error::Rejected);
        }
    }
    Ok(timeout)
}

impl RemoteViewApplicationHttp {
    pub(crate) fn new(origin: &str, timeout: Duration) -> Result<Self, Error> {
        let mut endpoint = reqwest::Url::parse(origin).map_err(|_| Error::Rejected)?;
        let loopback = endpoint.host_str().is_some_and(|host| {
            host.trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        });
        if !loopback
            || endpoint.scheme() != "http"
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || endpoint.path() != "/"
            || endpoint.port_or_known_default() == Some(0)
            || timeout.is_zero()
        {
            return Err(Error::Rejected);
        }
        endpoint.set_path("/v1/consumer");
        Ok(Self {
            endpoint,
            timeout,
            deadline: None,
            allowance_diagnostics: None,
            pool_maintenance: false,
            authorization: control_authorization()?,
        })
    }
}
impl RemoteViewApplicationHttp {
    /// Explicit Native allowance is shared by all owner subrequests. The MCP
    /// admission timestamp includes time waiting for the existing host.
    pub(crate) fn for_native_command(origin: &str, command: &Value) -> Result<Self, String> {
        let milliseconds = native_owner_timeout_ms(command)
            .map_err(|_| "browser_native_owner_allowance_invalid")?;
        let mut http = Self::new(origin, Duration::from_millis(milliseconds))
            .map_err(|_| "browser_native_owner_configuration_invalid")?;
        if command.get("ownerTimeoutMs").is_none() {
            return Ok(http);
        }
        let input = command["action"] == "native_input";
        let absolute = command.get("ownerDeadlineAtMs").and_then(Value::as_u64);
        let mut remaining_ns = i128::from(milliseconds) * 1_000_000;
        // An ordinary capture wait is independent read work. Without an absolute
        // UTC condition, never turn its OS wait into a StableTime availability
        // gate or interpret legacy guest admission as trustworthy queue elapsed.
        if !input && absolute.is_none() {
            http.allowance_diagnostics = Some(serde_json::json!({
                "schemaVersion":"agent-browser.native-owner-allowance.v1",
                "source":"agent_browser_transport","scope":"receiver_relative_os_wait",
                "aggregateQualification":"unavailable","aggregateRemainingNs":null,
                "reason":"cross_queue_elapsed_not_qualified_for_ordinary_capture_wait",
                "requestedOwnerTimeoutMs":milliseconds,"guestClockSubstituted":false
            }));
        } else {
            let admitted = if input {
                let stamp: crate::connection::stable_time::Stamp = command.get("_nativeOwnerAdmittedServiceTime")
                    .cloned().ok_or("browser_native_owner_allowance_unqualified: original admission has no qualified service observation; inspect original input; do not reset its budget")
                    .and_then(|value| serde_json::from_value(value).map_err(|_| "browser_native_owner_allowance_evidence_invalid"))?;
                stamp
                    .validate()
                    .map_err(|_| "browser_native_owner_allowance_evidence_invalid")?;
                Some(stamp)
            } else {
                None
            };
            let now = crate::connection::stable_time::native_now().map_err(|error| {
                if error.starts_with("browser_native_time_") { return error; }
                let candidate = error.split(':').next().unwrap_or_default();
                let cause = if candidate.starts_with("stable_time_") && candidate.len()<=128 && candidate.bytes().all(|byte|byte.is_ascii_lowercase()||byte.is_ascii_digit()||byte==b'_') { candidate } else { "stable_time_client_unclassified_failure" };
                format!("browser_native_time_unavailable:cause={cause}; repair the actual supported time client/qualification prerequisite; no input dispatched by this allowance factory")
            })?;
            if let Some(admitted) = admitted {
                now.validate()
                    .map_err(|_| "browser_native_owner_allowance_evidence_invalid")?;
                if admitted.epoch != now.epoch
                    || admitted.frequency_hz != now.frequency_hz
                    || now.counter < admitted.counter
                {
                    return Err("browser_native_owner_allowance_domain_changed: preserve the original allowance and inspect original input before any continuation".into());
                }
                let lower = i128::from(now.earliest_utc_ns) - i128::from(admitted.latest_utc_ns);
                let upper = i128::from(now.latest_utc_ns) - i128::from(admitted.earliest_utc_ns);
                if upper < 0 || lower > upper {
                    return Err("browser_native_owner_allowance_domain_changed".into());
                }
                if lower >= remaining_ns {
                    return Err("browser_native_owner_allowance_expired: qualified service observations establish the original aggregate allowance is exhausted; inspect original input before any new attempt".into());
                }
                if upper >= remaining_ns {
                    return Err("browser_native_owner_allowance_uncertain: service bounds cannot qualify remaining original allowance; do not reset or replay input".into());
                }
                remaining_ns -= upper.max(0);
            }
            if let Some(absolute) = absolute {
                let absolute_ns = i128::from(absolute) * 1_000_000;
                if i128::from(now.earliest_utc_ns) >= absolute_ns {
                    return Err("browser_native_owner_deadline_expired: caller deadline expired at the StableTime measurement instant".into());
                }
                if i128::from(now.latest_utc_ns) >= absolute_ns {
                    return Err("browser_native_owner_deadline_uncertain: service bounds overlap the unchanged caller deadline".into());
                }
                remaining_ns = remaining_ns.min(absolute_ns - i128::from(now.latest_utc_ns));
            }
            http.allowance_diagnostics = Some(serde_json::json!({
                "schemaVersion":"agent-browser.native-owner-allowance.v1","source":"agent_browser_transport",
                "scope":"service_measurement_then_receiver_os_wait","aggregateQualification":if input {"qualified_at_measurement_instants"}else{"caller_absolute_assessed_at_measurement_instant"},
                "receiverOsWaitBudgetNs":remaining_ns.to_string(),"guestClockSubstituted":false,
                "deliveryDelayExtrapolated":false,"callerDeadlineAtMs":absolute
            }));
        }
        let remaining = Duration::from_nanos(
            u64::try_from(remaining_ns)
                .map_err(|_| "browser_native_owner_allowance_evidence_invalid")?,
        );
        http.timeout = remaining;
        http.deadline = Some(std::time::Instant::now() + remaining);
        Ok(http)
    }

    /// Whether the private token file supplied an owner bearer. Presence alone
    /// is configuration evidence; only a successful owner request authenticates it.
    pub(crate) fn has_control_authorization(&self) -> bool {
        self.authorization.is_some()
    }

    /// Inspect consumer input policy on the lifecycle desktop. Viewing identity
    /// remains independently fenced by the existing Native operation.
    pub(crate) fn desktop_input_capability(
        &mut self,
        target: &agent_browser_service_model::RemoteViewApplicationTarget,
    ) -> Result<Value, Error> {
        let mut endpoint = self.endpoint.clone();
        endpoint.set_path("/v1/desktops/");
        endpoint
            .path_segments_mut()
            .map_err(|_| Error::Rejected)?
            .pop_if_empty()
            .push(&target.desktop_id);
        self.owner_http_request(reqwest::Method::GET, endpoint, None)
    }

    /// Read the native viewer route for this exact lifecycle generation.
    pub(crate) fn desktop_join(
        &mut self,
        target: &agent_browser_service_model::RemoteViewApplicationTarget,
    ) -> Result<Value, Error> {
        let mut endpoint = self.endpoint.clone();
        endpoint.set_path("/v1/desktops/");
        endpoint
            .path_segments_mut()
            .map_err(|_| Error::Rejected)?
            .pop_if_empty()
            .push(&target.desktop_id)
            .push("join");
        let body = serde_json::to_vec(
            &serde_json::json!({"expectedGeneration":target.lifecycle_generation}),
        )
        .map_err(|_| Error::Rejected)?;
        self.owner_http_request(reqwest::Method::POST, endpoint, Some(body))
    }

    /// Existing Remote View agent-desktop API. No browser/CDP attachment or
    /// controller takeover is performed by this transport.
    pub(crate) fn native_request(&mut self, operation: &str, body: &Value) -> Result<Value, Error> {
        if !matches!(
            operation,
            "observe"
                | "control"
                | "capture"
                | "capture_region"
                | "accessibility_find"
                | "accessibility_action"
                | "ocr"
                | "input"
                | "window"
                | "input_cancel"
        ) || (operation == "control"
            && !matches!(
                body["operation"].as_str(),
                Some("status" | "automation_status" | "enable_automation" | "block_automation")
            ))
        {
            return Err(Error::Rejected);
        }
        let mut endpoint = self.endpoint.clone();
        endpoint.set_path(&format!("/v1/agent-desktop/{operation}"));
        let body = serde_json::to_vec(body).map_err(|_| Error::Rejected)?;
        if body.len() > 1_048_576 {
            return Err(Error::Rejected);
        }
        self.owner_http_request(reqwest::Method::POST, endpoint, Some(body))
    }

    /// Exact control-status preflight shared by checkbox and image attempts.
    pub(crate) fn native_control_status(&mut self, body: &Value) -> Result<Value, String> {
        self.native_operation("control", body).map_err(|error| {
            format!("browser_native_original_observation_control_unverified:{error}")
        })
    }

    /// Retain a safe owner cause and operation-specific uncertainty through the
    /// actual Native host request boundary. This method never retries input.
    pub(crate) fn native_operation(
        &mut self,
        operation: &str,
        body: &Value,
    ) -> Result<Value, String> {
        let diagnostics = self.allowance_diagnostics.clone();
        self.native_request(operation, body)
            .map(|mut result| {
                if matches!(operation, "capture" | "capture_region") && result.is_object() {
                    if let Some(diagnostics) = diagnostics {
                        result["consumerOwnerAllowance"] = diagnostics;
                    }
                }
                result
            })
            .map_err(|error| {
                let mutating = matches!(
                    operation,
                    "input" | "window" | "input_cancel" | "accessibility_action"
                );
                if matches!(
                    error,
                    Error::OwnerFailure {
                        cause: "automation_input_blocked",
                        ..
                    }
                ) {
                    return AUTOMATION_INPUT_BLOCKED.into();
                }
                let rejected = matches!(
                    error,
                    Error::Rejected
                        | Error::Unavailable
                        | Error::OwnerAuthenticationRequired
                        | Error::OwnerAccessDenied
                        | Error::OwnerInputDisabled
                );
                let effect = if !mutating {
                    "observation_failed; no input dispatched"
                } else if rejected {
                    "rejected; no input dispatched"
                } else {
                    "observe before retry; input may have been delivered"
                };
                let status = match error {
                    Error::OwnerAuthenticationRequired => Some(401),
                    Error::OwnerAccessDenied | Error::OwnerInputDisabled => Some(403),
                    Error::OwnerFailure { status, .. } => Some(status),
                    _ => None,
                };
                let status = status
                    .map(|value| format!(":httpStatus={value}"))
                    .unwrap_or_default();
                format!("browser_native_owner_request:{operation}:{error:?}{status}:{effect}")
            })
    }

    fn owner_http_request(
        &mut self,
        method: reqwest::Method,
        endpoint: reqwest::Url,
        body: Option<Vec<u8>>,
    ) -> Result<Value, Error> {
        let authorization = self.authorization.clone();
        let timeout = self.timeout;
        let deadline = self.deadline;
        if deadline.is_some_and(|end| std::time::Instant::now() >= end) {
            return Err(Error::Rejected);
        }
        std::thread::Builder::new()
            .name("remote-view-native-http".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| Error::Unavailable)?;
                runtime.block_on(async move {
                    let client = reqwest::Client::builder()
                        .no_proxy()
                        .redirect(reqwest::redirect::Policy::none())
                        .http1_only()
                        .pool_max_idle_per_host(0)
                        .timeout(timeout)
                        .connect_timeout(timeout)
                        .build()
                        .map_err(|_| Error::Unavailable)?;
                    let mut request = client
                        .request(method, endpoint)
                        .header(reqwest::header::CONNECTION, "close");
                    if let Some(body) = body {
                        request = request
                            .header(reqwest::header::CONTENT_TYPE, "application/json")
                            .body(body);
                    }
                    if let Some(authorization) = authorization {
                        request = request.header(reqwest::header::AUTHORIZATION, authorization);
                    }
                    if let Some(end) = deadline {
                        let remaining = end
                            .checked_duration_since(std::time::Instant::now())
                            .filter(|d| !d.is_zero())
                            .ok_or(Error::Rejected)?;
                        request = request.timeout(remaining);
                    }
                    let mut response = request.send().await.map_err(|_| Error::OutcomeUnknown)?;
                    if response.status() != reqwest::StatusCode::OK {
                        return Err(owner_failure(response).await);
                    }
                    // Raw captures are bounded at 4 MiB; allow base64 and metadata.
                    const LIMIT: usize = 6 * 1024 * 1024;
                    if response
                        .content_length()
                        .is_some_and(|size| size > LIMIT as u64)
                    {
                        return Err(Error::OutcomeUnknown);
                    }
                    let mut bytes = Vec::new();
                    while let Some(chunk) =
                        response.chunk().await.map_err(|_| Error::OutcomeUnknown)?
                    {
                        if chunk.len() > LIMIT.saturating_sub(bytes.len()) {
                            return Err(Error::OutcomeUnknown);
                        }
                        bytes.extend_from_slice(&chunk);
                    }
                    serde_json::from_slice(&bytes).map_err(|_| Error::OutcomeUnknown)
                })
            })
            .map_err(|_| Error::Unavailable)?
            .join()
            .map_err(|_| Error::OutcomeUnknown)?
    }
}

/// Only reviewed static reason codes leave the HTTP boundary. Never retain
/// arbitrary messages, headers or provider response bodies in an error.
async fn owner_failure(mut response: reqwest::Response) -> Error {
    let status = response.status().as_u16();
    if status == 401 {
        return Error::OwnerAuthenticationRequired;
    }
    let fallback = if status == 403 {
        Error::OwnerAccessDenied
    } else {
        Error::OwnerFailure {
            status,
            cause: "unrecognized_owner_failure",
        }
    };
    const LIMIT: usize = 8192;
    if response
        .content_length()
        .is_some_and(|size| size > LIMIT as u64)
    {
        return fallback;
    }
    let mut bytes = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if chunk.len() <= LIMIT.saturating_sub(bytes.len()) => {
                bytes.extend_from_slice(&chunk)
            }
            Ok(None) => break,
            _ => return fallback,
        }
    }
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return fallback;
    };
    let code = value
        .get("code")
        .and_then(Value::as_str)
        .or_else(|| value.get("error").and_then(Value::as_str))
        .or_else(|| value.pointer("/error/code").and_then(Value::as_str));
    let cause = match code {
        Some("input_disabled" | "native_input_disabled") if status == 403 => {
            return Error::OwnerInputDisabled
        }
        Some("input_disabled") => "input_disabled",
        Some("native_input_disabled") => "native_input_disabled",
        Some("desktop_not_found") => "desktop_not_found",
        Some("desktop_generation_conflict") => "desktop_generation_conflict",
        Some("consumer_not_found") => "consumer_not_found",
        Some("launch_environment_unavailable") => "launch_environment_unavailable",
        Some("provider_unavailable") => "provider_unavailable",
        Some("automation_input_blocked") => "automation_input_blocked",
        _ => return fallback,
    };
    Error::OwnerFailure { status, cause }
}
impl RemoteViewApplicationTransport for RemoteViewApplicationHttp {
    fn request(&mut self, envelope: &RemoteViewApplicationEnvelope) -> Result<Value, Error> {
        let body = serde_json::to_vec(envelope).map_err(|_| Error::Rejected)?;
        let envelope_operation = serde_json::to_value(&envelope.request)
            .map_err(|_| Error::Rejected)?["operation"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let endpoint = self.endpoint.clone();
        let timeout = self.timeout;
        let pool_maintenance = self.pool_maintenance;
        let authorization = self.authorization.clone();
        std::thread::Builder::new()
            .name("remote-view-http".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| Error::Unavailable)?;
                runtime.block_on(async move {
                    let client = reqwest::Client::builder()
                        .no_proxy()
                        .redirect(reqwest::redirect::Policy::none())
                        .http1_only()
                        .pool_max_idle_per_host(0)
                        .timeout(timeout)
                        .connect_timeout(timeout)
                        .build()
                        .map_err(|_| Error::Unavailable)?;
                    let mut request = client
                        .post(endpoint)
                        .header(reqwest::header::CONTENT_TYPE, "application/json")
                        .header(reqwest::header::CONNECTION, "close")
                        .body(body);
                    if pool_maintenance {
                        request = request.header("x-agent-browser-operation", "pool-maintenance");
                    }
                    if let Some(authorization) = authorization {
                        request = request.header(reqwest::header::AUTHORIZATION, authorization);
                    }
                    let mut response = request.send().await.map_err(|_| Error::OutcomeUnknown)?;
                    let status = response.status();
                    if matches!(status.as_u16(), 401 | 403) {
                        return Err(owner_failure(response).await);
                    }
                    let invalid_response = || {
                        if matches!(
                            envelope_operation.as_str(),
                            "launch_environment" | "observe_assignment"
                        ) && status != reqwest::StatusCode::OK
                        {
                            Error::OwnerFailure {
                                status: status.as_u16(),
                                cause: "unrecognized_owner_failure",
                            }
                        } else {
                            Error::OutcomeUnknown
                        }
                    };
                    if response
                        .content_length()
                        .is_some_and(|length| length > RESPONSE_LIMIT as u64)
                        || response
                            .headers()
                            .get(reqwest::header::CONTENT_TYPE)
                            .and_then(|value| value.to_str().ok())
                            .is_none_or(|value| value.split(';').next() != Some("application/json"))
                    {
                        return Err(invalid_response());
                    }
                    let mut bytes = Vec::new();
                    while let Some(chunk) =
                        response.chunk().await.map_err(|_| invalid_response())?
                    {
                        if chunk.len() > RESPONSE_LIMIT.saturating_sub(bytes.len()) {
                            return Err(invalid_response());
                        }
                        bytes.extend_from_slice(&chunk);
                    }
                    let value: Value =
                        serde_json::from_slice(&bytes).map_err(|_| invalid_response())?;
                    if status == reqwest::StatusCode::BAD_REQUEST
                        && envelope_operation == "prepare_idle_retirement"
                        && value.get("schema_version").and_then(Value::as_u64) == Some(1)
                        && value.get("retryable").and_then(Value::as_bool) == Some(true)
                        && matches!(
                            (
                                value.get("code").and_then(Value::as_str),
                                value.get("message").and_then(Value::as_str)
                            ),
                            (
                                Some("idle_retirement_viewer_active"),
                                Some("native retirement exclusion unavailable")
                            ) | (
                                Some("idle_retirement_activity_changed"),
                                Some("viewing retirement target changed")
                            )
                        )
                    {
                        return Err(Error::IdleRetirementDeferred);
                    }
                    if status == reqwest::StatusCode::BAD_REQUEST
                        && envelope_operation == "observe_native_handoff_use"
                        && value.get("schema_version").and_then(Value::as_u64) == Some(1)
                        && value.get("code").and_then(Value::as_str) == Some("native_use_missing")
                        && value.get("message").and_then(Value::as_str)
                            == Some("native handoff observation unavailable")
                        && value.get("retryable").and_then(Value::as_bool) == Some(false)
                    {
                        return Err(Error::NativeObservationMissing);
                    }
                    if status == reqwest::StatusCode::BAD_REQUEST
                        && matches!(envelope_operation.as_str(), "issue_view")
                        && value.get("schema_version").and_then(Value::as_u64) == Some(1)
                        && value.get("code").and_then(Value::as_str)
                            == Some("consumer_grant_unavailable")
                        && value.get("message").and_then(Value::as_str) == Some("grant is terminal")
                        && value.get("retryable").and_then(Value::as_bool) == Some(false)
                    {
                        return Err(Error::ViewGrantTerminal);
                    }
                    if status == reqwest::StatusCode::BAD_REQUEST
                        && envelope_operation == "observe_assignment"
                        && value["schema_version"].as_u64() == Some(1)
                        && value["retryable"] == true
                    {
                        let cause = match value["code"].as_str() {
                            Some("verification_overdue") => Some("verification_overdue"),
                            Some("viewer_mapping_pending") => Some("viewer_mapping_pending"),
                            _ => None,
                        };
                        if let Some(cause) = cause {
                            return Err(Error::OwnerFailure { status: 400, cause });
                        }
                    }
                    if status == reqwest::StatusCode::BAD_REQUEST
                        && envelope_operation == "acquire"
                        && value["schema_version"].as_u64() == Some(1)
                    {
                        let cause = match (value["code"].as_str(), value["retryable"].as_bool()) {
                            (Some("capacity_exhausted"), Some(true)) => Some("capacity_exhausted"),
                            (Some("desktop_unavailable"), Some(false)) => {
                                Some("desktop_unavailable")
                            }
                            (Some("desktop_provisioning_failed"), Some(false)) => {
                                Some("desktop_provisioning_failed")
                            }
                            _ => None,
                        };
                        if let Some(cause) = cause {
                            return Err(Error::OwnerFailure { status: 400, cause });
                        }
                    }
                    if status != reqwest::StatusCode::OK {
                        // Preserve the existing uncertain-mutation classification.
                        // This diagnostic projection belongs to the private read.
                        if !matches!(
                            envelope_operation.as_str(),
                            "launch_environment" | "observe_assignment"
                        ) {
                            return Err(Error::OutcomeUnknown);
                        }
                        // Consumer errors also retain only static allowlisted codes.
                        let cause = match value.get("code").and_then(Value::as_str) {
                            Some("launch_environment_unavailable") => {
                                "launch_environment_unavailable"
                            }
                            Some("desktop_not_found") => "desktop_not_found",
                            Some("desktop_generation_conflict") => "desktop_generation_conflict",
                            Some("stale_generation") => "stale_generation",
                            Some("provider_unavailable") => "provider_unavailable",
                            Some("automation_input_blocked") => "automation_input_blocked",
                            _ => "unrecognized_owner_failure",
                        };
                        return Err(Error::OwnerFailure {
                            status: status.as_u16(),
                            cause,
                        });
                    }
                    Ok(value)
                })
            })
            .map_err(|_| Error::Unavailable)?
            .join()
            .map_err(|_| Error::OutcomeUnknown)?
    }
}

/// Read once at transport construction; invalid explicit credentials reject
/// before network effects. A token grants control API admission, not viewer use.
fn control_authorization() -> Result<Option<reqwest::header::HeaderValue>, Error> {
    let Some(path) = std::env::var_os("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE") else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(path);
    if !path.is_absolute() {
        return Err(Error::Rejected);
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| Error::Rejected)?;
    let metadata = file.metadata().map_err(|_| Error::Rejected)?;
    if !metadata.is_file() || metadata.len() > 257 {
        return Err(Error::Rejected);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
            return Err(Error::Rejected);
        }
    }
    use std::io::Read;
    let mut raw = String::new();
    file.take(258)
        .read_to_string(&mut raw)
        .map_err(|_| Error::Rejected)?;
    let token = raw.strip_suffix('\n').unwrap_or(&raw);
    if !(16..=256).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Error::Rejected);
    }
    let mut value = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| Error::Rejected)?;
    value.set_sensitive(true);
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_browser_service_model::{RemoteViewApplicationAdapter, RemoteViewApplicationRequest};
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
    };

    #[test]
    fn native_owner_allowance596_delayed_ack_keeps_one_original_request() {
        let guard =
            crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let request = read_request(&mut socket);
            assert!(request.starts_with("POST /v1/agent-desktop/input "));
            let body: Value =
                serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert!(body.get("ownerTimeoutMs").is_none());
            // Fault injection: the owner has received exactly one synthetic input;
            // its positive response is delayed beyond the legacy ten-second cap.
            std::thread::sleep(Duration::from_secs(11));
            let reply = r#"{"delivery":"dispatched"}"#;
            let _ = write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            listener.set_nonblocking(true).unwrap();
            assert!(
                listener.accept().is_err(),
                "original input must not be retried"
            );
        });
        let mut client = RemoteViewApplicationHttp::for_native_command(
            &origin,
            &serde_json::json!({"ownerTimeoutMs":30000}),
        )
        .unwrap();
        let result = client.native_operation(
            "input",
            &serde_json::json!({"desktopId":"synthetic","expectedGeneration":7}),
        );
        server.join().unwrap();
        assert_eq!(
            result.expect("configured allowance must retain delayed original ACK")["delivery"],
            "dispatched"
        );
    }

    #[test]
    fn native_owner_allowance596_validates_bounds_and_expiry_without_dispatch() {
        let guard =
            crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE");
        let origin = "http://127.0.0.1:1";
        let compatible =
            RemoteViewApplicationHttp::for_native_command(origin, &serde_json::json!({})).unwrap();
        assert_eq!(compatible.timeout, Duration::from_secs(10));
        assert!(compatible.deadline.is_none());
        for value in [
            serde_json::json!(99),
            serde_json::json!(300001),
            serde_json::json!(1.5),
            serde_json::json!("30000"),
            Value::Null,
        ] {
            assert!(RemoteViewApplicationHttp::for_native_command(
                origin,
                &serde_json::json!({"ownerTimeoutMs":value})
            )
            .is_err());
        }
        let _clock = crate::connection::stable_time::Fixture::set(Ok(
            crate::connection::stable_time::fixture_stamp(1_000),
        ));
        for command in [
            serde_json::json!({"ownerDeadlineAtMs":2_000}),
            serde_json::json!({"ownerTimeoutMs":30000,"ownerDeadlineAtMs":999}),
        ] {
            assert!(RemoteViewApplicationHttp::for_native_command(origin, &command).is_err());
        }
        for guest_admitted in [1, u64::MAX] {
            let command = serde_json::json!({"action":"native_input","ownerTimeoutMs":30000,"_nativeOwnerAdmittedAtMs":guest_admitted});
            let error = RemoteViewApplicationHttp::for_native_command(origin, &command)
                .err()
                .unwrap();
            assert!(error.starts_with("browser_native_owner_allowance_unqualified"));
            assert!(!error.contains("expired"));
        }
    }

    #[test]
    fn native_input_allowance_uses_original_service_interval_and_capture_stays_independent() {
        use crate::connection::stable_time::{fixture_stamp, Fixture};
        let guard =
            crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE");
        let origin = "http://127.0.0.1:1";
        let command = serde_json::json!({"action":"native_input","ownerTimeoutMs":1000,"_nativeOwnerAdmittedServiceTime":fixture_stamp(1_000)});
        {
            let _clock = Fixture::set(Ok(fixture_stamp(1_500)));
            let client = RemoteViewApplicationHttp::for_native_command(origin, &command).unwrap();
            assert_eq!(client.timeout, Duration::from_millis(500));
        }
        {
            let _clock = Fixture::set(Ok(fixture_stamp(2_000)));
            assert!(
                RemoteViewApplicationHttp::for_native_command(origin, &command)
                    .err()
                    .unwrap()
                    .starts_with("browser_native_owner_allowance_expired")
            );
        }
        {
            let mut uncertain = fixture_stamp(2_000);
            uncertain.earliest_utc_ns = 1_999_000_000;
            uncertain.latest_utc_ns = 2_001_000_000;
            let _clock = Fixture::set(Ok(uncertain));
            assert!(
                RemoteViewApplicationHttp::for_native_command(origin, &command)
                    .err()
                    .unwrap()
                    .starts_with("browser_native_owner_allowance_uncertain")
            );
        }
        {
            let mut changed = fixture_stamp(1_500);
            changed.epoch = "22222222-2222-4222-8222-222222222222".into();
            let _clock = Fixture::set(Ok(changed));
            assert!(
                RemoteViewApplicationHttp::for_native_command(origin, &command)
                    .err()
                    .unwrap()
                    .starts_with("browser_native_owner_allowance_domain_changed")
            );
        }
        {
            let _clock = Fixture::set(Err(
                "browser_native_time_unavailable:cause=stable_time_client_start_failed".into(),
            ));
            let capture = serde_json::json!({"action":"native_capture","ownerTimeoutMs":1000,"_nativeOwnerAdmittedAtMs":u64::MAX});
            let client = RemoteViewApplicationHttp::for_native_command(origin, &capture).unwrap();
            assert_eq!(
                client.allowance_diagnostics.as_ref().unwrap()["scope"],
                "receiver_relative_os_wait"
            );
            assert_eq!(client.timeout, Duration::from_millis(1_000));
            assert!(
                RemoteViewApplicationHttp::for_native_command(origin, &command)
                    .err()
                    .unwrap()
                    .contains("stable_time_client_start_failed")
            );
            let mut absolute = capture;
            absolute["ownerDeadlineAtMs"] = serde_json::json!(2_000);
            assert!(
                RemoteViewApplicationHttp::for_native_command(origin, &absolute)
                    .err()
                    .unwrap()
                    .contains("stable_time_client_start_failed")
            );
        }
    }

    #[test]
    fn native_owner_allowance596_does_not_renew_between_owner_requests() {
        let guard =
            crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for operation in ["observe", "input"] {
                let (mut socket, _) = listener.accept().unwrap();
                assert!(read_request(&mut socket)
                    .starts_with(&format!("POST /v1/agent-desktop/{operation} ")));
                std::thread::sleep(Duration::from_millis(600));
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                );
            }
            listener.set_nonblocking(true).unwrap();
            assert!(listener.accept().is_err());
        });
        let mut client = RemoteViewApplicationHttp::for_native_command(
            &origin,
            &serde_json::json!({"ownerTimeoutMs":1000}),
        )
        .unwrap();
        assert!(client
            .native_operation("observe", &serde_json::json!({}))
            .is_ok());
        let error = client
            .native_operation("input", &serde_json::json!({}))
            .unwrap_err();
        assert!(error.contains("input:OutcomeUnknown"));
        let refused = client
            .native_operation("input", &serde_json::json!({}))
            .unwrap_err();
        assert!(refused.contains("input:Rejected"));
        server.join().unwrap();
    }

    #[test]
    fn assignment_observation_preserves_retryable_verification_delay() {
        assert_observation_delay("verification_overdue");
    }

    #[test]
    fn assignment_observation_preserves_retryable_mapping_delay() {
        assert_observation_delay("viewer_mapping_pending");
    }

    fn assert_observation_delay(cause: &'static str) {
        let guard =
            crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            assert!(read_request(&mut socket).contains("observe_assignment"));
            let body = serde_json::json!({"schema_version":1,"code":cause,"retryable":true,"message":"NEVER_REFLECT"}).to_string();
            write!(socket, "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let mut http = RemoteViewApplicationHttp::new(&origin, Duration::from_secs(2)).unwrap();
        let envelope = RemoteViewApplicationEnvelope {
            application: "agent-browser".into(),
            request: RemoteViewApplicationRequest::ObserveAssignment {
                assignment_id: "assigned".into(),
                expected_generation: 1,
            },
        };
        assert_eq!(
            http.request(&envelope).unwrap_err(),
            Error::OwnerFailure { status: 400, cause }
        );
        server.join().unwrap();
    }

    #[test]
    fn assignment_observation_preserves_upstream_status_on_non_json_failure() {
        let guard =
            crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            assert!(read_request(&mut socket).contains("observe_assignment"));
            socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/plain\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let mut http = RemoteViewApplicationHttp::new(&origin, Duration::from_secs(2)).unwrap();
        let envelope = RemoteViewApplicationEnvelope {
            application: "agent-browser".into(),
            request: RemoteViewApplicationRequest::ObserveAssignment {
                assignment_id: "assigned".into(),
                expected_generation: 1,
            },
        };
        assert_eq!(
            http.request(&envelope).unwrap_err(),
            Error::OwnerFailure {
                status: 503,
                cause: "unrecognized_owner_failure",
            }
        );
        server.join().unwrap();
    }

    #[test]
    fn acquire_preserves_explicit_desktop_unavailability_and_unknown_replies() {
        let guard =
            crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE");
        for (body, expected) in [
            (
                r#"{"schema_version":1,"code":"desktop_unavailable","retryable":false,"message":"DO_NOT_REFLECT"}"#,
                Error::OwnerFailure {
                    status: 400,
                    cause: "desktop_unavailable",
                },
            ),
            (
                r#"{"schema_version":1,"code":"desktop_provisioning_failed","retryable":false,"message":"DO_NOT_REFLECT"}"#,
                Error::OwnerFailure {
                    status: 400,
                    cause: "desktop_provisioning_failed",
                },
            ),
            (
                r#"{"schema_version":1,"code":"capacity_exhausted","retryable":true,"message":"no desktop capacity is available"}"#,
                Error::OwnerFailure {
                    status: 400,
                    cause: "capacity_exhausted",
                },
            ),
            (r#"{"code":"unreviewed"}"#, Error::OutcomeUnknown),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let request = read_request(&mut socket);
                assert!(request.starts_with("POST /v1/consumer "));
                assert!(request.contains("acquire"));
                write!(socket, "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            });
            let mut http = RemoteViewApplicationHttp::new(&origin, Duration::from_secs(2)).unwrap();
            let envelope = RemoteViewApplicationEnvelope {
                application: "agent-browser".into(),
                request: RemoteViewApplicationRequest::Acquire {
                    pool_name: "main".into(),
                    idempotency_key: "original".into(),
                },
            };
            assert_eq!(http.request(&envelope).unwrap_err(), expected);
            server.join().unwrap();
        }
    }

    #[test]
    fn native_owner_rejection_preserves_safe_http_cause() {
        let guard =
            crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE");
        for (status, expected) in [
            ("401 Unauthorized", "OwnerAuthenticationRequired"),
            ("403 Forbidden", "OwnerAccessDenied"),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let request = read_request(&mut socket);
                assert!(request.starts_with("POST /v1/agent-desktop/capture "));
                let body = r#"{"code":"unreviewed_secret_text","token":"DO_NOT_REFLECT"}"#;
                write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            });
            let mut http = RemoteViewApplicationHttp::new(&origin, Duration::from_secs(2)).unwrap();
            let result = http.native_request(
                "capture",
                &serde_json::json!({"desktopId":"viewing-520","expectedGeneration":7}),
            );
            server.join().unwrap();
            let diagnostic = format!("{:?}", result.unwrap_err());
            assert_eq!(diagnostic, expected);
            assert!(!diagnostic.contains("DO_NOT_REFLECT"));
        }
    }

    #[test]
    fn native_owner_rejection_classifies_observation_and_uncertain_input_without_secrets() {
        let guard =
            crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE");
        for (operation, status, body, expected, uncertain) in [
            (
                "capture",
                "401 Unauthorized",
                "not-json-secret",
                "OwnerAuthenticationRequired",
                false,
            ),
            (
                "input",
                "403 Forbidden",
                r#"{"code":"input_disabled","message":"DO_NOT_REFLECT"}"#,
                "OwnerInputDisabled",
                false,
            ),
            (
                "input",
                "409 Conflict",
                r#"{"error":{"code":"automation_input_blocked","message":"DO_NOT_REFLECT"}}"#,
                "automation_input_blocked",
                false,
            ),
            (
                "input",
                "500 Internal Server Error",
                r#"{"code":"DO_NOT_REFLECT","token":"DO_NOT_REFLECT"}"#,
                "unrecognized_owner_failure",
                true,
            ),
            (
                "observe",
                "503 Service Unavailable",
                r#"{"code":"provider_unavailable","headers":"DO_NOT_REFLECT"}"#,
                "provider_unavailable",
                false,
            ),
            (
                "capture",
                "500 Internal Server Error",
                "DO_NOT_REFLECT",
                "unrecognized_owner_failure",
                false,
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let request = read_request(&mut socket);
                assert!(request.starts_with(&format!("POST /v1/agent-desktop/{operation} ")));
                write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            });
            let mut http = RemoteViewApplicationHttp::new(&origin, Duration::from_secs(2)).unwrap();
            let error = http
                .native_operation(
                    operation,
                    &serde_json::json!({"desktopId":"viewing-520","expectedGeneration":7}),
                )
                .unwrap_err();
            server.join().unwrap();
            assert!(error.contains(expected), "{error}");
            assert_eq!(
                error.contains("input may have been delivered"),
                uncertain,
                "{error}"
            );
            if !uncertain {
                assert!(error.contains("no input dispatched"), "{error}");
            }
            assert!(!error.contains("DO_NOT_REFLECT"));
        }
    }

    #[test]
    fn native_control_preflight_retains_rejected_owner_authentication() {
        let guard =
            crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let request = read_request(&mut socket);
            assert!(request.starts_with("POST /v1/agent-desktop/control "));
            assert!(request.contains(r#""operation":"status""#));
            let body = r#"{"code":"authentication_required","token":"DO_NOT_REFLECT"}"#;
            write!(socket, "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        });
        let mut http = RemoteViewApplicationHttp::new(&origin, Duration::from_secs(2)).unwrap();
        let error = http.native_control_status(&serde_json::json!({"desktopId":"viewing-520","expectedGeneration":7,"operation":"status"})).unwrap_err();
        server.join().unwrap();
        assert!(error.contains("OwnerAuthenticationRequired"), "{error}");
        assert!(error.contains("httpStatus=401"), "{error}");
        assert!(error.contains("no input dispatched"), "{error}");
        assert!(!error.contains("DO_NOT_REFLECT"));
    }

    #[test]
    fn launch_environment_failure_retains_status_independent_of_response_body() {
        let guard =
            crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE");
        for kind in ["html", "malformed", "oversized"] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let request = read_request(&mut socket);
                assert!(request.starts_with("POST /v1/consumer "));
                assert!(request.contains("launch_environment"));
                let body = "DO_NOT_REFLECT";
                let content_type = if kind == "html" {
                    "text/html"
                } else {
                    "application/json"
                };
                let length = if kind == "oversized" {
                    RESPONSE_LIMIT + 1
                } else {
                    body.len()
                };
                write!(socket, "HTTP/1.1 503 Service Unavailable\r\nContent-Type: {content_type}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}").unwrap();
            });
            let mut http = RemoteViewApplicationHttp::new(&origin, Duration::from_secs(2)).unwrap();
            let request = RemoteViewApplicationEnvelope {
                application: "agent-browser".into(),
                request: RemoteViewApplicationRequest::LaunchEnvironment {
                    assignment_id: "assignment-520".into(),
                    expected_generation: 3,
                    expected_viewing_generation: 7,
                },
            };
            let error = format!("{:?}", http.request(&request).unwrap_err());
            server.join().unwrap();
            assert!(
                error.contains("status: 503"),
                "known owner status lost for {kind}: {error}"
            );
            assert!(!error.contains("DO_NOT_REFLECT"));
        }
    }

    #[test]
    fn native_owner_rejection_bounds_oversized_provider_errors() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&mut socket);
            write!(socket, "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: 99999999\r\nConnection: close\r\n\r\n").unwrap();
        });
        let mut http = RemoteViewApplicationHttp::new(&origin, Duration::from_secs(2)).unwrap();
        let error = http
            .native_operation("capture", &serde_json::json!({}))
            .unwrap_err();
        server.join().unwrap();
        assert!(error.contains("unrecognized_owner_failure"));
        assert!(error.contains("no input dispatched"));
    }

    #[test]
    fn configured_native_control_token_authenticates_direct_inventory() {
        use crate::test_utils::EnvGuard;
        let path =
            std::env::temp_dir().join(format!("native-control-token-{}", uuid::Uuid::new_v4()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path).unwrap();
        file.write_all(b"test-native-control-token-1234567890\n")
            .unwrap();
        let guard = EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.set(
            "AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE",
            path.to_str().unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let request = read_request(&mut socket);
            let authorized = request.lines().any(|line| {
                line.eq_ignore_ascii_case(
                    "authorization: Bearer test-native-control-token-1234567890",
                )
            });
            let (status, body) = if authorized {
                ("200 OK", "{\"admitted\":true}")
            } else {
                ("401 Unauthorized", "{\"error\":\"control_token_required\"}")
            };
            write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let mut client = RemoteViewApplicationHttp::new(&origin, Duration::from_secs(5)).unwrap();
        let result = client.request(&envelope());
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(
            result.is_ok(),
            "configured private token must reach the native control service without a connector"
        );
    }

    #[test]
    fn native_input_uses_existing_owner_endpoint_with_exact_target_and_no_retry() {
        let guard =
            crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let end = std::time::Instant::now() + Duration::from_secs(2);
            let mut socket = loop {
                if let Ok((socket, _)) = listener.accept() {
                    break socket;
                }
                if std::time::Instant::now() >= end {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(2));
            };
            let request = read_request(&mut socket);
            let body = "{\"schemaVersion\":1,\"dispatched\":true}";
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            Some(request)
        });
        let mut client = RemoteViewApplicationHttp::new(&origin, Duration::from_secs(2)).unwrap();
        let target = serde_json::json!({"desktopId":"synthetic","expectedGeneration":7,"windowId":42,"controlEpoch":3,"actions":[{"kind":"key","chord":"Tab"}]});
        let result = client.native_request("input", &target);
        let request = server.join().unwrap();
        assert_eq!(result.unwrap()["dispatched"], true);
        let request = request.expect("native request reached its owner");
        assert!(request.starts_with("POST /v1/agent-desktop/input HTTP/1.1"));
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body, target);
    }

    #[cfg(unix)]
    #[test]
    fn configured_native_control_token_rejects_unsafe_files_before_network() {
        use crate::test_utils::EnvGuard;
        use std::os::unix::fs::{symlink, PermissionsExt};
        let path =
            std::env::temp_dir().join(format!("native-control-rejection-{}", uuid::Uuid::new_v4()));
        std::fs::write(&path, "test-private-native-control-token").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let guard = EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE"]);
        guard.set(
            "AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE",
            path.to_str().unwrap(),
        );
        assert!(
            RemoteViewApplicationHttp::new("http://127.0.0.1:1", Duration::from_secs(1)).is_err()
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = path.with_extension("link");
        symlink(&path, &link).unwrap();
        guard.set(
            "AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE",
            link.to_str().unwrap(),
        );
        assert!(
            RemoteViewApplicationHttp::new("http://127.0.0.1:1", Duration::from_secs(1)).is_err()
        );
        guard.set(
            "AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE",
            path.to_str().unwrap(),
        );
        std::fs::write(&path, "token-with-newline\nin-the-middle-of-secret").unwrap();
        assert!(
            RemoteViewApplicationHttp::new("http://127.0.0.1:1", Duration::from_secs(1)).is_err()
        );
        std::fs::remove_file(link).unwrap();
        std::fs::remove_file(path).unwrap();
        guard.set(
            "AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE",
            "relative-control.token",
        );
        assert!(
            RemoteViewApplicationHttp::new("http://127.0.0.1:1", Duration::from_secs(1)).is_err()
        );
    }

    #[test]
    fn idle_retirement_denials_are_scoped_to_prepare_and_exact_pre_effect_errors() {
        for (operation, code, message, retryable, expected) in [
            (
                "prepare_idle_retirement",
                "idle_retirement_viewer_active",
                "native retirement exclusion unavailable",
                true,
                Error::IdleRetirementDeferred,
            ),
            (
                "prepare_idle_retirement",
                "idle_retirement_activity_changed",
                "viewing retirement target changed",
                true,
                Error::IdleRetirementDeferred,
            ),
            (
                "inventory",
                "idle_retirement_viewer_active",
                "native retirement exclusion unavailable",
                true,
                Error::OutcomeUnknown,
            ),
            (
                "prepare_idle_retirement",
                "idle_retirement_viewer_active",
                "native retirement exclusion unavailable",
                false,
                Error::OutcomeUnknown,
            ),
            (
                "prepare_idle_retirement",
                "idle_retirement_viewer_active",
                "different failure",
                true,
                Error::OutcomeUnknown,
            ),
            (
                "prepare_idle_retirement",
                "idle_retirement_native_unavailable",
                "native retirement exclusion unavailable",
                true,
                Error::OutcomeUnknown,
            ),
        ] {
            let body = serde_json::json!({"schema_version":1,"code":code,"message":message,"retryable":retryable}).to_string();
            let (origin, handle) = server(format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body));
            let request = if operation == "inventory" {
                serde_json::json!({"operation":operation})
            } else {
                serde_json::json!({"operation":operation,"assignment_id":"assignment-a","expected_generation":7,
                    "expected_viewing_generation":19,"idempotency_key":"close-one","expected_revision":0,
                    "expected_retirement":{"schemaVersion":1,"desktopId":"22222222-2222-4222-8222-222222222222",
                        "generation":7,"routes":[],"sessions":[]}})
            };
            let envelope = serde_json::from_value(
                serde_json::json!({"application":"agent-browser","request":request}),
            )
            .unwrap();
            let mut transport =
                RemoteViewApplicationHttp::new(&origin, Duration::from_secs(5)).unwrap();
            assert_eq!(transport.request(&envelope), Err(expected));
            handle.join().unwrap();
        }
    }

    #[test]
    fn terminal_grant_response_is_scoped_to_issue_view_and_exact_error() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../docs/dev/contracts/remote-view-application-r3.v1.fixture.json"
        ))
        .unwrap();
        for (index, code, expected) in [
            (7, "consumer_grant_unavailable", Error::ViewGrantTerminal),
            (7, "provider_unavailable", Error::OutcomeUnknown),
            // A private assignment read reports its owner failure. It still
            // cannot end a viewing grant.
            (
                2,
                "consumer_grant_unavailable",
                Error::OwnerFailure {
                    status: 400,
                    cause: "unrecognized_owner_failure",
                },
            ),
        ] {
            let body = serde_json::json!({"schema_version":1,"code":code,"message":"grant is terminal","retryable":false}).to_string();
            let (origin, handle) = server(format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body));
            let mut transport =
                RemoteViewApplicationHttp::new(&origin, Duration::from_secs(5)).unwrap();
            let envelope = serde_json::from_value(fixture["requests"][index].clone()).unwrap();
            assert_eq!(transport.request(&envelope), Err(expected));
            handle.join().unwrap();
        }
    }

    #[test]
    fn native_missing_response_is_scoped_to_exact_private_read() {
        for (operation, code, schema, retryable, expected) in [
            (
                "observe_native_handoff_use",
                "native_use_missing",
                1,
                false,
                Error::NativeObservationMissing,
            ),
            (
                "inventory",
                "native_use_missing",
                1,
                false,
                Error::OutcomeUnknown,
            ),
            (
                "observe_native_handoff_use",
                "provider_unavailable",
                1,
                false,
                Error::OutcomeUnknown,
            ),
            (
                "observe_native_handoff_use",
                "native_use_missing",
                2,
                false,
                Error::OutcomeUnknown,
            ),
            (
                "observe_native_handoff_use",
                "native_use_missing",
                1,
                true,
                Error::OutcomeUnknown,
            ),
        ] {
            let body = serde_json::json!({"schema_version":schema,"code":code,"message":"native handoff observation unavailable","retryable":retryable}).to_string();
            let (origin, handle) = server(format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body));
            let request = if operation == "inventory" {
                serde_json::json!({"operation":operation})
            } else {
                serde_json::json!({"operation":operation,"correlation_id":"a".repeat(64),"target_digest":"synthetic-target"})
            };
            let envelope = serde_json::from_value(
                serde_json::json!({"application":"agent-browser","request":request}),
            )
            .unwrap();
            let mut transport =
                RemoteViewApplicationHttp::new(&origin, Duration::from_secs(5)).unwrap();
            assert_eq!(transport.request(&envelope), Err(expected));
            handle.join().unwrap();
        }
    }

    fn read_request(stream: &mut TcpStream) -> String {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let header_end = loop {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            bytes.push(byte[0]);
            assert!(bytes.len() < 8192);
            if bytes.ends_with(b"\r\n\r\n") {
                break bytes.len();
            }
        };
        let headers = String::from_utf8(bytes.clone()).unwrap();
        let length: usize = headers
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|value| value.trim().parse().unwrap())
            })
            .unwrap();
        bytes.resize(header_end + length, 0);
        stream.read_exact(&mut bytes[header_end..]).unwrap();
        String::from_utf8(bytes).unwrap()
    }
    fn envelope() -> RemoteViewApplicationEnvelope {
        RemoteViewApplicationEnvelope {
            application: "agent-browser".into(),
            request: RemoteViewApplicationRequest::Inventory {},
        }
    }
    fn server(response: String) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream);
            stream.write_all(response.as_bytes()).unwrap();
            request
        });
        (origin, handle)
    }
    #[tokio::test]
    async fn http_consumer_uses_exact_wire_inside_existing_runtime() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../docs/dev/contracts/remote-view-application-r3.v1.fixture.json"
        ))
        .unwrap();
        let body = fixture["assignmentObservation"].to_string();
        let (origin, handle) = server(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body));
        let transport = RemoteViewApplicationHttp::new(&origin, Duration::from_secs(5)).unwrap();
        let mut adapter =
            RemoteViewApplicationAdapter::new("agent-browser".into(), transport).unwrap();
        let assignment = serde_json::from_value(fixture["assignment"].clone()).unwrap();
        let observation = adapter.observe_assignment(&assignment).unwrap();
        assert_eq!(
            serde_json::to_value(observation).unwrap(),
            fixture["assignmentObservation"]
        );
        let request = handle.join().unwrap();
        assert!(request.starts_with("POST /v1/consumer HTTP/1.1\r\n"));
        assert!(!request.to_ascii_lowercase().contains("authorization:"));
        let payload: Value =
            serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(payload["application"], "agent-browser");
        assert_eq!(payload["request"]["operation"], "observe_assignment");
    }
    #[test]
    fn http_consumer_lost_reply_is_unknown_without_a_second_post() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream);
            drop(stream);
            listener.set_nonblocking(true).unwrap();
            (listener, request)
        });
        let mut transport =
            RemoteViewApplicationHttp::new(&origin, Duration::from_secs(2)).unwrap();
        assert_eq!(transport.request(&envelope()), Err(Error::OutcomeUnknown));
        let (listener, request) = handle.join().unwrap();
        assert!(request.starts_with("POST /v1/consumer "));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert!(
            RemoteViewApplicationHttp::new("http://[::1]:9000", Duration::from_secs(1)).is_ok()
        );
    }
    #[test]
    fn http_consumer_rejects_redirects_and_invalid_replies_without_echo() {
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        for response in [
            format!("HTTP/1.1 302 Found\r\nLocation: http://{}/redirect\r\nContent-Length: 0\r\n\r\n", target.local_addr().unwrap()),
            "HTTP/1.1 400 Bad Request\r\nContent-Length: 14\r\n\r\nprivate-secret".into(),
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 14\r\n\r\nprivate-secret".into(),
            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", RESPONSE_LIMIT + 1),
        ] {
            let (origin, handle) = server(response);
            let mut transport = RemoteViewApplicationHttp::new(&origin, Duration::from_secs(5)).unwrap();
            assert_eq!(transport.request(&envelope()).unwrap_err(), Error::OutcomeUnknown);
            assert!(handle.join().unwrap().starts_with("POST /v1/consumer "));
        }
        assert_eq!(
            target.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        for origin in [
            "http://example.test",
            "https://127.0.0.1:9000",
            "http://user:secret@127.0.0.1:9000",
            "http://127.0.0.1:9000/path",
            "http://127.0.0.1:9000/?token=secret",
        ] {
            assert!(RemoteViewApplicationHttp::new(origin, Duration::from_secs(1)).is_err());
        }
    }
}
