//! Authenticated deep links to Remote View's current owned desktop route.

use crate::native::browser_session_remote_view::{public_origin, resolve_handoff_desktop_route};

// Cold Open includes assignment validation, a 20s Chrome launch, process
// qualification, and the native window/grant checks. Individual app phases
// stay bounded independently. The ingress and browser allow reply delivery.
pub(crate) const IM_RECEIPTS_OPEN_APP_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(75);

pub(super) fn is_im_receipts_browser_post(method: &str, path: &str) -> bool {
    method == "POST"
        && matches!(
            path,
            "/api/service/im-receipts/live-view" | "/api/service/im-receipts/take-control"
        )
}

/// The browser session is verified by the dashboard listener. Only the original
/// same-origin browser gesture and the verified principal can reach the app owner.
pub(super) async fn authenticated_im_receipts_browser_response(
    path: &str,
    body: &str,
    headers: &[(String, String)],
    username: &str,
) -> super::dashboard_auth::DashboardAuthResponse {
    use serde_json::json;
    use sha2::{Digest, Sha256};

    let mut sites = headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("sec-fetch-site"));
    if sites.next().is_none_or(|(_, value)| value != "same-origin") || sites.next().is_some() {
        return super::dashboard_auth::json_response(
            "403 Forbidden",
            json!({"success":false,"error":"same_origin_dashboard_required"}),
        );
    }
    let result = if path == "/api/service/im-receipts/take-control" {
        let actor = format!("{:x}", Sha256::digest(username.as_bytes()));
        take_im_receipts_control(body, &actor).await
    } else {
        open_im_receipts_live_view(body).await
    };
    let (status, payload) = match result {
        Ok(location) => ("200 OK", json!({"success":true,"data":{"url":location}})),
        Err(reason) if reason == "im_receipts_browser_open_timeout" => (
            "504 Gateway Timeout",
            json!({"success":false,"error":reason}),
        ),
        Err(reason) => ("409 Conflict", json!({"success":false,"error":reason})),
    };
    super::dashboard_auth::json_response(status, payload)
}

/// The app owns profile resolution, live browser verification and the observe grant.
pub(super) async fn open_im_receipts_live_view(body: &str) -> Result<String, String> {
    let origin = std::env::var("AGENT_BROWSER_REMOTE_VIEW_PUBLIC_ORIGIN")
        .map_err(|_| "remote_view_public_origin_missing")?;
    let base = std::env::var("IM_RECEIPTS_LOCAL_API_BASE_URL")
        .map_err(|_| "im_receipts_local_api_missing")?;
    request_im_receipts_live_view(body, &base, &origin).await
}

pub(super) async fn take_im_receipts_control(body: &str, actor: &str) -> Result<String, String> {
    let origin = std::env::var("AGENT_BROWSER_REMOTE_VIEW_PUBLIC_ORIGIN")
        .map_err(|_| "remote_view_public_origin_missing")?;
    let base = std::env::var("IM_RECEIPTS_LOCAL_API_BASE_URL")
        .map_err(|_| "im_receipts_local_api_missing")?;
    request_im_receipts_viewer(body, &base, &origin, Some(actor)).await
}

async fn request_im_receipts_live_view(
    body: &str,
    base: &str,
    origin: &str,
) -> Result<String, String> {
    request_im_receipts_viewer(body, base, origin, None).await
}

