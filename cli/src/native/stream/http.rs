use rust_embed::Embed;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{RwLock, Semaphore, SemaphorePermit};
use tokio_tungstenite::tungstenite::Message;

#[cfg(unix)]
use crate::connection::get_socket_path;
#[cfg(windows)]
use crate::connection::resolve_port;
use crate::connection::{attach_daemon_auth_token, daemon_startup_ready, get_socket_dir};
use crate::flags::{launch_config_status, parse_flags};
use crate::native::service_access::{
    parse_service_access_plan_query, service_access_plan_for_state_with_principal,
};
use crate::native::service_contracts::{
    service_contracts_metadata, SERVICE_BROWSER_CAPABILITY_PREFLIGHT_HTTP_ROUTE,
    SERVICE_BROWSER_CAPABILITY_REGISTRY_HTTP_ROUTE, SERVICE_PROFILE_DIAGNOSIS_HTTP_ROUTE,
    SERVICE_PROFILE_LEASES_HTTP_ROUTE, SERVICE_PROFILE_REPAIR_APPLY_HTTP_ROUTE,
    SERVICE_PROFILE_REPAIR_PLAN_HTTP_ROUTE, SERVICE_PROFILE_RESET_APPLY_HTTP_ROUTE,
    SERVICE_PROFILE_RESET_PLAN_HTTP_ROUTE, SERVICE_REMOTE_VIEW_ROUTE_PREFLIGHT_HTTP_ROUTE,
    SERVICE_REQUEST_ACTIONS, SERVICE_REQUEST_HTTP_ROUTE,
};
use crate::native::service_lifecycle::{
    discover_service_profiles, ProfileDiscoveryRequest, ProfileSelectionRequest,
};
use crate::native::service_model::{
    service_profile_allocations, service_profile_seeding_handoff, service_profile_sources,
    service_site_policy_id_for_url, service_site_policy_sources, BrowserBuild, BrowserProfile,
    ProfileSelectionReason, ServiceEntitySource, ServiceState,
};
use crate::native::service_monitors::{
    parse_monitor_state, service_monitors_response, MonitorCollectionFilters,
};
use crate::native::service_principal::AuthenticatedServicePrincipal;
use crate::native::service_profile_acquisition::diagnose_service_profile;
use crate::native::service_profile_lease::{
    doctor_profile_leases, inspect_profile_lease, profile_leases_for_state,
};
use crate::native::service_request::{
    apply_service_request_attribution, normalize_service_request, ServiceRequestFallbackPrincipal,
    ServiceRequestIssue, ServiceRequestIssueKind, ServiceRequestNormalization,
    ServiceRequestPrincipalSource, ServiceRequestRejection,
};
use crate::native::service_trace::service_commands::service_now_timestamp;

use super::app_intelligence::{
    app_intelligence_status_json, inspect_workspace_response, operator_confirm_response,
    operator_status_json, operator_turn_response, OperatorIdentity,
    APP_INTELLIGENCE_INSPECT_HTTP_ROUTE, APP_INTELLIGENCE_OPERATOR_CONFIRM_HTTP_ROUTE,
    APP_INTELLIGENCE_OPERATOR_STATUS_HTTP_ROUTE, APP_INTELLIGENCE_OPERATOR_TURN_HTTP_ROUTE,
    APP_INTELLIGENCE_STATUS_HTTP_ROUTE,
};
use super::chat::{chat_status_json, handle_chat_request, handle_models_request};
use super::dashboard::spawn_session;
use super::dashboard_auth;
use super::discovery::discover_sessions;

const SERVICE_REQUEST_ALLOWED_ACTIONS: &[&str] = SERVICE_REQUEST_ACTIONS;

#[derive(Embed)]
#[folder = "../packages/dashboard/out/"]
struct DashboardAssets;

pub(super) const CORS_HEADERS: &str = "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, DELETE, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Authorization\r\n";

pub(crate) fn runtime_manifest_json() -> Value {
    static RUNTIME_MANIFEST: OnceLock<Value> = OnceLock::new();
    RUNTIME_MANIFEST
        .get_or_init(runtime_manifest_json_uncached)
        .clone()
}

#[cfg(test)]
pub(crate) fn runtime_manifest_json_for_executable(path: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|error| {
        format!(
            "Unable to read dashboard runtime executable {}: {error}",
            path.display()
        )
    })?;
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let mut manifest = runtime_manifest_json();
    manifest["executable"] = json!({
        "path": path.display().to_string(),
        "sha256": format!("{:x}", hasher.finalize()),
    });
    Ok(manifest)
}

fn runtime_manifest_json_uncached() -> Value {
    let dashboard = dashboard_asset_manifest();
    let executable = executable_manifest();
    let runtime_environment = std::env::var("AGENT_BROWSER_RUNTIME_ENVIRONMENT").ok();
    json!({
        "schemaVersion": "agent-browser.runtime-manifest.v1",
        // The deployment-owned environment identity lets operators distinguish
        // production from an isolated development runtime without path heuristics.
        "runtimeEnvironment": runtime_environment_label(runtime_environment.as_deref()),
        "packageVersion": env!("CARGO_PKG_VERSION"),
        "serviceContractVersion": "service-ui-runtime.v1",
        "dashboard": dashboard,
        "executable": executable,
        "supportedUiFeatures": [
            "workspace.detectedBrowsers",
            "workspace.foreignCdpBorrow",
            "workspace.noRetainedLiveRail",
            "workspace.rdpGateway",
            "workspace.cdpScreencast",
            "workspace.serviceOwnedBrowsers"
        ],
        "apiShapes": {
            "sessions": 2,
            "serviceStatus": 4,
            "viewStreams": 3
        }
    })
}

/// Shared dashboard and per-session HTTP entry. Actor fields are rebuilt from
/// the existing authenticated identity; mutation requires its current role.
pub(super) async fn handle_siteguides_http(
    stream: &mut tokio::net::TcpStream,
    method: &str,
    body: &str,
    headers: &[(String, String)],
    secure_cookie: bool,
) {
    let identity = match dashboard_auth::require_authenticated(headers, secure_cookie) {
        Ok(identity) => identity,
        Err(response) => {
            let _ = stream.write_all(&response.into_http_bytes()).await;
            return;
        }
    };
    if !matches!(method, "GET" | "POST") {
        write_json_result(
            stream,
            Err("SiteGuides supports GET and POST".into()),
            "405 Method Not Allowed",
        )
        .await;
        return;
    }
    let input = if method == "GET" {
        json!({"operation":"list"})
    } else {
        match serde_json::from_str::<Value>(body) {
            Ok(value) if value.is_object() => value,
            _ => {
                write_json_result(
                    stream,
                    Err("Invalid SiteGuides request".into()),
                    "400 Bad Request",
                )
                .await;
                return;
            }
        }
    };
    let operation = input
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("list");
    match crate::native::workspace_siteguides::operation_is_write(operation) {
        Ok(true) => {
            if let Err(response) = dashboard_auth::require_superuser(headers, secure_cookie) {
                let _ = stream.write_all(&response.into_http_bytes()).await;
                return;
            }
        }
        Ok(false) => {}
        Err(error) => {
            write_json_result(stream, Err(error), "400 Bad Request").await;
            return;
        }
    }
    let result = crate::native::workspace_siteguides::handle_workspace_siteguides(
        &input,
        &identity.username,
        super::app_intelligence::operator_confirmation_directory(),
    )
    .await;
    let status = if result.is_ok() {
        "200 OK"
    } else {
        "503 Service Unavailable"
    };
    write_json_result(
        stream,
        result.map(|data| json!({"success":true,"data":data}).to_string()),
        status,
    )
    .await;
}

pub(super) async fn handle_profile_library_http(
    stream: &mut tokio::net::TcpStream,
    method: &str,
    body: &str,
    headers: &[(String, String)],
    secure_cookie: bool,
) {
    let identity = match dashboard_auth::require_authenticated(headers, secure_cookie) {
        Ok(identity) => identity,
        Err(response) => {
            let _ = stream.write_all(&response.into_http_bytes()).await;
            return;
        }
    };
    if !matches!(method, "GET" | "POST") {
        write_json_result(
            stream,
            Err("Profile library supports GET and POST".into()),
            "405 Method Not Allowed",
        )
        .await;
        return;
    }
    let input = if method == "GET" {
        json!({"operation":"list"})
    } else {
        match serde_json::from_str::<Value>(body) {
            Ok(value) if value.is_object() => value,
            _ => {
                write_json_result(
                    stream,
                    Err("Invalid profile library request".into()),
                    "400 Bad Request",
                )
                .await;
                return;
            }
        }
    };
    let mut command = json!({"action":"workspace_profile_library"});
    for field in [
        "operation",
        "profileId",
        "associations",
        "expectedAssociations",
        "sitePolicyId",
        "account",
        "organization",
        "browserBuild",
        "cdpConnected",
    ] {
        if let Some(value) = input.get(field) {
            command[field] = value.clone();
        }
    }
    if command.get("operation").and_then(Value::as_str) == Some("replace_associations") {
        if let Err(response) = dashboard_auth::require_superuser(headers, secure_cookie) {
            let _ = stream.write_all(&response.into_http_bytes()).await;
            return;
        }
    }
    command["servicePrincipalId"] = json!(format!("dashboard:{}", identity.username.trim()));
    command["servicePrincipalProvenance"] = json!("authenticated_transport");
    let result =
        crate::native::workspace_profile_library::handle_workspace_profile_library(&command).await;
    let status = match result.as_ref().err().map(String::as_str) {
        Some(error)
            if error.contains("changed; reload")
                || error == "browser_inventory_identity_conflict" =>
        {
            "409 Conflict"
        }
        Some(error) if error.starts_with("browser_runtime_") => "503 Service Unavailable",
        Some("Profile unavailable or permission denied") => "403 Forbidden",
        Some(_) => "400 Bad Request",
        None => "200 OK",
    };
    write_json_result(
        stream,
        result.map(|data| json!({"success":true,"data":data}).to_string()),
        status,
    )
    .await;
}

fn runtime_environment_label(configured: Option<&str>) -> &'static str {
    match configured {
        Some("development") => "development",
        _ => "production",
    }
}

/// The Rust fallback is never a built frontend, even beside stale script files.
fn dashboard_assets_built(index: Option<&[u8]>, has_javascript: bool) -> bool {
    const PLACEHOLDER: &[u8] = b"Dashboard not built.";
    has_javascript
        && index.is_some_and(|html| {
            !html.is_empty()
                && !html
                    .windows(PLACEHOLDER.len())
                    .any(|window| window == PLACEHOLDER)
        })
}

fn dashboard_asset_manifest() -> Value {
    let mut names = DashboardAssets::iter()
        .map(|name| name.to_string())
        .collect::<Vec<_>>();
    names.sort();
    let mut hasher = Sha256::new();
    let mut total_bytes = 0usize;
    for name in &names {
        hasher.update(name.as_bytes());
        hasher.update([0]);
        if let Some(content) = DashboardAssets::get(name) {
            total_bytes += content.data.len();
            hasher.update(&content.data);
        }
        hasher.update([0]);
    }
    let index = DashboardAssets::get("index.html");
    let built = dashboard_assets_built(
        index.as_ref().map(|content| content.data.as_ref()),
        names
            .iter()
            .any(|name| name.starts_with("_next/static/") && name.ends_with(".js")),
    );
    json!({
        "built": built,
        "assetCount": names.len(),
        "totalBytes": total_bytes,
        "sha256": format!("{:x}", hasher.finalize()),
    })
}

fn executable_manifest() -> Value {
    let path = std::env::current_exe().ok();
    let sha256 = path
        .as_ref()
        .and_then(|path| std::fs::read(path).ok())
        .map(|bytes| {
            let mut hasher = Sha256::new();
            hasher.update(bytes);
            format!("{:x}", hasher.finalize())
        });
    json!({
        "path": path.map(|path| path.display().to_string()),
        "sha256": sha256,
    })
}

/// Build CORS headers that reflect the request origin only when it passes
/// `is_allowed_origin`. Used for sensitive endpoints (chat, models) so the
/// API key is not accessible from arbitrary web pages.
pub(super) fn cors_headers_for_origin(origin: Option<&str>) -> String {
    let allowed_origin = match origin {
        Some(o) if super::is_allowed_origin(Some(o)) => o,
        _ => "http://localhost",
    };
    format!(
        "Access-Control-Allow-Origin: {}\r\nAccess-Control-Allow-Methods: GET, POST, DELETE, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Authorization\r\n",
        allowed_origin
    )
}

fn parse_origin(peeked: &[u8]) -> Option<String> {
    let header_str = std::str::from_utf8(peeked).ok()?;
    for line in header_str.lines() {
        if line.len() > 8 && line[..8].eq_ignore_ascii_case("origin: ") {
            return Some(line[8..].trim().to_string());
        }
    }
    None
}

