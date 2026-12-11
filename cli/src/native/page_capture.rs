#[allow(dead_code, unused_imports)]
pub(crate) mod action_commands {
    use crate::native::action_runtime::cancellation::cancellable;
    use crate::native::action_runtime::runtime::{
        is_stale_page_session_error, optional_command_string, recover_browser_command_channel,
        relaunch_and_restore_page, service_browser_id,
        validate_service_tab_handle_for_current_session,
        validate_service_tab_handle_route_for_current_session, DaemonState, FetchPausedRequest,
        HarEntry, MouseState, RouteEntry, RouteResponse, TrackedRequest,
        AUTH_LOGIN_PREFERRED_SELECTOR_WINDOW_MS, AUTH_LOGIN_SELECTOR_POLL_INTERVAL_MS,
        AUTH_LOGIN_WAIT_UNTIL,
    };
    use crate::native::screenshot::{self, ScreenshotOptions};
    use crate::native::service_diagnostics::truncate_utf8;
    use crate::native::snapshot::{self, SnapshotOptions};
    use crate::native::state;
    use crate::native::webdriver::backend::BrowserBackend;
    use serde_json::{json, Map, Value};
    use std::env;
    use std::fs;
    pub(crate) async fn handle_screenshot(
        cmd: &Value,
        state: &mut DaemonState,
    ) -> Result<Value, String> {
        let cancellation = state.current_cancellation.clone();
        let annotate = cmd
            .get("annotate")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if let Some(ref wb) = state.webdriver_backend {
            if state.browser.is_none() {
                if annotate {
                    return Err(
                        "Annotated screenshots are not yet implemented on the WebDriver backend"
                            .to_string(),
                    );
                }
                let base64_data = crate::native::observation_sanitizer::capture_with_dom(
                    |expression| async move { wb.evaluate(&format!("return {expression};")).await },
                    cancellable(wb.screenshot(), cancellation.clone()),
                )
                .await?;
                let path = cmd.get("path").and_then(|v| v.as_str());
                if let Some(p) = path {
                    let bytes = base64::Engine::decode(
                        &base64::engine::general_purpose::STANDARD,
                        &base64_data,
                    )
                    .map_err(|e| format!("Base64 decode error: {}", e))?;
                    std::fs::write(p, bytes)
                        .map_err(|e| format!("Failed to write screenshot: {}", e))?;
                    return Ok(json!({ "path" : p }));
                }
                let tmp = format!(
                    "/tmp/screenshot-{}.png",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0)
                );
                let bytes = base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    &base64_data,
                )
                .map_err(|e| format!("Base64 decode error: {}", e))?;
                std::fs::write(&tmp, bytes)
                    .map_err(|e| format!("Failed to write screenshot: {}", e))?;
                return Ok(json!({ "path" : tmp }));
            }
        }
        let mgr = state.browser.as_ref().ok_or("Browser not launched")?;
        let session_id = mgr.active_session_id()?.to_string();
        let format = cmd
            .get("format")
            .or_else(|| cmd.get("type"))
            .and_then(|v| v.as_str())
            .unwrap_or("png")
            .to_string();
        let options = ScreenshotOptions {
            selector: cmd
                .get("selector")
                .and_then(|v| v.as_str())
                .map(String::from),
            path: cmd.get("path").and_then(|v| v.as_str()).map(String::from),
            full_page: cmd
                .get("fullPage")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            format,
            quality: cmd
                .get("quality")
                .and_then(|v| v.as_i64())
                .map(|q| q as i32),
            annotate,
            output_dir: cmd
                .get("screenshotDir")
                .and_then(|v| v.as_str())
                .map(String::from),
        };
        if annotate {
            state.ref_map.clear();
            let _ = cancellable(
                snapshot::take_snapshot(
                    &mgr.client,
                    &session_id,
                    &SnapshotOptions {
                        interactive: true,
                        ..SnapshotOptions::default()
                    },
                    &mut state.ref_map,
                    state.active_frame_id.as_deref(),
                    &state.iframe_sessions,
                ),
                cancellation.clone(),
            )
            .await?;
        }
        let result = match cancellable(
            screenshot::take_screenshot(
                &mgr.client,
                &session_id,
                &state.ref_map,
                &options,
                &state.iframe_sessions,
            ),
            cancellation.clone(),
        )
        .await
        {
            Ok(result) => result,
            Err(err) if cmd["retainedTaskOnly"] == true => {
                return Err(format!("browser_task_capture_uncertain_no_recovery:{err}"));
            }
            Err(err)
                if err.contains("CDP response channel closed")
                    || err.contains("Trying to work with closed connection")
                    || err.contains("Session with given id not found")
                    || err.contains("No session with given id") =>
            {
                let desired_url = state
                    .browser
                    .as_ref()
                    .and_then(|mgr| mgr.active_page_url().map(|s| s.to_string()));
                let mgr = state.browser.as_mut().ok_or("Browser not launched")?;
                if recover_browser_command_channel(mgr, &err).await.is_err() {
                    relaunch_and_restore_page(state, desired_url).await?;
                }
                let mgr = state.browser.as_mut().ok_or("Browser not launched")?;
                let fresh_session_id = mgr.active_session_id()?.to_string();
                cancellable(
                    screenshot::take_screenshot(
                        &mgr.client,
                        &fresh_session_id,
                        &state.ref_map,
                        &options,
                        &state.iframe_sessions,
                    ),
                    cancellation,
                )
                .await?
            }
            Err(err) => return Err(err),
        };
        let mut response = json!({ "path" : result.path });
        if !result.annotations.is_empty() {
            response["annotations"] = serde_json::to_value(&result.annotations)
                .map_err(|e| format!("Failed to serialize annotations: {}", e))?;
        }
        Ok(response)
    }

    /// Refuse page PDF exports until the Sanitizer can verify them.
    pub(crate) async fn handle_pdf(_cmd: &Value, _state: &DaemonState) -> Result<Value, String> {
        crate::native::observation_sanitizer::load()?;
        Err("sanitize_unsupported".to_owned())
    }
}
pub(crate) use action_commands::*;