async fn request_im_receipts_viewer(
    body: &str,
    base: &str,
    origin: &str,
    control_actor: Option<&str>,
) -> Result<String, String> {
    let input: serde_json::Value =
        serde_json::from_str(body).map_err(|_| "im_receipts_browser_profile_required")?;
    let profile = input["profileId"]
        .as_str()
        .filter(|value| {
            value.starts_with("im-receipts-google-")
                && value.len() <= 128
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
        .ok_or("im_receipts_browser_profile_required")?;
    let origin = public_origin(origin)?;
    let mut endpoint = url::Url::parse(base).map_err(|_| "im_receipts_local_api_invalid")?;
    if endpoint.scheme() != "http"
        || !matches!(
            endpoint.host_str(),
            Some("127.0.0.1" | "[::1]" | "localhost")
        )
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
    {
        return Err("im_receipts_local_api_invalid".into());
    }
    endpoint.set_path(if control_actor.is_some() {
        "/v1/internal/google-browser/take-control"
    } else {
        "/v1/internal/google-browser/live-view"
    });
    endpoint.set_query(None);
    endpoint.set_fragment(None);
    endpoint.query_pairs_mut().append_pair("profile", profile);
    if let Some(actor) = control_actor {
        let operation_id = input["operationId"]
            .as_str()
            .and_then(|value| uuid::Uuid::parse_str(value).ok())
            .ok_or("google_remote_view_control_request_invalid")?;
        endpoint
            .query_pairs_mut()
            .append_pair("operationId", &operation_id.to_string())
            .append_pair("actor", actor);
    }
    let request_error = |error: reqwest::Error| {
        if control_actor.is_none() && error.is_timeout() {
            "im_receipts_browser_open_timeout"
        } else {
            "im_receipts_browser_view_unavailable"
        }
    };
    let response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(if control_actor.is_some() {
            std::time::Duration::from_secs(140)
        } else {
            IM_RECEIPTS_OPEN_APP_TIMEOUT
        })
        .build()
        .map_err(|_| "im_receipts_browser_view_unavailable")?
        .post(endpoint)
        .send()
        .await
        .map_err(request_error)?;
    let status = response.status();
    let payload: serde_json::Value = response.json().await.map_err(request_error)?;
    if !status.is_success() || payload["success"] != true {
        return Err(payload["error"]["code"]
            .as_str()
            .filter(|code| {
                code.len() <= 100
                    && (code.starts_with("google_remote_view_")
                        || (status == reqwest::StatusCode::NOT_FOUND
                            && *code == "google_browser_profile_not_enrolled"))
                    && code
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            })
            .unwrap_or("im_receipts_browser_view_unavailable")
            .into());
    }
    let data = &payload["data"];
    let allowed_capability = if control_actor.is_some() {
        data["capability"] == "control" && data["presentation"] == "operator_handoff"
    } else {
        data["capability"] == "observe"
            || (data["capability"] == "control" && data["presentation"] == "native_sign_in")
    };
    let path = data["path"]
        .as_str()
        .filter(|path| {
            allowed_capability
                && path.strip_prefix("/view/").is_some_and(|id| {
                    !id.is_empty()
                        && id.len() <= 128
                        && id
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                })
        })
        .ok_or("im_receipts_browser_view_invalid")?;
    origin
        .join(path)
        .map(|location| location.to_string())
        .map_err(|_| "im_receipts_browser_view_invalid".into())
}

/// Return actionable terminal link failures without exposing internal identities
/// or presenting a closed task as a transient provider outage.
pub(super) fn failure_response(reason: &str, html: bool) -> String {
    failure_response_with_headers(reason, html, "")
}

pub(super) fn failure_response_with_headers(
    reason: &str,
    html: bool,
    additional_headers: &str,
) -> String {
    let (status, error, message) = match reason {
        "remote_view_handoff_expired" => (
            "410 Gone",
            "remote_view_handoff_expired",
            "This handoff link expired. Ask the task owner for a current link.",
        ),
        "remote_view_handoff_reopen_required" => (
            if html { "200 OK" } else { "409 Conflict" },
            "remote_view_handoff_reopen_required",
            "The browser task was closed. This handoff link remains valid; explicitly reopen the task using this same link.",
        ),
        "remote_view_tab_handoff_missing" => (
            "404 Not Found",
            "remote_view_handoff_not_found",
            "This handoff link was not found. Check the link with the task owner.",
        ),
        _ => (
            "503 Service Unavailable",
            "remote_view_presentation_unavailable",
            "The desktop is unavailable right now. Keep this link and ask the task owner to check browser readiness before reconnecting.",
        ),
    };
    let (content_type, body) = if html {
        // Only the fixed messages above enter this page, never the raw reason.
        if reason == "remote_view_handoff_reopen_required" {
            (
                "text/html; charset=utf-8",
                include_str!("handoff-reopen.html").to_owned(),
            )
        } else {
            ("text/html; charset=utf-8", format!("<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Browser handoff</title><body><main><h1>Browser handoff</h1><p>{message}</p></main></body></html>"))
        }
    } else {
        let mut body = serde_json::json!({"success":false,"error":error,"message":message});
        if reason == "remote_view_handoff_reopen_required" {
            body["reopenRequired"] = true.into();
        }
        ("application/json", body.to_string())
    };
    format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'\r\nX-Content-Type-Options: nosniff\r\n{additional_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

pub(super) fn handoff_id(path: &str) -> Option<&str> {
    let id = path
        .strip_prefix("/api/remote-view/")?
        .strip_suffix("/presentation")?;
    (!id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    .then_some(id)
}

pub(super) fn public_handoff_id(path: &str) -> Option<&str> {
    let id = path.strip_prefix("/remote-view/")?;
    (!id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    .then_some(id)
}

/// Private gateway callback, never a browser authentication alternative.
pub(super) fn native_resume_id(path: &str) -> Option<&str> {
    let id = path
        .strip_prefix("/api/native-remote-view/")?
        .strip_suffix("/resume")?;
    (!id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
    .then_some(id)
}

/// Authenticate only the narrowly configured native gateway capability. Native
/// authentication happens at Remote View; no cookie or caller-selected target
/// reaches browser recovery through this callback.
pub(super) fn native_resume_operator(
    peer: std::net::IpAddr,
    headers: &[(String, String)],
) -> Result<String, String> {
    native_callback_operator(peer, headers, 0)
}

/// Reuse the gateway capability for a bounded JSON callback. The caller checks
/// the exact content length before allocating or reading its body.
pub(super) fn native_callback_operator(
    peer: std::net::IpAddr,
    headers: &[(String, String)],
    body_length: usize,
) -> Result<String, String> {
    if !peer.is_loopback()
        || headers.iter().any(|(name, _)| {
            name.eq_ignore_ascii_case("cookie") || name.eq_ignore_ascii_case("transfer-encoding")
        })
    {
        return Err("remote_view_native_callback_denied".into());
    }
    let one = |name: &str| -> Result<&str, String> {
        let mut values = headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name));
        let value = values
            .next()
            .map(|(_, value)| value.trim())
            .ok_or("remote_view_native_callback_denied")?;
        if values.next().is_some() {
            return Err("remote_view_native_callback_denied".into());
        }
        Ok(value)
    };
    if body_length > 4096 || one("content-length")? != body_length.to_string() {
        return Err("remote_view_native_callback_denied".into());
    }
    let supplied = one("authorization")?
        .strip_prefix("Bearer ")
        .ok_or("remote_view_native_callback_denied")?;
    let path = std::env::var_os("AGENT_BROWSER_NATIVE_HANDOFF_TOKEN_FILE")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("remote_view_native_callback_unconfigured")?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(&path)
        .map_err(|_| "remote_view_native_callback_unconfigured")?;
    let metadata = file
        .metadata()
        .map_err(|_| "remote_view_native_callback_unconfigured")?;
    if !metadata.is_file() || metadata.len() > 257 {
        return Err("remote_view_native_callback_unconfigured".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
            return Err("remote_view_native_callback_unconfigured".into());
        }
    }
    use std::io::Read;
    let mut token = String::new();
    file.take(258)
        .read_to_string(&mut token)
        .map_err(|_| "remote_view_native_callback_unconfigured")?;
    let token = token.strip_suffix('\n').unwrap_or(&token);
    if !(32..=256).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("remote_view_native_callback_unconfigured".into());
    }
    let different = token
        .as_bytes()
        .iter()
        .zip(supplied.as_bytes())
        .fold(0u8, |different, (a, b)| different | (a ^ b));
    if token.len() != supplied.len() || different != 0 {
        return Err("remote_view_native_callback_denied".into());
    }
    let operator = one("x-remote-view-operator")?;
    if operator.is_empty() || operator.len() > 128 || operator.chars().any(char::is_control) {
        return Err("remote_view_native_callback_denied".into());
    }
    Ok(operator.to_owned())
}

fn native_continuation_location(origin: &url::Url, id: &str) -> Result<String, String> {
    let state = crate::native::browser_session_store::BrowserSessionSqliteStore::default_sqlite()?
        .load_session_state()?;
    crate::native::browser_session_remote_view::handoff_resume_intent(&state, id, false)?;
    origin
        .join(&format!("/handoff/agent-browser/{id}"))
        .map(|url| url.to_string())
        .map_err(|_| "remote_view_presentation_path_invalid".into())
}

/// Validate the public link without launching, recovering or focusing a browser.
/// The destination's native Remote View authentication protects desktop access.
/// Resolve without effects. Embedded callers use Remote View's existing
/// same-origin workspace mode; this never grants access or weakens its CSP.
pub(super) async fn resolve_public_location(id: &str, workspace: bool) -> Result<String, String> {
    let configured = std::env::var("AGENT_BROWSER_REMOTE_VIEW_PUBLIC_ORIGIN")
        .map_err(|_| "remote_view_public_origin_missing")?;
    let origin = public_origin(&configured)?;
    let id = id.to_string();
    if !workspace {
        // A live browser may show a different tab, or exit while native login
        // is pending. Select the addressed target only after native auth.
        return tokio::task::spawn_blocking(move || native_continuation_location(&origin, &id))
            .await
            .map_err(|_| "remote_view_presentation_join_failed")?;
    }
    let handoff = id.clone();
    let presentation = tokio::task::spawn_blocking(move || {
        crate::native::browser_session_remote_view::resolve_handoff_desktop_presentation(&handoff)
    })
    .await
    .map_err(|_| "remote_view_presentation_join_failed")?;
    let (route, correlation) = match presentation {
        Ok(presentation) => presentation,
        Err(reason)
            if matches!(
                reason.as_str(),
                "remote_view_tab_handoff_session_unavailable"
                    | "remote_view_tab_handoff_tab_unavailable"
                    | "remote_view_tab_handoff_browser_unavailable"
                    | "remote_view_human_use_target_changed"
            ) =>
        {
            // Lost processes and changed physical observations require the
            // authenticated owner continuation, not a stale desktop or a stuck
            // link. Validate retained intent without starting its owner here.
            return native_continuation_location(&origin, &id);
        }
        Err(reason) => return Err(reason),
    };
    let mut location = url::Url::parse(&presentation_url(&origin, &route)?)
        .map_err(|_| "remote_view_presentation_path_invalid")?;
    if workspace {
        location.query_pairs_mut().append_pair("workspace", "true");
    }
    if let Some(correlation) = correlation {
        location
            .query_pairs_mut()
            .append_pair("handoff-observation", &correlation);
    }
    // Workspace CSP allows only its own origin. The dashboard origin routes
    // these native paths through the existing Remote View gateway; standalone
    // handoffs above continue to the configured native public origin.
    Ok(location[url::Position::BeforePath..].to_owned())
}

fn presentation_url(origin: &url::Url, route: &str) -> Result<String, String> {
    let slot = route
        .strip_prefix('/')
        .and_then(|slot| slot.parse::<u32>().ok())
        .filter(|slot| *slot > 0);
    if slot.is_none() || route != format!("/{}", slot.unwrap()) {
        return Err("remote_view_presentation_path_invalid".into());
    }
    origin
        .join(route)
        .map(|url| url.to_string())
        .map_err(|_| "remote_view_presentation_path_invalid".into())
}

/// Prepare a correlation for authenticated document navigation. A dashboard
/// redirect loses transient Fetch-User activation; the native viewer's private
/// connection and frame evidence remains the authority for successful use.
/// Navigation cannot acknowledge use; the private provider read supplies
/// successful-use facts.
pub(super) fn human_use_registration(
    id: &str,
    operator: Option<&str>,
    headers: &[(String, String)],
    ready: &serde_json::Value,
) -> Option<serde_json::Value> {
    operator.filter(|name| !name.trim().is_empty())?;
    let has = |name: &str, value: &str| {
        headers
            .iter()
            .any(|(key, observed)| key.eq_ignore_ascii_case(name) && observed.trim() == value)
    };
    let prefetch = headers.iter().any(|(key, value)| {
        (key.eq_ignore_ascii_case("purpose") || key.eq_ignore_ascii_case("sec-purpose"))
            && value.to_ascii_lowercase().contains("prefetch")
    });
    if prefetch
        || !has("sec-fetch-mode", "navigate")
        || !has("sec-fetch-dest", "document")
        || ready["success"] != true
        || ready["data"]["operatorVisible"]["state"] != "ready"
        || ready["data"]["handoffId"] != id
    {
        return None;
    }
    let tab_id = ready["data"]["tabId"]
        .as_str()
        .filter(|value| !value.is_empty())?;
    let target_id = ready["data"]["targetId"]
        .as_str()
        .filter(|value| !value.is_empty())?;
    Some(
        serde_json::json!({"action":"service_remote_view_handoff_resolve", "handoffId":id,
        "handoffOperation":"prepare_native_use",
        "expectedTabId":tab_id, "expectedTargetId":target_id}),
    )
}

/// Destination for gateways that enforce the viewing generation on page admission.
pub(super) async fn administrator_destination(id: &str) -> Result<String, String> {
    let _lookup = crate::native::browser_session_host::HandoffTiming::start(
        "administrator_desktop_route_lookup",
    );
    let configured = std::env::var("AGENT_BROWSER_REMOTE_VIEW_PUBLIC_ORIGIN")
        .map_err(|_| "remote_view_public_origin_missing")?;
    let origin = public_origin(&configured)?;
    let id = id.to_owned();
    let (route, generation) = tokio::task::spawn_blocking(move || {
        crate::native::browser_session_remote_view::handoff_viewing_destination(&id)
    })
    .await
    .map_err(|_| "remote_view_presentation_join_failed")??;
    let location = presentation_url(&origin, &route)?;
    Ok(format!("{location}?viewing-generation={generation}"))
}

/// Restore the retained browser through its owner before redirecting to the native desktop.
/// Native authenticated callbacks and the existing dashboard compatibility API
/// share this owner path; no temporary viewer grant is issued.
pub(super) async fn resolve_location(
    id: &str,
    operator: Option<&str>,
    headers: &[(String, String)],
) -> Result<String, String> {
    use crate::native::browser_session_host::HandoffTiming;

    let _resume = HandoffTiming::start("resume_total");
    let lookup = HandoffTiming::start("session_lookup");
    let configured = std::env::var("AGENT_BROWSER_REMOTE_VIEW_PUBLIC_ORIGIN")
        .map_err(|_| "remote_view_public_origin_missing")?;
    let origin = public_origin(&configured)?;
    let handoff = id.to_string();
    let session = tokio::task::spawn_blocking(move || {
        let state =
            crate::native::browser_session_store::BrowserSessionSqliteStore::default_sqlite()?
                .load_session_state()?;
        let intent = crate::native::browser_session_remote_view::handoff_resume_intent(
            &state, &handoff, false,
        )?;
        Ok::<_, String>(intent.session_name)
    })
    .await
    .map_err(|_| "remote_view_presentation_join_failed")??;
    drop(lookup);
    let command = serde_json::json!({
        "action":"service_remote_view_handoff_resolve", "handoffId":id, "nativeDesktop":true,
    });
    let daemon_ready = HandoffTiming::start("daemon_ready");
    super::http::ensure_service_daemon_session(&session, Some(&command)).await?;
    drop(daemon_ready);
    let resolve = HandoffTiming::start("daemon_resolve");
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(90),
        super::http::relay_command_to_daemon(&session, &command.to_string()),
    )
    .await
    .map_err(|_| "remote_view_browser_recovery_timeout")??;
    drop(resolve);
    let response: serde_json::Value = serde_json::from_str(&response)
        .map_err(|_| "remote_view_browser_recovery_response_invalid")?;
    let mode_recovery = response["success"] == true
        && response["data"]["handoffId"] == id
        && response["data"]["status"] == "mode_recovery"
        && response["data"]["operatorVisible"]["state"] == "not_ready"
        && response["data"]["operatorVisible"]["reason"] == "mode_operation_pending"
        && response["data"]["modeRecovery"]["operationId"]
            .as_str()
            .is_some_and(|id| !id.is_empty());
    if response["success"] != true
        || (!mode_recovery && response["data"]["operatorVisible"]["state"] != "ready")
    {
        return Err(response["error"]
            .as_str()
            .unwrap_or("remote_view_browser_recovery_pending")
            .to_string());
    }
    let desktop_route = HandoffTiming::start("desktop_route_lookup");
    let retained_id = id.to_string();
    let route = tokio::task::spawn_blocking(move || resolve_handoff_desktop_route(&retained_id))
        .await
        .map_err(|_| "remote_view_presentation_join_failed")??;
    drop(desktop_route);
    let mut location = presentation_url(&origin, &route)?;
    if mode_recovery {
        let mut url =
            url::Url::parse(&location).map_err(|_| "remote_view_presentation_path_invalid")?;
        url.query_pairs_mut()
            .append_pair("browser-mode-recovery", "1");
        return Ok(url.to_string());
    }
    if let Some(registration) = human_use_registration(id, operator, headers, &response) {
        let prepare = HandoffTiming::start("viewer_observation_prepare");
        let prepared = tokio::time::timeout(
            std::time::Duration::from_secs(90),
            super::http::relay_command_to_daemon(&session, &registration.to_string()),
        )
        .await
        .map_err(|_| "remote_view_native_registration_timeout")??;
        drop(prepare);
        let prepared: serde_json::Value = serde_json::from_str(&prepared)
            .map_err(|_| "remote_view_native_registration_response_invalid")?;
        if prepared["success"] != true {
            return Err(prepared["error"]
                .as_str()
                .unwrap_or("remote_view_native_registration_failed")
                .to_string());
        }
        let correlation = prepared["data"]["correlationId"]
            .as_str()
            .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or("remote_view_native_registration_response_invalid")?;
        if prepared["data"]["tabId"] != response["data"]["tabId"]
            || prepared["data"]["targetId"] != response["data"]["targetId"]
        {
            return Err("remote_view_human_use_target_changed".into());
        }
        let mut url =
            url::Url::parse(&location).map_err(|_| "remote_view_presentation_path_invalid")?;
        url.query_pairs_mut()
            .append_pair("handoff-observation", correlation);
        location = url.to_string();
        let generation = crate::dashboard_ingress::native_journey::selected_generation();
        poll_native_handoff_use(session, id.to_string(), correlation.to_string(), generation);
    }
    Ok(location)
}

/// Foreground continuation reads the private owner until use or expiry, with one
/// task per exact correlation. Restart recovery also reads durable observations
/// from the existing session reaper; no browser-supplied success is accepted.
fn poll_native_handoff_use(
    session: String,
    id: String,
    correlation: String,
    generation: Option<String>,
) {
    static ACTIVE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashSet::new()));
    let Ok(mut active) = ACTIVE.lock() else {
        return;
    };
    if !active.insert(correlation.clone()) {
        return;
    }
    drop(active);
    tokio::spawn(async move {
        struct PollGuard(String);
        impl Drop for PollGuard {
            fn drop(&mut self) {
                if let Ok(mut active) = ACTIVE.lock() {
                    active.remove(&self.0);
                }
            }
        }
        let _guard = PollGuard(correlation.clone());
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(300);
        let command = serde_json::json!({"action":"service_remote_view_handoff_resolve","handoffId":id,"handoffOperation":"observe_native_use"}).to_string();
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let Ok(Ok(reply)) = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                super::http::relay_command_to_daemon(&session, &command),
            )
            .await
            else {
                break;
            };
            let Ok(reply) = serde_json::from_str::<serde_json::Value>(&reply) else {
                break;
            };
            if reply["success"] == true && reply["data"]["status"] == "native_use_pending" {
                continue;
            }
            if native_journey_confirmed(&reply) {
                if let Some(generation) = generation {
                    let result = tokio::task::spawn_blocking(move || {
                        crate::dashboard_ingress::native_journey::record(
                            &generation,
                            &id,
                            &correlation,
                        )
                    })
                    .await;
                    if !matches!(result, Ok(Ok(()))) {
                        eprintln!("Native operator-journey receipt recording failed; inspect workstation status");
                    }
                }
            }
            break;
        }
    });
}