pub(super) async fn handle_http_request(
    mut stream: tokio::net::TcpStream,
    peeked: &[u8],
    last_tabs: &Arc<RwLock<Vec<Value>>>,
    last_engine: &Arc<RwLock<String>>,
    session_name: &str,
) {
    let peeked_len = peeked.len();
    let mut discard = vec![0u8; peeked_len];
    let _ = stream.read_exact(&mut discard).await;

    let request = String::from_utf8_lossy(peeked);
    let first_line = request.lines().next().unwrap_or("");
    let method = first_line.split_whitespace().next().unwrap_or("GET");
    let raw_path = first_line.split_whitespace().nth(1).unwrap_or("/");
    let (path, query) = split_path_query(raw_path);
    let headers = dashboard_auth::parse_headers(&request);
    let secure_cookie = dashboard_auth::request_is_secure(&headers);
    let origin = parse_origin(peeked);

    if method == "OPTIONS" {
        let response = format!(
            "HTTP/1.1 204 No Content\r\n{CORS_HEADERS}Access-Control-Max-Age: 86400\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let _ = stream.write_all(response.as_bytes()).await;
        return;
    }

    if method == "GET" {
        if let Some(port) = stream_api_frame_port(path) {
            let value = stream_api_frame_snapshot(port).await;
            write_json_value(&mut stream, "200 OK", value).await;
            return;
        }
    }

    if path == "/api/dashboard/siteguides" && method != "POST" {
        handle_siteguides_http(&mut stream, method, "", &headers, secure_cookie).await;
        return;
    }

    if path == "/api/dashboard/profile-library" && method != "POST" {
        handle_profile_library_http(&mut stream, method, "", &headers, secure_cookie).await;
        return;
    }

    if method == "GET" && path == "/api/dashboard-auth/status" {
        let response = dashboard_auth::auth_status_response(&headers, secure_cookie);
        let _ = stream.write_all(&response.into_http_bytes()).await;
        return;
    }

    if method == "GET" && path == "/api/dashboard-auth/verify" {
        let response = dashboard_auth::verify_forward_auth_response(&headers, secure_cookie);
        let _ = stream.write_all(&response.into_http_bytes()).await;
        return;
    }

    if path == crate::sanitizer::SETTINGS_ROUTE {
        super::dashboard::handle_sanitizer_settings(&mut stream, peeked, method, query).await;
        return;
    }

    if method == "POST" {
        let full_body = read_full_body(&mut stream, peeked).await;
        if full_body.is_none()
            && (path == "/api/dashboard/profile-library"
                || path == "/api/dashboard/siteguides"
                || path == "/api/chat"
                || path == APP_INTELLIGENCE_INSPECT_HTTP_ROUTE
                || path == APP_INTELLIGENCE_OPERATOR_TURN_HTTP_ROUTE
                || path == APP_INTELLIGENCE_OPERATOR_CONFIRM_HTTP_ROUTE
                || path == "/api/sessions"
                || path == "/api/command"
                || path.starts_with("/api/browser/"))
        {
            let body = r#"{"error":"Request body too large"}"#;
            let response = format!(
                "HTTP/1.1 413 Payload Too Large\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{CORS_HEADERS}\r\n",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.write_all(body.as_bytes()).await;
            return;
        }
        let body_str = full_body.as_deref().unwrap_or("");
        if path == "/api/dashboard/siteguides" {
            handle_siteguides_http(&mut stream, method, body_str, &headers, secure_cookie).await;
            return;
        }
        if path == "/api/dashboard/profile-library" {
            handle_profile_library_http(&mut stream, method, body_str, &headers, secure_cookie)
                .await;
            return;
        }

        if let Some((encoded_profile_id, operation)) = service_profile_repair_route(path) {
            let profile_id = match decode_path_segment(encoded_profile_id, "profile repair id") {
                Ok(profile_id) => profile_id,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let capability = match profile_capability_bearer(&headers) {
                Ok(capability) => capability,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "401 Unauthorized").await;
                    return;
                }
            };
            let mut repair_input = match parse_service_config_body(body_str, "profile repair") {
                Ok(input) => input,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            if repair_input
                .get("profileId")
                .and_then(Value::as_str)
                .is_some_and(|body_profile_id| body_profile_id != profile_id)
            {
                write_json_result(
                    &mut stream,
                    Err("profile_recovery_profile_mismatch".to_string()),
                    "400 Bad Request",
                )
                .await;
                return;
            }
            repair_input["profileId"] = json!(profile_id);
            let repair_body = repair_input.to_string();
            let (mut command, relay_session) =
                match service_profile_recovery_http_command(operation, &repair_body, capability) {
                    Ok(command) => command,
                    Err(err) => {
                        write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                        return;
                    }
                };
            command["profileId"] = json!(profile_id);
            command["action"] = json!(if operation == "plan" {
                "service_profile_repair_plan"
            } else {
                "service_profile_repair_apply"
            });
            let result =
                relay_service_command(relay_session.as_deref().unwrap_or(session_name), command)
                    .await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }
        if let Some((encoded_profile_id, operation)) = service_profile_reset_route(path) {
            let profile_id = match decode_path_segment(encoded_profile_id, "profile reset id") {
                Ok(profile_id) => profile_id,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let capability = match profile_capability_bearer(&headers) {
                Ok(capability) => capability,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "401 Unauthorized").await;
                    return;
                }
            };
            let input = match parse_service_config_body(body_str, "profile reset") {
                Ok(input) => input,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let command = match service_profile_reset_http_command(
                &profile_id,
                operation,
                &input,
                capability,
            ) {
                Ok(command) => command,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let result = relay_service_command(session_name, command).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }
        if matches!(
            path,
            "/api/service/profiles/acquire"
                | "/api/service/recovery/plan"
                | "/api/service/recovery/apply"
        ) {
            let capability = match profile_capability_bearer(&headers) {
                Ok(capability) => capability,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "401 Unauthorized").await;
                    return;
                }
            };
            let operation = if path.ends_with("/acquire") {
                "acquire"
            } else if path.ends_with("/plan") {
                "plan"
            } else {
                "apply"
            };
            let (command, relay_session) =
                match service_profile_recovery_http_command(operation, body_str, capability) {
                    Ok(command) => command,
                    Err(err) => {
                        write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                        return;
                    }
                };
            let result =
                relay_service_command(relay_session.as_deref().unwrap_or(session_name), command)
                    .await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if path == "/api/dashboard-auth/login" {
            let response = dashboard_auth::login_response(&headers, body_str, secure_cookie);
            let _ = stream.write_all(&response.into_http_bytes()).await;
            return;
        }

        if path == "/api/dashboard-auth/logout" {
            let response = dashboard_auth::logout_response(secure_cookie);
            let _ = stream.write_all(&response.into_http_bytes()).await;
            return;
        }

        if let Some(port) = stream_api_input_port(path) {
            let value = stream_api_send_input(port, body_str).await;
            write_json_value(&mut stream, "200 OK", value).await;
            return;
        }

        if path == "/api/sessions" {
            let result = spawn_session(body_str).await;
            let (status, resp_body) = match result {
                Ok(msg) => ("200 OK", msg),
                Err(e) => (
                    "400 Bad Request",
                    format!(
                        r#"{{"success":false,"error":{}}}"#,
                        serde_json::to_string(&e).unwrap_or_else(|_| format!("\"{}\"", e))
                    ),
                ),
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n{CORS_HEADERS}\r\n",
                resp_body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.write_all(resp_body.as_bytes()).await;
            return;
        }

        if path == "/api/command"
            && serde_json::from_str::<Value>(body_str)
                .ok()
                .as_ref()
                .and_then(|value| value.get("action"))
                .and_then(Value::as_str)
                == Some("workspace_profile_library")
        {
            // The legacy raw-command alias must retain this action's same
            // authenticated role and actor boundary before native dispatch.
            handle_profile_library_http(&mut stream, method, body_str, &headers, secure_cookie)
                .await;
            return;
        }
        if path == "/api/command" {
            let result = relay_command_to_daemon(session_name, body_str).await;
            let (status, resp_body) = match result {
                Ok(resp) => ("200 OK", resp),
                Err(e) => (
                    "502 Bad Gateway",
                    format!(
                        r#"{{"success":false,"error":{}}}"#,
                        serde_json::to_string(&e).unwrap_or_else(|_| format!("\"{}\"", e))
                    ),
                ),
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n{CORS_HEADERS}\r\n",
                resp_body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.write_all(resp_body.as_bytes()).await;
            return;
        }

        if let Some(command) = browser_api_command(method, path, query, body_str) {
            match command {
                Ok(cmd) => {
                    let result = relay_service_command(session_name, cmd).await;
                    write_json_result(&mut stream, result, "502 Bad Gateway").await;
                }
                Err(err) => write_json_result(&mut stream, Err(err), "400 Bad Request").await,
            }
            return;
        }

        if path == APP_INTELLIGENCE_INSPECT_HTTP_ROUTE {
            let (status, value) = inspect_workspace_response(body_str);
            write_json_value(&mut stream, status, value).await;
            return;
        }

        if super::remote_view_presentation::is_im_receipts_browser_post(method, path) {
            let identity = match dashboard_auth::require_authenticated(&headers, secure_cookie) {
                Ok(identity) => identity,
                Err(response) => {
                    let _ = stream.write_all(&response.into_http_bytes()).await;
                    return;
                }
            };
            let response =
                super::remote_view_presentation::authenticated_im_receipts_browser_response(
                    path,
                    body_str,
                    &headers,
                    &identity.username,
                )
                .await;
            let _ = stream.write_all(&response.into_http_bytes()).await;
            return;
        }

        if path == APP_INTELLIGENCE_OPERATOR_TURN_HTTP_ROUTE {
            let identity = match dashboard_auth::require_superuser(&headers, secure_cookie) {
                Ok(identity) => identity,
                Err(response) => {
                    let _ = stream.write_all(&response.into_http_bytes()).await;
                    return;
                }
            };
            let operator_identity = OperatorIdentity {
                username: identity.username,
                display_name: identity.display_name,
                role: identity.role,
            };
            let (status, value) = operator_turn_response(body_str, &operator_identity);
            write_json_value(&mut stream, status, value).await;
            return;
        }

        if path == APP_INTELLIGENCE_OPERATOR_CONFIRM_HTTP_ROUTE {
            let identity = match dashboard_auth::require_superuser(&headers, secure_cookie) {
                Ok(identity) => identity,
                Err(response) => {
                    let _ = stream.write_all(&response.into_http_bytes()).await;
                    return;
                }
            };
            let operator_identity = OperatorIdentity {
                username: identity.username,
                display_name: identity.display_name,
                role: identity.role,
            };
            let (status, value) = operator_confirm_response(body_str, &operator_identity);
            write_json_value(&mut stream, status, value).await;
            return;
        }

        if path == "/api/service/reconcile" {
            let result = relay_service_command(session_name, service_reconcile_command()).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if path == SERVICE_REQUEST_HTTP_ROUTE {
            if let Some(response) = super::super::service_store::sqlite_maintenance_refusal(
                "service_request",
                None,
                false,
            ) {
                write_json_value(&mut stream, "503 Service Unavailable", json!(response)).await;
                return;
            }
            let service_state = match checked_service_state() {
                Ok(state) => state,
                Err(error) => {
                    write_json_result(&mut stream, Err(error), "503 Service Unavailable").await;
                    return;
                }
            };
            let authenticated_principal =
                match optional_profile_capability_authority(&headers, &service_state) {
                    Ok(authority) => authority,
                    Err(err) => {
                        write_json_result(&mut stream, Err(err), "401 Unauthorized").await;
                        return;
                    }
                };
            let dashboard_identity = dashboard_auth::authenticate_headers(&headers)
                .ok()
                .flatten();
            let cmd = match service_request_command_with_state_and_authority(
                body_str,
                Some(&service_state),
                dashboard_identity
                    .as_ref()
                    .map(|identity| identity.username.as_str()),
                session_name,
                authenticated_principal.as_ref(),
            ) {
                Ok(cmd) => cmd,
                Err(err) => {
                    write_json_value(&mut stream, "400 Bad Request", err.response()).await;
                    return;
                }
            };
            let relay_session_name = service_request_relay_session(session_name, body_str, &cmd);
            if service_request_requires_relay_session_recovery(
                session_name,
                &relay_session_name,
                &cmd,
            ) {
                if let Err(err) =
                    ensure_service_daemon_session(&relay_session_name, Some(&cmd)).await
                {
                    write_json_result(&mut stream, Err(err), "502 Bad Gateway").await;
                    return;
                }
            }
            let result = relay_service_command(&relay_session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(job_id) = service_job_cancel_id(path) {
            let result =
                relay_service_command(session_name, service_job_cancel_command(job_id)).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(browser_id) = service_browser_retry_id(path) {
            let cmd = service_browser_retry_command(browser_id, query);
            let result = relay_service_command(session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if path == "/api/service/remedies/apply" {
            let cmd = match service_remedies_apply_command(query) {
                Ok(cmd) => cmd,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let result = relay_service_command(session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(incident_id) = service_incident_action_id(path, "/acknowledge") {
            let incident_id = match decode_path_segment(incident_id, "service incident id") {
                Ok(incident_id) => incident_id,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let cmd = service_incident_mutation_command(
                "service_incident_acknowledge",
                &incident_id,
                query,
            );
            let result = relay_service_command(session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(incident_id) = service_incident_action_id(path, "/resolve") {
            let incident_id = match decode_path_segment(incident_id, "service incident id") {
                Ok(incident_id) => incident_id,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let cmd =
                service_incident_mutation_command("service_incident_resolve", &incident_id, query);
            let result = relay_service_command(session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(profile_id) = service_profile_seeding_handoff_id(path) {
            let cmd = match service_profile_seeding_handoff_update_command(profile_id, body_str) {
                Ok(cmd) => cmd,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let result = relay_service_command(session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some((encoded_lease_id, operation)) = service_profile_lease_mutation_route(path) {
            let lease_id = match decode_path_segment(encoded_lease_id, "profile lease id") {
                Ok(lease_id) => lease_id,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let capability = match profile_capability_bearer(&headers) {
                Ok(capability) => capability,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "401 Unauthorized").await;
                    return;
                }
            };
            let cmd = match service_profile_lease_mutation_command(
                &lease_id, operation, body_str, capability,
            ) {
                Ok(cmd) => cmd,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let result = relay_service_command(session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(profile_id) = service_profile_id(path) {
            let cmd = match service_profile_upsert_command(profile_id, body_str) {
                Ok(cmd) => cmd,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let result = relay_service_command(session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(profile_id) = service_profile_freshness_id(path) {
            let cmd = match service_profile_freshness_command(profile_id, body_str) {
                Ok(cmd) => cmd,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let result = relay_service_command(session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(service_session_id) = service_session_id(path) {
            let cmd = match service_session_upsert_command(service_session_id, body_str) {
                Ok(cmd) => cmd,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let result = relay_service_command(session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(site_policy_id) = service_site_policy_id(path) {
            let cmd = match service_site_policy_upsert_command(site_policy_id, body_str) {
                Ok(cmd) => cmd,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let result = relay_service_command(session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if path == "/api/service/monitors/run-due" {
            let result =
                relay_service_command(session_name, service_monitors_run_due_command()).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(monitor_id) = service_monitor_action_id(path, "/pause") {
            let result = relay_service_command(
                session_name,
                service_monitor_state_command(monitor_id, "service_monitor_pause"),
            )
            .await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(monitor_id) = service_monitor_action_id(path, "/resume") {
            let result = relay_service_command(
                session_name,
                service_monitor_state_command(monitor_id, "service_monitor_resume"),
            )
            .await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(monitor_id) = service_monitor_action_id(path, "/reset-failures") {
            let result = relay_service_command(
                session_name,
                service_monitor_state_command(monitor_id, "service_monitor_reset_failures"),
            )
            .await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(monitor_id) = service_monitor_action_id(path, "/triage") {
            let result = relay_service_command(
                session_name,
                service_monitor_triage_command(monitor_id, query),
            )
            .await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(monitor_id) = service_monitor_id(path) {
            let cmd = match service_monitor_upsert_command(monitor_id, body_str) {
                Ok(cmd) => cmd,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let result = relay_service_command(session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(provider_id) = service_provider_id(path) {
            let cmd = match service_provider_upsert_command(provider_id, body_str) {
                Ok(cmd) => cmd,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let result = relay_service_command(session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some((collection, record_id)) = service_browser_capability_registry_record_id(path) {
            let cmd = match service_browser_capability_registry_upsert_command(
                collection, record_id, body_str,
            ) {
                Ok(cmd) => cmd,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let result = relay_service_command(session_name, cmd).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if path == "/api/chat" {
            handle_chat_request(&mut stream, body_str, origin.as_deref()).await;
            return;
        }
    }

    if method == "DELETE" {
        if let Some(profile_id) = service_profile_id(path) {
            let result =
                relay_service_command(session_name, service_profile_delete_command(profile_id))
                    .await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(service_session_id) = service_session_id(path) {
            let result = relay_service_command(
                session_name,
                service_session_delete_command(service_session_id),
            )
            .await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(site_policy_id) = service_site_policy_id(path) {
            let result = relay_service_command(
                session_name,
                service_site_policy_delete_command(site_policy_id),
            )
            .await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(monitor_id) = service_monitor_id(path) {
            let result =
                relay_service_command(session_name, service_monitor_delete_command(monitor_id))
                    .await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }

        if let Some(provider_id) = service_provider_id(path) {
            let result =
                relay_service_command(session_name, service_provider_delete_command(provider_id))
                    .await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }
    }

    if method == "GET" && path.starts_with("/api/browser/tasks/") && path.contains("/operations/") {
        if let Err(response) = dashboard_auth::require_authenticated(&headers, secure_cookie) {
            let _ = stream.write_all(&response.into_http_bytes()).await;
            return;
        }
        let result = path
            .strip_prefix("/api/browser/tasks/")
            .and_then(|path| path.split_once("/operations/"))
            .ok_or_else(|| "task_operation_route_invalid".to_string())
            .and_then(|(task, request)| {
                let task = decode_path_segment(task, "task id")?;
                let request = decode_path_segment(request, "request id")?;
                if task.is_empty() || request.is_empty() {
                    return Err("task_operation_route_invalid".into());
                }
                crate::mcp::task_operation_response(&task, &request)
            })
            .map(|data| json!({"success":true,"data":data}).to_string());
        write_json_result(&mut stream, result, "400 Bad Request").await;
        return;
    }
    if method == "GET" && path.starts_with("/api/browser/tasks/") && path.ends_with("/briefing") {
        if let Err(response) = dashboard_auth::require_authenticated(&headers, secure_cookie) {
            let _ = stream.write_all(&response.into_http_bytes()).await;
            return;
        }
        let encoded = path
            .strip_prefix("/api/browser/tasks/")
            .and_then(|p| p.strip_suffix("/briefing"))
            .unwrap_or("");
        let result = decode_path_segment(encoded, "task id")
            .and_then(|id| crate::mcp::task_briefing_response(&id))
            .map(|data| json!({"success":true,"data":data}).to_string());
        write_json_result(&mut stream, result, "400 Bad Request").await;
        return;
    }

    if method == "GET" && path == "/api/service/contracts" {
        write_json_value(
            &mut stream,
            "200 OK",
            json!({
                "success": true,
                "data": service_contracts_metadata(),
            }),
        )
        .await;
        return;
    }

    if method == "GET" && path == "/api/service/status" {
        let result =
            service_status_http_with_relay(session_name, query, |session, command| async move {
                relay_service_command(&session, command).await
            })
            .await;
        write_json_result(&mut stream, result, "502 Bad Gateway").await;
        return;
    }

    if method == "GET" && path == "/api/service/resources" {
        let result = relay_service_command(session_name, service_resources_command()).await;
        write_json_result(&mut stream, result, "502 Bad Gateway").await;
        return;
    }

    if method == "GET" && path == SERVICE_BROWSER_CAPABILITY_PREFLIGHT_HTTP_ROUTE {
        match service_browser_capability_preflight_command(query) {
            Ok(cmd) => {
                let result = relay_service_command(session_name, cmd).await;
                write_json_result(&mut stream, result, "502 Bad Gateway").await;
            }
            Err(err) => {
                write_json_result(&mut stream, Err(err), "400 Bad Request").await;
            }
        }
        return;
    }

    if method == "GET" && path == SERVICE_REMOTE_VIEW_ROUTE_PREFLIGHT_HTTP_ROUTE {
        match service_remote_view_route_preflight_command(query) {
            Ok(cmd) => {
                let result = relay_service_command(session_name, cmd).await;
                write_json_result(&mut stream, result, "502 Bad Gateway").await;
            }
            Err(err) => {
                write_json_result(&mut stream, Err(err), "400 Bad Request").await;
            }
        }
        return;
    }

    if method == "GET" && path == "/api/service/profiles/lookup" {
        match service_profile_lookup_response(query) {
            Ok(data) => {
                write_json_value(
                    &mut stream,
                    "200 OK",
                    json!({
                        "success": true,
                        "data": data,
                    }),
                )
                .await;
            }
            Err(err) => {
                write_json_result(&mut stream, Err(err), "400 Bad Request").await;
            }
        }
        return;
    }

    if method == "GET" && path == "/api/service/access-plan" {
        let service_state = match checked_service_state() {
            Ok(state) => state,
            Err(error) => {
                write_json_result(&mut stream, Err(error), "503 Service Unavailable").await;
                return;
            }
        };
        let authenticated_principal =
            match optional_profile_capability_authority(&headers, &service_state) {
                Ok(authority) => authority,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "401 Unauthorized").await;
                    return;
                }
            };
        match service_access_plan_response_for_state_and_principal(
            query,
            &service_state,
            authenticated_principal.as_ref(),
        ) {
            Ok(data) => {
                write_json_value(
                    &mut stream,
                    "200 OK",
                    json!({
                        "success": true,
                        "data": data,
                    }),
                )
                .await;
            }
            Err(err) => {
                write_json_result(&mut stream, Err(err), "400 Bad Request").await;
            }
        }
        return;
    }

    if method == "GET" {
        if let Some(encoded_profile_id) = service_profile_diagnosis_id(path) {
            let profile_id = match decode_path_segment(encoded_profile_id, "profile diagnosis id") {
                Ok(profile_id) => profile_id,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let state = load_service_state();
            let observed_at = service_now_timestamp();
            let correlation_id = format!("http-service-profile-diagnosis-{}", uuid::Uuid::new_v4());
            match diagnose_service_profile(&state, &profile_id, &observed_at, &correlation_id) {
                Ok(data) => {
                    write_json_value(
                        &mut stream,
                        "200 OK",
                        json!({"success": true, "data": data}),
                    )
                    .await
                }
                Err(err) => write_json_result(&mut stream, Err(err), "404 Not Found").await,
            }
            return;
        }
        if let Some(encoded_recovery_id) = service_profile_recovery_status_id(path) {
            let recovery_id = match decode_path_segment(encoded_recovery_id, "profile recovery id")
            {
                Ok(recovery_id) => recovery_id,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let capability = match profile_capability_bearer(&headers) {
                Ok(capability) => capability,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "401 Unauthorized").await;
                    return;
                }
            };
            let command = json!({
                "id": format!("http-service-profile-recovery-status-{}", uuid::Uuid::new_v4()),
                "action": "service_profile_recovery_status",
                "recoveryId": recovery_id,
                "profileCapability": capability,
            });
            let result = relay_service_command(session_name, command).await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }
        if path == "/api/service/profile-leases/doctor" {
            let state = load_service_state();
            let now = service_now_timestamp();
            write_json_value(
                &mut stream,
                "200 OK",
                json!({
                    "success": true,
                    "data": { "doctor": doctor_profile_leases(&state, &now) },
                }),
            )
            .await;
            return;
        }

        if let Some((encoded_lease_id, explain)) = service_profile_lease_read_route(path) {
            let lease_id = match decode_path_segment(encoded_lease_id, "profile lease id") {
                Ok(lease_id) => lease_id,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let state = load_service_state();
            let now = service_now_timestamp();
            match inspect_profile_lease(&state, &lease_id, &now) {
                Ok(lease) => {
                    let data = if explain {
                        let doctor = doctor_profile_leases(&state, &now);
                        let findings = doctor
                            .findings
                            .into_iter()
                            .filter(|finding| finding.lease_id == lease.id)
                            .collect::<Vec<_>>();
                        json!({
                            "lease": lease,
                            "explanation": {
                                "recourse": lease.recourse,
                                "blockingIdentityAxes": lease.blocking_identity_axes,
                                "authorizedActions": lease.authorized_actions,
                                "observationOnly": lease.observation_only,
                                "findings": findings,
                            },
                            "observedAt": now,
                        })
                    } else {
                        json!({ "lease": lease, "observedAt": now })
                    };
                    write_json_value(
                        &mut stream,
                        "200 OK",
                        json!({ "success": true, "data": data }),
                    )
                    .await;
                }
                Err(error) => {
                    write_json_result(
                        &mut stream,
                        Err(format!(
                            "profile_lease_{}:{}",
                            error.code.as_str(),
                            error.message
                        )),
                        "404 Not Found",
                    )
                    .await;
                }
            }
            return;
        }

        if let Some(profile_id) = service_profile_seeding_handoff_id(path) {
            let mut service_state = load_service_state();
            service_state.refresh_profile_readiness();
            let target_service_id = query_params(query).into_iter().find_map(|(key, value)| {
                matches!(
                    key.as_str(),
                    "targetServiceId"
                        | "target_service_id"
                        | "target-service-id"
                        | "targetService"
                        | "target_service"
                        | "target-service"
                        | "siteId"
                        | "site_id"
                        | "site-id"
                        | "loginId"
                        | "login_id"
                        | "login-id"
                )
                .then_some(value)
            });
            match service_profile_seeding_handoff(
                &service_state,
                profile_id,
                target_service_id.as_deref(),
            ) {
                Ok(data) => {
                    write_json_value(
                        &mut stream,
                        "200 OK",
                        json!({"success": true, "data": data}),
                    )
                    .await;
                }
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "404 Not Found").await;
                }
            }
            return;
        }

        if let Some(profile_id) = service_profile_readiness_id(path) {
            let service_state = load_service_state();
            let profile = service_state.profiles.get(profile_id);
            match profile {
                Some(profile) => {
                    write_json_value(
                        &mut stream,
                        "200 OK",
                        json!({
                            "success": true,
                            "data": {
                                "profileId": profile.id.clone(),
                                "targetReadiness": profile.target_readiness.clone(),
                                "count": profile.target_readiness.len(),
                            },
                        }),
                    )
                    .await;
                }
                None => {
                    write_json_result(
                        &mut stream,
                        Err(format!("Profile readiness not found: {profile_id}")),
                        "404 Not Found",
                    )
                    .await;
                }
            }
            return;
        }

        if let Some(profile_id) = service_profile_allocation_id(path) {
            let service_state = load_service_state();
            let profile_allocation = service_profile_allocations(&service_state)
                .into_iter()
                .find(|allocation| allocation.profile_id == profile_id);
            match profile_allocation {
                Some(profile_allocation) => {
                    write_json_value(
                        &mut stream,
                        "200 OK",
                        json!({
                            "success": true,
                            "data": {
                                "profileAllocation": profile_allocation,
                            },
                        }),
                    )
                    .await;
                }
                None => {
                    write_json_result(
                        &mut stream,
                        Err(format!("Profile allocation not found: {profile_id}")),
                        "404 Not Found",
                    )
                    .await;
                }
            }
            return;
        }
    }

    if method == "GET" {
        if let Some(command) = browser_api_command(method, path, query, "") {
            match command {
                Ok(cmd) => {
                    let result = relay_service_command(session_name, cmd).await;
                    write_json_result(&mut stream, result, "502 Bad Gateway").await;
                }
                Err(err) => write_json_result(&mut stream, Err(err), "400 Bad Request").await,
            }
            return;
        }
    }

    if method == "GET" {
        if let Some(contents) = service_collection_contents(path, query) {
            write_json_value(
                &mut stream,
                "200 OK",
                json!({
                    "success": true,
                    "data": contents,
                }),
            )
            .await;
            return;
        }
    }

    if method == "GET" && path == "/api/service/trace" {
        let cmd = match service_trace_command(query) {
            Ok(cmd) => cmd,
            Err(err) => {
                write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                return;
            }
        };
        let result = relay_service_command(session_name, cmd).await;
        write_json_result(&mut stream, result, "502 Bad Gateway").await;
        return;
    }

    if method == "GET" && path == "/api/service/failures" {
        super::dashboard::write_failure_journal_response(&mut stream, query, false).await;
        return;
    }

    if method == "GET" && path == "/api/service/events" {
        let cmd = match service_events_command(query) {
            Ok(cmd) => cmd,
            Err(err) => {
                write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                return;
            }
        };
        let result = relay_service_command(session_name, cmd).await;
        write_json_result(&mut stream, result, "502 Bad Gateway").await;
        return;
    }

    if method == "GET" && path == "/api/service/incidents" {
        let cmd = match service_incidents_command(query) {
            Ok(cmd) => cmd,
            Err(err) => {
                write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                return;
            }
        };
        let result = relay_service_command(session_name, cmd).await;
        write_json_result(&mut stream, result, "502 Bad Gateway").await;
        return;
    }

    if method == "GET" {
        if let Some(incident_id) = service_incident_action_id(path, "/activity") {
            let incident_id = match decode_path_segment(incident_id, "service incident id") {
                Ok(incident_id) => incident_id,
                Err(err) => {
                    write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                    return;
                }
            };
            let result = relay_service_command(
                session_name,
                service_incident_activity_command(&incident_id),
            )
            .await;
            write_json_result(&mut stream, result, "502 Bad Gateway").await;
            return;
        }
    }

    if method == "GET" && path.starts_with("/api/service/incidents/") {
        let Some(incident_id) = path
            .strip_prefix("/api/service/incidents/")
            .filter(|id| !id.is_empty())
        else {
            write_json_result(
                &mut stream,
                Err("Missing service incident id".to_string()),
                "400 Bad Request",
            )
            .await;
            return;
        };
        let incident_id = match decode_path_segment(incident_id, "service incident id") {
            Ok(incident_id) => incident_id,
            Err(err) => {
                write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                return;
            }
        };
        let mut cmd = match service_incidents_command(query) {
            Ok(cmd) => cmd,
            Err(err) => {
                write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                return;
            }
        };
        cmd["incidentId"] = json!(incident_id);
        let result = relay_service_command(session_name, cmd).await;
        write_json_result(&mut stream, result, "502 Bad Gateway").await;
        return;
    }

    if method == "GET" && path.starts_with("/api/service/jobs/") {
        let Some(job_id) = path
            .strip_prefix("/api/service/jobs/")
            .filter(|id| !id.is_empty())
        else {
            write_json_result(
                &mut stream,
                Err("Missing service job id".to_string()),
                "400 Bad Request",
            )
            .await;
            return;
        };
        let mut cmd = match service_jobs_command(query) {
            Ok(cmd) => cmd,
            Err(err) => {
                write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                return;
            }
        };
        cmd["jobId"] = json!(job_id);
        let result = relay_service_command(session_name, cmd).await;
        write_json_result(&mut stream, result, "502 Bad Gateway").await;
        return;
    }

    if method == "GET" && path == "/api/service/jobs" {
        let cmd = match service_jobs_command(query) {
            Ok(cmd) => cmd,
            Err(err) => {
                write_json_result(&mut stream, Err(err), "400 Bad Request").await;
                return;
            }
        };
        let result = relay_service_command(session_name, cmd).await;
        write_json_result(&mut stream, result, "502 Bad Gateway").await;
        return;
    }

    if method == "GET" && path == "/api/models" {
        handle_models_request(&mut stream, origin.as_deref()).await;
        return;
    }

    if method == "GET" && path == APP_INTELLIGENCE_STATUS_HTTP_ROUTE {
        write_json_value(&mut stream, "200 OK", app_intelligence_status_json()).await;
        return;
    }

    if method == "GET" && path == "/api/operator/sanitizer/status" {
        let owner = match dashboard_auth::require_superuser(&headers, secure_cookie) {
            Ok(identity) => identity.username,
            Err(response) => {
                let _ = stream.write_all(&response.into_http_bytes()).await;
                return;
            }
        };
        let response = crate::sanitizer::status_response(owner, query_params(query)).await;
        let _ = stream.write_all(response.as_bytes()).await;
        return;
    }

    if method == "GET" && path == APP_INTELLIGENCE_OPERATOR_STATUS_HTTP_ROUTE {
        let identity = match dashboard_auth::require_superuser(&headers, secure_cookie) {
            Ok(identity) => identity,
            Err(response) => {
                let _ = stream.write_all(&response.into_http_bytes()).await;
                return;
            }
        };
        let operator_identity = OperatorIdentity {
            username: identity.username,
            display_name: identity.display_name,
            role: identity.role,
        };
        write_json_value(
            &mut stream,
            "200 OK",
            operator_status_json(&operator_identity),
        )
        .await;
        return;
    }

    if method == "GET" && path == "/api/runtime/health" {
        if let Err(response) = dashboard_auth::require_authenticated(&headers, secure_cookie) {
            let _ = stream.write_all(&response.into_http_bytes()).await;
            return;
        }
        write_json_value(&mut stream, "200 OK", crate::install::runtime_health_json()).await;
        return;
    }

    let (status, content_type, body): (&str, &str, Vec<u8>) = if path == "/api/sessions" {
        (
            "200 OK",
            "application/json; charset=utf-8",
            discover_sessions().into_bytes(),
        )
    } else if path == "/api/runtime/manifest" {
        (
            "200 OK",
            "application/json; charset=utf-8",
            runtime_manifest_json().to_string().into_bytes(),
        )
    } else if path == "/api/tabs" {
        let tabs = last_tabs.read().await;
        (
            "200 OK",
            "application/json; charset=utf-8",
            serde_json::to_string(&*tabs)
                .unwrap_or_else(|_| "[]".to_string())
                .into_bytes(),
        )
    } else if path == "/api/status" {
        let engine = last_engine.read().await;
        (
            "200 OK",
            "application/json; charset=utf-8",
            format!(r#"{{"engine":"{}"}}"#, *engine).into_bytes(),
        )
    } else if path == "/api/chat/status" {
        (
            "200 OK",
            "application/json; charset=utf-8",
            chat_status_json().into_bytes(),
        )
    } else {
        let _ = stream
            .write_all(&dashboard_asset_response(path, &headers))
            .await;
        return;
    };

    let response = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n{CORS_HEADERS}\r\n",
        status,
        content_type,
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.write_all(&body).await;
}

/// Static-only wire response shared by dashboard and per-session listeners.
/// Only successful embedded Next assets may gain immutable caching. HTML and
/// dynamic/auth responses never enter compression or this representation cache.
pub(super) fn dashboard_asset_response(path: &str, headers: &[(String, String)]) -> Vec<u8> {
    let (status, content_type, identity) = serve_embedded_file(path);
    let key = path
        .split(['?', '#'])
        .next()
        .unwrap_or(path)
        .trim_start_matches('/');
    let static_asset = status == "200 OK"
        && key.starts_with("_next/static/")
        && content_type != "text/html; charset=utf-8";
    let compressible = static_asset
        && matches!(
            key.rsplit('.').next(),
            Some("js" | "css" | "svg" | "json" | "txt")
        );
    let immutable = static_asset && hashed_dashboard_asset(key);
    let compressed = (compressible && accepts_dashboard_gzip(headers))
        .then(|| compressed_dashboard_asset(key, &identity))
        .flatten();
    let body = compressed.unwrap_or(&identity);
    let mut metadata = String::new();
    if immutable {
        metadata.push_str("Cache-Control: public, max-age=31536000, immutable\r\n");
    }
    if compressible {
        metadata.push_str("Vary: Accept-Encoding\r\n");
    }
    if compressed.is_some() {
        metadata.push_str("Content-Encoding: gzip\r\n");
    }
    let mut response = format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n{metadata}{CORS_HEADERS}\r\n", body.len()).into_bytes();
    response.extend_from_slice(body);
    response
}

fn hashed_dashboard_asset(key: &str) -> bool {
    key.rsplit('/').next().is_some_and(|name| {
        name.split(['.', '-']).any(|part| {
            (16..=64).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    })
}

/// Explicit gzip exclusions override wildcard acceptance, including repeated
/// header fields. Malformed or ambiguous quality values fail to identity.
fn accepts_dashboard_gzip(headers: &[(String, String)]) -> bool {
    let mut gzip = None;
    let mut wildcard = None;
    for (_, value) in headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("accept-encoding"))
    {
        for item in value.split(',') {
            let mut parts = item.trim().split(';');
            let coding = parts.next().unwrap_or("").trim();
            let target = if coding.eq_ignore_ascii_case("gzip") {
                &mut gzip
            } else if coding == "*" {
                &mut wildcard
            } else {
                continue;
            };
            let mut quality = None;
            let mut valid = true;
            for parameter in parts {
                let Some((name, value)) = parameter.trim().split_once('=') else {
                    valid = false;
                    continue;
                };
                if name.trim().eq_ignore_ascii_case("q") {
                    if quality.is_some() {
                        valid = false;
                    }
                    let value = value.trim();
                    let (whole, decimals) = value.split_once('.').unwrap_or((value, ""));
                    let legal = matches!(whole, "0" | "1")
                        && decimals.len() <= 3
                        && decimals.bytes().all(|b| b.is_ascii_digit())
                        && (whole != "1" || decimals.bytes().all(|b| b == b'0'));
                    valid &= legal;
                    quality = Some(legal && (whole == "1" || decimals.bytes().any(|b| b != b'0')));
                }
            }
            let accepted = valid && quality.unwrap_or(true);
            *target = Some(target.unwrap_or(true) && accepted);
        }
    }
    gzip.or(wildcard).unwrap_or(false)
}

/// Finite, generation-local lazy cache: request paths cannot add entries. Each
/// embedded representation is encoded once, and identity remains the fallback
/// on encoding failure or when gzip would increase transfer size.
fn compressed_dashboard_asset(key: &str, identity: &[u8]) -> Option<&'static [u8]> {
    use std::collections::BTreeMap;
    type EncodingCache = BTreeMap<String, OnceLock<Option<Vec<u8>>>>;
    static CACHE: OnceLock<EncodingCache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        DashboardAssets::iter()
            .map(|name| (name.into_owned(), OnceLock::new()))
            .collect()
    });
    cache
        .get(key)?
        .get_or_init(|| gzip_dashboard_identity(identity))
        .as_deref()
}

fn gzip_dashboard_identity(identity: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write;
    if identity.len() < 512 {
        return None;
    }
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(identity).ok()?;
    encoder
        .finish()
        .ok()
        .filter(|bytes| bytes.len() < identity.len())
}

fn split_path_query(raw_path: &str) -> (&str, Option<&str>) {
    match raw_path.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (raw_path, None),
    }
}

async fn write_json_result(
    stream: &mut tokio::net::TcpStream,
    result: Result<String, String>,
    error_status: &str,
) {
    let (status, resp_body) = json_result_parts(result, error_status);
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n{CORS_HEADERS}\r\n",
        resp_body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.write_all(resp_body.as_bytes()).await;
}

fn json_result_parts(result: Result<String, String>, error_status: &str) -> (&str, String) {
    match result {
        Ok(resp) => ("200 OK", resp),
        Err(error) => {
            if let Some(error) = crate::service_recovery::marked_read_failure(&error) {
                return (
                    "503 Service Unavailable",
                    crate::service_recovery::unavailable(error).to_string(),
                );
            }
            // This adapter has no authenticated task or physical-effect proof.
            // Typed admission rejections retain their own response path; raw
            // owner errors acquire recourse without claiming safe replay.
            let request = uuid::Uuid::new_v4().to_string();
            let mut response = json!({"success":false,"error":error});
            crate::native::service_failure::attach_public_failure(
                &mut response,
                &json!({"action":"http_service_gateway","requestId":request}),
                "http_service_gateway",
            );
            (error_status, response.to_string())
        }
    }
}

#[cfg(test)]
pub(crate) fn service_status_http_fixture(body: String) -> Vec<u8> {
    let (status, body) = json_result_parts(Ok(body), "502 Bad Gateway");
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n{CORS_HEADERS}\r\n{body}",
        body.len()
    )
    .into_bytes()
}

async fn write_json_value(stream: &mut tokio::net::TcpStream, status: &str, value: Value) {
    let resp_body = serde_json::to_string(&value).unwrap_or_else(|_| {
        r#"{"success":false,"error":"Failed to serialize JSON response"}"#.to_string()
    });
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n{CORS_HEADERS}\r\n",
        resp_body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.write_all(resp_body.as_bytes()).await;
}

fn stream_api_port(path: &str, suffix: &str) -> Option<u16> {
    let rest = path.strip_prefix("/api/stream/")?;
    let raw_port = rest.strip_suffix(suffix)?;
    let port = raw_port.parse::<u16>().ok()?;
    if port > 0 {
        Some(port)
    } else {
        None
    }
}

fn stream_api_frame_port(path: &str) -> Option<u16> {
    stream_api_port(path, "/frame")
}

fn stream_api_input_port(path: &str) -> Option<u16> {
    stream_api_port(path, "/input")
}

fn frame_snapshot_semaphore() -> &'static Semaphore {
    static FRAME_SNAPSHOT_SEMAPHORE: OnceLock<Semaphore> = OnceLock::new();
    FRAME_SNAPSHOT_SEMAPHORE.get_or_init(|| Semaphore::new(2))
}

fn try_acquire_frame_snapshot_permit() -> Option<SemaphorePermit<'static>> {
    frame_snapshot_semaphore().try_acquire().ok()
}

async fn stream_api_frame_snapshot(port: u16) -> Value {
    let Some(_permit) = try_acquire_frame_snapshot_permit() else {
        return json!({
            "success": false,
            "error": "Another CDP frame snapshot is already in progress; retry after it completes.",
        });
    };
    let connect = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}/", port));
    let Ok((mut ws, _)) = connect.await else {
        return json!({
            "success": false,
            "error": format!("CDP stream port {} is not reachable", port),
        });
    };

    let mut status: Option<Value> = None;
    let mut frame: Option<String> = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let next = tokio::time::timeout(remaining, ws.next()).await;
        let Ok(Some(Ok(message))) = next else {
            break;
        };
        let Message::Text(text) = message else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        match value.get("type").and_then(|kind| kind.as_str()) {
            Some("status") => status = Some(value),
            Some("frame") => {
                frame = value
                    .get("data")
                    .and_then(|data| data.as_str())
                    .map(ToString::to_string);
                if frame.is_some() {
                    break;
                }
            }
            _ => {}
        }
    }

    json!({
        "success": frame.is_some(),
        "status": status,
        "frame": frame,
        "error": if frame.is_some() { Value::Null } else { json!("No CDP frame was available before the stream snapshot timeout.") },
    })
}

async fn stream_api_send_input(port: u16, body: &str) -> Value {
    let Ok(input) = serde_json::from_str::<Value>(body) else {
        return json!({"success": false, "error": "Invalid stream input JSON"});
    };
    let connect = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}/", port));
    let Ok((mut ws, _)) = connect.await else {
        return json!({
            "success": false,
            "error": format!("CDP stream port {} is not reachable", port),
        });
    };
    if ws.send(Message::Text(input.to_string())).await.is_err() {
        return json!({"success": false, "error": "Failed to send CDP stream input"});
    }
    let _ = ws.close(None).await;
    json!({"success": true})
}

async fn service_status_command(query: Option<&str>) -> Result<Value, String> {
    let query = query.map(str::to_string);
    tokio::task::spawn_blocking(move || service_status_command_blocking(query.as_deref()))
        .await
        .unwrap_or_else(|_| Ok(json!({ "action": "service_status" })))
}

fn service_status_command_blocking(query: Option<&str>) -> Result<Value, String> {
    let query = query_params(query);
    let full_tab_history = query.iter().any(|(key, value)| {
        matches!(key.as_str(), "full-tab-history" | "fullTabHistory")
            && matches!(value.as_str(), "1" | "true" | "yes")
    });
    let status_projection = query
        .iter()
        .find(|(key, _)| key == "projection")
        .and_then(|(_, value)| (value == "dashboard-summary").then_some("dashboard_summary"));
    let flags = parse_flags(&["service".to_string(), "status".to_string()]);
    if let Some(error) = flags.service_state_error {
        return Err(crate::service_recovery::mark_read_failure(error));
    }
    Ok(json!({
        "action": "service_status",
        "launchConfig": launch_config_status(&flags),
        "fullTabHistory": full_tab_history,
        "statusProjection": status_projection,
    }))
}

pub(crate) async fn service_status_http_with_relay<F, Fut>(
    session_name: &str,
    query: Option<&str>,
    relay: F,
) -> Result<String, String>
where
    F: FnOnce(String, Value) -> Fut,
    Fut: std::future::Future<Output = Result<String, String>>,
{
    if let Some(rail_only) = workspace_projection_query(query) {
        return workspace_status_response(rail_only)
            .await
            .map(|response| response.to_string());
    }
    relay(
        session_name.to_string(),
        service_status_command(query).await?,
    )
    .await
}

/// Both the legacy full workspace and the live-only rail bypass diagnostic relay.
pub(super) fn workspace_projection_query(query: Option<&str>) -> Option<bool> {
    query_params(query).into_iter().find_map(|(key, value)| {
        if key != "projection" {
            return None;
        }
        match value.as_str() {
            "rail" => Some(true),
            "workspace" => Some(false),
            _ => None,
        }
    })
}

/// Read the owner workspace directly for both HTTP listeners. Inventory must
/// not enter diagnostic transport discovery or a full Service CLI fallback.
pub(super) async fn workspace_status_response(rail_only: bool) -> Result<Value, String> {
    let browser_runtime = crate::native::browser_session_store::BrowserSessionSqliteStore::default_observed_workspace_status(rail_only).await?;
    Ok(json!({"success": true, "data": {"browserRuntime": browser_runtime}}))
}

fn service_reconcile_command() -> Value {
    json!({
        "action": "service_reconcile",
        "serviceState": load_service_state_snapshot(),
    })
}

fn service_resources_command() -> Value {
    json!({
        "action": "service_resources",
    })
}

fn browser_api_command(
    method: &str,
    path: &str,
    query: Option<&str>,
    body: &str,
) -> Option<Result<Value, String>> {
    match (method, path) {
        ("GET", "/api/browser/url") => {
            Some(browser_read_api_command("url", "http-browser-url", query))
        }
        ("GET", "/api/browser/title") => Some(browser_read_api_command(
            "title",
            "http-browser-title",
            query,
        )),
        ("GET", "/api/browser/tabs") => Some(browser_tabs_api_command(query)),
        ("POST", "/api/browser/navigate") => Some(browser_body_command(
            "navigate",
            "http-browser-navigate",
            body,
        )),
        ("POST", "/api/browser/back") => {
            Some(browser_body_command("back", "http-browser-back", body))
        }
        ("POST", "/api/browser/forward") => Some(browser_body_command(
            "forward",
            "http-browser-forward",
            body,
        )),
        ("POST", "/api/browser/reload") => {
            Some(browser_body_command("reload", "http-browser-reload", body))
        }
        ("POST", "/api/browser/new-tab") => Some(browser_body_command(
            "tab_new",
            "http-browser-new-tab",
            body,
        )),
        ("POST", "/api/browser/switch-tab") => Some(browser_body_command(
            "tab_switch",
            "http-browser-switch-tab",
            body,
        )),
        ("POST", "/api/browser/close-tab") => Some(browser_body_command(
            "tab_close",
            "http-browser-close-tab",
            body,
        )),
        ("POST", "/api/browser/viewport") => Some(browser_body_command(
            "viewport",
            "http-browser-viewport",
            body,
        )),
        ("POST", "/api/browser/user-agent") => Some(browser_body_command(
            "user_agent",
            "http-browser-user-agent",
            body,
        )),
        ("POST", "/api/browser/media") => Some(browser_body_command(
            "emulatemedia",
            "http-browser-media",
            body,
        )),
        ("POST", "/api/browser/timezone") => Some(browser_body_command(
            "timezone",
            "http-browser-timezone",
            body,
        )),
        ("POST", "/api/browser/locale") => {
            Some(browser_body_command("locale", "http-browser-locale", body))
        }
        ("POST", "/api/browser/geolocation") => Some(browser_body_command(
            "geolocation",
            "http-browser-geolocation",
            body,
        )),
        ("POST", "/api/browser/permissions") => Some(browser_body_command(
            "permissions",
            "http-browser-permissions",
            body,
        )),
        ("POST", "/api/browser/cookies/get") => Some(browser_body_command(
            "cookies_get",
            "http-browser-cookies-get",
            body,
        )),
        ("POST", "/api/browser/cookies/set") => Some(browser_body_command(
            "cookies_set",
            "http-browser-cookies-set",
            body,
        )),
        ("POST", "/api/browser/cookies/clear") => Some(browser_body_command(
            "cookies_clear",
            "http-browser-cookies-clear",
            body,
        )),
        ("POST", "/api/browser/storage/get") => Some(browser_body_command(
            "storage_get",
            "http-browser-storage-get",
            body,
        )),
        ("POST", "/api/browser/storage/set") => Some(browser_body_command(
            "storage_set",
            "http-browser-storage-set",
            body,
        )),
        ("POST", "/api/browser/storage/clear") => Some(browser_body_command(
            "storage_clear",
            "http-browser-storage-clear",
            body,
        )),
        ("POST", "/api/browser/console") => Some(browser_body_command(
            "console",
            "http-browser-console",
            body,
        )),
        ("POST", "/api/browser/errors") => {
            Some(browser_body_command("errors", "http-browser-errors", body))
        }
        ("POST", "/api/browser/set-content") => Some(browser_body_command(
            "setcontent",
            "http-browser-set-content",
            body,
        )),
        ("POST", "/api/browser/headers") => Some(browser_body_command(
            "headers",
            "http-browser-headers",
            body,
        )),
        ("POST", "/api/browser/offline") => Some(browser_body_command(
            "offline",
            "http-browser-offline",
            body,
        )),
        ("POST", "/api/browser/dialog") => {
            Some(browser_body_command("dialog", "http-browser-dialog", body))
        }
        ("POST", "/api/browser/clipboard") => Some(browser_body_command(
            "clipboard",
            "http-browser-clipboard",
            body,
        )),
        ("POST", "/api/browser/upload") => {
            Some(browser_body_command("upload", "http-browser-upload", body))
        }
        ("POST", "/api/browser/download") => Some(browser_body_command(
            "download",
            "http-browser-download",
            body,
        )),
        ("POST", "/api/browser/wait-for-download") => Some(browser_body_command(
            "waitfordownload",
            "http-browser-wait-for-download",
            body,
        )),
        ("POST", "/api/browser/pdf") => Some(browser_body_command("pdf", "http-browser-pdf", body)),
        ("POST", "/api/browser/response-body") => Some(browser_body_command(
            "responsebody",
            "http-browser-response-body",
            body,
        )),
        ("POST", "/api/browser/har/start") => Some(browser_body_command(
            "har_start",
            "http-browser-har-start",
            body,
        )),
        ("POST", "/api/browser/har/stop") => Some(browser_body_command(
            "har_stop",
            "http-browser-har-stop",
            body,
        )),
        ("POST", "/api/browser/route") => {
            Some(browser_body_command("route", "http-browser-route", body))
        }
        ("POST", "/api/browser/unroute") => Some(browser_body_command(
            "unroute",
            "http-browser-unroute",
            body,
        )),
        ("POST", "/api/browser/requests") => Some(browser_body_command(
            "requests",
            "http-browser-requests",
            body,
        )),
        ("POST", "/api/browser/request-detail") => Some(browser_body_command(
            "request_detail",
            "http-browser-request-detail",
            body,
        )),
        ("POST", "/api/browser/snapshot") => Some(browser_body_command(
            "snapshot",
            "http-browser-snapshot",
            body,
        )),
        ("POST", "/api/browser/screenshot") => Some(browser_body_command(
            "screenshot",
            "http-browser-screenshot",
            body,
        )),
        ("POST", "/api/browser/click") => {
            Some(browser_body_command("click", "http-browser-click", body))
        }
        ("POST", "/api/browser/fill") => {
            Some(browser_body_command("fill", "http-browser-fill", body))
        }
        ("POST", "/api/browser/wait") => {
            Some(browser_body_command("wait", "http-browser-wait", body))
        }
        ("POST", "/api/browser/type") => {
            Some(browser_body_command("type", "http-browser-type", body))
        }
        ("POST", "/api/browser/press") => {
            Some(browser_body_command("press", "http-browser-press", body))
        }
        ("POST", "/api/browser/hover") => {
            Some(browser_body_command("hover", "http-browser-hover", body))
        }
        ("POST", "/api/browser/select") => {
            Some(browser_body_command("select", "http-browser-select", body))
        }
        ("POST", "/api/browser/get-text") => Some(browser_body_command(
            "gettext",
            "http-browser-get-text",
            body,
        )),
        ("POST", "/api/browser/get-value") => Some(browser_body_command(
            "inputvalue",
            "http-browser-get-value",
            body,
        )),
        ("POST", "/api/browser/is-visible") => Some(browser_body_command(
            "isvisible",
            "http-browser-is-visible",
            body,
        )),
        ("POST", "/api/browser/get-attribute") => Some(browser_body_command(
            "getattribute",
            "http-browser-get-attribute",
            body,
        )),
        ("POST", "/api/browser/get-html") => Some(browser_body_command(
            "innerhtml",
            "http-browser-get-html",
            body,
        )),
        ("POST", "/api/browser/get-styles") => Some(browser_body_command(
            "styles",
            "http-browser-get-styles",
            body,
        )),
        ("POST", "/api/browser/count") => {
            Some(browser_body_command("count", "http-browser-count", body))
        }
        ("POST", "/api/browser/get-box") => Some(browser_body_command(
            "boundingbox",
            "http-browser-get-box",
            body,
        )),
        ("POST", "/api/browser/is-enabled") => Some(browser_body_command(
            "isenabled",
            "http-browser-is-enabled",
            body,
        )),
        ("POST", "/api/browser/is-checked") => Some(browser_body_command(
            "ischecked",
            "http-browser-is-checked",
            body,
        )),
        ("POST", "/api/browser/check") => {
            Some(browser_body_command("check", "http-browser-check", body))
        }
        ("POST", "/api/browser/uncheck") => Some(browser_body_command(
            "uncheck",
            "http-browser-uncheck",
            body,
        )),
        ("POST", "/api/browser/scroll") => {
            Some(browser_body_command("scroll", "http-browser-scroll", body))
        }
        ("POST", "/api/browser/scroll-into-view") => Some(browser_body_command(
            "scrollintoview",
            "http-browser-scroll-into-view",
            body,
        )),
        ("POST", "/api/browser/focus") => {
            Some(browser_body_command("focus", "http-browser-focus", body))
        }
        ("POST", "/api/browser/clear") => {
            Some(browser_body_command("clear", "http-browser-clear", body))
        }
        _ => None,
    }
}

fn browser_get_command(action: &str, id_prefix: &str) -> Value {
    json!({
        "id": format!("{}-{}", id_prefix, uuid::Uuid::new_v4()),
        "action": action,
    })
}

fn browser_read_api_command(
    action: &str,
    id_prefix: &str,
    query: Option<&str>,
) -> Result<Value, String> {
    let mut command = browser_get_command(action, id_prefix);
    apply_browser_common_query(&mut command, query, "browser read")?;
    Ok(command)
}

fn browser_tabs_api_command(query: Option<&str>) -> Result<Value, String> {
    let mut command = browser_get_command("tab_list", "http-browser-tabs");

    for (key, value) in query_params(query) {
        match key.as_str() {
            "verbose" => {
                command["verbose"] = json!(parse_query_bool("verbose", &value)?);
            }
            "jobTimeoutMs" | "job_timeout_ms" | "job-timeout-ms" => {
                command["jobTimeoutMs"] = json!(parse_positive_query_u64("jobTimeoutMs", &value)?)
            }
            "serviceName" | "service_name" | "service-name" => {
                command["serviceName"] = json!(value)
            }
            "agentName" | "agent_name" | "agent-name" => command["agentName"] = json!(value),
            "taskName" | "task_name" | "task-name" => command["taskName"] = json!(value),
            "" => {}
            _ => return Err(format!("Unknown browser tabs query parameter: {}", key)),
        }
    }

    Ok(command)
}

fn apply_browser_common_query(
    command: &mut Value,
    query: Option<&str>,
    label: &str,
) -> Result<(), String> {
    for (key, value) in query_params(query) {
        match key.as_str() {
            "jobTimeoutMs" | "job_timeout_ms" | "job-timeout-ms" => {
                command["jobTimeoutMs"] = json!(parse_positive_query_u64("jobTimeoutMs", &value)?);
            }
            "serviceName" | "service_name" | "service-name" => {
                command["serviceName"] = json!(value);
            }
            "agentName" | "agent_name" | "agent-name" => {
                command["agentName"] = json!(value);
            }
            "taskName" | "task_name" | "task-name" => {
                command["taskName"] = json!(value);
            }
            "" => {}
            _ => return Err(format!("Unknown {} query parameter: {}", label, key)),
        }
    }
    Ok(())
}

fn browser_body_command(action: &str, id_prefix: &str, body: &str) -> Result<Value, String> {
    let mut command = if body.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str::<Value>(body).map_err(|err| format!("Invalid JSON: {}", err))?
    };

    if !command.is_object() {
        return Err("Browser API request body must be a JSON object".to_string());
    }
    if command.get("id").is_none() {
        command["id"] = json!(format!("{}-{}", id_prefix, uuid::Uuid::new_v4()));
    }
    command["action"] = json!(action);
    Ok(command)
}

fn service_request_command(body: &str) -> Result<Value, String> {
    service_request_command_with_state(body, None)
}

fn service_request_command_with_state(
    body: &str,
    service_state: Option<&ServiceState>,
) -> Result<Value, String> {
    service_request_command_with_state_and_principal(
        body,
        service_state,
        Some("test-adapter"),
        "test-adapter",
    )
}

fn service_request_command_with_state_and_principal(
    body: &str,
    service_state: Option<&ServiceState>,
    authenticated_dashboard_user: Option<&str>,
    effective_session: &str,
) -> Result<Value, String> {
    service_request_command_with_state_and_authority(
        body,
        service_state,
        authenticated_dashboard_user,
        effective_session,
        None,
    )
    .map_err(|rejection| rejection.to_string())
}

fn service_request_command_with_state_and_authority(
    body: &str,
    service_state: Option<&ServiceState>,
    authenticated_dashboard_user: Option<&str>,
    effective_session: &str,
    authenticated_principal: Option<&AuthenticatedServicePrincipal>,
) -> Result<Value, ServiceRequestRejection> {
    let request_nonce = uuid::Uuid::new_v4();
    let request_id = format!("http-service-request-unknown-{request_nonce}");
    let mut request = if body.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str::<Value>(body).map_err(|err| {
            ServiceRequestRejection::record(
                "http_service_request",
                None,
                &request_id,
                effective_session,
                ServiceRequestIssue::new(
                    ServiceRequestIssueKind::InvalidRequest,
                    format!("Invalid JSON: {err}"),
                ),
            )
        })?
    };
    // Top-level args predates the canonical cross-transport contract. Keep its
    // raw HTTP precedence without teaching the shared normalizer about it.
    let legacy_args = request
        .as_object_mut()
        .and_then(|request| request.remove("args"));
    let action_hint = request
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let request_id = format!("http-service-request-{action_hint}-{request_nonce}");
    let dashboard_principal =
        authenticated_dashboard_user.map(|username| format!("dashboard:{}", username.trim()));
    let fallback_principal =
        dashboard_principal
            .as_deref()
            .map(|principal| ServiceRequestFallbackPrincipal {
                source: ServiceRequestPrincipalSource::AuthenticatedDashboard,
                principal,
            });
    let normalized = normalize_service_request(ServiceRequestNormalization {
        request: &request,
        service_state,
        authenticated_principal,
        fallback_principal,
        request_id: &request_id,
        effective_session: Some(effective_session),
    })
    .map_err(|issue| {
        ServiceRequestRejection::record(
            "http_service_request",
            request.get("action").and_then(Value::as_str),
            &request_id,
            effective_session,
            issue,
        )
    })?;
    let mut command = normalized.command;
    if let Some(object) = command.as_object_mut() {
        object.remove("dashboardSignerStagesMs");
    }
    command["id"] = json!(request_id);
    apply_service_request_attribution(&mut command, &normalized.attribution);
    if action_hint == "workspace_profile_library" {
        if command.get("operation").and_then(Value::as_str) == Some("replace_associations") {
            let operator = authenticated_dashboard_user.ok_or_else(|| {
                "Profile association writes require an authenticated dashboard operator".to_string()
            });
            operator.map_err(|message| {
                ServiceRequestRejection::record(
                    "http_service_request",
                    Some(action_hint),
                    &request_id,
                    effective_session,
                    ServiceRequestIssue::new(
                        ServiceRequestIssueKind::OperatorFocusAuthority,
                        message,
                    ),
                )
            })?;
        }
        if let Some(username) = authenticated_dashboard_user {
            command["servicePrincipalId"] = json!(format!("dashboard:{}", username.trim()));
            command["servicePrincipalProvenance"] = json!("authenticated_transport");
            command["clientSubjectId"] = command["servicePrincipalId"].clone();
        }
    }

    if action_hint == "tab_close" && command["operatorClose"] == true {
        let proof = authenticated_dashboard_user
            .zip(service_state)
            .ok_or_else(|| {
                "operator_tab_close_authority_required: authenticated dashboard required"
                    .to_string()
            })
            .and_then(|(username, state)| {
                dashboard_auth::issue_operator_tab_close(state, &command, username)
            })
            .map_err(|message| {
                ServiceRequestRejection::record(
                    "http_service_request",
                    Some(action_hint),
                    &request_id,
                    effective_session,
                    ServiceRequestIssue::new(
                        ServiceRequestIssueKind::OperatorTabCloseAuthority,
                        message,
                    ),
                )
            })?;
        command["operatorTabCloseProofToken"] = json!(proof);
        command["clientSubjectId"] = json!(dashboard_principal);
        command["identityAssurance"] = json!("authenticated-ingress");
    }
    let existing_managed_handoff = action_hint == "remote_view_open"
        && command["browserId"]
            .as_str()
            .is_some_and(|id| id.starts_with("browser:"))
        && command["targetId"].as_str().is_some()
        && command.get("url").is_none();
    if command.get("operatorFocus").and_then(Value::as_bool) == Some(true)
        || existing_managed_handoff
    {
        // Preparing an existing native target includes exact focus, not agent
        // navigation. Sign that bounded subaction using the authenticated actor.
        let mut focus_command = command.clone();
        if existing_managed_handoff {
            focus_command["action"] = json!("view_focus");
            command["operatorFocus"] = json!(true);
        }
        let (proof, timing) = authenticated_dashboard_user
            .zip(service_state)
            .ok_or_else(|| {
                "operator_focus_authority_required: authenticated dashboard required".to_string()
            })
            .and_then(|(username, state)| {
                dashboard_auth::issue_operator_focus(state, &focus_command, username)
            })
            .map_err(|message| {
                ServiceRequestRejection::record(
                    "http_service_request",
                    Some(action_hint),
                    &request_id,
                    effective_session,
                    ServiceRequestIssue::new(
                        ServiceRequestIssueKind::OperatorFocusAuthority,
                        message,
                    ),
                )
            })?;
        if let Some(timing) = timing {
            command["dashboardSignerStagesMs"] = timing;
        }
        command["operatorFocusProofToken"] = json!(proof);
        // Retain the authenticated actor for diagnosis, separately from the
        // caller's service/agent/task labels and without retaining the token.
        command["clientSubjectId"] = json!(dashboard_principal);
        command["identityAssurance"] = json!("authenticated-ingress");
    }
    if let Some(username) = authenticated_dashboard_user {
        if matches!(
            action_hint,
            "service_viewer_lease_request" | "service_controller_lease_takeover"
        ) {
            command["viewerId"] = json!(format!("dashboard:{username}"));
        }
    }
    if authenticated_dashboard_user.is_some() {
        apply_dashboard_deployment_generation(
            &mut command,
            std::env::var("AGENT_BROWSER_DASHBOARD_GENERATION")
                .ok()
                .as_deref(),
        );
    }
    if let Some(args) = legacy_args {
        command["args"] = args;
    }
    Ok(command)
}

pub(super) fn service_request_command_with_dashboard_generation(
    body: &str,
    service_state: Option<&ServiceState>,
    authenticated_dashboard_user: &str,
    effective_session: &str,
    dashboard_deployment_generation: Option<&str>,
) -> Result<Value, ServiceRequestRejection> {
    let mut command = service_request_command_with_state_and_authority(
        body,
        service_state,
        Some(authenticated_dashboard_user),
        effective_session,
        None,
    )?;
    apply_dashboard_deployment_generation(&mut command, dashboard_deployment_generation);
    Ok(command)
}

fn apply_dashboard_deployment_generation(command: &mut Value, generation_id: Option<&str>) {
    if let Some(generation_id) = generation_id.filter(|value| !value.trim().is_empty()) {
        command["dashboardDeploymentGeneration"] = json!(generation_id);
    }
}

#[cfg(test)]
pub(crate) fn service_request_adapter_fixture(body: &str) -> Result<Value, Value> {
    service_request_adapter_fixture_for_session(body, "test-adapter")
}

#[cfg(test)]
pub(crate) fn service_request_adapter_fixture_for_session(
    body: &str,
    effective_session: &str,
) -> Result<Value, Value> {
    match service_request_command_with_state_and_authority(
        body,
        None,
        Some("test-adapter"),
        effective_session,
        None,
    ) {
        Ok(command) => Ok(command),
        Err(message) => Err(json!({
            "status": "400 Bad Request",
            "body": message.response(),
        })),
    }
}

pub(super) fn service_request_relay_session(
    default_session: &str,
    body: &str,
    command: &Value,
) -> String {
    let request = if body.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str::<Value>(body).unwrap_or(Value::Null)
    };

    if matches!(
        command.get("action").and_then(Value::as_str),
        Some(
            "desktop_capture"
                | "desktop_locate"
                | "desktop_evidence_observe"
                | "desktop_prompt_observe"
                | "desktop_interact",
        )
    ) {
        for value in [request.pointer("/sessionName"), command.get("sessionName")] {
            if let Some(session_name) = service_request_relay_session_candidate(value) {
                return session_name;
            }
        }
        return default_session.to_string();
    }

    if !matches!(
        command.get("action").and_then(Value::as_str),
        Some(
            "view_focus"
                | "view_takeover"
                | "service_viewer_lease_request"
                | "service_viewer_lease_heartbeat"
                | "service_viewer_lease_release"
                | "service_controller_lease_takeover"
        )
    ) {
        for value in SERVICE_REQUEST_HTTP_RELAY_CANONICAL_POINTERS
            .iter()
            .map(|(_, pointer)| request.pointer(pointer))
            .chain([
                request.pointer("/daemonSession"),
                request.pointer("/targetSession"),
                request.pointer("/targetSessionName"),
                request.pointer("/sessionId"),
            ])
        {
            if let Some(session_name) = service_request_relay_session_candidate(value) {
                return session_name;
            }
        }
        for value in [
            service_request_command_relay_hint(&request, command, "sessionName"),
            service_request_command_relay_hint(&request, command, "browserId"),
        ] {
            if let Some(session_name) = service_request_relay_session_candidate(value) {
                return session_name;
            }
        }
        return default_session.to_string();
    }

    for value in [
        request.pointer("/params/sessionName"),
        request.pointer("/params/daemonSession"),
        request.pointer("/params/targetSession"),
        request.pointer("/params/targetSessionName"),
        request.pointer("/params/sessionId"),
        request.pointer("/sessionName"),
        request.pointer("/daemonSession"),
        request.pointer("/targetSession"),
        request.pointer("/targetSessionName"),
        request.pointer("/sessionId"),
        command.get("sessionName"),
        command.get("daemonSession"),
        command.get("targetSession"),
        command.get("targetSessionName"),
        command.get("sessionId"),
    ] {
        if let Some(session_name) = service_request_relay_session_candidate(value) {
            return session_name;
        }
    }

    for value in [
        request.pointer("/params/browserId"),
        request.pointer("/browserId"),
        command.get("browserId"),
    ] {
        if let Some(session_name) = service_request_relay_session_candidate(value) {
            return session_name;
        }
    }

    default_session.to_string()
}

pub(crate) const SERVICE_REQUEST_HTTP_RELAY_CANONICAL_POINTERS: &[(&str, &str)] = &[
    ("sessionName", "/sessionName"),
    ("browserId", "/browserId"),
    ("serviceTabHandle", "/serviceTabHandle/sessionName"),
    ("serviceTabHandle", "/serviceTabHandle/browserId"),
];

fn service_request_requires_relay_session_recovery(
    default_session: &str,
    relay_session: &str,
    command: &Value,
) -> bool {
    if relay_session == default_session {
        return false;
    }
    let action = command.get("action").and_then(Value::as_str);
    let authenticated_cold_profile_acquisition =
        matches!(action, Some("tab_new" | "remote_view_open"))
            && command
                .get("servicePrincipalId")
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
            && command.get("browserId").is_none();
    let unsafe_claim_any = matches!(action, Some("tab_new" | "remote_view_open"))
        && command["profileLeaseUnsafeClaim"]["applied"].as_bool() == Some(true);
    action == Some("service_remote_view_handoff_resolve")
        || authenticated_cold_profile_acquisition
        || unsafe_claim_any
}

fn service_daemon_session_recovery_args(
    session_name: &str,
    service_command: Option<&Value>,
) -> Vec<String> {
    let mut args = vec!["--session".to_string(), session_name.to_string()];
    for (field, flag) in [
        ("runtimeProfile", "--runtime-profile"),
        ("profile", "--profile"),
    ] {
        if let Some(value) = service_command
            .and_then(|command| command.get(field))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            args.push(flag.to_string());
            args.push(value.to_string());
        }
    }
    args.extend([
        "--json".to_string(),
        "stream".to_string(),
        "enable".to_string(),
    ]);
    args
}

fn service_daemon_session_requires_lane_refresh(service_command: Option<&Value>) -> bool {
    service_command.is_some_and(|command| {
        ["runtimeProfile", "profile"].iter().any(|field| {
            command
                .get(field)
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
        })
    })
}

const SERVICE_DAEMON_SESSION_RECOVERY_ENV_REMOVALS: &[&str] = &[
    "AGENT_BROWSER_DAEMON",
    crate::runtime_host::RUNTIME_HOST_PROCESS_ENV,
    "AGENT_BROWSER_DAEMON_AUTH_TOKEN",
    "AGENT_BROWSER_SESSION",
    "AGENT_BROWSER_RUNTIME_PROFILE",
    "AGENT_BROWSER_PROFILE",
    "AGENT_BROWSER_CDP_URL",
    "AGENT_BROWSER_STREAM_PORT",
    "AGENT_BROWSER_DASHBOARD",
    "AGENT_BROWSER_DASHBOARD_INGRESS",
    "AGENT_BROWSER_DASHBOARD_BACKEND_ONLY",
    "AGENT_BROWSER_DASHBOARD_PORT",
    "AGENT_BROWSER_DASHBOARD_BACKEND_PORT",
    "AGENT_BROWSER_HEADED",
    "AGENT_BROWSER_LEAVE_OPEN",
    "AGENT_BROWSER_EXECUTABLE_PATH",
    "AGENT_BROWSER_ARGS",
    "AGENT_BROWSER_EXTENSIONS",
    "AGENT_BROWSER_USER_AGENT",
];

fn service_daemon_session_ready_for_request(
    named_lane_ready: bool,
    stream_port_ready: bool,
    requires_lane_refresh: bool,
) -> bool {
    named_lane_ready && stream_port_ready && !requires_lane_refresh
}

/// Verify that the named lane's published HTTP stream port is accepting
/// connections. A shared runtime host can remain reachable after one logical
/// lane exits, and that lane's `.stream` file can briefly outlive its listener.
/// Treating only the host socket as readiness would return a stale port to the
/// dashboard and surface a transient 502 instead of recreating the lane.
fn service_daemon_stream_ready(session_name: &str) -> bool {
    service_daemon_stream_file_ready(&get_socket_dir().join(format!("{session_name}.stream")))
}

fn service_daemon_stream_file_ready(stream_path: &Path) -> bool {
    let Some(port) = std::fs::read_to_string(stream_path)
        .ok()
        .and_then(|value| value.trim().parse::<u16>().ok())
        .filter(|port| *port > 0)
    else {
        return false;
    };
    TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(50),
    )
    .is_ok()
}

async fn wait_for_service_daemon_session(session_name: &str) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if daemon_startup_ready(session_name) && service_daemon_stream_ready(session_name) {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub(super) async fn ensure_service_daemon_session(
    session_name: &str,
    service_command: Option<&Value>,
) -> Result<(), String> {
    if service_daemon_session_ready_for_request(
        daemon_startup_ready(session_name),
        service_daemon_stream_ready(session_name),
        service_daemon_session_requires_lane_refresh(service_command),
    ) {
        return Ok(());
    }

    let exe = std::env::current_exe()
        .map_err(|err| format!("Cannot resolve executable for remote-view recovery: {err}"))?;
    let mut command = tokio::process::Command::new(exe);
    command.args(service_daemon_session_recovery_args(
        session_name,
        service_command,
    ));
    for variable in SERVICE_DAEMON_SESSION_RECOVERY_ENV_REMOVALS {
        command.env_remove(variable);
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    let status = tokio::time::timeout(Duration::from_secs(20), command.status())
        .await
        .map_err(|_| {
            format!(
                "Timed out preparing service daemon session '{}'",
                session_name
            )
        })?
        .map_err(|err| {
            format!(
                "Failed to prepare service daemon session '{}': {}",
                session_name, err
            )
        })?;

    if wait_for_service_daemon_session(session_name).await {
        return Ok(());
    }
    Err(format!(
        "Service daemon session '{}' did not become ready (child {})",
        session_name, status
    ))
}

fn service_request_command_relay_hint<'a>(
    request: &'a Value,
    command: &'a Value,
    key: &str,
) -> Option<&'a Value> {
    if request.pointer(&format!("/params/{key}")).is_some() {
        None
    } else {
        command.get(key)
    }
}

fn service_request_relay_session_candidate(value: Option<&Value>) -> Option<String> {
    normalize_service_request_session_name(value?.as_str()?)
}

fn normalize_service_request_session_name(value: &str) -> Option<String> {
    let mut trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("browser:") {
        trimmed = rest.trim();
    }
    if let Some(rest) = trimmed.strip_prefix("session:") {
        trimmed = rest.trim();
    }
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_query_bool(name: &str, value: &str) -> Result<bool, String> {
    match value {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(format!("Invalid {} value: {}", name, value)),
    }
}

fn parse_positive_query_u64(name: &str, value: &str) -> Result<u64, String> {
    let parsed = value
        .parse::<u64>()
        .map_err(|_| format!("Invalid {} value: {}", name, value))?;
    if parsed == 0 {
        return Err(format!("{} must be a positive integer", name));
    }
    Ok(parsed)
}

fn service_collection_contents(path: &str, query: Option<&str>) -> Option<Value> {
    let service_state = load_service_state();
    match path {
        "/api/service/profiles" => {
            let profile_allocations = service_profile_allocations(&service_state);
            let profile_sources = service_profile_sources(&service_state);
            let profiles = service_state.profiles.values().cloned().collect::<Vec<_>>();
            Some(json!({
                "profiles": profiles,
                "profileSources": profile_sources,
                "profileAllocations": profile_allocations,
                "count": profiles.len(),
            }))
        }
        "/api/service/sessions" => {
            let sessions = service_state.sessions.values().cloned().collect::<Vec<_>>();
            Some(json!({
                "sessions": sessions,
                "count": sessions.len(),
            }))
        }
        "/api/service/browsers" => {
            let browsers = service_state.browsers.values().cloned().collect::<Vec<_>>();
            Some(json!({
                "browsers": browsers,
                "count": browsers.len(),
            }))
        }
        "/api/service/display-allocations" => {
            let display_allocations = service_state
                .display_allocations
                .values()
                .cloned()
                .collect::<Vec<_>>();
            Some(json!({
                "displayAllocations": display_allocations,
                "count": display_allocations.len(),
            }))
        }
        "/api/service/remote-view-routes" => {
            let remote_view_routes = service_state
                .remote_view_routes
                .values()
                .cloned()
                .collect::<Vec<_>>();
            Some(json!({
                "remoteViewRoutes": remote_view_routes,
                "count": remote_view_routes.len(),
            }))
        }
        "/api/service/route-pool" => {
            let route_pool = service_state
                .route_pool
                .values()
                .cloned()
                .collect::<Vec<_>>();
            Some(json!({
                "routePool": route_pool,
                "count": route_pool.len(),
            }))
        }
        "/api/service/viewer-leases" => {
            let viewer_leases = service_state
                .viewer_leases
                .values()
                .cloned()
                .collect::<Vec<_>>();
            Some(json!({
                "viewerLeases": viewer_leases,
                "count": viewer_leases.len(),
            }))
        }
        SERVICE_PROFILE_LEASES_HTTP_ROUTE => {
            let now = service_now_timestamp();
            let profile_leases = profile_leases_for_state(&service_state, &now);
            let doctor = doctor_profile_leases(&service_state, &now);
            Some(json!({
                "profileLeases": profile_leases,
                "count": profile_leases.len(),
                "observedAt": now,
                "doctor": doctor,
            }))
        }
        "/api/service/tabs" => {
            let tabs = service_state.tabs.values().cloned().collect::<Vec<_>>();
            Some(json!({
                "tabs": tabs,
                "count": tabs.len(),
            }))
        }
        "/api/service/monitors" => Some(service_monitors_response(
            &service_state,
            parse_monitor_collection_filters(query),
        )),
        "/api/service/site-policies" => {
            let site_policies = service_state
                .site_policies
                .values()
                .cloned()
                .collect::<Vec<_>>();
            let site_policy_sources = service_site_policy_sources(&service_state);
            Some(json!({
                "sitePolicies": site_policies,
                "sitePolicySources": site_policy_sources,
                "count": site_policies.len(),
            }))
        }
        "/api/service/providers" => {
            let providers = service_state
                .providers
                .values()
                .cloned()
                .collect::<Vec<_>>();
            Some(json!({
                "providers": providers,
                "count": providers.len(),
            }))
        }
        "/api/service/challenges" => {
            let challenges = service_state
                .challenges
                .values()
                .cloned()
                .collect::<Vec<_>>();
            Some(json!({
                "challenges": challenges,
                "count": challenges.len(),
            }))
        }
        SERVICE_BROWSER_CAPABILITY_REGISTRY_HTTP_ROUTE => {
            let registry = service_state.browser_capability_registry;
            Some(json!({
                "browserHosts": registry.browser_hosts,
                "browserExecutables": registry.browser_executables,
                "browserCapabilities": registry.browser_capabilities,
                "profileCompatibility": registry.profile_compatibility,
                "browserPreferenceBindings": registry.browser_preference_bindings,
                "validationEvidence": registry.validation_evidence,
                "generatedAt": registry.generated_at,
            }))
        }
        _ => None,
    }
}

fn service_profile_lookup_response(query: Option<&str>) -> Result<Value, String> {
    let service_state = checked_service_state()?;
    service_profile_lookup_response_for_state(query, &service_state)
}

fn service_access_plan_response(query: Option<&str>) -> Result<Value, String> {
    let service_state = load_service_state();
    service_access_plan_response_for_state(query, &service_state)
}

fn parse_monitor_collection_filters(query: Option<&str>) -> MonitorCollectionFilters {
    let mut filters = MonitorCollectionFilters::default();
    for (key, value) in query_params(query) {
        match key.as_str() {
            "state" => {
                filters.state = parse_monitor_state(value.trim());
            }
            "failed" | "failedOnly" | "failed-only" => {
                filters.failed_only = matches!(value.as_str(), "1" | "true" | "yes");
            }
            "summary" => {
                filters.summary = matches!(value.as_str(), "1" | "true" | "yes");
            }
            _ => {}
        }
    }
    filters
}

fn service_browser_capability_preflight_command(query: Option<&str>) -> Result<Value, String> {
    let mut cmd = json!({
        "id": format!("http-service-browser-capability-preflight-{}", uuid::Uuid::new_v4()),
        "action": "service_browser_capability_preflight",
    });
    let mut has_browser_build = false;

    for (key, value) in query_params(query) {
        match key.as_str() {
            "browserBuild" | "browser_build" | "browser-build" => {
                if let Some(browser_build) = parse_browser_build(&value)? {
                    cmd["browserBuild"] = json!(browser_build);
                    has_browser_build = true;
                }
            }
            "targetServiceId" | "target_service_id" | "target-service-id" | "targetService"
            | "target_service" | "target-service" | "siteId" | "site_id" | "site-id"
            | "loginId" | "login_id" | "login-id" => {
                if let Some(value) = non_empty(value) {
                    cmd[key_to_camel_case(key.as_str())] = json!(value);
                }
            }
            "targetServiceIds" | "target_service_ids" | "target-service-ids" | "targetServices"
            | "target_services" | "target-services" | "siteIds" | "site_ids" | "site-ids"
            | "loginIds" | "login_ids" | "login-ids" => {
                let values = identity_values(&value);
                if !values.is_empty() {
                    cmd[key_to_camel_case(key.as_str())] = json!(values);
                }
            }
            "accountId" | "account_id" | "account-id" | "account" => {
                if let Some(value) = non_empty(value) {
                    cmd["accountId"] = json!(value);
                }
            }
            "accountIds" | "account_ids" | "account-ids" | "accounts" => {
                let values = identity_values(&value);
                if !values.is_empty() {
                    cmd["accountIds"] = json!(values);
                }
            }
            "url" | "targetUrl" | "target_url" | "target-url" => {
                if let Some(value) = non_empty(value) {
                    cmd["url"] = json!(value);
                }
            }
            "runtimeProfile" | "runtime_profile" | "runtime-profile" => {
                if let Some(value) = non_empty(value) {
                    cmd["runtimeProfile"] = json!(value);
                }
            }
            "profile" => {
                if let Some(value) = non_empty(value) {
                    cmd["profile"] = json!(value);
                }
            }
            "serviceName" | "service_name" | "service-name" => {
                if let Some(value) = non_empty(value) {
                    cmd["serviceName"] = json!(value);
                }
            }
            "agentName" | "agent_name" | "agent-name" => {
                if let Some(value) = non_empty(value) {
                    cmd["agentName"] = json!(value);
                }
            }
            "taskName" | "task_name" | "task-name" => {
                if let Some(value) = non_empty(value) {
                    cmd["taskName"] = json!(value);
                }
            }
            "headless" => {
                cmd["headless"] = json!(parse_query_bool("headless", &value)?);
            }
            "headed" => {
                if parse_query_bool("headed", &value)? {
                    cmd["headless"] = json!(false);
                }
            }
            "cdpFree" | "cdp_free" | "cdp-free" | "requiresCdpFree" | "requires_cdp_free"
            | "requires-cdp-free" => {
                if parse_query_bool(key.as_str(), &value)? {
                    cmd["requiresCdpFree"] = json!(true);
                    cmd["cdpAttachmentAllowed"] = json!(false);
                    cmd["headless"] = json!(false);
                }
            }
            "cdpAttachmentAllowed" | "cdp_attachment_allowed" | "cdp-attachment-allowed" => {
                cmd["cdpAttachmentAllowed"] =
                    json!(parse_query_bool("cdpAttachmentAllowed", &value)?);
            }
            "" => {}
            _ => {
                return Err(format!(
                    "Unknown browser capability preflight query parameter: {}",
                    key
                ))
            }
        }
    }

    if !has_browser_build {
        return Err("Missing browserBuild query parameter".to_string());
    }

    Ok(cmd)
}

fn service_remote_view_route_preflight_command(query: Option<&str>) -> Result<Value, String> {
    let mut params = Map::new();
    let mut cmd = json!({
        "id": format!("http-service-remote-view-route-preflight-{}", uuid::Uuid::new_v4()),
        "action": "service_remote_view_route_preflight",
    });

    for (key, value) in query_params(query) {
        match key.as_str() {
            "displayAllocationId"
            | "display_allocation_id"
            | "display-allocation-id"
            | "routeId"
            | "route_id"
            | "route-id"
            | "remoteViewRouteId"
            | "remote_view_route_id"
            | "remote-view-route-id"
            | "routePoolEntryId"
            | "route_pool_entry_id"
            | "route-pool-entry-id"
            | "browserId"
            | "browser_id"
            | "browser-id"
            | "sessionName"
            | "session_name"
            | "session-name"
            | "streamId"
            | "stream_id"
            | "stream-id"
            | "viewStreamProvider"
            | "view_stream_provider"
            | "view-stream-provider"
            | "provider"
            | "providerMode"
            | "provider_mode"
            | "provider-mode"
            | "frameUrl"
            | "frame_url"
            | "frame-url"
            | "externalUrl"
            | "external_url"
            | "external-url"
            | "connectionId"
            | "connection_id"
            | "connection-id"
            | "connectionName"
            | "connection_name"
            | "connection-name" => {
                if let Some(value) = non_empty(value) {
                    let field = key_to_camel_case(key.as_str());
                    if matches!(field, "browserId" | "sessionName") {
                        cmd[field] = json!(value);
                    } else {
                        params.insert(field.to_string(), json!(value));
                    }
                }
            }
            "routeDescriptor" | "route_descriptor" | "route-descriptor" | "routePoolEntry"
            | "route_pool_entry" | "route-pool-entry" | "routePool" | "route_pool"
            | "route-pool" => {
                if let Some(value) = non_empty(value) {
                    let field = key_to_camel_case(key.as_str());
                    params.insert(
                        field.to_string(),
                        serde_json::from_str::<Value>(&value)
                            .map_err(|err| format!("Invalid {} JSON: {}", key, err))?,
                    );
                }
            }
            "jobTimeoutMs" | "job_timeout_ms" | "job-timeout-ms" => {
                cmd["jobTimeoutMs"] = json!(parse_positive_query_u64("jobTimeoutMs", &value)?);
            }
            "serviceName" | "service_name" | "service-name" => {
                if let Some(value) = non_empty(value) {
                    cmd["serviceName"] = json!(value);
                }
            }
            "agentName" | "agent_name" | "agent-name" => {
                if let Some(value) = non_empty(value) {
                    cmd["agentName"] = json!(value);
                }
            }
            "taskName" | "task_name" | "task-name" => {
                if let Some(value) = non_empty(value) {
                    cmd["taskName"] = json!(value);
                }
            }
            "" => {}
            _ => {
                return Err(format!(
                    "Unknown remote-view route preflight query parameter: {}",
                    key
                ))
            }
        }
    }

    if !params.is_empty() {
        cmd["params"] = Value::Object(params);
    }
    Ok(cmd)
}

fn service_access_plan_response_for_state(
    query: Option<&str>,
    service_state: &ServiceState,
) -> Result<Value, String> {
    service_access_plan_response_for_state_and_principal(query, service_state, None)
}

fn service_access_plan_response_for_state_and_principal(
    query: Option<&str>,
    service_state: &ServiceState,
    authenticated_principal: Option<&AuthenticatedServicePrincipal>,
) -> Result<Value, String> {
    let request = parse_service_access_plan_query(query_params(query))?;
    Ok(service_access_plan_for_state_with_principal(
        service_state,
        request,
        authenticated_principal,
    ))
}

pub(crate) fn service_profile_lookup_response_for_state(
    query: Option<&str>,
    service_state: &ServiceState,
) -> Result<Value, String> {
    let mut service_name = None;
    let mut target_service_ids = Vec::new();
    let mut account_ids = Vec::new();
    let mut target_url = None;
    let mut readiness_profile_id = None;
    let mut browser_build = None;
    let mut profile_ids = Vec::new();
    let mut profile_names = Vec::new();
    let mut hostnames = Vec::new();
    let mut authentication_states = Vec::new();
    let mut freshness_states = Vec::new();
    let mut tags = Vec::new();
    let mut free_text = None;

    for (key, value) in query_params(query) {
        match key.as_str() {
            "serviceName" | "service_name" | "service-name" => service_name = non_empty(value),
            "targetServiceId" | "target_service_id" | "target-service-id" | "targetService"
            | "target_service" | "target-service" | "siteId" | "site_id" | "site-id"
            | "loginId" | "login_id" | "login-id" => {
                append_identity_values(&mut target_service_ids, &value);
            }
            "targetServiceIds" | "target_service_ids" | "target-service-ids" | "targetServices"
            | "target_services" | "target-services" | "siteIds" | "site_ids" | "site-ids"
            | "loginIds" | "login_ids" | "login-ids" => {
                append_identity_values(&mut target_service_ids, &value);
            }
            "accountId" | "account_id" | "account-id" | "account" => {
                append_identity_values(&mut account_ids, &value);
            }
            "accountIds" | "account_ids" | "account-ids" | "accounts" => {
                append_identity_values(&mut account_ids, &value);
            }
            "url" | "targetUrl" | "target_url" | "target-url" => {
                target_url = non_empty(value);
            }
            "readinessProfileId" | "readiness_profile_id" | "readiness-profile-id" => {
                readiness_profile_id = non_empty(value);
            }
            "browserBuild" | "browser_build" | "browser-build" => {
                browser_build = parse_browser_build(&value)?;
            }
            "profileId" | "profile_id" | "profile-id" | "profile" => {
                append_identity_values(&mut profile_ids, &value);
            }
            "profileName" | "profile_name" | "profile-name" => {
                append_identity_values(&mut profile_names, &value);
            }
            "hostname" | "host" => append_identity_values(&mut hostnames, &value),
            "authenticationState"
            | "authentication_state"
            | "authentication-state"
            | "authState"
            | "auth_state"
            | "auth-state" => {
                append_identity_values(&mut authentication_states, &value);
            }
            "freshnessState" | "freshness_state" | "freshness-state" | "freshness" => {
                append_identity_values(&mut freshness_states, &value);
            }
            "tag" | "tags" => append_identity_values(&mut tags, &value),
            "q" | "query" | "search" => free_text = non_empty(value),
            "" => {}
            _ => {
                return Err(format!(
                    "Unknown service profile lookup query parameter: {}",
                    key
                ))
            }
        }
    }

    target_service_ids.sort();
    target_service_ids.dedup();
    account_ids.sort();
    account_ids.dedup();
    profile_ids.sort();
    profile_ids.dedup();
    profile_names.sort();
    profile_names.dedup();
    hostnames.sort();
    hostnames.dedup();
    authentication_states.sort();
    authentication_states.dedup();
    freshness_states.sort();
    freshness_states.dedup();
    tags.sort();
    tags.dedup();
    if let Some(hostname) = target_url
        .as_deref()
        .and_then(|value| url::Url::parse(value).ok())
        .and_then(|url| url.host_str().map(str::to_string))
    {
        hostnames.push(hostname);
        hostnames.sort();
        hostnames.dedup();
    }
    if let Some(site_policy_id) = target_url
        .as_deref()
        .and_then(|url| service_site_policy_id_for_url(service_state, url))
    {
        target_service_ids.push(site_policy_id);
        target_service_ids.sort();
        target_service_ids.dedup();
    }
    if browser_build.is_none() {
        browser_build = browser_build_for_profile_lookup(service_state, &target_service_ids);
    }

    let request = ProfileSelectionRequest {
        service_name: service_name.clone(),
        target_service_ids: target_service_ids.clone(),
        account_ids: account_ids.clone(),
        target_url: target_url.clone(),
        browser_build,
    };
    let discovery_request = ProfileDiscoveryRequest {
        selection: request.clone(),
        profile_ids: profile_ids.clone(),
        profile_names: profile_names.clone(),
        hostnames: hostnames.clone(),
        authentication_states: authentication_states.clone(),
        freshness_states: freshness_states.clone(),
        tags: tags.clone(),
        free_text: free_text.clone(),
    };
    let candidates = discover_service_profiles(service_state, &discovery_request);
    let selection = candidates.first();
    let selected_profile = selection
        .and_then(|selection| service_state.profiles.get(&selection.profile_id))
        .cloned();
    let readiness_id = readiness_profile_id
        .clone()
        .or_else(|| selection.map(|selection| selection.profile_id.clone()));
    let readiness_profile = readiness_id
        .as_deref()
        .and_then(|profile_id| service_state.profiles.get(profile_id));
    let target_readiness = readiness_profile
        .map(|profile| profile.target_readiness.clone())
        .unwrap_or_default();
    let target_readiness_count = target_readiness.len();
    let readiness = readiness_id.map(|profile_id| {
        json!({
            "profileId": profile_id,
            "targetReadiness": target_readiness,
            "count": target_readiness_count,
        })
    });
    let readiness_summary = readiness_summary(readiness.as_ref());
    let seeding_handoff =
        seeding_handoff_for_readiness(service_state, readiness.as_ref(), &readiness_summary);
    let allocations = service_profile_allocations(service_state);
    let ranked_profiles = candidates
        .iter()
        .enumerate()
        .filter_map(|(index, candidate)| {
            let profile = service_state.profiles.get(&candidate.profile_id)?.clone();
            let allocation = allocations
                .iter()
                .find(|allocation| allocation.profile_id == candidate.profile_id)
                .cloned();
            let has_manual_seed_requirement = profile.target_readiness.iter().any(|readiness| {
                readiness.manual_seeding_required
                    || readiness.state
                        == crate::native::service_model::ProfileReadinessState::NeedsManualSeeding
            });
            let has_conflicting_holder = allocation.as_ref().is_some_and(|allocation| {
                !allocation.conflict_session_ids.is_empty()
                    || !allocation.exclusive_holder_session_ids.is_empty()
            });
            let has_live_browser = allocation
                .as_ref()
                .is_some_and(|allocation| !allocation.browser_summaries.is_empty());
            let has_attachable_browser = allocation.as_ref().is_some_and(|allocation| {
                allocation
                    .browser_summaries
                    .iter()
                    .any(|browser| browser.has_cdp_endpoint)
            });
            let route_available = allocation.as_ref().is_some_and(|allocation| {
                allocation.browser_ids.iter().any(|browser_id| {
                    service_state
                        .browsers
                        .get(browser_id)
                        .is_some_and(|browser| !browser.view_streams.is_empty())
                })
            });
            let next_action = if has_conflicting_holder {
                "inspect_holder"
            } else if has_attachable_browser {
                "add_tab"
            } else if has_live_browser && route_available {
                "view"
            } else if has_manual_seed_requirement {
                "seed"
            } else {
                "launch"
            };
            let service_action = match next_action {
                "add_tab" => "tab_new",
                "view" => "remote_view_open",
                "seed" => "cdp_free_launch",
                "inspect_holder" => "diagnostics",
                _ => "navigate",
            };
            let recommended_url = target_url
                .clone()
                .or_else(|| profile.origins.first().cloned());
            let recommendation = json!({
                "action": next_action,
                "routeAvailable": route_available,
                "serviceRequest": {
                    "action": service_action,
                    "runtimeProfile": candidate.profile_id,
                    "profileId": candidate.profile_id,
                    "url": recommended_url,
                    "targetServiceIds": target_service_ids,
                    "accountIds": account_ids,
                    "serviceName": service_name,
                },
                "dashboardUrl": format!(
                    "/?profile-id={}&profile-action={}",
                    urlencoding::encode(&candidate.profile_id),
                    next_action
                ),
            });
            Some(json!({
                "rank": index + 1,
                "profileId": candidate.profile_id,
                "profile": profile,
                "profileSource": profile_source_value(service_state, &candidate.profile_id),
                "reason": candidate.reason,
                "matchedField": candidate.matched_field,
                "matchedIdentity": candidate.matched_identity,
                "allocation": allocation,
                "recommendation": recommendation,
            }))
        })
        .collect::<Vec<_>>();
    let selected_recommendation = ranked_profiles
        .first()
        .and_then(|candidate| candidate.get("recommendation"))
        .cloned();
    let status = if selection.is_some() {
        "matched"
    } else {
        "not_found"
    };

    Ok(json!({
        "schemaVersion": "service-profile-discovery.v1",
        "status": status,
        "query": {
            "serviceName": service_name,
            "targetServiceIds": target_service_ids,
            "accountIds": account_ids,
            "url": target_url,
            "readinessProfileId": readiness_profile_id,
            "browserBuild": browser_build,
            "profileIds": profile_ids,
            "profileNames": profile_names,
            "hostnames": hostnames,
            "authenticationStates": authentication_states,
            "freshnessStates": freshness_states,
            "tags": tags,
            "search": free_text,
        },
        "rankedProfiles": ranked_profiles,
        "selectedRecommendation": selected_recommendation,
        "selectedProfile": selected_profile.clone(),
        "selectedProfileSource": selection.map(|selection| {
            profile_source_value(service_state, &selection.profile_id)
        }),
        "selectedProfileMatch": selection.map(|selection| {
            json!({
                "profileId": selection.profile_id,
                "profile": selected_profile.clone(),
                "reason": selection.reason,
                "matchedField": selection.matched_field,
                "matchedIdentity": selection.matched_identity,
            })
        }),
        "readiness": readiness,
        "readinessSummary": readiness_summary,
        "seedingHandoff": seeding_handoff,
        "notFound": (selection.is_none()).then(|| json!({
            "code": "profile_not_found",
            "message": "No managed browser profile matched the requested identity.",
            "nextActions": [
                "Review ranked identity inputs and profile catalog metadata.",
                "Register or seed a dedicated profile before requesting launch.",
                "Use an access plan only after choosing an explicit profile."
            ]
        })),
    }))
}

fn profile_source_value(service_state: &ServiceState, profile_id: &str) -> Value {
    let source = service_state
        .profile_source(profile_id)
        .unwrap_or(ServiceEntitySource::PersistedState);
    json!({
        "id": profile_id,
        "source": source.as_str(),
        "overrideable": source.overrideable(),
        "precedence": ["config", "runtime_observed", "persisted_state"],
    })
}

fn service_profile_match_details(
    profile: &BrowserProfile,
    request: &ProfileSelectionRequest,
    reason: ProfileSelectionReason,
) -> (Option<&'static str>, Option<String>) {
    match reason {
        ProfileSelectionReason::AuthenticatedTarget => (
            Some("authenticatedServiceIds"),
            first_matching_identity(
                &request.target_service_ids,
                &profile.authenticated_service_ids,
            ),
        ),
        ProfileSelectionReason::AccountMatch => (
            Some("accountIds"),
            first_matching_identity(&request.account_ids, &profile.account_ids),
        ),
        ProfileSelectionReason::TargetMatch => (
            Some("targetServiceIds"),
            first_matching_identity(&request.target_service_ids, &profile.target_service_ids),
        ),
        ProfileSelectionReason::ServiceAllowList => (
            Some("sharedServiceIds"),
            request
                .service_name
                .as_ref()
                .filter(|service_name| {
                    profile
                        .shared_service_ids
                        .iter()
                        .any(|allowed| allowed == *service_name)
                })
                .cloned(),
        ),
        ProfileSelectionReason::BrowserBuildDefault => (
            Some("browserBuild"),
            request.browser_build.map(|browser_build| {
                serde_json::to_value(browser_build)
                    .ok()
                    .and_then(|value| value.as_str().map(ToString::to_string))
                    .unwrap_or_default()
            }),
        ),
        ProfileSelectionReason::ExplicitProfile => (None, None),
        ProfileSelectionReason::ExistingOwner => {
            (Some("runtimeOwnerRegistry"), Some(profile.id.clone()))
        }
    }
}

fn first_matching_identity(requested: &[String], candidates: &[String]) -> Option<String> {
    requested
        .iter()
        .find(|requested| candidates.iter().any(|candidate| candidate == *requested))
        .cloned()
}

fn append_identity_values(target_service_ids: &mut Vec<String>, value: &str) {
    for item in value.split(',') {
        if let Some(item) = non_empty(item.to_string()) {
            target_service_ids.push(item);
        }
    }
}

fn identity_values(value: &str) -> Vec<String> {
    let mut values = Vec::new();
    append_identity_values(&mut values, value);
    values.sort();
    values.dedup();
    values
}

fn key_to_camel_case(key: &str) -> &str {
    match key {
        "targetServiceId" | "target_service_id" | "target-service-id" => "targetServiceId",
        "targetService" | "target_service" | "target-service" => "targetService",
        "targetServiceIds" | "target_service_ids" | "target-service-ids" => "targetServiceIds",
        "targetServices" | "target_services" | "target-services" => "targetServices",
        "siteId" | "site_id" | "site-id" => "siteId",
        "siteIds" | "site_ids" | "site-ids" => "siteIds",
        "loginId" | "login_id" | "login-id" => "loginId",
        "loginIds" | "login_ids" | "login-ids" => "loginIds",
        "displayAllocationId" | "display_allocation_id" | "display-allocation-id" => {
            "displayAllocationId"
        }
        "routeId" | "route_id" | "route-id" => "routeId",
        "remoteViewRouteId" | "remote_view_route_id" | "remote-view-route-id" => {
            "remoteViewRouteId"
        }
        "routePoolEntryId" | "route_pool_entry_id" | "route-pool-entry-id" => "routePoolEntryId",
        "browserId" | "browser_id" | "browser-id" => "browserId",
        "sessionName" | "session_name" | "session-name" => "sessionName",
        "streamId" | "stream_id" | "stream-id" => "streamId",
        "viewStreamProvider" | "view_stream_provider" | "view-stream-provider" => {
            "viewStreamProvider"
        }
        "providerMode" | "provider_mode" | "provider-mode" => "providerMode",
        "frameUrl" | "frame_url" | "frame-url" => "frameUrl",
        "externalUrl" | "external_url" | "external-url" => "externalUrl",
        "connectionId" | "connection_id" | "connection-id" => "connectionId",
        "connectionName" | "connection_name" | "connection-name" => "connectionName",
        "routeDescriptor" | "route_descriptor" | "route-descriptor" => "routeDescriptor",
        "routePoolEntry" | "route_pool_entry" | "route-pool-entry" => "routePoolEntry",
        "routePool" | "route_pool" | "route-pool" => "routePool",
        _ => key,
    }
}

fn parse_browser_build(value: &str) -> Result<Option<BrowserBuild>, String> {
    let Some(value) = non_empty(value.to_string()) else {
        return Ok(None);
    };
    BrowserBuild::parse_label(&value)
        .map(Some)
        .ok_or_else(|| format!("Unknown browserBuild value: {}", value))
}

fn browser_build_for_profile_lookup(
    service_state: &ServiceState,
    target_service_ids: &[String],
) -> Option<BrowserBuild> {
    for target_service_id in target_service_ids {
        if let Some(browser_build) = service_state
            .site_policies
            .get(target_service_id)
            .and_then(|policy| policy.browser_build)
        {
            return Some(browser_build);
        }
    }
    service_state.default_browser_build
}

fn non_empty(value: String) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn readiness_summary(readiness: Option<&Value>) -> Value {
    let manual_rows = readiness
        .and_then(|readiness| readiness["targetReadiness"].as_array())
        .map(|rows| {
            rows.iter()
                .filter(|row| {
                    row["state"] == "needs_manual_seeding"
                        || row["manualSeedingRequired"].as_bool() == Some(true)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let target_service_ids = manual_rows
        .iter()
        .filter_map(|row| row["targetServiceId"].as_str())
        .collect::<Vec<_>>();
    let mut recommended_actions = manual_rows
        .iter()
        .filter_map(|row| row["recommendedAction"].as_str())
        .filter(|action| !action.is_empty())
        .collect::<Vec<_>>();
    recommended_actions.sort();
    recommended_actions.dedup();

    json!({
        "needsManualSeeding": manual_rows.iter().any(|row| row["state"] == "needs_manual_seeding"),
        "manualSeedingRequired": !manual_rows.is_empty(),
        "targetServiceIds": target_service_ids,
        "recommendedActions": recommended_actions,
    })
}

fn seeding_handoff_for_readiness(
    service_state: &ServiceState,
    readiness: Option<&Value>,
    readiness_summary: &Value,
) -> Value {
    if readiness_summary["manualSeedingRequired"].as_bool() != Some(true) {
        return Value::Null;
    }
    let Some(profile_id) = readiness.and_then(|readiness| readiness["profileId"].as_str()) else {
        return Value::Null;
    };
    let target_service_id = readiness_summary["targetServiceIds"]
        .as_array()
        .and_then(|targets| targets.iter().find_map(|target| target.as_str()));

    service_profile_seeding_handoff(service_state, profile_id, target_service_id)
        .unwrap_or(Value::Null)
}

fn service_site_policy_id(path: &str) -> Option<&str> {
    path.strip_prefix("/api/service/site-policies/")
        .filter(|id| !id.is_empty() && !id.contains('/'))
}

fn service_profile_id(path: &str) -> Option<&str> {
    path.strip_prefix("/api/service/profiles/")
        .filter(|id| !id.is_empty() && !id.contains('/'))
}

fn service_profile_allocation_id(path: &str) -> Option<&str> {
    path.strip_prefix("/api/service/profiles/")
        .and_then(|suffix| suffix.strip_suffix("/allocation"))
        .filter(|id| !id.is_empty() && !id.contains('/'))
}

fn service_profile_readiness_id(path: &str) -> Option<&str> {
    path.strip_prefix("/api/service/profiles/")
        .and_then(|suffix| suffix.strip_suffix("/readiness"))
        .filter(|id| !id.is_empty() && !id.contains('/'))
}

fn service_profile_diagnosis_id(path: &str) -> Option<&str> {
    let (prefix, suffix) = SERVICE_PROFILE_DIAGNOSIS_HTTP_ROUTE.split_once("<id>")?;
    path.strip_prefix(prefix)
        .and_then(|profile_id| profile_id.strip_suffix(suffix))
        .filter(|id| !id.is_empty() && !id.contains('/'))
}

fn service_profile_repair_route(path: &str) -> Option<(&str, &str)> {
    for (template, operation) in [
        (SERVICE_PROFILE_REPAIR_PLAN_HTTP_ROUTE, "plan"),
        (SERVICE_PROFILE_REPAIR_APPLY_HTTP_ROUTE, "apply"),
    ] {
        let (prefix, suffix) = template.split_once("<id>")?;
        if let Some(profile_id) = path
            .strip_prefix(prefix)
            .and_then(|profile_id| profile_id.strip_suffix(suffix))
            .filter(|profile_id| !profile_id.is_empty() && !profile_id.contains('/'))
        {
            return Some((profile_id, operation));
        }
    }
    None
}

fn service_profile_reset_route(path: &str) -> Option<(&str, &str)> {
    for (template, operation) in [
        (SERVICE_PROFILE_RESET_PLAN_HTTP_ROUTE, "plan"),
        (SERVICE_PROFILE_RESET_APPLY_HTTP_ROUTE, "apply"),
    ] {
        let (prefix, suffix) = template.split_once("<id>")?;
        if let Some(profile_id) = path
            .strip_prefix(prefix)
            .and_then(|profile_id| profile_id.strip_suffix(suffix))
            .filter(|profile_id| !profile_id.is_empty() && !profile_id.contains('/'))
        {
            return Some((profile_id, operation));
        }
    }
    None
}

fn service_profile_seeding_handoff_id(path: &str) -> Option<&str> {
    path.strip_prefix("/api/service/profiles/")
        .and_then(|suffix| suffix.strip_suffix("/seeding-handoff"))
        .filter(|id| !id.is_empty() && !id.contains('/'))
}

fn service_profile_freshness_id(path: &str) -> Option<&str> {
    path.strip_prefix("/api/service/profiles/")
        .and_then(|suffix| suffix.strip_suffix("/freshness"))
        .filter(|id| !id.is_empty() && !id.contains('/'))
}

fn service_profile_lease_read_route(path: &str) -> Option<(&str, bool)> {
    let suffix = path.strip_prefix("/api/service/profile-leases/")?;
    if suffix.is_empty() || suffix == "doctor" {
        return None;
    }
    if let Some(id) = suffix.strip_suffix("/explain") {
        return (!id.is_empty() && !id.contains('/')).then_some((id, true));
    }
    (!suffix.contains('/')).then_some((suffix, false))
}

fn service_profile_lease_mutation_route(path: &str) -> Option<(&str, &str)> {
    let suffix = path.strip_prefix("/api/service/profile-leases/")?;
    for (route_suffix, operation) in [
        ("/reconcile/plan", "reconcile_plan"),
        ("/reconcile/apply", "reconcile_apply"),
        ("/recover/plan", "recover_plan"),
        ("/recover/apply", "recover_apply"),
    ] {
        if let Some(id) = suffix.strip_suffix(route_suffix) {
            return (!id.is_empty() && !id.contains('/')).then_some((id, operation));
        }
    }
    let (id, operation) = suffix.rsplit_once('/')?;
    (!id.is_empty() && !id.contains('/') && matches!(operation, "rejoin" | "renew" | "release"))
        .then_some((id, operation))
}

fn service_profile_recovery_status_id(path: &str) -> Option<&str> {
    path.strip_prefix("/api/service/recovery/")
        .filter(|id| !id.is_empty() && !id.contains('/') && !matches!(*id, "plan" | "apply"))
}

fn profile_capability_bearer(headers: &[(String, String)]) -> Result<String, String> {
    let authorization = headers
        .iter()
        .find(|(name, _)| name == "authorization")
        .map(|(_, value)| value.as_str())
        .ok_or_else(|| "profile_capability_authorization_required".to_string())?;
    let capability = authorization
        .strip_prefix("Bearer ")
        .or_else(|| authorization.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "profile_capability_bearer_invalid".to_string())?;
    Ok(capability.to_string())
}

fn optional_profile_capability_authority(
    headers: &[(String, String)],
    service_state: &ServiceState,
) -> Result<Option<AuthenticatedServicePrincipal>, String> {
    let Some(authorization) = headers
        .iter()
        .find(|(name, _)| name == "authorization")
        .map(|(_, value)| value.as_str())
    else {
        return Ok(None);
    };
    if !authorization.starts_with("Bearer ") && !authorization.starts_with("bearer ") {
        return Ok(None);
    }
    let capability = profile_capability_bearer(headers)?;
    service_state
        .authenticate_profile_capability(capability.as_str(), None)
        .map(Some)
        .map_err(|error| {
            format!(
                "profile_capability_authentication_failed:{}",
                error.code.as_str()
            )
        })
}

fn service_session_id(path: &str) -> Option<&str> {
    path.strip_prefix("/api/service/sessions/")
        .filter(|id| !id.is_empty() && !id.contains('/'))
}

fn service_provider_id(path: &str) -> Option<&str> {
    path.strip_prefix("/api/service/providers/")
        .filter(|id| !id.is_empty() && !id.contains('/'))
}

fn service_monitor_id(path: &str) -> Option<&str> {
    path.strip_prefix("/api/service/monitors/")
        .filter(|id| !id.is_empty() && !id.contains('/') && *id != "run-due")
}

fn service_browser_capability_registry_record_id(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix("/api/service/browser-capability-registry/")?;
    let (collection, id) = rest.split_once('/')?;
    (!collection.is_empty() && !collection.contains('/') && !id.is_empty() && !id.contains('/'))
        .then_some((collection, id))
}

fn service_monitor_action_id<'a>(path: &'a str, suffix: &str) -> Option<&'a str> {
    path.strip_prefix("/api/service/monitors/")
        .and_then(|rest| rest.strip_suffix(suffix))
        .filter(|id| !id.is_empty() && !id.contains('/'))
}

fn service_job_cancel_id(path: &str) -> Option<&str> {
    path.strip_prefix("/api/service/jobs/")
        .and_then(|rest| rest.strip_suffix("/cancel"))
        .filter(|id| !id.is_empty())
}

fn service_browser_retry_id(path: &str) -> Option<&str> {
    path.strip_prefix("/api/service/browsers/")
        .and_then(|rest| rest.strip_suffix("/retry"))
        .filter(|id| !id.is_empty())
}

fn service_incident_action_id<'a>(path: &'a str, suffix: &str) -> Option<&'a str> {
    path.strip_prefix("/api/service/incidents/")
        .and_then(|rest| rest.strip_suffix(suffix))
        .filter(|id| !id.is_empty())
}

fn decode_path_segment(value: &str, label: &str) -> Result<String, String> {
    urlencoding::decode(value)
        .map(|decoded| decoded.into_owned())
        .map_err(|err| format!("Invalid encoded {}: {}", label, err))
}

fn service_job_cancel_command(job_id: &str) -> Value {
    json!({
        "action": "service_job_cancel",
        "jobId": job_id,
    })
}

fn service_profile_upsert_command(profile_id: &str, body: &str) -> Result<Value, String> {
    let profile = parse_service_config_body(body, "profile")?;
    Ok(json!({
        "id": format!("http-service-profile-upsert-{}", uuid::Uuid::new_v4()),
        "action": "service_profile_upsert",
        "profileId": profile_id,
        "profile": profile,
    }))
}

fn service_profile_freshness_command(profile_id: &str, body: &str) -> Result<Value, String> {
    let freshness = parse_service_config_body(body, "profile freshness")?;
    Ok(json!({
        "id": format!("http-service-profile-freshness-{}", uuid::Uuid::new_v4()),
        "action": "service_profile_freshness_update",
        "profileId": profile_id,
        "freshness": freshness,
    }))
}

fn service_profile_lease_mutation_command(
    lease_id: &str,
    operation: &str,
    body: &str,
    profile_capability: String,
) -> Result<Value, String> {
    let input = parse_service_config_body(body, "profile lease mutation")?;
    let lease_revision = input
        .get("leaseRevision")
        .and_then(Value::as_str)
        .map(str::trim);
    if !matches!(operation, "reconcile_apply" | "recover_apply")
        && lease_revision.is_none_or(str::is_empty)
    {
        return Err("profile_lease_revision_required".to_string());
    }
    let mut command = json!({
        "id": format!("http-service-profile-lease-{operation}-{}", uuid::Uuid::new_v4()),
        "action": format!("service_profile_lease_{operation}"),
        "leaseId": lease_id,
        "profileCapability": profile_capability,
    });
    if let Some(lease_revision) = lease_revision.filter(|value| !value.is_empty()) {
        command["leaseRevision"] = json!(lease_revision);
    }
    for field in [
        "expiresAt",
        "idempotencyKey",
        "plan",
        "serviceName",
        "agentName",
        "taskName",
    ] {
        if let Some(value) = input.get(field) {
            command[field] = value.clone();
        }
    }
    if matches!(operation, "renew" | "reconcile_plan")
        && command
            .get("expiresAt")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_none_or(str::is_empty)
    {
        return Err("profile_lease_expires_at_required".to_string());
    }
    if matches!(operation, "reconcile_apply" | "recover_apply")
        && !command.get("plan").is_some_and(Value::is_object)
    {
        return Err("profile_lease_plan_required".to_string());
    }
    Ok(command)
}

fn service_profile_recovery_http_command(
    operation: &str,
    body: &str,
    profile_capability: String,
) -> Result<(Value, Option<String>), String> {
    let input = parse_service_config_body(body, "profile recovery")?;
    let action = match operation {
        "acquire" => "service_profile_acquire",
        "plan" => "service_profile_recovery_plan",
        "apply" => "service_profile_recovery_apply",
        _ => return Err("profile_recovery_operation_invalid".to_string()),
    };
    let mut command = json!({
        "id": format!("http-service-profile-recovery-{operation}-{}", uuid::Uuid::new_v4()),
        "action": action,
        "profileCapability": profile_capability,
    });
    for field in [
        "profileId",
        "expiresAt",
        "idempotencyKey",
        "targetServiceIds",
        "plan",
        "serviceName",
        "agentName",
        "taskName",
        "automaticRecovery",
    ] {
        if let Some(value) = input.get(field) {
            command[field] = value.clone();
        }
    }
    if operation == "plan" && !command.get("profileId").is_some_and(Value::is_string) {
        return Err("profile_recovery_plan_profile_required".to_string());
    }
    if operation == "acquire" && !command.get("profileId").is_some_and(Value::is_string) {
        return Err("profile_acquisition_profile_required".to_string());
    }
    if operation == "apply" && !command.get("plan").is_some_and(Value::is_object) {
        return Err("profile_recovery_plan_required".to_string());
    }
    let relay_session = command
        .get("plan")
        .and_then(|plan| plan.get("identities"))
        .and_then(|identities| identities.get("daemonSessionRoute"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|route| !route.is_empty())
        .map(str::to_string);
    if operation == "apply" && relay_session.is_none() {
        return Err("profile_recovery_plan_daemon_route_required".to_string());
    }
    Ok((command, relay_session))
}

fn service_profile_reset_http_command(
    profile_id: &str,
    operation: &str,
    input: &Value,
    profile_capability: String,
) -> Result<Value, String> {
    if input
        .get("profileId")
        .and_then(Value::as_str)
        .is_some_and(|body_profile_id| body_profile_id != profile_id)
    {
        return Err("profile_reset_profile_mismatch".to_string());
    }
    let action = match operation {
        "plan" => "service_profile_reset_plan",
        "apply" => "service_profile_reset_apply",
        _ => return Err("profile_reset_operation_invalid".to_string()),
    };
    let mut command = json!({
        "id": format!("http-service-profile-reset-{operation}-{}", uuid::Uuid::new_v4()),
        "action": action,
        "profileId": profile_id,
        "profileCapability": profile_capability,
    });
    for field in [
        "scope",
        "targetServiceId",
        "expiresAt",
        "idempotencyKey",
        "plan",
    ] {
        if let Some(value) = input.get(field) {
            command[field] = value.clone();
        }
    }
    if operation == "plan" && !command.get("scope").is_some_and(Value::is_string) {
        return Err("profile_reset_scope_required".to_string());
    }
    if operation == "apply" && !command.get("plan").is_some_and(Value::is_object) {
        return Err("profile_reset_plan_required".to_string());
    }
    Ok(command)
}

fn service_profile_seeding_handoff_update_command(
    profile_id: &str,
    body: &str,
) -> Result<Value, String> {
    let handoff = parse_service_config_body(body, "profile seeding handoff")?;
    Ok(json!({
        "id": format!("http-service-profile-seeding-handoff-{}", uuid::Uuid::new_v4()),
        "action": "service_profile_seeding_handoff_update",
        "profileId": profile_id,
        "handoff": handoff,
    }))
}

fn service_profile_delete_command(profile_id: &str) -> Value {
    json!({
        "id": format!("http-service-profile-delete-{}", uuid::Uuid::new_v4()),
        "action": "service_profile_delete",
        "profileId": profile_id,
    })
}

fn service_session_upsert_command(session_id: &str, body: &str) -> Result<Value, String> {
    let session = parse_service_config_body(body, "session")?;
    Ok(json!({
        "id": format!("http-service-session-upsert-{}", uuid::Uuid::new_v4()),
        "action": "service_session_upsert",
        "sessionId": session_id,
        "session": session,
    }))
}

fn service_session_delete_command(session_id: &str) -> Value {
    json!({
        "id": format!("http-service-session-delete-{}", uuid::Uuid::new_v4()),
        "action": "service_session_delete",
        "sessionId": session_id,
    })
}

fn service_site_policy_upsert_command(site_policy_id: &str, body: &str) -> Result<Value, String> {
    let site_policy = parse_service_config_body(body, "site policy")?;
    Ok(json!({
        "id": format!("http-service-site-policy-upsert-{}", uuid::Uuid::new_v4()),
        "action": "service_site_policy_upsert",
        "sitePolicyId": site_policy_id,
        "sitePolicy": site_policy,
    }))
}

fn service_site_policy_delete_command(site_policy_id: &str) -> Value {
    json!({
        "id": format!("http-service-site-policy-delete-{}", uuid::Uuid::new_v4()),
        "action": "service_site_policy_delete",
        "sitePolicyId": site_policy_id,
    })
}

fn service_provider_upsert_command(provider_id: &str, body: &str) -> Result<Value, String> {
    let provider = parse_service_config_body(body, "provider")?;
    Ok(json!({
        "id": format!("http-service-provider-upsert-{}", uuid::Uuid::new_v4()),
        "action": "service_provider_upsert",
        "providerId": provider_id,
        "provider": provider,
    }))
}

fn service_monitor_upsert_command(monitor_id: &str, body: &str) -> Result<Value, String> {
    let monitor = parse_service_config_body(body, "monitor")?;
    Ok(json!({
        "id": format!("http-service-monitor-upsert-{}", uuid::Uuid::new_v4()),
        "action": "service_monitor_upsert",
        "monitorId": monitor_id,
        "monitor": monitor,
    }))
}

fn service_browser_capability_registry_upsert_command(
    collection: &str,
    record_id: &str,
    body: &str,
) -> Result<Value, String> {
    let record = parse_service_config_body(body, "browser capability registry record")?;
    Ok(json!({
        "id": format!("http-service-browser-capability-registry-upsert-{}", uuid::Uuid::new_v4()),
        "action": "service_browser_capability_registry_upsert",
        "collection": collection,
        "recordId": record_id,
        "record": record,
    }))
}

fn service_monitor_delete_command(monitor_id: &str) -> Value {
    json!({
        "id": format!("http-service-monitor-delete-{}", uuid::Uuid::new_v4()),
        "action": "service_monitor_delete",
        "monitorId": monitor_id,
    })
}

fn service_monitors_run_due_command() -> Value {
    json!({
        "id": format!("http-service-monitors-run-due-{}", uuid::Uuid::new_v4()),
        "action": "service_monitors_run_due",
    })
}

fn service_monitor_state_command(monitor_id: &str, action: &str) -> Value {
    json!({
        "id": format!("http-{action}-{}", uuid::Uuid::new_v4()),
        "action": action,
        "monitorId": monitor_id,
    })
}

fn service_monitor_triage_command(monitor_id: &str, query: Option<&str>) -> Value {
    let mut cmd = json!({
        "id": format!("http-service-monitor-triage-{}", uuid::Uuid::new_v4()),
        "action": "service_monitor_triage",
        "monitorId": monitor_id,
    });

    for (key, value) in query_params(query) {
        match key.as_str() {
            "by" => cmd["by"] = json!(value),
            "note" => cmd["note"] = json!(value),
            "serviceName" | "service_name" | "service-name" => {
                cmd["serviceName"] = json!(value);
            }
            "agentName" | "agent_name" | "agent-name" => {
                cmd["agentName"] = json!(value);
            }
            "taskName" | "task_name" | "task-name" => {
                cmd["taskName"] = json!(value);
            }
            "" => {}
            _ => {}
        }
    }

    cmd
}

fn service_provider_delete_command(provider_id: &str) -> Value {
    json!({
        "id": format!("http-service-provider-delete-{}", uuid::Uuid::new_v4()),
        "action": "service_provider_delete",
        "providerId": provider_id,
    })
}

fn parse_service_config_body(body: &str, label: &str) -> Result<Value, String> {
    serde_json::from_str::<Value>(body).map_err(|err| format!("Invalid {label} JSON: {err}"))
}

fn service_browser_retry_command(browser_id: &str, query: Option<&str>) -> Value {
    let mut cmd = json!({
        "action": "service_browser_retry",
        "browserId": browser_id,
    });

    for (key, value) in query_params(query) {
        match key.as_str() {
            "by" => cmd["by"] = json!(value),
            "note" => cmd["note"] = json!(value),
            "serviceName" | "service_name" | "service-name" => {
                cmd["serviceName"] = json!(value);
            }
            "agentName" | "agent_name" | "agent-name" => {
                cmd["agentName"] = json!(value);
            }
            "taskName" | "task_name" | "task-name" => {
                cmd["taskName"] = json!(value);
            }
            "" => {}
            _ => {}
        }
    }

    cmd
}

fn service_incident_mutation_command(
    action: &str,
    incident_id: &str,
    query: Option<&str>,
) -> Value {
    let mut cmd = json!({
        "action": action,
        "incidentId": incident_id,
    });

    for (key, value) in query_params(query) {
        match key.as_str() {
            "by" => cmd["by"] = json!(value),
            "note" => cmd["note"] = json!(value),
            "" => {}
            _ => {}
        }
    }

    cmd
}

fn service_incident_activity_command(incident_id: &str) -> Value {
    json!({
        "action": "service_incident_activity",
        "incidentId": incident_id,
        "serviceState": load_service_state_snapshot(),
    })
}

fn service_trace_command(query: Option<&str>) -> Result<Value, String> {
    let mut cmd = json!({
        "action": "service_trace",
        "serviceState": load_service_state_snapshot(),
    });

    for (key, value) in query_params(query) {
        match key.as_str() {
            "limit" => {
                let limit = value
                    .parse::<usize>()
                    .map_err(|_| format!("Invalid limit value: {}", value))?;
                cmd["limit"] = json!(limit);
            }
            "browserId" | "browser_id" | "browser-id" => {
                cmd["browserId"] = json!(value);
            }
            "profileId" | "profile_id" | "profile-id" => {
                cmd["profileId"] = json!(value);
            }
            "sessionId" | "session_id" | "session-id" => {
                cmd["sessionId"] = json!(value);
            }
            "serviceName" | "service_name" | "service-name" => {
                cmd["serviceName"] = json!(value);
            }
            "agentName" | "agent_name" | "agent-name" => {
                cmd["agentName"] = json!(value);
            }
            "taskName" | "task_name" | "task-name" => {
                cmd["taskName"] = json!(value);
            }
            "since" => {
                cmd["since"] = json!(value);
            }
            "" => {}
            _ => return Err(format!("Unknown service trace query parameter: {}", key)),
        }
    }

    Ok(cmd)
}

fn service_events_command(query: Option<&str>) -> Result<Value, String> {
    let mut cmd = json!({
        "action": "service_events",
        "serviceState": load_service_state_snapshot(),
    });

    for (key, value) in query_params(query) {
        match key.as_str() {
            "limit" => {
                let limit = value
                    .parse::<usize>()
                    .map_err(|_| format!("Invalid limit value: {}", value))?;
                cmd["limit"] = json!(limit);
            }
            "kind" => match value.as_str() {
                "reconciliation"
                | "browser_launch_recorded"
                | "browser_health_changed"
                | "browser_recovery_started"
                | "browser_recovery_override"
                | "tab_lifecycle_changed"
                | "profile_lease_wait_started"
                | "profile_lease_wait_ended"
                | "viewer_takeover_requested"
                | "reconciliation_error"
                | "incident_acknowledged"
                | "incident_resolved" => {
                    cmd["kind"] = json!(value);
                }
                _ => return Err(format!("Invalid kind value: {}", value)),
            },
            "browserId" | "browser_id" | "browser-id" => {
                cmd["browserId"] = json!(value);
            }
            "profileId" | "profile_id" | "profile-id" => {
                cmd["profileId"] = json!(value);
            }
            "sessionId" | "session_id" | "session-id" => {
                cmd["sessionId"] = json!(value);
            }
            "serviceName" | "service_name" | "service-name" => {
                cmd["serviceName"] = json!(value);
            }
            "agentName" | "agent_name" | "agent-name" => {
                cmd["agentName"] = json!(value);
            }
            "taskName" | "task_name" | "task-name" => {
                cmd["taskName"] = json!(value);
            }
            "since" => {
                cmd["since"] = json!(value);
            }
            "" => {}
            _ => return Err(format!("Unknown service events query parameter: {}", key)),
        }
    }

    Ok(cmd)
}

fn service_incidents_command(query: Option<&str>) -> Result<Value, String> {
    let mut cmd = json!({
        "action": "service_incidents",
        "serviceState": load_service_state_snapshot(),
    });

    for (key, value) in query_params(query) {
        match key.as_str() {
            "summary" => {
                cmd["summary"] = json!(parse_query_bool("summary", &value)?);
            }
            "remedies" | "remediesOnly" | "remedies_only" | "remedies-only" => {
                let enabled = parse_query_bool(&key, &value)?;
                cmd["remediesOnly"] = json!(enabled);
                if enabled {
                    cmd["summary"] = json!(true);
                    cmd["state"] = json!("active");
                }
            }
            "limit" => {
                let limit = value
                    .parse::<usize>()
                    .map_err(|_| format!("Invalid limit value: {}", value))?;
                cmd["limit"] = json!(limit);
            }
            "id" | "incidentId" | "incident_id" | "incident-id" => {
                cmd["incidentId"] = json!(value);
            }
            "state" => match value.as_str() {
                "active" | "recovered" | "service" => {
                    cmd["state"] = json!(value);
                }
                _ => return Err(format!("Invalid state value: {}", value)),
            },
            "severity" => match value.as_str() {
                "info" | "warning" | "error" | "critical" => {
                    cmd["severity"] = json!(value);
                }
                _ => return Err(format!("Invalid severity value: {}", value)),
            },
            "escalation" => match value.as_str() {
                "none"
                | "browser_degraded"
                | "browser_recovery"
                | "job_attention"
                | "monitor_attention"
                | "service_triage"
                | "os_degraded_possible" => {
                    cmd["escalation"] = json!(value);
                }
                _ => return Err(format!("Invalid escalation value: {}", value)),
            },
            "handlingState" | "handling_state" | "handling-state" => match value.as_str() {
                "unacknowledged" | "acknowledged" | "resolved" => {
                    cmd["handlingState"] = json!(value);
                }
                _ => return Err(format!("Invalid handlingState value: {}", value)),
            },
            "kind" => match value.as_str() {
                "browser_health_changed"
                | "reconciliation_error"
                | "service_job_timeout"
                | "service_job_cancelled" => {
                    cmd["kind"] = json!(value);
                }
                _ => return Err(format!("Invalid kind value: {}", value)),
            },
            "browserId" | "browser_id" | "browser-id" => {
                cmd["browserId"] = json!(value);
            }
            "profileId" | "profile_id" | "profile-id" => {
                cmd["profileId"] = json!(value);
            }
            "sessionId" | "session_id" | "session-id" => {
                cmd["sessionId"] = json!(value);
            }
            "serviceName" | "service_name" | "service-name" => {
                cmd["serviceName"] = json!(value);
            }
            "agentName" | "agent_name" | "agent-name" => {
                cmd["agentName"] = json!(value);
            }
            "taskName" | "task_name" | "task-name" => {
                cmd["taskName"] = json!(value);
            }
            "since" => {
                cmd["since"] = json!(value);
            }
            "" => {}
            _ => {
                return Err(format!(
                    "Unknown service incidents query parameter: {}",
                    key
                ))
            }
        }
    }

    Ok(cmd)
}

fn service_remedies_apply_command(query: Option<&str>) -> Result<Value, String> {
    let mut cmd = json!({
        "action": "service_remedies_apply",
        "escalation": "monitor_attention",
    });

    for (key, value) in query_params(query) {
        match key.as_str() {
            "escalation" => match value.as_str() {
                "browser_degraded" | "monitor_attention" | "os_degraded_possible" => {
                    cmd["escalation"] = json!(value)
                }
                _ => return Err(format!("Invalid escalation value: {}", value)),
            },
            "by" => cmd["by"] = json!(value),
            "note" => cmd["note"] = json!(value),
            "serviceName" | "service_name" | "service-name" => {
                cmd["serviceName"] = json!(value);
            }
            "agentName" | "agent_name" | "agent-name" => {
                cmd["agentName"] = json!(value);
            }
            "taskName" | "task_name" | "task-name" => {
                cmd["taskName"] = json!(value);
            }
            "" => {}
            _ => {
                return Err(format!(
                    "Unknown service remedies apply query parameter: {}",
                    key
                ))
            }
        }
    }

    Ok(cmd)
}

fn service_jobs_command(query: Option<&str>) -> Result<Value, String> {
    let mut cmd = json!({
        "action": "service_jobs",
        "serviceState": load_service_state_snapshot(),
    });

    for (key, value) in query_params(query) {
        match key.as_str() {
            "limit" => {
                let limit = value
                    .parse::<usize>()
                    .map_err(|_| format!("Invalid limit value: {}", value))?;
                cmd["limit"] = json!(limit);
            }
            "id" | "jobId" | "job_id" | "job-id" => {
                cmd["jobId"] = json!(value);
            }
            "state" => match value.as_str() {
                "queued"
                | "waiting_profile_lease"
                | "running"
                | "succeeded"
                | "failed"
                | "cancelled"
                | "timed_out" => {
                    cmd["state"] = json!(value);
                }
                _ => return Err(format!("Invalid state value: {}", value)),
            },
            "action" | "jobAction" | "job_action" | "job-action" => {
                cmd["jobAction"] = json!(value);
            }
            "profileId" | "profile_id" | "profile-id" => {
                cmd["profileId"] = json!(value);
            }
            "sessionId" | "session_id" | "session-id" => {
                cmd["sessionId"] = json!(value);
            }
            "serviceName" | "service_name" | "service-name" => {
                cmd["serviceName"] = json!(value);
            }
            "agentName" | "agent_name" | "agent-name" => {
                cmd["agentName"] = json!(value);
            }
            "taskName" | "task_name" | "task-name" => {
                cmd["taskName"] = json!(value);
            }
            "since" => {
                cmd["since"] = json!(value);
            }
            "" => {}
            _ => return Err(format!("Unknown service jobs query parameter: {}", key)),
        }
    }

    Ok(cmd)
}

fn query_params(query: Option<&str>) -> Vec<(String, String)> {
    query
        .map(|query| {
            url::form_urlencoded::parse(query.as_bytes())
                .into_owned()
                .collect()
        })
        .unwrap_or_default()
}

fn load_service_state_snapshot() -> Value {
    let args = vec!["service".to_string(), "status".to_string()];
    serde_json::to_value(parse_flags(&args).service_state).unwrap_or_else(|_| json!({}))
}

pub(super) fn checked_service_state() -> Result<ServiceState, String> {
    let args = vec!["service".to_string(), "status".to_string()];
    let flags = parse_flags(&args);
    if let Some(error) = flags.service_state_error {
        return Err(crate::service_recovery::mark_read_failure(error));
    }
    let mut state = flags.service_state;
    state.refresh_profile_readiness();
    Ok(state)
}

pub(super) fn load_service_state() -> ServiceState {
    let args = vec!["service".to_string(), "status".to_string()];
    let mut service_state = parse_flags(&args).service_state;
    service_state.refresh_profile_readiness();
    service_state
}

pub(super) fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|p| p + 4)
        .or_else(|| buf.windows(2).position(|w| w == b"\n\n").map(|p| p + 2))
}

fn parse_content_length_bytes(headers: &[u8]) -> Option<usize> {
    let header_str = std::str::from_utf8(headers).ok()?;
    for line in header_str.lines() {
        if line.len() > 16 && line[..16].eq_ignore_ascii_case("content-length: ") {
            return line[16..].trim().parse().ok();
        }
    }
    None
}

const MAX_BODY_SIZE: usize = 10 * 1024 * 1024;

async fn read_full_body(stream: &mut tokio::net::TcpStream, peeked: &[u8]) -> Option<String> {
    let body_offset = find_header_end(peeked)?;
    let content_length = parse_content_length_bytes(&peeked[..body_offset])?;
    if content_length == 0 {
        return Some(String::new());
    }
    if content_length > MAX_BODY_SIZE {
        return None;
    }

    let peeked_body = &peeked[body_offset..];
    let peeked_body_len = peeked_body.len().min(content_length);

    let mut body = Vec::with_capacity(content_length);
    body.extend_from_slice(&peeked_body[..peeked_body_len]);

    let remaining = content_length - peeked_body_len;
    if remaining > 0 {
        let mut rest = vec![0u8; remaining];
        if stream.read_exact(&mut rest).await.is_err() {
            return String::from_utf8(body).ok();
        }
        body.extend_from_slice(&rest);
    }

    String::from_utf8(body).ok()
}

pub(super) async fn relay_command_to_daemon(
    session_name: &str,
    body: &str,
) -> Result<String, String> {
    let mut cmd: Value = serde_json::from_str(body).map_err(|e| format!("Invalid JSON: {}", e))?;

    if cmd.get("id").is_none() {
        let id = format!(
            "dash-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
        );
        cmd["id"] = json!(id);
    }

    let authenticated_cmd = attach_daemon_auth_token(&cmd, session_name)?;
    let mut json_str = serde_json::to_string(&authenticated_cmd).map_err(|e| e.to_string())?;
    json_str.push('\n');

    #[cfg(unix)]
    let stream = {
        let socket_path = get_socket_path(session_name);
        tokio::net::UnixStream::connect(&socket_path)
            .await
            .map_err(|e| format!("Failed to connect to daemon: {}", e))?
    };

    #[cfg(windows)]
    let stream = {
        let port = resolve_port(session_name);
        tokio::net::TcpStream::connect(format!("127.0.0.1:{}", port))
            .await
            .map_err(|e| format!("Failed to connect to daemon: {}", e))?
    };

    let (reader, mut writer) = tokio::io::split(stream);

    writer
        .write_all(json_str.as_bytes())
        .await
        .map_err(|e| format!("Failed to send command: {}", e))?;

    let mut buf_reader = tokio::io::BufReader::new(reader);
    let mut response_line = String::new();
    tokio::io::AsyncBufReadExt::read_line(&mut buf_reader, &mut response_line)
        .await
        .map_err(|e| format!("Failed to read response: {}", e))?;

    Ok(response_line.trim().to_string())
}

async fn relay_service_command(session_name: &str, cmd: Value) -> Result<String, String> {
    let body = serde_json::to_string(&cmd).map_err(|e| e.to_string())?;
    let response = relay_command_to_daemon(session_name, &body).await?;
    if response.contains(crate::service_recovery::READ_FAILURE_PREFIX) {
        if let Ok(value) = serde_json::from_str::<Value>(&response) {
            if value["success"] == false {
                if let Some(error) = value["error"].as_str() {
                    if crate::service_recovery::marked_read_failure(error).is_some() {
                        return Err(error.to_owned());
                    }
                }
            }
        }
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    #[test]
    fn http_json_error_owner_projection_preserves_error_and_uncertainty() {
        let directory =
            std::env::temp_dir().join(format!("http-owner-failure-{}", uuid::Uuid::new_v4()));
        let guard = crate::test_utils::EnvGuard::new(&["HOME", "AGENT_BROWSER_HOME"]);
        guard.set("HOME", directory.to_str().unwrap());
        guard.set("AGENT_BROWSER_HOME", directory.to_str().unwrap());
        let error = "service_state_stale_revision: retain original owner";
        let (status, body) = super::json_result_parts(Err(error.into()), "409 Conflict");
        let response: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(status, "409 Conflict");
        assert_eq!(response["error"], error);
        assert_eq!(response["failure"]["code"], "service_state_stale_revision");
        assert!(
            response["failure"]["occurrenceId"].is_string(),
            "{response}"
        );
        assert!(response["failure"].get("taskId").is_none());
        let (_, body) =
            super::json_result_parts(Err("opaque upstream response".into()), "502 Bad Gateway");
        let response: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(response["failure"]["code"], "service_operation_failed");
        assert_eq!(response["failure"]["effectState"], "effect_uncertain");
        let original = "{\"success\":true,\"data\":{\"unchanged\":true}}";
        assert_eq!(
            super::json_result_parts(Ok(original.into()), "502 Bad Gateway"),
            ("200 OK", original.into())
        );
        drop(guard);
        std::fs::remove_dir_all(directory).unwrap();
    }
    use super::*;
    use crate::native::action_runtime::DaemonState;
    use crate::native::actions::execute_command;
    use crate::native::service_model::{
        assert_service_event_record_contract, assert_service_incident_record_contract,
        assert_service_job_naming_warning_contract, service_job_naming_warning_values,
        BrowserProfile, Challenge, ChallengeKind, ChallengePolicy, ChallengeState, MonitorState,
        MonitorTarget, ProfileKeyringPolicy, ProfileReadinessState, ProfileSeedingMode,
        ProfileTargetReadiness, ProviderKind, ServiceProvider, SiteMonitor, SitePolicy,
    };

    #[test]
    fn service_daemon_recovery_requires_the_named_runtime_host_lane() {
        assert!(!service_daemon_session_ready_for_request(
            false, true, false
        ));
        assert!(!service_daemon_session_ready_for_request(
            true, false, false
        ));
        assert!(!service_daemon_session_ready_for_request(true, true, true));
        assert!(service_daemon_session_ready_for_request(true, true, false));
    }

    #[test]
    fn service_daemon_stream_readiness_rejects_a_stale_published_port() {
        let root = std::env::temp_dir().join(format!(
            "agent-browser-stale-stream-port-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let stream_path = root.join("dashboard-service-backend.stream");

        let released_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stale_port = released_listener.local_addr().unwrap().port();
        drop(released_listener);
        std::fs::write(&stream_path, stale_port.to_string()).unwrap();
        assert!(!service_daemon_stream_file_ready(&stream_path));

        let live_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(
            &stream_path,
            live_listener.local_addr().unwrap().port().to_string(),
        )
        .unwrap();
        assert!(service_daemon_stream_file_ready(&stream_path));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn service_daemon_recovery_scrubs_dashboard_process_modes() {
        for variable in [
            "AGENT_BROWSER_DASHBOARD",
            "AGENT_BROWSER_DASHBOARD_INGRESS",
            "AGENT_BROWSER_DASHBOARD_BACKEND_ONLY",
        ] {
            assert!(
                SERVICE_DAEMON_SESSION_RECOVERY_ENV_REMOVALS.contains(&variable),
                "recovery child must not inherit {variable}"
            );
        }
    }

    #[test]
    fn split_path_query_returns_path_and_query() {
        assert_eq!(
            split_path_query("/api/service/events?limit=2&kind=reconciliation"),
            ("/api/service/events", Some("limit=2&kind=reconciliation"))
        );
        assert_eq!(
            split_path_query("/api/service/status"),
            ("/api/service/status", None)
        );
    }

    #[tokio::test]
    async fn workspace_status_does_not_wait_for_service_reconciliation() {
        for query in ["projection=workspace", "projection=rail"] {
            let response =
                service_status_http_with_relay("workspace-test", Some(query), |_, _| async {
                    panic!("live inventory entered the diagnostic service pipeline")
                })
                .await
                .unwrap();
            let response: Value = serde_json::from_str(&response).unwrap();
            assert_eq!(response["success"], true);
            assert!(response["data"]["browserRuntime"]["schemaVersion"].is_string());
            assert!(response["data"].get("runtimeLifecycle").is_none());
        }
    }

    #[tokio::test]
    async fn service_status_command_maps_full_tab_history_query() {
        let ordinary = service_status_command(None).await.unwrap();
        let full = service_status_command(Some("full-tab-history=true"))
            .await
            .unwrap();
        let dashboard = service_status_command(Some("projection=dashboard-summary"))
            .await
            .unwrap();

        assert_eq!(ordinary["fullTabHistory"], false);
        assert_eq!(full["fullTabHistory"], true);
        assert_eq!(ordinary["statusProjection"], Value::Null);
        assert_eq!(dashboard["statusProjection"], "dashboard_summary");
        assert!(ordinary.get("serviceState").is_none());
    }

    #[test]
    fn service_resources_command_maps_read_only_action() {
        let cmd = service_resources_command();

        assert_eq!(cmd["action"], "service_resources");
        assert!(cmd.get("serviceState").is_none());
    }

    #[test]
    fn service_profile_lookup_explicit_account_beats_other_session() {
        let mut state = ServiceState::default();
        for (id, account, authenticated) in [("wanted", "b", false), ("other", "a", true)] {
            state.profiles.insert(
                id.into(),
                BrowserProfile {
                    id: id.into(),
                    name: id.into(),
                    account_ids: vec![account.into()],
                    target_service_ids: vec!["chatgpt".into()],
                    authenticated_service_ids: if authenticated {
                        vec!["chatgpt".into()]
                    } else {
                        vec![]
                    },
                    persistent: true,
                    ..Default::default()
                },
            );
        }
        let lookup = |state: &ServiceState, query: &str| {
            service_profile_lookup_response_for_state(Some(query), state).unwrap()
        };
        let query = "account-id=b&target-service-id=chatgpt";
        let response = lookup(&state, query);
        assert_eq!(response["query"]["accountIds"][0], "b");
        assert_eq!(response["selectedProfile"]["id"], "wanted");
        assert_eq!(response["rankedProfiles"].as_array().unwrap().len(), 1);
        assert_eq!(response["rankedProfiles"][0]["profileId"], "wanted");
        assert_eq!(
            response["selectedProfileMatch"]["matchedField"],
            "accountIds"
        );
        assert_eq!(response["selectedProfileMatch"]["reason"], "account_match");
        assert_eq!(
            lookup(&state, "target-service-id=chatgpt")["selectedProfile"]["id"],
            "other"
        );
        let missing = lookup(&state, "account-id=absent&target-service-id=chatgpt");
        assert_eq!(missing["status"], "not_found");
        assert!(missing["selectedProfile"].is_null());
        state.profiles.get_mut("other").unwrap().account_ids.clear();
        assert_eq!(lookup(&state, query)["selectedProfile"]["id"], "wanted");
        state
            .profiles
            .get_mut("wanted")
            .unwrap()
            .account_labels
            .push("work".into());
        let by_label = lookup(&state, "account-id=work&target-service-id=chatgpt");
        assert_eq!(
            by_label["selectedProfileMatch"]["matchedField"],
            "accountLabels"
        );
        state
            .profiles
            .get_mut("other")
            .unwrap()
            .account_ids
            .push("b".into());
        assert_eq!(lookup(&state, query)["selectedProfile"]["id"], "other");
    }

    #[test]
    fn service_profile_lookup_response_prefers_authenticated_target_profile() {
        let mut service_state = ServiceState::default();
        service_state.profiles.insert(
            "target-only".to_string(),
            BrowserProfile {
                id: "target-only".to_string(),
                name: "Target-only ACS profile".to_string(),
                target_service_ids: vec!["acs".to_string()],
                shared_service_ids: vec!["JournalDownloader".to_string()],
                persistent: true,
                ..BrowserProfile::default()
            },
        );
        service_state.profiles.insert(
            "authenticated".to_string(),
            BrowserProfile {
                id: "authenticated".to_string(),
                name: "Authenticated ACS profile".to_string(),
                target_service_ids: vec!["acs".to_string()],
                authenticated_service_ids: vec!["acs".to_string()],
                shared_service_ids: vec!["JournalDownloader".to_string()],
                target_readiness: vec![ProfileTargetReadiness {
                    target_service_id: "acs".to_string(),
                    state: ProfileReadinessState::Fresh,
                    evidence: "seeded smoke fixture".to_string(),
                    recommended_action: "Use this profile for ACS".to_string(),
                    ..ProfileTargetReadiness::default()
                }],
                persistent: true,
                ..BrowserProfile::default()
            },
        );
        service_state.profiles.insert(
            "other-service".to_string(),
            BrowserProfile {
                id: "other-service".to_string(),
                name: "Other service ACS profile".to_string(),
                target_service_ids: vec!["acs".to_string()],
                authenticated_service_ids: vec!["acs".to_string()],
                shared_service_ids: vec!["OtherService".to_string()],
                persistent: true,
                ..BrowserProfile::default()
            },
        );

        let response = service_profile_lookup_response_for_state(
            Some("service-name=JournalDownloader&login-id=acs"),
            &service_state,
        )
        .expect("profile lookup response should be built");

        assert_eq!(response["query"]["serviceName"], "JournalDownloader");
        assert_eq!(response["query"]["targetServiceIds"][0], "acs");
        assert_eq!(response["schemaVersion"], "service-profile-discovery.v1");
        assert_eq!(response["status"], "matched");
        assert_eq!(response["rankedProfiles"][0]["rank"], 1);
        assert_eq!(response["rankedProfiles"][0]["profileId"], "authenticated");
        assert_eq!(response["selectedProfile"]["id"], "authenticated");
        assert_eq!(
            response["selectedProfileMatch"]["profileId"],
            "authenticated"
        );
        assert_eq!(
            response["selectedProfileMatch"]["reason"],
            "authenticated_target"
        );
        assert_eq!(
            response["selectedProfileMatch"]["matchedField"],
            "authenticatedServiceIds"
        );
        assert_eq!(response["selectedProfileMatch"]["matchedIdentity"], "acs");
        assert_eq!(response["readiness"]["profileId"], "authenticated");
        assert_eq!(
            response["readiness"]["targetReadiness"][0]["state"],
            "fresh"
        );
        assert_eq!(response["readinessSummary"]["needsManualSeeding"], false);
        assert_eq!(response["selectedRecommendation"]["action"], "launch");
        assert_eq!(
            response["selectedRecommendation"]["serviceRequest"]["action"],
            "navigate"
        );
        assert_ne!(response["selectedProfile"]["id"], "target-only");
        assert_ne!(response["selectedProfile"]["id"], "other-service");
    }

    #[test]
    fn service_profile_lookup_discovers_shared_profile_without_service_name() {
        let mut service_state = ServiceState::default();
        service_state.profiles.insert(
            "last30days-social".to_string(),
            BrowserProfile {
                id: "last30days-social".to_string(),
                name: "Last 30 days social".to_string(),
                target_service_ids: vec!["facebook".to_string(), "x".to_string()],
                authenticated_service_ids: vec!["facebook".to_string(), "x".to_string()],
                shared_service_ids: vec!["last30days".to_string()],
                persistent: true,
                ..BrowserProfile::default()
            },
        );

        let response =
            service_profile_lookup_response_for_state(Some("target-service-id=x"), &service_state)
                .expect("profile lookup response should be built");

        assert_eq!(response["status"], "matched");
        assert_eq!(response["selectedProfile"]["id"], "last30days-social");
        assert_eq!(
            response["selectedProfileMatch"]["reason"],
            "authenticated_target"
        );
    }

    #[test]
    fn service_profile_lookup_reports_not_found_without_silent_default() {
        let mut service_state = ServiceState {
            default_browser_build: Some(BrowserBuild::StealthcdpChromium),
            ..ServiceState::default()
        };
        service_state.profiles.insert(
            "stealth-default".to_string(),
            BrowserProfile {
                id: "stealth-default".to_string(),
                name: "Stealth default".to_string(),
                browser_build: Some(BrowserBuild::StealthcdpChromium),
                persistent: true,
                ..BrowserProfile::default()
            },
        );

        let response = service_profile_lookup_response_for_state(
            Some("target-service-id=unknown-site"),
            &service_state,
        )
        .expect("profile lookup response should be built");

        assert_eq!(response["status"], "not_found");
        assert!(response["rankedProfiles"].as_array().unwrap().is_empty());
        assert!(response["selectedProfile"].is_null());
        assert_eq!(response["notFound"]["code"], "profile_not_found");
    }

    #[test]
    fn service_profile_lookup_ranks_catalog_alias_hostname_name_and_tag_matches() {
        let mut service_state = ServiceState::default();
        service_state.profiles.insert(
            "last30days-facebook".to_string(),
            BrowserProfile {
                id: "last30days-facebook".to_string(),
                name: "Last30days social authenticated profile".to_string(),
                description: Some("Shared social login profile".to_string()),
                aliases: vec!["Twitter".to_string()],
                origins: vec!["https://x.com".to_string()],
                login_ids: vec!["x".to_string()],
                account_labels: vec!["social-work".to_string()],
                target_service_ids: vec![
                    "facebook".to_string(),
                    "linkedin".to_string(),
                    "x".to_string(),
                ],
                authenticated_service_ids: vec!["x".to_string()],
                tags: vec!["last30days".to_string()],
                persistent: true,
                ..BrowserProfile::default()
            },
        );

        for (query, reason) in [
            (
                "profile-name=Last30days%20social%20authenticated%20profile",
                "profile_name",
            ),
            ("profile-name=Twitter", "alias"),
            ("hostname=x.com", "origin"),
            ("tag=last30days", "tag"),
            ("search=social%20login", "free_text"),
        ] {
            let response = service_profile_lookup_response_for_state(Some(query), &service_state)
                .expect("catalog lookup response should be built");
            assert_eq!(response["status"], "matched", "query={query}");
            assert_eq!(
                response["selectedProfile"]["id"], "last30days-facebook",
                "query={query}"
            );
            assert_eq!(
                response["selectedProfileMatch"]["reason"], reason,
                "query={query}"
            );
        }
    }

    #[test]
    fn service_profile_lookup_response_reports_target_match_details() {
        let mut service_state = ServiceState::default();
        service_state.profiles.insert(
            "target-only".to_string(),
            BrowserProfile {
                id: "target-only".to_string(),
                name: "Target-only Google profile".to_string(),
                target_service_ids: vec!["google".to_string(), "acs".to_string()],
                shared_service_ids: vec!["JournalDownloader".to_string()],
                target_readiness: vec![ProfileTargetReadiness {
                    target_service_id: "google".to_string(),
                    state: ProfileReadinessState::NeedsManualSeeding,
                    manual_seeding_required: true,
                    evidence: "manual_seed_required_without_authenticated_hint".to_string(),
                    recommended_action:
                        "launch_detached_runtime_login_complete_signin_close_then_relaunch_attachable"
                            .to_string(),
                    seeding_mode: ProfileSeedingMode::DetachedHeadedNoCdp,
                    cdp_attachment_allowed_during_seeding: false,
                    preferred_keyring: Some(ProfileKeyringPolicy::BasicPasswordStore),
                    ..ProfileTargetReadiness::default()
                }],
                persistent: true,
                ..BrowserProfile::default()
            },
        );

        let response = service_profile_lookup_response_for_state(
            Some("service-name=JournalDownloader&login-id=acs&target-service-id=google"),
            &service_state,
        )
        .expect("profile lookup response should be built");

        assert_eq!(response["selectedProfile"]["id"], "target-only");
        assert_eq!(response["selectedProfileMatch"]["reason"], "target_match");
        assert_eq!(
            response["selectedProfileMatch"]["matchedField"],
            "targetServiceIds"
        );
        assert_eq!(response["selectedProfileMatch"]["matchedIdentity"], "acs");
        assert_eq!(response["seedingHandoff"]["profileId"], "target-only");
        assert_eq!(response["seedingHandoff"]["targetServiceId"], "google");
        assert_eq!(
            response["seedingHandoff"]["command"],
            "agent-browser --runtime-profile target-only runtime login https://accounts.google.com"
        );
        assert_eq!(response["selectedRecommendation"]["action"], "seed");
        assert_eq!(
            response["selectedRecommendation"]["serviceRequest"]["action"],
            "cdp_free_launch"
        );
    }

    #[test]
    fn service_profile_lookup_response_reports_service_allow_list_details() {
        let mut service_state = ServiceState::default();
        service_state.profiles.insert(
            "service-shared".to_string(),
            BrowserProfile {
                id: "service-shared".to_string(),
                name: "Journal Downloader shared profile".to_string(),
                shared_service_ids: vec!["JournalDownloader".to_string()],
                persistent: true,
                ..BrowserProfile::default()
            },
        );

        let response = service_profile_lookup_response_for_state(
            Some("service-name=JournalDownloader&login-id=unknown"),
            &service_state,
        )
        .expect("profile lookup response should be built");

        assert_eq!(response["selectedProfile"]["id"], "service-shared");
        assert_eq!(
            response["selectedProfileMatch"]["reason"],
            "service_allow_list"
        );
        assert_eq!(
            response["selectedProfileMatch"]["matchedField"],
            "sharedServiceIds"
        );
        assert_eq!(
            response["selectedProfileMatch"]["matchedIdentity"],
            "JournalDownloader"
        );
    }

    #[test]
    fn service_access_plan_response_combines_profile_policy_provider_and_challenge() {
        let mut service_state = ServiceState::default();
        service_state.profiles.insert(
            "work".to_string(),
            BrowserProfile {
                id: "work".to_string(),
                name: "Work".to_string(),
                target_service_ids: vec!["google".to_string()],
                credential_provider_ids: vec!["manual".to_string()],
                target_readiness: vec![ProfileTargetReadiness {
                    target_service_id: "google".to_string(),
                    state: ProfileReadinessState::NeedsManualSeeding,
                    manual_seeding_required: true,
                    evidence: "manual_seed_required_without_authenticated_hint".to_string(),
                    recommended_action:
                        "launch_detached_runtime_login_complete_signin_close_then_relaunch_attachable"
                            .to_string(),
                    ..ProfileTargetReadiness::default()
                }],
                ..BrowserProfile::default()
            },
        );
        service_state.site_policies.insert(
            "google".to_string(),
            SitePolicy {
                id: "google".to_string(),
                origin_pattern: "https://accounts.google.com".to_string(),
                manual_login_preferred: true,
                profile_required: true,
                auth_providers: vec!["manual".to_string()],
                challenge_policy: ChallengePolicy::ManualOnly,
                ..SitePolicy::default()
            },
        );
        service_state.providers.insert(
            "manual".to_string(),
            ServiceProvider {
                id: "manual".to_string(),
                kind: ProviderKind::ManualApproval,
                display_name: "Manual approval".to_string(),
                ..ServiceProvider::default()
            },
        );
        service_state.challenges.insert(
            "challenge-1".to_string(),
            Challenge {
                id: "challenge-1".to_string(),
                kind: ChallengeKind::TwoFactor,
                state: ChallengeState::WaitingForHuman,
                provider_id: Some("manual".to_string()),
                ..Challenge::default()
            },
        );

        let response = service_access_plan_response_for_state(
            Some("service-name=JournalDownloader&login-id=google&site-policy-id=google&challenge-id=challenge-1"),
            &service_state,
        )
        .expect("access plan response should be built");

        assert_eq!(response["query"]["serviceName"], "JournalDownloader");
        assert_eq!(response["selectedProfile"]["id"], "work");
        assert_eq!(response["sitePolicy"]["id"], "google");
        assert_eq!(response["providers"][0]["id"], "manual");
        assert_eq!(response["challenges"][0]["id"], "challenge-1");
        assert_eq!(response["readinessSummary"]["manualSeedingRequired"], true);
        assert_eq!(
            response["decision"]["recommendedAction"],
            "launch_detached_runtime_login_complete_signin_close_then_relaunch_attachable"
        );
    }

    #[test]
    fn service_events_command_maps_query_filters() {
        let cmd = service_events_command(Some(
            "limit=7&kind=browser_health_changed&browser-id=browser-1&profile-id=work&session-id=session-1&service-name=JournalDownloader&agent-name=codex&task-name=probeACSwebsite&since=2026-04-22T00%3A00%3A00Z",
        ))
        .unwrap();

        assert_eq!(cmd["action"], "service_events");
        assert_eq!(cmd["limit"], 7);
        assert_eq!(cmd["kind"], "browser_health_changed");
        assert_eq!(cmd["browserId"], "browser-1");
        assert_eq!(cmd["profileId"], "work");
        assert_eq!(cmd["sessionId"], "session-1");
        assert_eq!(cmd["serviceName"], "JournalDownloader");
        assert_eq!(cmd["agentName"], "codex");
        assert_eq!(cmd["taskName"], "probeACSwebsite");
        assert_eq!(cmd["since"], "2026-04-22T00:00:00Z");
        assert!(cmd.get("serviceState").is_some());
    }

    #[tokio::test]
    async fn service_events_http_command_returns_record_contract_fields() {
        let mut cmd = service_events_command(Some("kind=browser_health_changed")).unwrap();
        cmd["serviceState"] = json!({
            "events": [
                {
                    "id": "event-1",
                    "timestamp": "2026-04-22T00:01:00Z",
                    "kind": "browser_health_changed",
                    "message": "Browser crashed",
                    "browserId": "browser-1",
                    "profileId": "work",
                    "sessionId": "session-1",
                    "serviceName": "JournalDownloader",
                    "agentName": "codex",
                    "taskName": "probeACSwebsite",
                    "previousHealth": "ready",
                    "currentHealth": "process_exited",
                    "details": {"reasonKind": "process_exited"}
                }
            ]
        });
        let mut state = DaemonState::new();

        let result = execute_command(&cmd, &mut state).await;

        assert_eq!(result["success"], true);
        assert_eq!(result["data"]["count"], 1);
        assert_eq!(result["data"]["events"][0]["id"], "event-1");
        assert_service_event_record_contract(&result["data"]["events"][0]);
    }

    #[test]
    fn service_events_command_accepts_tab_lifecycle_kind() {
        let cmd = service_events_command(Some("kind=tab_lifecycle_changed")).unwrap();

        assert_eq!(cmd["kind"], "tab_lifecycle_changed");
    }

    #[test]
    fn service_events_command_accepts_profile_lease_wait_kinds() {
        let started = service_events_command(Some("kind=profile_lease_wait_started")).unwrap();
        let ended = service_events_command(Some("kind=profile_lease_wait_ended")).unwrap();

        assert_eq!(started["kind"], "profile_lease_wait_started");
        assert_eq!(ended["kind"], "profile_lease_wait_ended");
    }

    #[test]
    fn service_events_command_accepts_viewer_takeover_kind() {
        let cmd = service_events_command(Some("kind=viewer_takeover_requested")).unwrap();

        assert_eq!(cmd["kind"], "viewer_takeover_requested");
    }

    #[test]
    fn service_events_command_accepts_browser_launch_kind() {
        let cmd = service_events_command(Some("kind=browser_launch_recorded")).unwrap();

        assert_eq!(cmd["kind"], "browser_launch_recorded");
    }

    #[test]
    fn service_events_command_accepts_browser_recovery_kind() {
        let cmd = service_events_command(Some("kind=browser_recovery_started")).unwrap();

        assert_eq!(cmd["kind"], "browser_recovery_started");
    }

    #[test]
    fn service_events_command_accepts_browser_recovery_override_kind() {
        let cmd = service_events_command(Some("kind=browser_recovery_override")).unwrap();

        assert_eq!(cmd["kind"], "browser_recovery_override");
    }

    #[test]
    fn service_events_command_accepts_incident_handling_kinds() {
        let acknowledged = service_events_command(Some("kind=incident_acknowledged")).unwrap();
        let resolved = service_events_command(Some("kind=incident_resolved")).unwrap();

        assert_eq!(acknowledged["kind"], "incident_acknowledged");
        assert_eq!(resolved["kind"], "incident_resolved");
    }

    #[test]
    fn service_incidents_command_maps_query_filters() {
        let cmd = service_incidents_command(Some(
            "summary=true&remedies=true&id=incident-1&limit=7&state=active&severity=critical&escalation=os_degraded_possible&handling-state=unacknowledged&kind=service_job_timeout&browser-id=browser-1&profile-id=work&session-id=session-1&service-name=JournalDownloader&agent-name=codex&task-name=probeACSwebsite&since=2026-04-22T00%3A00%3A00Z",
        ))
        .unwrap();

        assert_eq!(cmd["action"], "service_incidents");
        assert_eq!(cmd["summary"], true);
        assert_eq!(cmd["remediesOnly"], true);
        assert_eq!(cmd["incidentId"], "incident-1");
        assert_eq!(cmd["limit"], 7);
        assert_eq!(cmd["state"], "active");
        assert_eq!(cmd["severity"], "critical");
        assert_eq!(cmd["escalation"], "os_degraded_possible");
        assert_eq!(cmd["handlingState"], "unacknowledged");
        assert_eq!(cmd["kind"], "service_job_timeout");
        assert_eq!(cmd["browserId"], "browser-1");
        assert_eq!(cmd["profileId"], "work");
        assert_eq!(cmd["sessionId"], "session-1");
        assert_eq!(cmd["serviceName"], "JournalDownloader");
        assert_eq!(cmd["agentName"], "codex");
        assert_eq!(cmd["taskName"], "probeACSwebsite");
        assert_eq!(cmd["since"], "2026-04-22T00:00:00Z");
        assert!(cmd.get("serviceState").is_some());
    }

    #[test]
    fn split_path_query_handles_service_incident_detail() {
        assert_eq!(
            split_path_query("/api/service/incidents/incident-123?since=2026-04-22T00%3A00%3A00Z"),
            (
                "/api/service/incidents/incident-123",
                Some("since=2026-04-22T00%3A00%3A00Z")
            )
        );
    }

    #[test]
    fn service_remedies_apply_command_maps_query() {
        let cmd = service_remedies_apply_command(Some(
            "escalation=monitor_attention&by=operator&note=reviewed&service-name=JournalDownloader",
        ))
        .unwrap();

        assert_eq!(cmd["action"], "service_remedies_apply");
        assert_eq!(cmd["escalation"], "monitor_attention");
        assert_eq!(cmd["by"], "operator");
        assert_eq!(cmd["note"], "reviewed");
        assert_eq!(cmd["serviceName"], "JournalDownloader");
    }

    #[test]
    fn service_remedies_apply_command_accepts_os_degraded_possible() {
        let cmd =
            service_remedies_apply_command(Some("escalation=os_degraded_possible&by=operator"))
                .unwrap();

        assert_eq!(cmd["action"], "service_remedies_apply");
        assert_eq!(cmd["escalation"], "os_degraded_possible");
        assert_eq!(cmd["by"], "operator");
    }

    #[test]
    fn service_remedies_apply_command_accepts_browser_degraded() {
        let cmd = service_remedies_apply_command(Some("escalation=browser_degraded&by=operator"))
            .unwrap();

        assert_eq!(cmd["action"], "service_remedies_apply");
        assert_eq!(cmd["escalation"], "browser_degraded");
        assert_eq!(cmd["by"], "operator");
    }

    #[test]
    fn service_jobs_command_maps_query_filters() {
        let cmd = service_jobs_command(Some(
            "limit=7&state=waiting_profile_lease&action=navigate&profile-id=work&session-id=session-1&service-name=JournalDownloader&agent-name=codex&task-name=probeACSwebsite&since=2026-04-22T00%3A00%3A00Z",
        ))
        .unwrap();

        assert_eq!(cmd["action"], "service_jobs");
        assert_eq!(cmd["limit"], 7);
        assert_eq!(cmd["state"], "waiting_profile_lease");
        assert_eq!(cmd["jobAction"], "navigate");
        assert_eq!(cmd["profileId"], "work");
        assert_eq!(cmd["sessionId"], "session-1");
        assert_eq!(cmd["serviceName"], "JournalDownloader");
        assert_eq!(cmd["agentName"], "codex");
        assert_eq!(cmd["taskName"], "probeACSwebsite");
        assert_eq!(cmd["since"], "2026-04-22T00:00:00Z");
        assert!(cmd.get("serviceState").is_some());
    }

    #[test]
    fn service_jobs_command_maps_id_filter() {
        let cmd = service_jobs_command(Some("id=job-123")).unwrap();

        assert_eq!(cmd["action"], "service_jobs");
        assert_eq!(cmd["jobId"], "job-123");
    }

    #[tokio::test]
    async fn service_jobs_http_command_returns_naming_warning_contract_fields() {
        let mut cmd = service_jobs_command(Some("id=job-unnamed")).unwrap();
        cmd["serviceState"] = json!({
            "jobs": {
                "job-unnamed": {
                    "id": "job-unnamed",
                    "action": "navigate",
                    "state": "succeeded",
                    "namingWarnings": service_job_naming_warning_values(),
                    "hasNamingWarning": true,
                    "submittedAt": "2026-04-22T00:00:00Z"
                }
            }
        });
        let mut state = DaemonState::new();

        let result = execute_command(&cmd, &mut state).await;

        assert_eq!(result["success"], true);
        assert_eq!(result["data"]["count"], 1);
        assert_eq!(result["data"]["job"]["id"], "job-unnamed");
        assert_eq!(result["data"]["jobs"][0]["id"], "job-unnamed");
        for job in [&result["data"]["job"], &result["data"]["jobs"][0]] {
            assert_service_job_naming_warning_contract(job);
        }
    }

    #[tokio::test]
    async fn service_incidents_http_command_returns_record_contract_fields() {
        let mut cmd = service_incidents_command(Some("id=browser-1")).unwrap();
        cmd["serviceState"] = json!({
            "incidents": [
                {
                    "id": "browser-1",
                    "browserId": "browser-1",
                    "label": "browser-1",
                    "state": "active",
                    "severity": "error",
                    "escalation": "browser_recovery",
                    "recommendedAction": "Review recovery trace and retry or relaunch the affected browser.",
                    "latestTimestamp": "2026-04-22T00:01:00Z",
                    "latestMessage": "Browser crashed",
                    "latestKind": "browser_health_changed",
                    "currentHealth": "process_exited",
                    "eventIds": ["event-1"],
                    "jobIds": ["job-1"]
                }
            ]
        });
        let mut state = DaemonState::new();

        let result = execute_command(&cmd, &mut state).await;

        assert_eq!(result["success"], true);
        assert_eq!(result["data"]["count"], 1);
        assert_eq!(result["data"]["incident"]["id"], "browser-1");
        assert_eq!(result["data"]["incidents"][0]["id"], "browser-1");
        for incident in [&result["data"]["incident"], &result["data"]["incidents"][0]] {
            assert_service_incident_record_contract(incident);
        }
    }

    #[test]
    fn service_job_cancel_id_maps_path() {
        assert_eq!(
            service_job_cancel_id("/api/service/jobs/job-123/cancel"),
            Some("job-123")
        );
        assert_eq!(service_job_cancel_id("/api/service/jobs//cancel"), None);
        assert_eq!(service_job_cancel_id("/api/service/jobs/job-123"), None);
    }

    #[test]
    fn service_browser_retry_id_maps_path() {
        assert_eq!(
            service_browser_retry_id("/api/service/browsers/browser-123/retry"),
            Some("browser-123")
        );
        assert_eq!(
            service_browser_retry_id("/api/service/browsers//retry"),
            None
        );
        assert_eq!(
            service_browser_retry_id("/api/service/browsers/browser-123"),
            None
        );
    }

    #[test]
    fn service_browser_retry_command_maps_query() {
        let cmd = service_browser_retry_command(
            "browser-123",
            Some("by=operator&note=approved&service-name=JournalDownloader&agent-name=codex&task-name=probeACSwebsite"),
        );

        assert_eq!(cmd["action"], "service_browser_retry");
        assert_eq!(cmd["browserId"], "browser-123");
        assert_eq!(cmd["by"], "operator");
        assert_eq!(cmd["note"], "approved");
        assert_eq!(cmd["serviceName"], "JournalDownloader");
        assert_eq!(cmd["agentName"], "codex");
        assert_eq!(cmd["taskName"], "probeACSwebsite");
    }

    #[test]
    fn service_browser_retry_command_maps_trace_query_aliases() {
        let camel_case = service_browser_retry_command(
            "browser-123",
            Some("serviceName=JournalDownloader&agentName=codex&taskName=probeACSwebsite"),
        );
        assert_eq!(camel_case["serviceName"], "JournalDownloader");
        assert_eq!(camel_case["agentName"], "codex");
        assert_eq!(camel_case["taskName"], "probeACSwebsite");

        let snake_case = service_browser_retry_command(
            "browser-123",
            Some("service_name=JournalDownloader&agent_name=codex&task_name=probeACSwebsite"),
        );
        assert_eq!(snake_case["serviceName"], "JournalDownloader");
        assert_eq!(snake_case["agentName"], "codex");
        assert_eq!(snake_case["taskName"], "probeACSwebsite");
    }

    #[test]
    fn service_incident_action_id_maps_path() {
        assert_eq!(
            service_incident_action_id(
                "/api/service/incidents/incident-123/acknowledge",
                "/acknowledge"
            ),
            Some("incident-123")
        );
        assert_eq!(
            service_incident_action_id("/api/service/incidents/incident-123/resolve", "/resolve"),
            Some("incident-123")
        );
        assert_eq!(
            service_incident_action_id("/api/service/incidents/incident-123/activity", "/activity"),
            Some("incident-123")
        );
        assert_eq!(
            service_incident_action_id("/api/service/incidents//resolve", "/resolve"),
            None
        );
    }

    #[test]
    fn service_profile_lease_routes_and_bearer_auth_are_exact() {
        assert_eq!(
            service_profile_lease_read_route("/api/service/profile-leases/lease%3Aone"),
            Some(("lease%3Aone", false))
        );
        assert_eq!(
            service_profile_lease_read_route("/api/service/profile-leases/lease%3Aone/explain"),
            Some(("lease%3Aone", true))
        );
        assert_eq!(
            service_profile_lease_mutation_route("/api/service/profile-leases/lease%3Aone/renew"),
            Some(("lease%3Aone", "renew"))
        );
        assert_eq!(
            service_profile_lease_mutation_route(
                "/api/service/profile-leases/lease%3Aone/reconcile/plan"
            ),
            Some(("lease%3Aone", "reconcile_plan"))
        );
        assert_eq!(
            service_profile_lease_mutation_route(
                "/api/service/profile-leases/lease%3Aone/reconcile/apply"
            ),
            Some(("lease%3Aone", "reconcile_apply"))
        );
        assert_eq!(
            service_profile_lease_mutation_route(
                "/api/service/profile-leases/lease%3Aone/recover/plan"
            ),
            Some(("lease%3Aone", "recover_plan"))
        );
        assert_eq!(
            service_profile_lease_mutation_route(
                "/api/service/profile-leases/lease%3Aone/recover/apply"
            ),
            Some(("lease%3Aone", "recover_apply"))
        );
        assert_eq!(
            service_profile_lease_mutation_route("/api/service/profile-leases/lease%3Aone/delete"),
            None
        );
        assert_eq!(
            profile_capability_bearer(&[(
                "authorization".to_string(),
                "Bearer secret-capability".to_string(),
            )])
            .unwrap(),
            "secret-capability"
        );
        assert!(profile_capability_bearer(&[]).is_err());
    }

    #[test]
    fn bearer_capability_authenticates_access_and_request_authority() {
        use crate::native::service_principal::{
            register_profile_capability, ServicePrincipalRegistrationRequest,
        };

        let mut state = ServiceState::default();
        register_profile_capability(
            &mut state.service_principals,
            ServicePrincipalRegistrationRequest {
                principal_id: "principal:odollo-fulfillment".to_string(),
                display_name: Some("Odollo fulfillment".to_string()),
                profile_id: "odollo-fedex".to_string(),
                registered_at: Some("2026-08-27T12:00:00Z".to_string()),
                registered_by: Some("operator".to_string()),
            },
            "synthetic-capability-token-with-more-than-thirty-two-characters",
        )
        .unwrap();
        let headers = vec![(
            "authorization".to_string(),
            "Bearer synthetic-capability-token-with-more-than-thirty-two-characters".to_string(),
        )];

        let authority = optional_profile_capability_authority(&headers, &state)
            .unwrap()
            .unwrap();

        assert_eq!(authority.principal_id, "principal:odollo-fulfillment");
        assert_eq!(authority.profile_id, "odollo-fedex");
        assert!(optional_profile_capability_authority(&[], &state)
            .unwrap()
            .is_none());
    }

    #[test]
    fn service_profile_lease_http_mutation_keeps_capability_out_of_body_fields() {
        let command = service_profile_lease_mutation_command(
            "lease-1",
            "renew",
            r#"{"leaseRevision":"sha256:one","expiresAt":"2026-08-28T12:00:00Z","serviceName":"OdolloFulfillment"}"#,
            "secret-capability".to_string(),
        )
        .unwrap();

        assert_eq!(command["action"], "service_profile_lease_renew");
        assert_eq!(command["leaseId"], "lease-1");
        assert_eq!(command["leaseRevision"], "sha256:one");
        assert_eq!(command["profileCapability"], "secret-capability");
        assert!(command.get("capabilityFile").is_none());
    }

    #[test]
    fn decode_path_segment_decodes_reserved_incident_id_characters() {
        assert_eq!(
            decode_path_segment("session%3Asip-123", "service incident id").unwrap(),
            "session:sip-123"
        );
    }

    #[test]
    fn service_incident_activity_command_maps_id() {
        let cmd = service_incident_activity_command("incident-123");

        assert_eq!(cmd["action"], "service_incident_activity");
        assert_eq!(cmd["incidentId"], "incident-123");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn service_trace_command_maps_query_filters() {
        let cmd = service_trace_command(Some(
            "limit=7&browser-id=browser-1&profile-id=work&session-id=session-1&service-name=JournalDownloader&agent-name=codex&task-name=probeACSwebsite&since=2026-04-22T00%3A00%3A00Z",
        ))
        .unwrap();

        assert_eq!(cmd["action"], "service_trace");
        assert_eq!(cmd["limit"], 7);
        assert_eq!(cmd["browserId"], "browser-1");
        assert_eq!(cmd["profileId"], "work");
        assert_eq!(cmd["sessionId"], "session-1");
        assert_eq!(cmd["serviceName"], "JournalDownloader");
        assert_eq!(cmd["agentName"], "codex");
        assert_eq!(cmd["taskName"], "probeACSwebsite");
        assert_eq!(cmd["since"], "2026-04-22T00:00:00Z");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn service_collection_contents_maps_known_resource_routes() {
        let profiles = service_collection_contents("/api/service/profiles", None).unwrap();
        let sessions = service_collection_contents("/api/service/sessions", None).unwrap();
        let browsers = service_collection_contents("/api/service/browsers", None).unwrap();
        let display_allocations =
            service_collection_contents("/api/service/display-allocations", None).unwrap();
        let remote_view_routes =
            service_collection_contents("/api/service/remote-view-routes", None).unwrap();
        let route_pool = service_collection_contents("/api/service/route-pool", None).unwrap();
        let viewer_leases =
            service_collection_contents("/api/service/viewer-leases", None).unwrap();
        let profile_leases =
            service_collection_contents(SERVICE_PROFILE_LEASES_HTTP_ROUTE, None).unwrap();
        let tabs = service_collection_contents("/api/service/tabs", None).unwrap();
        let monitors = service_collection_contents("/api/service/monitors", None).unwrap();
        let site_policies =
            service_collection_contents("/api/service/site-policies", None).unwrap();
        let providers = service_collection_contents("/api/service/providers", None).unwrap();
        let challenges = service_collection_contents("/api/service/challenges", None).unwrap();
        let registry =
            service_collection_contents("/api/service/browser-capability-registry", None).unwrap();

        assert!(profiles["profiles"].is_array());
        assert!(profiles["profileSources"].is_array());
        assert!(profiles["profileAllocations"].is_array());
        assert!(sessions["sessions"].is_array());
        assert!(browsers["browsers"].is_array());
        assert!(display_allocations["displayAllocations"].is_array());
        assert!(remote_view_routes["remoteViewRoutes"].is_array());
        assert!(route_pool["routePool"].is_array());
        assert!(viewer_leases["viewerLeases"].is_array());
        assert!(profile_leases["profileLeases"].is_array());
        assert!(profile_leases["doctor"].is_object());
        assert!(tabs["tabs"].is_array());
        assert!(monitors["monitors"].is_array());
        assert!(site_policies["sitePolicies"].is_array());
        assert!(providers["providers"].is_array());
        assert!(challenges["challenges"].is_array());
        assert!(registry["browserHosts"].is_array());
        assert!(registry["browserExecutables"].is_array());
        assert!(registry["browserCapabilities"].is_array());
        assert_eq!(
            service_collection_contents("/api/service/unknown", None),
            None
        );
    }

    #[test]
    fn service_collection_contents_filters_monitor_failures() {
        let mut service_state = ServiceState::default();
        service_state.monitors.insert(
            "healthy".to_string(),
            SiteMonitor {
                id: "healthy".to_string(),
                state: MonitorState::Active,
                target: MonitorTarget::SitePolicy("google".to_string()),
                last_checked_at: Some("2026-05-07T00:00:00Z".to_string()),
                last_succeeded_at: Some("2026-05-07T00:00:00Z".to_string()),
                ..SiteMonitor::default()
            },
        );
        service_state.monitors.insert(
            "faulted".to_string(),
            SiteMonitor {
                id: "faulted".to_string(),
                state: MonitorState::Faulted,
                target: MonitorTarget::SitePolicy("google".to_string()),
                last_checked_at: Some("2026-05-07T00:01:00Z".to_string()),
                last_failed_at: Some("2026-05-07T00:01:00Z".to_string()),
                consecutive_failures: 2,
                ..SiteMonitor::default()
            },
        );
        let response = service_monitors_response(
            &service_state,
            parse_monitor_collection_filters(Some("failed=true&summary=true&state=faulted")),
        );

        assert_eq!(response["count"], 1);
        assert_eq!(response["total"], 2);
        assert_eq!(response["monitors"][0]["id"], "faulted");
        assert_eq!(response["summary"]["failing"], 1);
        assert_eq!(response["summary"]["repeatedFailures"], 1);
    }

    #[test]
    fn service_config_entity_ids_map_mutation_paths() {
        assert_eq!(
            service_profile_id("/api/service/profiles/journal-downloader"),
            Some("journal-downloader")
        );
        assert_eq!(
            service_profile_allocation_id("/api/service/profiles/journal-downloader/allocation"),
            Some("journal-downloader")
        );
        assert_eq!(
            service_profile_readiness_id("/api/service/profiles/journal-downloader/readiness"),
            Some("journal-downloader")
        );
        assert_eq!(
            service_profile_diagnosis_id("/api/service/profiles/journal-downloader/diagnosis"),
            Some("journal-downloader")
        );
        assert_eq!(
            service_profile_repair_route("/api/service/profiles/journal-downloader/repair/plan"),
            Some(("journal-downloader", "plan"))
        );
        assert_eq!(
            service_profile_repair_route("/api/service/profiles/journal-downloader/repair/apply"),
            Some(("journal-downloader", "apply"))
        );
        assert_eq!(
            service_profile_reset_route("/api/service/profiles/journal-downloader/reset/plan"),
            Some(("journal-downloader", "plan"))
        );
        assert_eq!(
            service_profile_reset_route("/api/service/profiles/journal-downloader/reset/apply"),
            Some(("journal-downloader", "apply"))
        );
        assert_eq!(
            service_profile_seeding_handoff_id(
                "/api/service/profiles/journal-downloader/seeding-handoff"
            ),
            Some("journal-downloader")
        );
        assert_eq!(
            service_profile_freshness_id("/api/service/profiles/journal-downloader/freshness"),
            Some("journal-downloader")
        );
        assert_eq!(
            service_session_id("/api/service/sessions/journal-run"),
            Some("journal-run")
        );
        assert_eq!(
            service_site_policy_id("/api/service/site-policies/google"),
            Some("google")
        );
        assert_eq!(
            service_provider_id("/api/service/providers/manual"),
            Some("manual")
        );
        assert_eq!(
            service_monitor_id("/api/service/monitors/google-login-freshness"),
            Some("google-login-freshness")
        );
        assert_eq!(service_monitor_id("/api/service/monitors/run-due"), None);
        assert_eq!(
            service_monitors_run_due_command()["action"],
            "service_monitors_run_due"
        );
        let handoff = service_profile_seeding_handoff_update_command(
            "journal-downloader",
            r#"{"targetServiceId":"google","state":"seeding_launched_detached","pid":1234}"#,
        )
        .unwrap();
        assert_eq!(handoff["action"], "service_profile_seeding_handoff_update");
        assert_eq!(handoff["profileId"], "journal-downloader");
        assert_eq!(handoff["handoff"]["targetServiceId"], "google");
        assert_eq!(handoff["handoff"]["state"], "seeding_launched_detached");
        assert_eq!(handoff["handoff"]["pid"], 1234);
        assert_eq!(
            service_monitor_action_id(
                "/api/service/monitors/google-login-freshness/pause",
                "/pause"
            ),
            Some("google-login-freshness")
        );
        assert_eq!(
            service_monitor_action_id(
                "/api/service/monitors/google-login-freshness/resume",
                "/resume"
            ),
            Some("google-login-freshness")
        );
        assert_eq!(
            service_monitor_action_id(
                "/api/service/monitors/google-login-freshness/reset-failures",
                "/reset-failures"
            ),
            Some("google-login-freshness")
        );
        assert_eq!(
            service_monitor_action_id(
                "/api/service/monitors/google-login-freshness/triage",
                "/triage"
            ),
            Some("google-login-freshness")
        );
        assert_eq!(
            service_monitor_state_command("google-login-freshness", "service_monitor_pause")
                ["action"],
            "service_monitor_pause"
        );
        assert_eq!(
            service_monitor_state_command(
                "google-login-freshness",
                "service_monitor_reset_failures"
            )["action"],
            "service_monitor_reset_failures"
        );
        let triage = service_monitor_triage_command(
            "google-login-freshness",
            Some("by=operator&note=reviewed&service-name=JournalDownloader"),
        );
        assert_eq!(triage["action"], "service_monitor_triage");
        assert_eq!(triage["monitorId"], "google-login-freshness");
        assert_eq!(triage["by"], "operator");
        assert_eq!(triage["note"], "reviewed");
        assert_eq!(triage["serviceName"], "JournalDownloader");
        assert_eq!(service_profile_id("/api/service/profiles/"), None);
        assert_eq!(
            service_profile_allocation_id("/api/service/profiles/journal/extra/allocation"),
            None
        );
        assert_eq!(
            service_profile_readiness_id("/api/service/profiles/journal/extra/readiness"),
            None
        );
        assert_eq!(
            service_profile_diagnosis_id("/api/service/profiles/journal/extra/diagnosis"),
            None
        );
        assert_eq!(
            service_profile_seeding_handoff_id(
                "/api/service/profiles/journal/extra/seeding-handoff"
            ),
            None
        );
        assert_eq!(
            service_profile_allocation_id("/api/service/profiles/journal-downloader"),
            None
        );
        assert_eq!(
            service_profile_readiness_id("/api/service/profiles/journal-downloader"),
            None
        );
        assert_eq!(
            service_profile_diagnosis_id("/api/service/profiles/journal-downloader"),
            None
        );
        assert_eq!(
            service_profile_freshness_id("/api/service/profiles/journal-downloader"),
            None
        );
        assert_eq!(
            service_profile_id("/api/service/profiles/journal/extra"),
            None
        );
        assert_eq!(service_session_id("/api/service/sessions/"), None);
        assert_eq!(
            service_session_id("/api/service/sessions/journal/extra"),
            None
        );
        assert_eq!(service_site_policy_id("/api/service/site-policies/"), None);
        assert_eq!(
            service_site_policy_id("/api/service/site-policies/google/extra"),
            None
        );
        assert_eq!(service_provider_id("/api/service/providers/"), None);
        assert_eq!(
            service_provider_id("/api/service/providers/manual/extra"),
            None
        );
        assert_eq!(service_monitor_id("/api/service/monitors/"), None);
        assert_eq!(
            service_monitor_id("/api/service/monitors/google/extra"),
            None
        );
    }

    #[test]
    fn browser_api_command_maps_named_get_routes() {
        let url = browser_api_command(
            "GET",
            "/api/browser/url",
            Some("service-name=JournalDownloader&agent-name=codex&task-name=probeACSwebsite&job-timeout-ms=1000"),
            "",
        )
        .unwrap()
        .unwrap();
        let title = browser_api_command("GET", "/api/browser/title", None, "")
            .unwrap()
            .unwrap();
        let tabs = browser_api_command(
            "GET",
            "/api/browser/tabs",
            Some("verbose=true&service-name=JournalDownloader&agent-name=codex&task-name=probeACSwebsite&job-timeout-ms=1000"),
            "",
        )
        .unwrap()
        .unwrap();

        assert_eq!(url["action"], "url");
        assert_eq!(url["serviceName"], "JournalDownloader");
        assert_eq!(url["agentName"], "codex");
        assert_eq!(url["taskName"], "probeACSwebsite");
        assert_eq!(url["jobTimeoutMs"], 1000);
        assert_eq!(title["action"], "title");
        assert_eq!(tabs["action"], "tab_list");
        assert_eq!(tabs["verbose"], true);
        assert_eq!(tabs["serviceName"], "JournalDownloader");
        assert_eq!(tabs["agentName"], "codex");
        assert_eq!(tabs["taskName"], "probeACSwebsite");
        assert_eq!(tabs["jobTimeoutMs"], 1000);
    }

    #[test]
    fn service_request_command_parses_json_and_adds_http_request_id() {
        let command = service_request_command(r##"{"action":"navigate"}"##).unwrap();

        assert_eq!(command["action"], "navigate");
        assert!(command["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("http-service-request-navigate-")));
    }

    #[test]
    fn unauthenticated_unlabeled_effectful_service_request_rejects_before_relay() {
        let error = service_request_command_with_state_and_principal(
            r##"{"action":"navigate","params":{"url":"https://example.com"}}"##,
            None,
            None,
            "default",
        )
        .unwrap_err();

        assert!(error.contains("requires serviceName, agentName, and taskName"));
    }

    include!("p300_profile_library.rs");
    include!("p300_siteguides.rs");
    include!("p237_physical_selection.rs");
    include!("p237_http_selection.rs");
    include!("p278_tab_close.rs");

    #[test]
    fn authenticated_operator_focus_survives_dashboard_proxy_and_daemon_verification() {
        const CHILD: &str = "P160_OPERATOR_FOCUS_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let root =
                std::env::temp_dir().join(format!("p160-operator-proof-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&root).unwrap();
            let auth = root.join("dashboard-auth.json");
            std::fs::write(&auth, serde_json::to_vec(&json!({
                "version":1,"createdAt":"fixture","sessionSecret":"ERERERERERERERERERERERERERERERERERERERERERE",
                "users":[
                    {"username":"admin","displayName":"Admin","role":"superuser","passwordHash":"","createdAt":"fixture","bootstrap":false},
                    {"username":"codex","displayName":"Codex","role":"observer","passwordHash":"","createdAt":"fixture","bootstrap":false}
                ]
            })).unwrap()).unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["native::stream::http::tests::authenticated_operator_focus_survives_dashboard_proxy_and_daemon_verification", "--exact", "--nocapture"])
                .env(CHILD, "1")
                .env("HOME", &root)
                .env("AGENT_BROWSER_HOME", root.join(".agent-browser"))
                .env("AGENT_BROWSER_DASHBOARD_AUTH_FILE", &auth)
                .env("AGENT_BROWSER_DASHBOARD_AUTH_DIR", &root)
                .status().unwrap();
            assert!(
                status.success(),
                "isolated operator proof fixture failed: {}",
                root.display()
            );
            std::fs::remove_dir_all(root).unwrap();
            return;
        }
        use crate::connection::stable_time::{fixture_stamp, Fixture};
        let _issued_time = Fixture::set(Ok(fixture_stamp(1_000_000)));
        // Real owner verification supplies an operator absent from the local store.
        let ingress = dashboard_auth::test_ingress::TestIngress::start();
        let identity = dashboard_auth::require_authenticated(
            &[("Cookie".into(), ingress.cookie("operator"))],
            false,
        )
        .unwrap();
        assert_eq!(identity.username, "operator");
        let state: ServiceState = serde_json::from_value(json!({
            "profiles":{"profile-a":{"id":"profile-a"}},
            "browsers":{"browser-a":{"id":"browser-a","profileId":"profile-a","health":"ready","pid":100,
                "activeSessionIds":["session-a"],"displayAllocationId":"display-a"}},
            "tabs":{"target:target-a":{"id":"target:target-a","browserId":"browser-a","targetId":"target-a",
                "sessionId":"session-a","ownerSessionId":"session-a","lifecycle":"ready","principalId":"original-agent"}},
            "remoteViewRoutes":{"route-a":{"id":"route-a","browserId":"browser-a","sessionId":"session-a",
                "displayAllocationId":"display-a","state":"ready","readOnly":false,
                "controllerLeaseId":"controller-a","controllerEpoch":1,"viewerLeaseIds":["controller-a"]}},
            "viewerLeases":{"controller-a":{"id":"controller-a","routeId":"route-a","browserId":"browser-a",
                "viewerId":"dashboard:operator","viewerRole":"controller","state":"controlling",
                "expiresAt":"2099-01-01T00:00:00Z"}}
        })).unwrap();
        let original = serde_json::to_value(&state).unwrap();
        let body = json!({"action":"view_focus","serviceName":"caller-label","agentName":"caller-agent","taskName":"focus",
            "browserId":"browser-a","sessionName":"session-a",
            "params":{"operatorFocus":true,"targetId":"target-a","routeId":"route-a","controllerLeaseId":"controller-a",
            "operatorFocusProofToken":"caller-forged","focusTiming":true,"dashboardSignerStagesMs":{"forged":true}}}).to_string();
        let command = service_request_command_with_dashboard_generation(
            &body,
            Some(&state),
            &identity.username,
            "session-a",
            None,
        )
        .unwrap();
        assert_ne!(command["operatorFocusProofToken"], "caller-forged");
        assert!(command["dashboardSignerStagesMs"]["currentBinding"].is_u64());
        assert!(command["dashboardSignerStagesMs"].get("forged").is_none());
        {
            let _expired_time = Fixture::set(Ok(fixture_stamp(1_031_000)));
            assert_eq!(
                dashboard_auth::verify_operator_focus(&state, &command).unwrap_err(),
                "operator_focus_authority_unproven: signed focus request expired"
            );
        }
        dashboard_auth::verify_operator_focus(&state, &command).unwrap();
        assert_eq!(serde_json::to_value(&state).unwrap(), original);
        // The controller proof admits human focus without borrowing the
        // service caller's child access. Exercise the earlier native binder,
        // which runs before daemon handle validation in the real dispatcher.
        use crate::native::service_store::{LockedServiceStateRepository, ServiceStateRepository};
        let repository = LockedServiceStateRepository::default_json().unwrap();
        repository
            .mutate(|snapshot| {
                *snapshot = state.clone();
                Ok(())
            })
            .unwrap();
        let durable_before = serde_json::to_value(repository.load_snapshot().unwrap()).unwrap();
        let mut daemon =
            crate::native::action_runtime::runtime::DaemonState::new_for_session_with_stream(
                "session-a",
                None,
                None,
            );
        daemon.runtime_owner_binding = Some(
            crate::runtime_owner_transfer::RuntimeOwnerBinding::effect_capable(
                crate::runtime_owner_transfer::OwnerAuthorityClaim {
                    owner_id: "fixture-owner".into(),
                    profile_identity_digest: "0".repeat(64),
                    owner_generation: 1,
                    logical_browser_id: "browser-a".into(),
                    daemon_session_route: "session-a".into(),
                    process_instance_digest: "1".repeat(64),
                },
            ),
        );
        let mut wire_command = command.clone();
        wire_command["connectionInstanceId"] = json!("fixture-native-connection");
        let bound = crate::native::action_runtime::runtime::bind_native_service_tab_command(&wire_command, &daemon)
            .expect("authenticated controller focus must reach native handle validation without a service child grant");
        crate::native::action_runtime::runtime::validate_service_tab_handle_for_daemon(
            bound["serviceTabHandle"].as_object().unwrap(),
            &bound,
            &daemon,
        )
        .unwrap();
        let mut forged = wire_command.clone();
        forged["operatorFocusProofToken"] = json!("forged");
        assert!(
            crate::native::action_runtime::runtime::bind_native_service_tab_command(
                &forged, &daemon
            )
            .is_err()
        );
        let mut ordinary = wire_command.clone();
        ordinary["operatorFocus"] = json!(false);
        assert!(
            crate::native::action_runtime::runtime::bind_native_service_tab_command(
                &ordinary, &daemon
            )
            .is_err()
        );
        assert_eq!(
            serde_json::to_value(repository.load_snapshot().unwrap()).unwrap(),
            durable_before
        );
        let provenance =
            crate::native::service_request_provenance::capture_service_request_provenance(
                &command,
                "request",
                "job",
                "connection",
                "lane",
            );
        assert_eq!(
            provenance.client_subject_id.as_deref(),
            Some("dashboard:operator")
        );
        assert_eq!(provenance.identity_assurance, "authenticated-ingress");
        assert_eq!(provenance.service_name.as_deref(), Some("caller-label"));
        let retained = serde_json::to_string(&provenance).unwrap();
        assert!(!retained.contains(command["operatorFocusProofToken"].as_str().unwrap()));
        for key in [
            "id",
            "browserId",
            "sessionName",
            "targetId",
            "routeId",
            "controllerLeaseId",
        ] {
            let mut changed = command.clone();
            changed[key] = json!("changed");
            assert!(
                dashboard_auth::verify_operator_focus(&state, &changed).is_err(),
                "{key}"
            );
        }
        let mut changed = state.clone();
        changed
            .remote_view_routes
            .get_mut("route-a")
            .unwrap()
            .controller_epoch += 1;
        assert!(dashboard_auth::verify_operator_focus(&changed, &command).is_err());
        // Reassignment can preserve the process and controller epoch. A proof
        // issued for the old native desktop must not authorize the new one.
        let mut reassigned = state.clone();
        reassigned
            .browsers
            .get_mut("browser-a")
            .unwrap()
            .display_allocation_id = Some("display-b".into());
        reassigned
            .remote_view_routes
            .get_mut("route-a")
            .unwrap()
            .display_allocation_id = Some("display-b".into());
        assert!(
            dashboard_auth::verify_operator_focus(&reassigned, &command).is_err(),
            "old desktop focus proof authorized a replacement desktop"
        );
    }

    #[test]
    fn operator_tab_close_requires_authenticated_dashboard_without_accepting_caller_proof() {
        let body = json!({
            "action":"tab_close", "browserId":"browser:managed-a", "sessionName":"task-a",
            "serviceName":"agent-browser-dashboard", "agentName":"operator", "taskName":"Close selected task",
            "params":{"targetId":"target-a","operatorClose":true,"operatorTabCloseProofToken":"caller-forged-close"}
        }).to_string();
        let error = service_request_command_with_state_and_authority(
            &body, None, None, "task-a", None,
        ).expect_err("managed tab closure must not admit a caller label or supplied proof as operator authority");
        let response = error.response();
        assert_eq!(
            response["failure"]["code"], "operator_tab_close_authority_required",
            "{response}"
        );
        assert_eq!(response["failure"]["effectState"], "no_effect");
        assert!(!response.to_string().contains("caller-forged-close"));
    }

    #[test]
    fn operator_focus_labels_and_forged_proof_do_not_authenticate_dashboard() {
        let error = service_request_command_with_state_and_authority(
            r#"{"action":"view_focus","serviceName":"agent-browser-dashboard","agentName":"operator","taskName":"focus","params":{"operatorFocus":true,"operatorFocusProofToken":"forged"}}"#,
            None, None, "default", None,
        ).unwrap_err();
        let response = error.response();
        assert_eq!(
            response["failure"]["code"],
            "operator_focus_authority_required"
        );
        assert_eq!(response["failure"]["effectState"], "no_effect");
        assert_eq!(
            response["failure"]["recommendedAction"],
            "inspect_operator_focus_authority"
        );
        assert!(!response.to_string().contains("forged"));
    }

    #[test]
    fn service_request_rejection_response_exposes_route_conflict_recourse() {
        let response = ServiceRequestRejection::record(
            "http_service_request",
            Some("tab_new"),
            "request-route-conflict",
            "session",
            ServiceRequestIssue::new(
                ServiceRequestIssueKind::RouteHintFailure,
                "service_access_plan_route_browser_conflict",
            ),
        )
        .response();

        assert_eq!(response["success"], false);
        assert_eq!(
            response["failure"]["code"],
            "service_access_plan_route_browser_conflict"
        );
        assert_eq!(response["failure"]["effectState"], "no_effect");
        assert_eq!(
            response["failure"]["recommendedAction"],
            "refresh_access_plan_and_use_exact_route"
        );
    }

    #[test]
    fn authenticated_dashboard_identity_supplies_accountable_fallback() {
        let command = service_request_command_with_state_and_principal(
            r##"{"action":"navigate","params":{"url":"https://example.com"}}"##,
            None,
            Some("admin"),
            "default",
        )
        .unwrap();

        assert_eq!(command["callerId"], "dashboard:admin");
        assert_eq!(command["requestPrincipalSource"], "authenticated_dashboard");
        assert!(command["requestId"]
            .as_str()
            .is_some_and(|value| value.starts_with("http-service-request-navigate-")));
    }

    #[test]
    fn authenticated_cold_profile_request_recovers_its_principal_owned_daemon_lane() {
        use crate::native::service_principal::{
            AuthenticatedServicePrincipal, ServicePrincipalProvenance,
        };

        let authority = AuthenticatedServicePrincipal {
            principal_id: "principal:odollo-fulfillment".to_string(),
            profile_id: "odollo-fedex".to_string(),
            capability_id: "profile-capability-v1:odollo-fedex".to_string(),
            capability_revision: 1,
            provenance: ServicePrincipalProvenance::RegisteredCapability,
        };
        let state = ServiceState {
            profiles: std::collections::BTreeMap::from([(
                "odollo-fedex".to_string(),
                BrowserProfile {
                    id: "odollo-fedex".to_string(),
                    ..BrowserProfile::default()
                },
            )]),
            ..ServiceState::default()
        };
        let body = r##"{
            "action":"tab_new",
            "runtimeProfile":"odollo-fedex",
            "serviceName":"odollo-fulfillment",
            "agentName":"fulfillment-agent",
            "taskName":"fedex-tracking-lookup",
            "url":"about:blank"
        }"##;

        let command = service_request_command_with_state_and_authority(
            body,
            Some(&state),
            None,
            "default",
            Some(&authority),
        )
        .unwrap();
        let relay_session = service_request_relay_session("default", body, &command);

        assert!(relay_session.starts_with("principal-profile-"));
        assert!(service_request_requires_relay_session_recovery(
            "default",
            &relay_session,
            &command
        ));
    }

    #[test]
    fn authenticated_cold_remote_view_request_recovers_its_principal_owned_daemon_lane() {
        use crate::native::service_principal::{
            AuthenticatedServicePrincipal, ServicePrincipalProvenance,
        };

        let authority = AuthenticatedServicePrincipal {
            principal_id: "principal:agent-browser-install".to_string(),
            profile_id: "candidate-presentation".to_string(),
            capability_id: "profile-capability-v1:candidate-presentation".to_string(),
            capability_revision: 1,
            provenance: ServicePrincipalProvenance::RegisteredCapability,
        };
        let state = ServiceState {
            profiles: std::collections::BTreeMap::from([(
                "candidate-presentation".to_string(),
                BrowserProfile {
                    id: "candidate-presentation".to_string(),
                    ..BrowserProfile::default()
                },
            )]),
            ..ServiceState::default()
        };
        let body = r##"{
            "action":"remote_view_open",
            "runtimeProfile":"candidate-presentation",
            "serviceName":"agent-browser-install",
            "agentName":"codex",
            "taskName":"candidate-presentation",
            "params":{"url":"about:blank","viewStreamProvider":"rdp_gateway","originKind":"agent"}
        }"##;

        let command = service_request_command_with_state_and_authority(
            body,
            Some(&state),
            None,
            "default",
            Some(&authority),
        )
        .unwrap();
        let relay_session = service_request_relay_session("default", body, &command);

        assert_eq!(command["action"], "remote_view_open");
        assert!(relay_session.starts_with("principal-profile-"));
        assert_eq!(
            service_daemon_session_recovery_args(&relay_session, Some(&command)),
            vec![
                "--session",
                relay_session.as_str(),
                "--runtime-profile",
                "candidate-presentation",
                "--json",
                "stream",
                "enable",
            ]
        );
        assert!(service_daemon_session_requires_lane_refresh(Some(&command)));
        assert!(service_request_requires_relay_session_recovery(
            "default",
            &relay_session,
            &command
        ));
    }

    #[test]
    fn authenticated_dashboard_generation_is_internal_daemon_command_metadata() {
        let mut command = json!({"action": "service_remote_view_handoff_resolve"});

        apply_dashboard_deployment_generation(&mut command, Some("generation-candidate"));

        assert_eq!(
            command["dashboardDeploymentGeneration"],
            "generation-candidate"
        );
        apply_dashboard_deployment_generation(&mut command, Some("   "));
        assert_eq!(
            command["dashboardDeploymentGeneration"],
            "generation-candidate"
        );
    }

    #[test]
    fn service_request_command_preserves_http_legacy_args_precedence() {
        let command = service_request_command(
            r##"{"action":"navigate","params":{"args":["--from-params"]},"args":{"raw":true}}"##,
        )
        .unwrap();

        assert_eq!(command["args"], json!({"raw": true}));
    }

    #[test]
    fn service_request_error_uses_http_400_envelope() {
        let error =
            service_request_adapter_fixture(r##"{"action":"navigate","jobTimeoutMs":"1000"}"##)
                .unwrap_err();
        assert_eq!(error["status"], "400 Bad Request");
        assert_eq!(
            error["body"]["error"],
            "jobTimeoutMs must be a positive integer"
        );
        assert_eq!(error["body"]["failure"]["code"], "invalid_field_type");
        assert_eq!(error["body"]["failure"]["phase"], "ingress_validation");
        assert_eq!(error["body"]["failure"]["effectState"], "no_effect");
        assert!(error["body"]["id"].is_string());
    }

    #[test]
    fn service_request_handoff_resolution_revives_original_daemon_lane() {
        let body = r#"{"action":"service_remote_view_handoff_resolve","params":{"handoffId":"job-handoff-a"},"serviceName":"agent-browser-dashboard"}"#;
        let state = ServiceState {
            remote_view_handoffs: std::collections::BTreeMap::from([(
                "job-handoff-a".to_string(),
                crate::native::service_model::RemoteViewHandoff {
                    id: "job-handoff-a".to_string(),
                    browser_id: Some("session:original-lane".to_string()),
                    session_name: Some("original-lane".to_string()),
                    ..crate::native::service_model::RemoteViewHandoff::default()
                },
            )]),
            ..ServiceState::default()
        };

        let command = service_request_command_with_state(body, Some(&state)).unwrap();

        assert_eq!(command["browserId"], "session:original-lane");
        assert_eq!(command["sessionName"], "original-lane");
        assert_eq!(
            service_request_relay_session("AgentBrowserDashboard", body, &command),
            "original-lane"
        );
        assert!(service_request_requires_relay_session_recovery(
            "AgentBrowserDashboard",
            "original-lane",
            &command
        ));
    }

    #[test]
    fn service_request_relay_session_routes_view_focus_to_requested_daemon_session() {
        let body = r##"{"action":"view_focus","params":{"sessionName":"odollo-carrier-ups","targetId":"target-1"},"serviceName":"agent-browser-dashboard"}"##;
        let command = service_request_command(body).unwrap();

        assert_eq!(
            service_request_relay_session("AgentBrowserDashboard", body, &command),
            "odollo-carrier-ups"
        );
    }

    #[test]
    fn service_request_relay_session_routes_view_focus_from_browser_id() {
        let body = r##"{"action":"view_focus","params":{"browserId":"session:odollo-carrier-ups","targetId":"target-1"},"serviceName":"agent-browser-dashboard"}"##;
        let command = service_request_command(body).unwrap();

        assert_eq!(
            service_request_relay_session("AgentBrowserDashboard", body, &command),
            "odollo-carrier-ups"
        );
    }

    #[test]
    fn service_request_relay_session_routes_view_takeover_to_requested_daemon_session() {
        let body = r##"{"action":"view_takeover","params":{"sessionName":"odollo-carrier-ups","streamId":"rdp-guac","provider":"rdp_gateway","openMode":"iframe"},"serviceName":"agent-browser-dashboard"}"##;
        let command = service_request_command(body).unwrap();

        assert_eq!(
            service_request_relay_session("AgentBrowserDashboard", body, &command),
            "odollo-carrier-ups"
        );
        assert_eq!(command["streamId"], "rdp-guac");
        assert_eq!(command["provider"], "rdp_gateway");
        assert_eq!(command["openMode"], "iframe");
    }

    #[test]
    fn service_request_relay_session_routes_viewer_lease_actions_to_requested_daemon_session() {
        for action in [
            "service_viewer_lease_request",
            "service_viewer_lease_heartbeat",
            "service_viewer_lease_release",
            "service_controller_lease_takeover",
        ] {
            let body = format!(
                r##"{{"action":"{action}","params":{{"sessionName":"p158-external-vantage-e4","browserId":"session:p158-external-vantage-e4","routeId":"development-route-1"}},"serviceName":"routing-fixture","agentName":"test-agent","taskName":"lease-routing"}}"##
            );
            // This test covers routing of attributed service requests, not an
            // authenticated dashboard account or its controller permissions.
            let command = service_request_command_with_state_and_principal(
                &body,
                None,
                None,
                "AgentBrowserDashboard",
            )
            .unwrap();

            assert_eq!(
                service_request_relay_session("AgentBrowserDashboard", &body, &command),
                "p158-external-vantage-e4",
                "action {action}"
            );
        }
    }

    #[test]
    fn service_request_relay_session_keeps_non_focus_requests_on_service_daemon() {
        let body = r##"{"action":"navigate","params":{"url":"https://example.com","sessionName":"odollo-carrier-ups"},"serviceName":"agent-browser-dashboard"}"##;
        let command = service_request_command(body).unwrap();

        assert_eq!(
            service_request_relay_session("AgentBrowserDashboard", body, &command),
            "AgentBrowserDashboard"
        );
    }

    #[test]
    fn service_request_relay_session_routes_non_focus_top_level_reuse_hint() {
        let body = r##"{"action":"tab_new","browserId":"session:odollo-carrier-ups","sessionName":"odollo-carrier-ups","serviceName":"agent-browser-dashboard"}"##;
        let command = service_request_command(body).unwrap();

        assert_eq!(
            service_request_relay_session("AgentBrowserDashboard", body, &command),
            "odollo-carrier-ups"
        );
    }

    #[test]
    fn unsafe_claim_any_recovers_the_explicit_relay_session_for_any_client() {
        let command = json!({
            "action": "tab_new",
            "sessionName": "foreign-session",
            "runtimeProfile": "foreign-profile",
            "profileLeaseUnsafeClaim": {
                "applied": true,
                "mode": "unsafe_claim_any"
            }
        });

        assert!(service_request_requires_relay_session_recovery(
            "AgentBrowserDashboard",
            "foreign-session",
            &command,
        ));
    }

    #[test]
    fn desktop_capture_browser_identity_does_not_select_a_daemon_lane() {
        let body = r##"{"action":"desktop_capture","browserId":"browser-rdp-1","serviceName":"desktop-observer","agentName":"codex","taskName":"capture"}"##;
        let command = service_request_command(body).unwrap();

        assert_eq!(
            service_request_relay_session("AgentBrowserDashboard", body, &command),
            "AgentBrowserDashboard"
        );

        let narrowed = r##"{"action":"desktop_capture","browserId":"browser-rdp-1","sessionName":"rdp-session","serviceName":"desktop-observer","agentName":"codex","taskName":"capture"}"##;
        let command = service_request_command(narrowed).unwrap();
        assert_eq!(
            service_request_relay_session("AgentBrowserDashboard", narrowed, &command),
            "rdp-session"
        );
    }

    #[test]
    fn desktop_locate_browser_identity_does_not_select_a_daemon_lane() {
        let body = r##"{"action":"desktop_locate","browserId":"browser-rdp-1","locator":{"locatorId":"p110-control-v1"},"serviceName":"desktop-observer","agentName":"codex","taskName":"locate"}"##;
        let command = service_request_command(body).unwrap();

        assert_eq!(
            service_request_relay_session("AgentBrowserDashboard", body, &command),
            "AgentBrowserDashboard"
        );

        let narrowed = r##"{"action":"desktop_locate","browserId":"browser-rdp-1","sessionName":"rdp-session","locator":{"locatorId":"p110-control-v1"},"serviceName":"desktop-observer","agentName":"codex","taskName":"locate"}"##;
        let command = service_request_command(narrowed).unwrap();
        assert_eq!(
            service_request_relay_session("AgentBrowserDashboard", narrowed, &command),
            "rdp-session"
        );
    }

    #[test]
    fn desktop_interact_browser_identity_does_not_select_a_daemon_lane() {
        let body = r##"{"action":"desktop_interact","browserId":"browser-rdp-1","controllerLeaseId":"lease-1","operationId":"operation-1","recipe":{"recipeId":"p110-foundation-stress-v1"},"serviceName":"DesktopInteractor","agentName":"fixture-agent","taskName":"verify"}"##;
        let command = service_request_adapter_fixture_for_session(body, "default").unwrap();
        assert_eq!(command["sessionName"], "default");
        assert_eq!(command["requestPrincipalSource"], "attribution_tuple_v1");
        assert_eq!(
            service_request_relay_session("default", body, &command),
            "default"
        );

        let generic_request: Value = serde_json::from_str(body).unwrap();
        let generic_mcp =
            crate::mcp::service_request_adapter_fixture_for_session(&generic_request, "default")
                .unwrap();
        let dedicated_mcp = crate::mcp::desktop_interact_adapter_fixture_for_session(
            &json!({
                "browserId": "browser-rdp-1",
                "controllerLeaseId": "lease-1",
                "operationId": "operation-1",
                "recipeId": "p110-foundation-stress-v1",
                "serviceName": "DesktopInteractor",
                "agentName": "fixture-agent",
                "taskName": "verify"
            }),
            "default",
        )
        .unwrap();
        for normalized in [&generic_mcp, &dedicated_mcp] {
            assert_eq!(normalized["sessionName"], "default");
            assert_eq!(
                normalized["operationPrincipalId"],
                command["operationPrincipalId"]
            );
            assert_eq!(normalized["requestPrincipalSource"], "attribution_tuple_v1");
        }

        let narrowed = r##"{"action":"desktop_interact","browserId":"browser-rdp-1","sessionName":"rdp-session","controllerLeaseId":"lease-1","operationId":"operation-2","recipe":{"recipeId":"p110-foundation-stress-v1"},"serviceName":"DesktopInteractor","agentName":"fixture-agent","taskName":"verify"}"##;
        let command = service_request_adapter_fixture_for_session(narrowed, "default").unwrap();
        assert_eq!(
            service_request_relay_session("default", narrowed, &command),
            "rdp-session"
        );
    }

    #[test]
    fn desktop_prompt_observe_browser_identity_does_not_select_a_daemon_lane() {
        let body = r##"{"action":"desktop_prompt_observe","browserId":"browser-rdp-1","promptProfileId":"p110-external-prompt-v1","serviceName":"DesktopPromptObserver","agentName":"fixture-agent","taskName":"observe"}"##;
        let command = service_request_command(body).unwrap();
        assert_eq!(
            service_request_relay_session("default", body, &command),
            "default"
        );

        let narrowed = r##"{"action":"desktop_prompt_observe","browserId":"browser-rdp-1","sessionName":"rdp-session","promptProfileId":"p110-external-prompt-v1","serviceName":"DesktopPromptObserver","agentName":"fixture-agent","taskName":"observe"}"##;
        let command = service_request_command(narrowed).unwrap();
        assert_eq!(
            service_request_relay_session("default", narrowed, &command),
            "rdp-session"
        );
    }

    #[test]
    fn service_remote_view_route_preflight_command_maps_query() {
        let command = service_remote_view_route_preflight_command(Some(
            "routeId=guac-1&displayAllocationId=display-1&browserId=session%3Aabc&sessionName=abc&frameUrl=http%3A%2F%2F127.0.0.1%2Fguacamole%2F%23%2Fclient%2F1&jobTimeoutMs=2500&serviceName=RemoteView&agentName=codex&taskName=preflight",
        ))
        .unwrap();

        assert_eq!(command["action"], "service_remote_view_route_preflight");
        assert_eq!(command["browserId"], "session:abc");
        assert_eq!(command["sessionName"], "abc");
        assert_eq!(command["jobTimeoutMs"], 2500);
        assert_eq!(command["serviceName"], "RemoteView");
        assert_eq!(command["params"]["routeId"], "guac-1");
        assert_eq!(command["params"]["displayAllocationId"], "display-1");
        assert_eq!(
            command["params"]["frameUrl"],
            "http://127.0.0.1/guacamole/#/client/1"
        );
    }

    #[test]
    fn browser_api_command_maps_named_post_routes() {
        let navigate = browser_api_command(
            "POST",
            "/api/browser/navigate",
            None,
            r##"{"url":"https://example.com","waitUntil":"load","serviceName":"JournalDownloader"}"##,
        )
        .unwrap()
        .unwrap();
        let back = browser_api_command("POST", "/api/browser/back", None, "{}")
            .unwrap()
            .unwrap();
        let forward = browser_api_command("POST", "/api/browser/forward", None, "{}")
            .unwrap()
            .unwrap();
        let reload = browser_api_command("POST", "/api/browser/reload", None, "{}")
            .unwrap()
            .unwrap();
        let new_tab = browser_api_command(
            "POST",
            "/api/browser/new-tab",
            None,
            r##"{"url":"about:blank"}"##,
        )
        .unwrap()
        .unwrap();
        let switch_tab =
            browser_api_command("POST", "/api/browser/switch-tab", None, r##"{"index":0}"##)
                .unwrap()
                .unwrap();
        let close_tab =
            browser_api_command("POST", "/api/browser/close-tab", None, r##"{"index":1}"##)
                .unwrap()
                .unwrap();
        let viewport = browser_api_command(
            "POST",
            "/api/browser/viewport",
            None,
            r##"{"width":800,"height":600,"deviceScaleFactor":2,"mobile":true}"##,
        )
        .unwrap()
        .unwrap();
        let user_agent = browser_api_command(
            "POST",
            "/api/browser/user-agent",
            None,
            r##"{"userAgent":"TestBot/1.0"}"##,
        )
        .unwrap()
        .unwrap();
        let media = browser_api_command(
            "POST",
            "/api/browser/media",
            None,
            r##"{"colorScheme":"dark","reducedMotion":"reduce"}"##,
        )
        .unwrap()
        .unwrap();
        let timezone = browser_api_command(
            "POST",
            "/api/browser/timezone",
            None,
            r##"{"timezoneId":"America/Chicago"}"##,
        )
        .unwrap()
        .unwrap();
        let locale = browser_api_command(
            "POST",
            "/api/browser/locale",
            None,
            r##"{"locale":"en-US"}"##,
        )
        .unwrap()
        .unwrap();
        let geolocation = browser_api_command(
            "POST",
            "/api/browser/geolocation",
            None,
            r##"{"latitude":41.8781,"longitude":-87.6298,"accuracy":10}"##,
        )
        .unwrap()
        .unwrap();
        let permissions = browser_api_command(
            "POST",
            "/api/browser/permissions",
            None,
            r##"{"permissions":["geolocation"]}"##,
        )
        .unwrap()
        .unwrap();
        let cookies_get = browser_api_command("POST", "/api/browser/cookies/get", None, "{}")
            .unwrap()
            .unwrap();
        let cookies_set = browser_api_command(
            "POST",
            "/api/browser/cookies/set",
            None,
            r##"{"name":"smoke","value":"ok"}"##,
        )
        .unwrap()
        .unwrap();
        let cookies_clear = browser_api_command("POST", "/api/browser/cookies/clear", None, "{}")
            .unwrap()
            .unwrap();
        let storage_get = browser_api_command(
            "POST",
            "/api/browser/storage/get",
            None,
            r##"{"type":"local","key":"smoke"}"##,
        )
        .unwrap()
        .unwrap();
        let storage_set = browser_api_command(
            "POST",
            "/api/browser/storage/set",
            None,
            r##"{"type":"local","key":"smoke","value":"ok"}"##,
        )
        .unwrap()
        .unwrap();
        let storage_clear = browser_api_command(
            "POST",
            "/api/browser/storage/clear",
            None,
            r##"{"type":"local"}"##,
        )
        .unwrap()
        .unwrap();
        let console =
            browser_api_command("POST", "/api/browser/console", None, r##"{"clear":true}"##)
                .unwrap()
                .unwrap();
        let errors = browser_api_command("POST", "/api/browser/errors", None, "{}")
            .unwrap()
            .unwrap();
        let set_content = browser_api_command(
            "POST",
            "/api/browser/set-content",
            None,
            r##"{"html":"<h1>Ready</h1>"}"##,
        )
        .unwrap()
        .unwrap();
        let headers = browser_api_command(
            "POST",
            "/api/browser/headers",
            None,
            r##"{"headers":{"X-Smoke":"ok"}}"##,
        )
        .unwrap()
        .unwrap();
        let offline = browser_api_command(
            "POST",
            "/api/browser/offline",
            None,
            r##"{"offline":true}"##,
        )
        .unwrap()
        .unwrap();
        let dialog = browser_api_command(
            "POST",
            "/api/browser/dialog",
            None,
            r##"{"response":"status"}"##,
        )
        .unwrap()
        .unwrap();
        let clipboard = browser_api_command(
            "POST",
            "/api/browser/clipboard",
            None,
            r##"{"operation":"write","text":"ok"}"##,
        )
        .unwrap()
        .unwrap();
        let upload = browser_api_command(
            "POST",
            "/api/browser/upload",
            None,
            r##"{"selector":"#file","files":["/tmp/file.txt"]}"##,
        )
        .unwrap()
        .unwrap();
        let download = browser_api_command(
            "POST",
            "/api/browser/download",
            None,
            r##"{"selector":"#download","path":"/tmp/download.txt"}"##,
        )
        .unwrap()
        .unwrap();
        let wait_for_download = browser_api_command(
            "POST",
            "/api/browser/wait-for-download",
            None,
            r##"{"path":"/tmp/download.txt"}"##,
        )
        .unwrap()
        .unwrap();
        let pdf = browser_api_command(
            "POST",
            "/api/browser/pdf",
            None,
            r##"{"path":"/tmp/page.pdf"}"##,
        )
        .unwrap()
        .unwrap();
        let response_body = browser_api_command(
            "POST",
            "/api/browser/response-body",
            None,
            r##"{"url":"/api/data"}"##,
        )
        .unwrap()
        .unwrap();
        let har_start = browser_api_command("POST", "/api/browser/har/start", None, "{}")
            .unwrap()
            .unwrap();
        let har_stop = browser_api_command(
            "POST",
            "/api/browser/har/stop",
            None,
            r##"{"path":"/tmp/capture.har"}"##,
        )
        .unwrap()
        .unwrap();
        let route = browser_api_command(
            "POST",
            "/api/browser/route",
            None,
            r##"{"url":"**/api/*","abort":true}"##,
        )
        .unwrap()
        .unwrap();
        let unroute = browser_api_command(
            "POST",
            "/api/browser/unroute",
            None,
            r##"{"url":"**/api/*"}"##,
        )
        .unwrap()
        .unwrap();
        let requests = browser_api_command(
            "POST",
            "/api/browser/requests",
            None,
            r##"{"filter":"/pixel","method":"GET","status":"2xx"}"##,
        )
        .unwrap()
        .unwrap();
        let request_detail = browser_api_command(
            "POST",
            "/api/browser/request-detail",
            None,
            r##"{"requestId":"request-1"}"##,
        )
        .unwrap()
        .unwrap();
        let click = browser_api_command(
            "POST",
            "/api/browser/click",
            None,
            r##"{"selector":"#ready","captureClipboardWrite":true,"serviceName":"JournalDownloader"}"##,
        )
        .unwrap()
        .unwrap();
        let fill = browser_api_command(
            "POST",
            "/api/browser/fill",
            None,
            r##"{"selector":"#name","value":"Ada"}"##,
        )
        .unwrap()
        .unwrap();
        let snapshot = browser_api_command(
            "POST",
            "/api/browser/snapshot",
            None,
            r#"{"selector":"main","interactive":true}"#,
        )
        .unwrap()
        .unwrap();
        let screenshot = browser_api_command(
            "POST",
            "/api/browser/screenshot",
            None,
            r#"{"selector":"main","fullPage":true}"#,
        )
        .unwrap()
        .unwrap();
        let wait = browser_api_command(
            "POST",
            "/api/browser/wait",
            None,
            r##"{"selector":"#ready","state":"visible","timeoutMs":1000}"##,
        )
        .unwrap()
        .unwrap();
        let type_text = browser_api_command(
            "POST",
            "/api/browser/type",
            None,
            r##"{"selector":"#name","text":" Jr","delayMs":1}"##,
        )
        .unwrap()
        .unwrap();
        let press = browser_api_command("POST", "/api/browser/press", None, r#"{"key":"Enter"}"#)
            .unwrap()
            .unwrap();
        let hover = browser_api_command(
            "POST",
            "/api/browser/hover",
            None,
            r##"{"selector":"#ready"}"##,
        )
        .unwrap()
        .unwrap();
        let select = browser_api_command(
            "POST",
            "/api/browser/select",
            None,
            r##"{"selector":"#choice","values":["b"]}"##,
        )
        .unwrap()
        .unwrap();
        let get_text = browser_api_command(
            "POST",
            "/api/browser/get-text",
            None,
            r##"{"selector":"#ready"}"##,
        )
        .unwrap()
        .unwrap();
        let get_value = browser_api_command(
            "POST",
            "/api/browser/get-value",
            None,
            r##"{"selector":"#name"}"##,
        )
        .unwrap()
        .unwrap();
        let is_visible = browser_api_command(
            "POST",
            "/api/browser/is-visible",
            None,
            r##"{"selector":"#ready"}"##,
        )
        .unwrap()
        .unwrap();
        let get_attribute = browser_api_command(
            "POST",
            "/api/browser/get-attribute",
            None,
            r##"{"selector":"#ready","attribute":"id"}"##,
        )
        .unwrap()
        .unwrap();
        let get_html = browser_api_command(
            "POST",
            "/api/browser/get-html",
            None,
            r##"{"selector":"#box"}"##,
        )
        .unwrap()
        .unwrap();
        let get_styles = browser_api_command(
            "POST",
            "/api/browser/get-styles",
            None,
            r##"{"selector":"#box","properties":["display","width"]}"##,
        )
        .unwrap()
        .unwrap();
        let count = browser_api_command(
            "POST",
            "/api/browser/count",
            None,
            r##"{"selector":".item"}"##,
        )
        .unwrap()
        .unwrap();
        let get_box = browser_api_command(
            "POST",
            "/api/browser/get-box",
            None,
            r##"{"selector":"#box"}"##,
        )
        .unwrap()
        .unwrap();
        let is_enabled = browser_api_command(
            "POST",
            "/api/browser/is-enabled",
            None,
            r##"{"selector":"#name"}"##,
        )
        .unwrap()
        .unwrap();
        let is_checked = browser_api_command(
            "POST",
            "/api/browser/is-checked",
            None,
            r##"{"selector":"#remember"}"##,
        )
        .unwrap()
        .unwrap();
        let check = browser_api_command(
            "POST",
            "/api/browser/check",
            None,
            r##"{"selector":"#remember"}"##,
        )
        .unwrap()
        .unwrap();
        let uncheck = browser_api_command(
            "POST",
            "/api/browser/uncheck",
            None,
            r##"{"selector":"#remember"}"##,
        )
        .unwrap()
        .unwrap();
        let scroll = browser_api_command(
            "POST",
            "/api/browser/scroll",
            None,
            r##"{"direction":"down","amount":200}"##,
        )
        .unwrap()
        .unwrap();
        let scroll_into_view = browser_api_command(
            "POST",
            "/api/browser/scroll-into-view",
            None,
            r##"{"selector":"#box"}"##,
        )
        .unwrap()
        .unwrap();
        let focus = browser_api_command(
            "POST",
            "/api/browser/focus",
            None,
            r##"{"selector":"#name"}"##,
        )
        .unwrap()
        .unwrap();
        let clear = browser_api_command(
            "POST",
            "/api/browser/clear",
            None,
            r##"{"selector":"#name"}"##,
        )
        .unwrap()
        .unwrap();

        assert_eq!(navigate["action"], "navigate");
        assert_eq!(navigate["url"], "https://example.com");
        assert_eq!(navigate["waitUntil"], "load");
        assert_eq!(navigate["serviceName"], "JournalDownloader");
        assert_eq!(back["action"], "back");
        assert_eq!(forward["action"], "forward");
        assert_eq!(reload["action"], "reload");
        assert_eq!(new_tab["action"], "tab_new");
        assert_eq!(new_tab["url"], "about:blank");
        assert_eq!(switch_tab["action"], "tab_switch");
        assert_eq!(switch_tab["index"], 0);
        assert_eq!(close_tab["action"], "tab_close");
        assert_eq!(close_tab["index"], 1);
        assert_eq!(viewport["action"], "viewport");
        assert_eq!(viewport["width"], 800);
        assert_eq!(viewport["height"], 600);
        assert_eq!(viewport["deviceScaleFactor"], 2);
        assert_eq!(viewport["mobile"], true);
        assert_eq!(user_agent["action"], "user_agent");
        assert_eq!(user_agent["userAgent"], "TestBot/1.0");
        assert_eq!(media["action"], "emulatemedia");
        assert_eq!(media["colorScheme"], "dark");
        assert_eq!(timezone["action"], "timezone");
        assert_eq!(timezone["timezoneId"], "America/Chicago");
        assert_eq!(locale["action"], "locale");
        assert_eq!(locale["locale"], "en-US");
        assert_eq!(geolocation["action"], "geolocation");
        assert_eq!(geolocation["latitude"], 41.8781);
        assert_eq!(permissions["action"], "permissions");
        assert_eq!(permissions["permissions"][0], "geolocation");
        assert_eq!(cookies_get["action"], "cookies_get");
        assert_eq!(cookies_set["action"], "cookies_set");
        assert_eq!(cookies_set["name"], "smoke");
        assert_eq!(cookies_clear["action"], "cookies_clear");
        assert_eq!(storage_get["action"], "storage_get");
        assert_eq!(storage_get["type"], "local");
        assert_eq!(storage_set["action"], "storage_set");
        assert_eq!(storage_set["key"], "smoke");
        assert_eq!(storage_clear["action"], "storage_clear");
        assert_eq!(console["action"], "console");
        assert_eq!(console["clear"], true);
        assert_eq!(errors["action"], "errors");
        assert_eq!(set_content["action"], "setcontent");
        assert_eq!(set_content["html"], "<h1>Ready</h1>");
        assert_eq!(headers["action"], "headers");
        assert_eq!(headers["headers"]["X-Smoke"], "ok");
        assert_eq!(offline["action"], "offline");
        assert_eq!(offline["offline"], true);
        assert_eq!(dialog["action"], "dialog");
        assert_eq!(dialog["response"], "status");
        assert_eq!(clipboard["action"], "clipboard");
        assert_eq!(clipboard["operation"], "write");
        assert_eq!(upload["action"], "upload");
        assert_eq!(upload["selector"], "#file");
        assert_eq!(download["action"], "download");
        assert_eq!(download["path"], "/tmp/download.txt");
        assert_eq!(wait_for_download["action"], "waitfordownload");
        assert_eq!(wait_for_download["path"], "/tmp/download.txt");
        assert_eq!(pdf["action"], "pdf");
        assert_eq!(pdf["path"], "/tmp/page.pdf");
        assert_eq!(response_body["action"], "responsebody");
        assert_eq!(response_body["url"], "/api/data");
        assert_eq!(har_start["action"], "har_start");
        assert_eq!(har_stop["action"], "har_stop");
        assert_eq!(har_stop["path"], "/tmp/capture.har");
        assert_eq!(route["action"], "route");
        assert_eq!(route["url"], "**/api/*");
        assert_eq!(unroute["action"], "unroute");
        assert_eq!(unroute["url"], "**/api/*");
        assert_eq!(requests["action"], "requests");
        assert_eq!(requests["status"], "2xx");
        assert_eq!(request_detail["action"], "request_detail");
        assert_eq!(request_detail["requestId"], "request-1");
        assert_eq!(click["action"], "click");
        assert_eq!(click["selector"], "#ready");
        assert_eq!(click["captureClipboardWrite"], true);
        assert_eq!(click["serviceName"], "JournalDownloader");
        assert_eq!(fill["action"], "fill");
        assert_eq!(fill["value"], "Ada");
        assert_eq!(snapshot["action"], "snapshot");
        assert_eq!(snapshot["interactive"], true);
        assert_eq!(screenshot["action"], "screenshot");
        assert_eq!(screenshot["fullPage"], true);
        assert_eq!(wait["action"], "wait");
        assert_eq!(wait["state"], "visible");
        assert_eq!(type_text["action"], "type");
        assert_eq!(type_text["text"], " Jr");
        assert_eq!(press["action"], "press");
        assert_eq!(press["key"], "Enter");
        assert_eq!(hover["action"], "hover");
        assert_eq!(select["action"], "select");
        assert_eq!(select["values"][0], "b");
        assert_eq!(get_text["action"], "gettext");
        assert_eq!(get_value["action"], "inputvalue");
        assert_eq!(is_visible["action"], "isvisible");
        assert_eq!(get_attribute["action"], "getattribute");
        assert_eq!(get_attribute["attribute"], "id");
        assert_eq!(get_html["action"], "innerhtml");
        assert_eq!(get_styles["action"], "styles");
        assert_eq!(count["action"], "count");
        assert_eq!(get_box["action"], "boundingbox");
        assert_eq!(is_enabled["action"], "isenabled");
        assert_eq!(is_checked["action"], "ischecked");
        assert_eq!(check["action"], "check");
        assert_eq!(uncheck["action"], "uncheck");
        assert_eq!(scroll["action"], "scroll");
        assert_eq!(scroll["direction"], "down");
        assert_eq!(scroll_into_view["action"], "scrollintoview");
        assert_eq!(focus["action"], "focus");
        assert_eq!(clear["action"], "clear");
    }

    #[test]
    fn browser_api_command_rejects_invalid_arguments() {
        let tabs_err = browser_api_command("GET", "/api/browser/tabs", Some("verbose=maybe"), "")
            .unwrap()
            .unwrap_err();
        let body_err = browser_api_command("POST", "/api/browser/click", None, "[]")
            .unwrap()
            .unwrap_err();

        assert!(tabs_err.contains("Invalid verbose value"));
        assert!(body_err.contains("JSON object"));
        assert!(browser_api_command("GET", "/api/browser/unknown", None, "").is_none());
    }

    #[test]
    fn service_incident_mutation_command_maps_query() {
        let cmd = service_incident_mutation_command(
            "service_incident_acknowledge",
            "incident-123",
            Some("by=operator&note=triaged"),
        );

        assert_eq!(cmd["action"], "service_incident_acknowledge");
        assert_eq!(cmd["incidentId"], "incident-123");
        assert_eq!(cmd["by"], "operator");
        assert_eq!(cmd["note"], "triaged");
    }

    #[test]
    fn service_job_cancel_command_maps_id() {
        let cmd = service_job_cancel_command("job-123");

        assert_eq!(cmd["action"], "service_job_cancel");
        assert_eq!(cmd["jobId"], "job-123");
    }

    #[test]
    fn service_browser_capability_registry_upsert_command_maps_record_path() {
        let cmd = service_browser_capability_registry_upsert_command(
            "browserHosts",
            "local-linux",
            r#"{"name":"Local Linux host"}"#,
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_browser_capability_registry_upsert");
        assert_eq!(cmd["collection"], "browserHosts");
        assert_eq!(cmd["recordId"], "local-linux");
        assert_eq!(cmd["record"]["name"], "Local Linux host");
        assert_eq!(
            service_browser_capability_registry_record_id(
                "/api/service/browser-capability-registry/browserHosts/local-linux",
            ),
            Some(("browserHosts", "local-linux"))
        );
        assert_eq!(
            service_browser_capability_registry_record_id(
                "/api/service/browser-capability-registry/browserHosts/local-linux/extra",
            ),
            None
        );
    }

    #[test]
    fn service_jobs_command_rejects_invalid_state() {
        let err = service_jobs_command(Some("state=broken")).unwrap_err();

        assert!(err.contains("Invalid state value"));
    }

    #[test]
    fn service_events_command_rejects_unknown_query() {
        let err = service_events_command(Some("bogus=true")).unwrap_err();

        assert!(err.contains("Unknown service events query parameter"));
    }

    #[test]
    fn service_events_command_rejects_invalid_kind() {
        let err = service_events_command(Some("kind=crash")).unwrap_err();

        assert!(err.contains("Invalid kind value"));
    }

    #[test]
    fn service_incidents_command_rejects_invalid_state() {
        let err = service_incidents_command(Some("state=failed")).unwrap_err();

        assert!(err.contains("Invalid state value"));
    }

    #[test]
    fn service_incidents_command_rejects_invalid_severity() {
        let err = service_incidents_command(Some("severity=panic")).unwrap_err();

        assert!(err.contains("Invalid severity value"));
    }

    #[test]
    fn service_incidents_command_rejects_invalid_escalation() {
        let err = service_incidents_command(Some("escalation=panic")).unwrap_err();

        assert!(err.contains("Invalid escalation value"));
    }

    #[test]
    fn service_incidents_command_rejects_invalid_handling_state() {
        let err = service_incidents_command(Some("handling-state=active")).unwrap_err();

        assert!(err.contains("Invalid handlingState value"));
    }

    #[test]
    fn service_incidents_command_rejects_invalid_summary() {
        let err = service_incidents_command(Some("summary=yes")).unwrap_err();

        assert!(err.contains("Invalid summary value"));
    }

    #[test]
    fn service_incidents_command_rejects_unknown_query() {
        let err = service_incidents_command(Some("bogus=true")).unwrap_err();

        assert!(err.contains("Unknown service incidents query parameter"));
    }
}

pub(super) fn serve_embedded_file(url_path: &str) -> (&'static str, &'static str, Vec<u8>) {
    let clean = url_path
        .split(['?', '#'])
        .next()
        .unwrap_or(url_path)
        .trim_start_matches('/')
        .trim_end_matches('/');
    let key = if clean.is_empty() {
        "index.html"
    } else {
        clean
    };

    let extensionless_route = key
        .rsplit('/')
        .next()
        .map(|segment| !segment.contains('.'))
        .unwrap_or(true);
    let html_route_key = extensionless_route.then(|| format!("{key}.html"));
    let asset = DashboardAssets::get(key)
        .map(|content| (key, content))
        .or_else(|| {
            html_route_key
                .as_deref()
                .and_then(DashboardAssets::get)
                .map(|content| (html_route_key.as_deref().unwrap_or("index.html"), content))
        })
        .or_else(|| {
            extensionless_route
                .then(|| DashboardAssets::get("index.html").map(|content| ("index.html", content)))
                .flatten()
        });

    match asset {
        Some((asset_key, content)) => {
            let ext = asset_key.rsplit('.').next().unwrap_or("");
            let ct = content_type_for_dashboard_asset(ext);
            ("200 OK", ct, content.data.to_vec())
        }
        None => (
            "404 Not Found",
            "text/html; charset=utf-8",
            b"<html><body><p>404 Not Found</p></body></html>".to_vec(),
        ),
    }
}

fn content_type_for_dashboard_asset(ext: &str) -> &'static str {
    match ext {
        "html" => "text/html; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod dashboard_asset_tests {
    #[test]
    fn dashboard_static_delivery_gzip_round_trip_and_immutable_cache() {
        use std::io::Read;
        let Some(path) = super::DashboardAssets::iter().find(|name| {
            name.starts_with("_next/static/")
                && name.ends_with(".js")
                && super::DashboardAssets::get(name).is_some_and(|asset| asset.data.len() > 4096)
        }) else {
            // Rust-only builds may carry only the placeholder HTML. Encoding
            // fixtures remain unconditional; candidate HTTP acceptance uses
            // the actual built dashboard assets.
            return;
        };
        let path = format!("/{path}");
        let identity = super::dashboard_asset_response(&path, &[]);
        let encoded = super::dashboard_asset_response(
            &path,
            &[("accept-encoding".into(), "br, gzip".into())],
        );
        let split = |bytes: &[u8]| bytes.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let offset = split(&encoded);
        let headers = std::str::from_utf8(&encoded[..offset]).unwrap();
        assert!(headers.contains("Content-Encoding: gzip\r\n"), "{headers}");
        assert!(headers.contains("Vary: Accept-Encoding\r\n"));
        assert!(headers.contains("Cache-Control: public, max-age=31536000, immutable\r\n"));
        assert!(headers.contains(&format!("Content-Length: {}\r\n", encoded.len() - offset)));
        let mut decoded = Vec::new();
        flate2::read::GzDecoder::new(&encoded[offset..])
            .read_to_end(&mut decoded)
            .unwrap();
        assert_eq!(decoded, identity[split(&identity)..]);
        assert!(encoded.len() < identity.len() / 2);
        let identity_headers = std::str::from_utf8(&identity[..split(&identity)]).unwrap();
        assert!(identity_headers.contains("Vary: Accept-Encoding\r\n"));
        assert!(!identity_headers.contains("Content-Encoding:"));
        for value in ["br", "gzip;q=0", "*;q=1, gzip;q=0", "gzip;q=bogus"] {
            let refused =
                super::dashboard_asset_response(&path, &[("accept-encoding".into(), value.into())]);
            assert_eq!(refused, identity, "{value}");
        }
    }

    #[test]
    fn dashboard_static_delivery_encoding_fixture_without_dashboard_build() {
        use std::io::Read;
        let identity = b"synthetic public JavaScript fixture;".repeat(1024);
        let encoded = super::gzip_dashboard_identity(&identity).unwrap();
        let mut decoded = Vec::new();
        flate2::read::GzDecoder::new(encoded.as_slice())
            .read_to_end(&mut decoded)
            .unwrap();
        assert_eq!(decoded, identity);
        assert!(encoded.len() < identity.len() / 2);
        assert!(super::gzip_dashboard_identity(b"small asset").is_none());
    }

    #[test]
    fn dashboard_static_delivery_negotiation_and_hash_boundaries() {
        for value in ["gzip", "GZIP;Q=0.5", "br, gzip;q=1.000", "*;q=0.001"] {
            assert!(
                super::accepts_dashboard_gzip(&[("Accept-Encoding".into(), value.into())]),
                "{value}"
            );
        }
        for value in [
            "",
            "br",
            "gzip;q=0.000",
            "gzip;q=1.001",
            "gzip;q=1e0",
            "gzip;q=0.0001",
            "gzip;q=nan",
            "gzip;q=0;q=1",
            "*;q=1, gzip;q=0",
        ] {
            assert!(
                !super::accepts_dashboard_gzip(&[("accept-encoding".into(), value.into())]),
                "{value}"
            );
        }
        assert!(!super::accepts_dashboard_gzip(&[
            ("accept-encoding".into(), "gzip".into()),
            ("accept-encoding".into(), "gzip;q=0".into())
        ]));
        for path in [
            "_next/static/chunks/0123456789abcdef.js",
            "_next/static/chunks/turbopack-0123456789abcdef.js",
            "_next/static/media/0123456789abcdef-s.p.woff2",
        ] {
            assert!(super::hashed_dashboard_asset(path));
        }
        for path in [
            "_next/static/chunks/main.js",
            "_next/static/chunks/deadbeef.js",
            "_next/static/chunks/deadbeef01234567z.js",
        ] {
            assert!(!super::hashed_dashboard_asset(path));
        }
    }

    #[test]
    fn dashboard_static_delivery_does_not_cache_html_errors_or_api_paths() {
        for path in [
            "/",
            "/service?workspace=jobs",
            "/_next/static/chunks/missing.js",
            "/api/status",
            "/_next/static/chunks/missing-deadbeef01234567.js",
        ] {
            let bytes =
                super::dashboard_asset_response(path, &[("accept-encoding".into(), "gzip".into())]);
            let end = bytes.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let headers = std::str::from_utf8(&bytes[..end]).unwrap();
            assert!(!headers.contains("immutable"), "{path}");
            assert!(!headers.contains("Content-Encoding:"), "{path}");
        }
    }

    use super::{
        content_type_for_dashboard_asset, runtime_environment_label, runtime_manifest_json,
        runtime_manifest_json_for_executable, serve_embedded_file,
        try_acquire_frame_snapshot_permit,
    };

    fn assert_dashboard_route_body(body: &str, expected_section: &str) {
        if body.contains("Dashboard not built.") {
            return;
        }

        // Ingress access is restored before the workspace renders. Route
        // selection and the accessible loading state survive that initial shell.
        assert!(body.contains("Restoring workspace access"));
        assert!(body.contains(r#"aria-busy="true""#));
        assert!(body.contains(&format!(r#"initialSection\":\"{expected_section}"#)));
    }

    #[test]
    fn extensionless_dashboard_route_serves_exported_html_page() {
        let (status, content_type, body) = serve_embedded_file("/service");
        let body = String::from_utf8(body).expect("dashboard HTML should be UTF-8");

        assert_eq!(status, "200 OK");
        assert_eq!(content_type, "text/html; charset=utf-8");
        assert_dashboard_route_body(&body, "service");
    }

    #[test]
    fn extensionless_dashboard_route_strips_query_before_asset_lookup() {
        let (status, content_type, body) = serve_embedded_file("/service?workspace=jobs");
        let body = String::from_utf8(body).expect("dashboard HTML should be UTF-8");

        assert_eq!(status, "200 OK");
        assert_eq!(content_type, "text/html; charset=utf-8");
        assert_dashboard_route_body(&body, "service");
    }

    #[test]
    fn missing_static_asset_returns_not_found_instead_of_index_html() {
        let (status, content_type, body) = serve_embedded_file("/_next/static/chunks/missing.js");
        let body = String::from_utf8(body).expect("not found HTML should be UTF-8");

        assert_eq!(status, "404 Not Found");
        assert_eq!(content_type, "text/html; charset=utf-8");
        assert!(body.contains("404 Not Found"));
    }

    #[test]
    fn static_asset_content_types_are_mapped_by_extension() {
        assert_eq!(content_type_for_dashboard_asset("ico"), "image/x-icon");
        assert_eq!(content_type_for_dashboard_asset("woff2"), "font/woff2");
        assert_eq!(
            content_type_for_dashboard_asset("js"),
            "application/javascript; charset=utf-8"
        );
    }

    #[test]
    fn dashboard_build_state_requires_index_and_scripts_without_fallback() {
        assert!(!super::dashboard_assets_built(None, true));
        assert!(!super::dashboard_assets_built(Some(b""), true));
        assert!(!super::dashboard_assets_built(
            Some(b"Dashboard not built. Run: pnpm build"),
            true
        ));
        assert!(!super::dashboard_assets_built(
            Some(b"<html>App</html>"),
            false
        ));
        assert!(super::dashboard_assets_built(
            Some(b"<html>App</html>"),
            true
        ));
    }

    #[test]
    fn runtime_manifest_exposes_dashboard_and_feature_contract() {
        let manifest = runtime_manifest_json();

        assert_eq!(
            manifest["schemaVersion"],
            "agent-browser.runtime-manifest.v1"
        );
        assert_eq!(manifest["packageVersion"], env!("CARGO_PKG_VERSION"));
        assert!(matches!(
            manifest["runtimeEnvironment"].as_str(),
            Some("production" | "development")
        ));
        assert_eq!(manifest["serviceContractVersion"], "service-ui-runtime.v1");
        assert!(manifest["dashboard"]["assetCount"].as_u64().unwrap_or(0) > 0);
        assert_eq!(
            manifest["dashboard"]["sha256"]
                .as_str()
                .unwrap_or_default()
                .len(),
            64
        );
        assert!(manifest["supportedUiFeatures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|feature| feature.as_str() == Some("workspace.detectedBrowsers")));
        assert!(manifest["supportedUiFeatures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|feature| feature.as_str() == Some("workspace.foreignCdpBorrow")));
        assert!(manifest["supportedUiFeatures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|feature| feature.as_str() == Some("workspace.noRetainedLiveRail")));
    }

    #[test]
    fn runtime_environment_identity_is_closed_to_known_values() {
        assert_eq!(runtime_environment_label(None), "production");
        assert_eq!(runtime_environment_label(Some("production")), "production");
        assert_eq!(
            runtime_environment_label(Some("development")),
            "development"
        );
        assert_eq!(runtime_environment_label(Some("unexpected")), "production");
    }

    #[test]
    fn runtime_manifest_can_bind_a_staged_candidate_executable() {
        let candidate = std::env::temp_dir().join(format!(
            "agent-browser-runtime-manifest-candidate-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::write(&candidate, b"staged candidate bytes").unwrap();

        let manifest = runtime_manifest_json_for_executable(&candidate).unwrap();

        assert_eq!(
            manifest["executable"]["path"],
            candidate.display().to_string()
        );
        assert_eq!(
            manifest["executable"]["sha256"]
                .as_str()
                .unwrap_or_default()
                .len(),
            64
        );
        assert_ne!(manifest, runtime_manifest_json());
        std::fs::remove_file(candidate).unwrap();
    }

    #[test]
    fn frame_snapshot_concurrency_is_bounded() {
        let first = try_acquire_frame_snapshot_permit().expect("first frame snapshot permit");
        let second = try_acquire_frame_snapshot_permit().expect("second frame snapshot permit");
        assert!(try_acquire_frame_snapshot_permit().is_none());

        drop(first);
        assert!(try_acquire_frame_snapshot_permit().is_some());
        drop(second);
    }
}