#[cfg(test)]
mod tests {
    use super::handle_pdf;
    use crate::native::{action_runtime::runtime::DaemonState, browser::BrowserManager};
    use crate::test_utils::EnvGuard;
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{json, Value};
    use std::fs;
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;

    #[tokio::test]
    async fn pdf_refuses_valid_sanitizer_override_before_printing() {
        assert_pdf_refused(
            Some(include_str!(
                "../../../crates/agent-browser-sanitizer/sanitizer.json"
            )),
            "sanitize_unsupported",
        )
        .await;
    }

    #[tokio::test]
    async fn pdf_refuses_shipped_sanitizer_defaults_before_printing() {
        assert_pdf_refused(None, "sanitize_unsupported").await;
    }

    #[tokio::test]
    async fn pdf_reports_invalid_sanitizer_override_before_printing() {
        assert_pdf_refused(Some("{}"), "sanitize_failed").await;
    }

    #[allow(clippy::await_holding_lock)]
    async fn assert_pdf_refused(override_config: Option<&str>, expected_error: &str) {
        let guard = EnvGuard::new(&["AGENT_BROWSER_HOME"]);
        let home = std::env::temp_dir().join(format!("page-pdf-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&home).unwrap();
        guard.set("AGENT_BROWSER_HOME", home.to_str().unwrap());
        if let Some(config) = override_config {
            fs::write(home.join("sanitizer.json"), config).unwrap();
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("ws://{}", listener.local_addr().unwrap());
        let (record, mut methods) = tokio::sync::mpsc::unbounded_channel();
        let peer = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(text))) = socket.next().await {
                let command: Value = serde_json::from_str(&text).unwrap();
                let method = command["method"].as_str().unwrap();
                record.send(method.to_owned()).unwrap();
                let result = match method {
                    "Page.printToPDF" => json!({"data": "JVBERi0xLjQK"}),
                    _ => json!({}),
                };
                socket
                    .send(Message::Text(
                        json!({"id": command["id"], "result": result}).to_string(),
                    ))
                    .await
                    .unwrap();
            }
        });

        let mut state = DaemonState::new();
        state.browser = Some(BrowserManager::connect_cdp_direct(&endpoint).await.unwrap());
        let output = home.join("page.pdf");
        let result = handle_pdf(&json!({"action": "pdf", "path": output}), &state).await;
        let wrote_pdf = output.exists();
        fs::remove_dir_all(home).unwrap();
        peer.abort();
        let mut sent_print = false;
        while let Ok(method) = methods.try_recv() {
            sent_print |= method == "Page.printToPDF";
        }

        assert_eq!(
            (result, sent_print, wrote_pdf),
            (Err(expected_error.to_owned()), false, false),
        );
    }
}