/// Owner confirmation triggers a private evidence read, never caller-supplied success.
fn native_journey_confirmed(reply: &serde_json::Value) -> bool {
    reply["success"] == true
        && matches!(
            reply["data"]["status"].as_str(),
            Some("human_use_confirmed" | "human_use_already_confirmed")
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn im_receipts_viewer_preserves_profile_and_distinguishes_open_from_explicit_control() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        const BODY: &str = r#"{"profileId":"im-receipts-google-voice-fixture","operationId":"7b7c79cb-d21b-49b1-a27b-f54c124d6035"}"#;
        for (actor, status, payload, expected) in [
            (
                None,
                "200 OK",
                r#"{"success":true,"data":{"path":"/view/fixture","capability":"observe"}}"#,
                Ok("https://viewer.example.test/view/fixture".to_string()),
            ),
            (
                None,
                "200 OK",
                r#"{"success":true,"data":{"path":"/view/fixture","capability":"control","presentation":"native_sign_in"}}"#,
                Ok("https://viewer.example.test/view/fixture".to_string()),
            ),
            (
                None,
                "200 OK",
                r#"{"success":true,"data":{"path":"/view/fixture","capability":"control"}}"#,
                Err("im_receipts_browser_view_invalid".to_string()),
            ),
            (
                None,
                "200 OK",
                r#"{"success":true,"data":{"path":"//other.example.test/view/fixture","capability":"observe"}}"#,
                Err("im_receipts_browser_view_invalid".to_string()),
            ),
            (
                None,
                "404 Not Found",
                r#"{"success":false,"error":{"code":"google_browser_profile_not_enrolled"}}"#,
                Err("google_browser_profile_not_enrolled".to_string()),
            ),
            (
                None,
                "409 Conflict",
                r#"{"success":false,"error":{"code":"google_remote_view_owner_unverified"}}"#,
                Err("google_remote_view_owner_unverified".to_string()),
            ),
            (
                None,
                "200 OK",
                r#"{"success":true,"data":{"path":"/view/fixture","capability":"control","presentation":"operator_handoff"}}"#,
                Err("im_receipts_browser_view_invalid".to_string()),
            ),
            (
                Some("fixture-actor"),
                "200 OK",
                r#"{"success":true,"data":{"path":"/view/fixture","capability":"control","presentation":"operator_handoff"}}"#,
                Ok("https://viewer.example.test/view/fixture".to_string()),
            ),
            (
                Some("fixture-actor"),
                "200 OK",
                r#"{"success":true,"data":{"path":"/view/fixture","capability":"observe"}}"#,
                Err("im_receipts_browser_view_invalid".to_string()),
            ),
            (
                Some("fixture-actor"),
                "200 OK",
                r#"{"success":true,"data":{"path":"/view/fixture","capability":"control","presentation":"native_sign_in"}}"#,
                Err("im_receipts_browser_view_invalid".to_string()),
            ),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                if let Some(actor) = actor {
                    assert_eq!(
                        line,
                        format!("POST /v1/internal/google-browser/take-control?profile=im-receipts-google-voice-fixture&operationId=7b7c79cb-d21b-49b1-a27b-f54c124d6035&actor={actor} HTTP/1.1\r\n")
                    );
                } else {
                    assert_eq!(
                        line,
                        "POST /v1/internal/google-browser/live-view?profile=im-receipts-google-voice-fixture HTTP/1.1\r\n"
                    );
                }
                loop {
                    line.clear();
                    if stream.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                }
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                stream
                    .get_mut()
                    .write_all(response.as_bytes())
                    .await
                    .unwrap();
            });
            assert_eq!(
                request_im_receipts_viewer(BODY, &base, "https://viewer.example.test", actor).await,
                expected
            );
            server.await.unwrap();
        }
    }

    #[test]
    fn native_journey_requires_successful_owner_use_before_private_recording() {
        for status in [
            "native_use_pending",
            "native_use_expired",
            "ready",
            "human_use_confirmed",
            "human_use_already_confirmed",
        ] {
            for success in [true, false] {
                let reply = serde_json::json!({"success":success,"data":{"status":status}});
                assert_eq!(
                    native_journey_confirmed(&reply),
                    success && status.starts_with("human_use_")
                );
            }
        }
        assert!(!native_journey_confirmed(
            &serde_json::json!({"success":true,"data":{"operatorVisible":{"state":"ready"}}})
        ));
    }

    #[test]
    fn authenticated_user_navigation_registers_exact_target_without_acknowledging_use() {
        let headers = vec![
            ("Sec-Fetch-User".into(), "?1".into()),
            ("Sec-Fetch-Mode".into(), "navigate".into()),
            ("Sec-Fetch-Dest".into(), "document".into()),
        ];
        let ready = serde_json::json!({"success":true,"data":{"handoffId":"handoff-a",
            "tabId":"tab-a","targetId":"target-a","operatorVisible":{"state":"ready"}}});
        let acknowledgement =
            human_use_registration("handoff-a", Some("synthetic-operator"), &headers, &ready)
                .expect("authenticated user navigation after readiness must register correlation");
        assert_eq!(acknowledgement["handoffOperation"], "prepare_native_use");
        assert_eq!(acknowledgement["handoffId"], "handoff-a");
        assert_eq!(acknowledgement["expectedTabId"], "tab-a");
        assert_eq!(acknowledgement["expectedTargetId"], "target-a");
        assert!(human_use_registration("handoff-a", None, &headers, &ready).is_none());
        assert!(
            human_use_registration("handoff-a", Some("synthetic-operator"), &[], &ready).is_none()
        );
        let mut prefetch = headers.clone();
        prefetch.push(("Sec-Purpose".into(), "prefetch".into()));
        assert!(
            human_use_registration("handoff-a", Some("synthetic-operator"), &prefetch, &ready)
                .is_none()
        );
        let mut pending = ready.clone();
        pending["data"]["operatorVisible"]["state"] = "pending".into();
        assert!(human_use_registration(
            "handoff-a",
            Some("synthetic-operator"),
            &headers,
            &pending
        )
        .is_none());
    }

    #[test]
    fn authenticated_dashboard_redirect_registers_without_transient_user_activation() {
        // Captured from the real dashboard after a trusted opaque-link click:
        // its React redirect remains a document navigation but loses Fetch-User.
        let headers = vec![
            ("Sec-Fetch-Site".into(), "same-origin".into()),
            ("Sec-Fetch-Mode".into(), "navigate".into()),
            ("Sec-Fetch-Dest".into(), "document".into()),
        ];
        let ready = serde_json::json!({"success":true,"data":{
            "handoffId":"handoff-a","tabId":"tab-a","targetId":"target-a",
            "operatorVisible":{"state":"ready"}
        }});
        let registration =
            human_use_registration("handoff-a", Some("synthetic-operator"), &headers, &ready)
                .expect("actual opaque-link navigation must register native viewer observation");
        assert_eq!(registration["handoffOperation"], "prepare_native_use");
        assert!(registration.get("humanUseEvidence").is_none());
        assert!(human_use_registration("handoff-a", None, &headers, &ready).is_none());
        let mut prefetch = headers;
        prefetch.push(("Sec-Purpose".into(), "prefetch".into()));
        assert!(
            human_use_registration("handoff-a", Some("synthetic-operator"), &prefetch, &ready)
                .is_none()
        );
    }

    #[test]
    fn authenticated_navigation_without_native_viewer_use_cannot_acknowledge_first_use() {
        let headers = vec![
            ("Sec-Fetch-User".into(), "?1".into()),
            ("Sec-Fetch-Mode".into(), "navigate".into()),
            ("Sec-Fetch-Dest".into(), "document".into()),
        ];
        let ready = serde_json::json!({"success":true,"data":{
            "handoffId":"handoff-a","tabId":"tab-a","targetId":"target-a",
            "operatorVisible":{"state":"ready"}
        }});
        let registration =
            human_use_registration("handoff-a", Some("synthetic-operator"), &headers, &ready)
                .unwrap();
        assert_ne!(
            registration["handoffOperation"], "confirm_human_use",
            "authenticated navigation and target readiness alone acknowledged native viewer use"
        );
        assert!(registration.get("humanUseEvidence").is_none());
    }

    #[test]
    fn terminal_handoff_failures_are_actionable_and_never_echo_private_reasons() {
        for reason in [
            "remote_view_tab_handoff_session_unavailable",
            "remote_view_tab_handoff_tab_unavailable",
            "remote_view_tab_handoff_browser_unavailable",
        ] {
            let json = failure_response(reason, false);
            assert!(json.starts_with("HTTP/1.1 503 Service Unavailable\r\n"));
            assert!(json.contains("Keep this link"));
            assert!(!json.contains("Start a new task"));
            assert!(!json.contains(reason));
            let html = failure_response(reason, true);
            assert!(html.contains("Content-Type: text/html; charset=utf-8"));
            assert!(html.contains("Keep this link"));
            assert!(!html.contains("Start a new task"));
            assert!(!html.contains("remote_view_"));
        }
        assert!(
            failure_response("remote_view_handoff_expired", false).starts_with("HTTP/1.1 410 Gone")
        );
        assert!(failure_response("remote_view_tab_handoff_missing", false)
            .starts_with("HTTP/1.1 404 Not Found"));
        let private_reason = "transport_failed:/private/profile?token=secret";
        for html in [false, true] {
            let response = failure_response(private_reason, html);
            assert!(response.starts_with("HTTP/1.1 503 Service Unavailable"));
            assert!(!response.contains(private_reason));
            assert!(response.contains("Keep this link"));
        }
    }

    #[test]
    fn valid_closed_link_is_actionable_without_disclosing_or_revoking_its_target() {
        let html = failure_response("remote_view_handoff_reopen_required", true);
        assert!(html.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(html.contains("Reopen task"));
        assert!(html.contains("reopen_with_new_profile"));
        assert!(!html.contains("Start a new task"));
        assert!(html.contains("frame-ancestors 'self'"));
        let json = failure_response("remote_view_handoff_reopen_required", false);
        assert!(json.starts_with("HTTP/1.1 409 Conflict\r\n"));
        assert!(json.contains("\"reopenRequired\":true"));
    }

    #[test]
    fn presentation_rejects_foreign_routes_and_uses_native_desktop_path() {
        let origin = public_origin("https://view.example").unwrap();
        assert_eq!(
            presentation_url(&origin, "/1").unwrap(),
            "https://view.example/1"
        );
        for route in [
            "//foreign.example/",
            "/view/grant",
            "/0",
            "/01",
            "/1?token=x",
            "/1#x",
            "/../1",
        ] {
            assert!(presentation_url(&origin, route).is_err());
        }
        assert_eq!(
            handoff_id("/api/remote-view/opaque-a/presentation"),
            Some("opaque-a")
        );
        for path in [
            "/api/remote-view/../presentation",
            "/api/remote-view/a/b/presentation",
            "/api/remote-view/a%2fb/presentation",
        ] {
            assert!(handoff_id(path).is_none());
        }
    }
}
