#[cfg(test)]
mod evaluation_action_tests;

#[allow(dead_code, unused_imports)]
pub(crate) mod action_commands {
    use crate::native::action_runtime::runtime::{
        is_stale_page_session_error, optional_command_string, recover_browser_command_channel,
        relaunch_and_restore_page, service_browser_id,
        validate_service_tab_handle_for_current_session,
        validate_service_tab_handle_route_for_current_session, DaemonState, FetchPausedRequest,
        HarEntry, MouseState, RouteEntry, RouteResponse, TrackedRequest,
        AUTH_LOGIN_PREFERRED_SELECTOR_WINDOW_MS, AUTH_LOGIN_SELECTOR_POLL_INTERVAL_MS,
        AUTH_LOGIN_WAIT_UNTIL,
    };
    use crate::native::inspect_server::InspectServer;
    use crate::native::network;
    use crate::native::observation_sanitizer::sanitize_json;
    use crate::native::service_diagnostics::truncate_utf8;
    use crate::native::service_probe::handle_bounded_service_evaluate;
    use crate::native::webdriver::backend::BrowserBackend;
    use serde_json::{json, Value};
    use std::io::Write;
    pub(crate) async fn handle_url(state: &mut DaemonState) -> Result<Value, String> {
        handle_url_with_recovery(state, true).await
    }
    pub(crate) async fn handle_url_without_recovery(
        state: &mut DaemonState,
    ) -> Result<Value, String> {
        handle_url_with_recovery(state, false).await
    }
    async fn recover_url_only_when_allowed(
        allow_recovery: bool,
        recovery: impl std::future::Future<Output = Result<String, String>>,
    ) -> Result<String, String> {
        if !allow_recovery {
            return Err("browser_control_fresh_observation_target_stale".into());
        }
        recovery.await
    }
    async fn handle_url_with_recovery(
        state: &mut DaemonState,
        allow_recovery: bool,
    ) -> Result<Value, String> {
        if let Some(ref wb) = state.webdriver_backend {
            if state.browser.is_none() {
                let url = wb.get_url().await?;
                return sanitize_json(json!({ "url" : url }));
            }
        }
        let desired_url = state
            .browser
            .as_ref()
            .and_then(|mgr| mgr.active_page_url().map(|s| s.to_string()));
        let first_result = {
            let mgr = state.browser.as_mut().ok_or("Browser not launched")?;
            mgr.get_url().await
        };
        let url = match first_result {
            Ok(url) => url,
            Err(err) if is_stale_page_session_error(&err) => {
                recover_url_only_when_allowed(allow_recovery, async {
                    let recovered = {
                        let mgr = state.browser.as_mut().ok_or("Browser not launched")?;
                        recover_browser_command_channel(mgr, &err).await
                    };
                    if recovered.is_err() {
                        relaunch_and_restore_page(state, desired_url).await?;
                    }
                    state
                        .browser
                        .as_mut()
                        .ok_or("Browser not launched")?
                        .get_url()
                        .await
                })
                .await?
            }
            Err(err) => return Err(err),
        };
        sanitize_json(json!({ "url" : url }))
    }
    #[cfg(test)]
    mod host_control_return_tests {
        use super::*;
        #[tokio::test]
        async fn host_control_fresh_url_observation_never_runs_recovery_future() {
            let effects = std::sync::atomic::AtomicUsize::new(0);
            let result = recover_url_only_when_allowed(false, async {
                effects.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok("synthetic recovered URL".into())
            })
            .await;
            assert_eq!(
                result.unwrap_err(),
                "browser_control_fresh_observation_target_stale"
            );
            assert_eq!(effects.load(std::sync::atomic::Ordering::SeqCst), 0);
            let normal = recover_url_only_when_allowed(true, async {
                effects.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok("synthetic current URL".into())
            })
            .await
            .unwrap();
            assert_eq!(normal, "synthetic current URL");
            assert_eq!(effects.load(std::sync::atomic::Ordering::SeqCst), 1);
        }
    }
    pub(crate) fn handle_cdp_url(state: &DaemonState) -> Result<Value, String> {
        let mgr = state.browser.as_ref().ok_or("Browser not launched")?;
        Ok(json!({ "cdpUrl" : mgr.get_cdp_url() }))
    }
    pub(crate) async fn handle_inspect(state: &mut DaemonState) -> Result<Value, String> {
        let mgr = state.browser.as_ref().ok_or("Browser not launched")?;
        if let Some(server) = state.inspect_server.take() {
            server.shutdown();
        }
        let target_id = mgr.active_target_id()?.to_string();
        let chrome_hp = mgr.chrome_host_port().to_string();
        let proxy_handle = mgr.client.inspect_handle();
        let server = InspectServer::start(proxy_handle, target_id, chrome_hp).await?;
        let url = format!("http://127.0.0.1:{}", server.port());
        open_url_in_browser(&url);
        state.inspect_server = Some(server);
        Ok(json!({ "opened" : true, "url" : url }))
    }
    pub(crate) fn open_url_in_browser(url: &str) {
        #[cfg(target_os = "macos")]
        let result = std::process::Command::new("open").arg(url).spawn();
        #[cfg(target_os = "linux")]
        let result = std::process::Command::new("xdg-open").arg(url).spawn();
        #[cfg(target_os = "windows")]
        let result = std::process::Command::new("cmd")
            .args(["/c", "start", "", url])
            .spawn();
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        let result: Result<std::process::Child, std::io::Error> = Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "unsupported platform",
        ));
        if let Err(e) = result {
            let _ = writeln!(std::io::stderr(), "[inspect] Failed to open browser: {}", e);
        }
    }
    pub(crate) async fn handle_title(state: &mut DaemonState) -> Result<Value, String> {
        if let Some(ref wb) = state.webdriver_backend {
            if state.browser.is_none() {
                let title = wb.get_title().await?;
                return sanitize_json(json!({ "title" : title }));
            }
        }
        let desired_url = state
            .browser
            .as_ref()
            .and_then(|mgr| mgr.active_page_url().map(|s| s.to_string()));
        let first_result = {
            let mgr = state.browser.as_mut().ok_or("Browser not launched")?;
            mgr.get_title().await
        };
        let title = match first_result {
            Ok(title) => title,
            Err(err) if is_stale_page_session_error(&err) => {
                let recovered = {
                    let mgr = state.browser.as_mut().ok_or("Browser not launched")?;
                    recover_browser_command_channel(mgr, &err).await
                };
                if recovered.is_err() {
                    relaunch_and_restore_page(state, desired_url).await?;
                }
                state
                    .browser
                    .as_mut()
                    .ok_or("Browser not launched")?
                    .get_title()
                    .await?
            }
            Err(err) => return Err(err),
        };
        sanitize_json(json!({ "title" : title }))
    }
    pub(crate) async fn handle_content(state: &mut DaemonState) -> Result<Value, String> {
        if let Some(ref wb) = state.webdriver_backend {
            if state.browser.is_none() {
                let html = wb.get_content().await?;
                let url = wb.get_url().await.unwrap_or_default();
                return sanitize_json(json!({ "html" : html, "origin" : url }));
            }
        }
        let desired_url = state
            .browser
            .as_ref()
            .and_then(|mgr| mgr.active_page_url().map(|s| s.to_string()));
        let first_result = {
            let mgr = state.browser.as_mut().ok_or("Browser not launched")?;
            mgr.get_content().await
        };
        let html = match first_result {
            Ok(html) => html,
            Err(err) if is_stale_page_session_error(&err) => {
                let recovered = {
                    let mgr = state.browser.as_mut().ok_or("Browser not launched")?;
                    recover_browser_command_channel(mgr, &err).await
                };
                if recovered.is_err() {
                    relaunch_and_restore_page(state, desired_url).await?;
                }
                state
                    .browser
                    .as_mut()
                    .ok_or("Browser not launched")?
                    .get_content()
                    .await?
            }
            Err(err) => return Err(err),
        };
        let url = state
            .browser
            .as_mut()
            .ok_or("Browser not launched")?
            .get_url()
            .await
            .unwrap_or_default();
        sanitize_json(json!({ "html" : html, "origin" : url }))
    }
    pub(crate) async fn handle_setcontent(
        cmd: &Value,
        state: &DaemonState,
    ) -> Result<Value, String> {
        let mgr = state.browser.as_ref().ok_or("Browser not launched")?;
        let session_id = mgr.active_session_id()?.to_string();
        let html = cmd
            .get("html")
            .and_then(|v| v.as_str())
            .ok_or("Missing 'html' parameter")?;
        network::set_content(&mgr.client, &session_id, html).await?;
        Ok(json!({ "set" : true }))
    }
    pub(crate) async fn handle_console(
        cmd: &Value,
        state: &mut DaemonState,
    ) -> Result<Value, String> {
        let clear = cmd.get("clear").and_then(|v| v.as_bool()).unwrap_or(false);
        if clear {
            state.event_tracker.clear_console();
            Ok(json!({ "cleared" : true }))
        } else {
            let result = state.event_tracker.get_console_json();
            sanitize_json(result)
        }
    }
    pub(crate) async fn handle_errors(state: &DaemonState) -> Result<Value, String> {
        sanitize_json(state.event_tracker.get_errors_json())
    }
    pub(crate) async fn handle_styles(
        cmd: &Value,
        state: &mut DaemonState,
    ) -> Result<Value, String> {
        let mgr = state.browser.as_ref().ok_or("Browser not launched")?;
        let session_id = mgr.active_session_id()?.to_string();
        let selector = cmd
            .get("selector")
            .and_then(|v| v.as_str())
            .ok_or("Missing 'selector' parameter")?;
        let properties = cmd.get("properties").and_then(|v| v.as_array()).map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        });
        let styles = super::super::element::get_element_styles(
            &mgr.client,
            &session_id,
            &state.ref_map,
            selector,
            properties,
            &state.iframe_sessions,
        )
        .await?;
        sanitize_json(json!({ "styles" : styles }))
    }

    pub(crate) fn command_evaluation_timeout_ms(cmd: &Value) -> Option<u64> {
        cmd.get("jobTimeoutMs")
            .and_then(Value::as_u64)
            .filter(|timeout_ms| *timeout_ms > 0)
    }

    /// Preserve native eval semantics after the dispatcher adds an owned target
    /// handle. Only an explicitly supplied Service handle selects the bounded
    /// Service API contract. Target authorization precedes either evaluator.
    pub(crate) async fn handle_evaluate(
        cmd: &Value,
        state: &mut DaemonState,
        explicit_service_handle: bool,
        latency_samples: &mut Vec<Value>,
    ) -> Result<Value, String> {
        if explicit_service_handle {
            return sanitize_json(handle_bounded_service_evaluate(cmd, state).await?);
        }
        if let Some(ref webdriver) = state.webdriver_backend {
            if state.browser.is_none() {
                let script = cmd
                    .get("script")
                    .and_then(Value::as_str)
                    .ok_or("Missing 'script' parameter")?;
                let result = webdriver.evaluate(script).await?;
                let url = webdriver.get_url().await.unwrap_or_default();
                return sanitize_json(json!({ "result": result, "origin": url }));
            }
        }
        let manager = state.browser.as_ref().ok_or("Browser not launched")?;
        let script = cmd
            .get("script")
            .and_then(Value::as_str)
            .ok_or("Missing 'script' parameter")?;
        let timeout_ms = command_evaluation_timeout_ms(cmd).unwrap_or(manager.default_timeout_ms());
        let result = manager
            .evaluate_with_latency(script, timeout_ms, latency_samples)
            .await;
        let url = manager.active_page_url().unwrap_or_default().to_string();
        result.and_then(|result| sanitize_json(json!({ "result": result, "origin": url })))
    }
}
pub(crate) use action_commands::*;
