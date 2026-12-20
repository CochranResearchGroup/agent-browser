#![allow(unused_imports)]
use super::deadline::{RouteBoundOpenFuture, RouteBoundRuntimeIssue};
use super::operator_route::{
    remote_view_open_ensure_display_access, remote_view_open_operator_access_readiness,
};
use super::proof::remote_view_open_visible_window_proof;
use super::route_lifecycle::handle_service_remote_view_route_checkout;
pub(crate) use super::runtime_model::*;
use super::shared::*;
use crate::native::action_runtime::runtime::{
    handle_cdp_free_launch, handle_runtime_handoff_resume, terminate_runtime_browser,
};
use crate::native::service_store::JsonServiceStateStore;

const X11_SCENE_READY_ATTEMPTS: usize = 30;
const X11_SCENE_READY_INTERVAL: Duration = Duration::from_millis(100);

fn x11_scene_readiness_is_transient(message: &str) -> bool {
    message.contains("X11 authoritative stacking inventory is unavailable")
        || message.contains("X11 active window is unavailable for reversible staging")
        || message.contains("No viewable X11 window belongs to the browser PID")
}

async fn snapshot_browser_scene_when_ready(
    browser_pid: u32,
    display_name: &str,
) -> Result<crate::native::x11_scene::X11SceneSnapshot, RouteBoundRuntimeIssue> {
    for attempt in 0..X11_SCENE_READY_ATTEMPTS {
        match crate::native::x11_scene::snapshot_browser_scene(browser_pid, display_name) {
            Ok(snapshot) => return Ok(snapshot),
            Err(message)
                if x11_scene_readiness_is_transient(&message)
                    && attempt + 1 < X11_SCENE_READY_ATTEMPTS =>
            {
                tokio::time::sleep(X11_SCENE_READY_INTERVAL).await;
            }
            Err(message) => {
                return Err(route_bound_runtime_issue(
                    "stage_visible_window",
                    message,
                    None,
                ));
            }
        }
    }
    unreachable!("bounded X11 readiness loop always returns")
}
/// Raw browser facts observed by the coordinator. The runtime adapter does
/// not decide whether a browser or target is reusable.
#[derive(Debug, Clone)]
pub(crate) struct RouteBoundBrowserObservation {
    pub(crate) browser_present: bool,
    pub(crate) browser_pid: Option<u32>,
    pub(crate) browser_id: String,
    pub(crate) session_id: String,
    pub(crate) runtime_profile: Option<String>,
    pub(crate) active_target_id: Option<String>,
    pub(crate) active_url: Option<String>,
    pub(crate) active_title: Option<String>,
    pub(crate) pages: Vec<PageInfo>,
}
#[derive(Debug, Clone)]
pub(crate) struct LaunchBrowserRequest {
    pub(crate) command: LaunchBrowserCommand,
}
#[derive(Debug, Clone)]
pub(crate) struct AdoptRetainedBrowserRequest {
    pub(crate) handoff_id: String,
    pub(crate) source_session: String,
    pub(crate) logical_browser_id: String,
}
#[derive(Debug, Clone)]
pub(crate) struct SwitchTargetRequest {
    pub(crate) target_id: String,
}
#[derive(Debug, Clone)]
pub(crate) struct NavigateTargetRequest {
    pub(crate) url: String,
}
#[derive(Debug, Clone)]
pub(crate) struct OpenTargetRequest {
    pub(crate) command: OpenTargetCommand,
}
#[derive(Debug, Clone)]
pub(crate) struct FocusTargetRequest {
    pub(crate) command: FocusTargetCommand,
}
#[derive(Debug, Clone)]
pub(crate) struct CloseCreatedTargetRequest {
    pub(crate) target_id: String,
}
#[derive(Debug, Clone)]
pub(crate) struct CloseCreatedBrowserRequest {
    pub(crate) browser_identity: RouteBoundBrowserIdentity,
}
#[derive(Debug, Clone)]
pub(crate) struct CheckoutRouteRequest {
    pub(crate) command: CheckoutRouteCommand,
}
#[derive(Debug, Clone)]
pub(crate) struct DisplayAccessRequest {
    pub(crate) binding: RemoteViewRouteBinding,
}
#[derive(Debug, Clone)]
pub(crate) struct StageVisibleWindowRequest {
    pub(crate) binding: RemoteViewRouteBinding,
    pub(crate) browser_pid: Option<u32>,
}
#[derive(Debug, Clone)]
pub(crate) struct VisibleWindowRequest {
    pub(crate) binding: RemoteViewRouteBinding,
    pub(crate) browser_pid: Option<u32>,
}
#[derive(Debug, Clone)]
pub(crate) struct OperatorAccessRequest {
    pub(crate) binding: RemoteViewRouteBinding,
}
/// The frozen route-bound effect ledger. It deliberately has no generic
/// execute command or daemon-state escape hatch.
pub(crate) trait RouteBoundOpenRuntime {
    fn observe_browser(&mut self) -> RouteBoundOpenFuture<'_, RouteBoundBrowserObservation>;
    fn retained_process_is_live(
        &self,
        identity: &crate::process_identity::RecordedProcessIdentity,
    ) -> bool;

    /// Attach this daemon to a verified surviving browser through the runtime
    /// owner registry. Durable resolution never substitutes a browser launch.
    fn adopt_retained_browser(
        &mut self,
        request: AdoptRetainedBrowserRequest,
    ) -> RouteBoundOpenFuture<'_, RouteBoundBrowserObservation>;
    fn launch_browser(
        &mut self,
        request: LaunchBrowserRequest,
    ) -> RouteBoundOpenFuture<'_, LaunchBrowserResult>;
    /// Launch headed stock Chrome on an already-reserved display without
    /// opening a DevTools endpoint. Manual seeding is the only coordinator
    /// path that invokes this effect.
    fn launch_cdp_free_browser(
        &mut self,
        request: LaunchBrowserRequest,
    ) -> RouteBoundOpenFuture<'_, LaunchBrowserResult>;
    fn refresh_targets(&mut self) -> RouteBoundOpenFuture<'_, RouteBoundBrowserObservation>;
    fn switch_target(
        &mut self,
        request: SwitchTargetRequest,
    ) -> RouteBoundOpenFuture<'_, SwitchTargetResult>;
    fn navigate_target(
        &mut self,
        request: NavigateTargetRequest,
    ) -> RouteBoundOpenFuture<'_, NavigateTargetResult>;
    fn open_target(
        &mut self,
        request: OpenTargetRequest,
    ) -> RouteBoundOpenFuture<'_, OpenTargetResult>;
    fn focus_target(
        &mut self,
        request: FocusTargetRequest,
    ) -> RouteBoundOpenFuture<'_, FocusTargetResult>;
    fn close_created_target(
        &mut self,
        request: CloseCreatedTargetRequest,
    ) -> RouteBoundOpenFuture<'_, CloseCreatedTargetResult>;
    fn close_created_browser(
        &mut self,
        request: CloseCreatedBrowserRequest,
    ) -> RouteBoundOpenFuture<'_, CloseCreatedBrowserResult>;
    fn checkout_route(
        &mut self,
        request: CheckoutRouteRequest,
    ) -> RouteBoundOpenFuture<'_, CheckoutRouteResult>;
    fn ensure_display_access(
        &mut self,
        request: DisplayAccessRequest,
    ) -> RouteBoundOpenFuture<'_, DisplayAccessResult>;
    /// Stage the exact process-owned browser window for operator use without
    /// requiring a CDP target. The coordinator always re-observes afterward.
    fn stage_visible_window(
        &mut self,
        request: StageVisibleWindowRequest,
    ) -> RouteBoundOpenFuture<'_, StageVisibleWindowResult>;
    fn observe_visible_window(
        &mut self,
        request: VisibleWindowRequest,
    ) -> RouteBoundOpenFuture<'_, VisibleWindowResult>;
    fn observe_operator_access(
        &mut self,
        request: OperatorAccessRequest,
    ) -> RouteBoundOpenFuture<'_, Option<OperatorAccessResult>>;
}

/// Deadline-supervised repository work used by route-bound coordination.
/// The future is owned by the coordinator and is never detached, so dropping
/// the coordinator at the total deadline leaves no repository task behind.
pub(crate) trait RouteBoundOpenRepository {
    fn snapshot(&self, lock_timeout: Duration) -> RouteBoundOpenFuture<'_, ServiceState>;

    fn execute<'a, T, F>(
        &'a self,
        operation: &'static str,
        lock_timeout: Duration,
        work: F,
    ) -> RouteBoundOpenFuture<'a, T>
    where
        T: Send + 'a,
        F: FnOnce(&LockedServiceStateRepository<JsonServiceStateStore>) -> Result<T, String>
            + Send
            + 'a;
}

pub(crate) struct DaemonRouteBoundOpenRepository {
    repository: LockedServiceStateRepository<JsonServiceStateStore>,
}

impl DaemonRouteBoundOpenRepository {
    pub(crate) fn new() -> Result<Self, String> {
        Ok(Self {
            repository: LockedServiceStateRepository::default_json()?,
        })
    }
}

impl RouteBoundOpenRepository for DaemonRouteBoundOpenRepository {
    fn snapshot(&self, lock_timeout: Duration) -> RouteBoundOpenFuture<'_, ServiceState> {
        Box::pin(async move {
            self.repository
                .load_snapshot_with_lock_timeout(lock_timeout)
                .map_err(|message| RouteBoundRuntimeIssue::EffectFailed {
                    operation: "repository_load_snapshot",
                    message,
                })
        })
    }

    fn execute<'a, T, F>(
        &'a self,
        operation: &'static str,
        lock_timeout: Duration,
        work: F,
    ) -> RouteBoundOpenFuture<'a, T>
    where
        T: Send + 'a,
        F: FnOnce(&LockedServiceStateRepository<JsonServiceStateStore>) -> Result<T, String>
            + Send
            + 'a,
    {
        Box::pin(async move {
            let repository = self.repository.with_lock_timeout(lock_timeout);
            work(&repository)
                .map_err(|message| RouteBoundRuntimeIssue::EffectFailed { operation, message })
        })
    }
}

/// Permanent daemon and browser effect adapter. Route selection, reuse,
/// proof classification, and compensation ownership stay in the coordinator.
pub(crate) struct DaemonRouteBoundOpenRuntime<'a> {
    pub(crate) state: &'a mut DaemonState,
}
impl<'a> DaemonRouteBoundOpenRuntime<'a> {
    pub(crate) fn new(state: &'a mut DaemonState) -> Self {
        Self { state }
    }
}
pub(crate) async fn observe_daemon_browser(
    state: &mut DaemonState,
) -> Result<RouteBoundBrowserObservation, RouteBoundRuntimeIssue> {
    let session_id = state.session_id.clone();
    let browser_id = state
        .runtime_owner_binding
        .as_ref()
        .filter(|binding| {
            binding.effect_capable && binding.claim.daemon_session_route == session_id
        })
        .map(|binding| binding.claim.logical_browser_id.clone())
        .unwrap_or_else(|| service_browser_id(&session_id));
    let attached_browser_pid = state.attached_browser_pid;
    let attached_runtime_profile = state.attached_runtime_profile.clone();
    let Some(manager) = state.browser.as_mut() else {
        return Ok(RouteBoundBrowserObservation {
            browser_present: false,
            browser_pid: None,
            browser_id,
            session_id,
            runtime_profile: None,
            active_target_id: None,
            active_url: None,
            active_title: None,
            pages: Vec::new(),
        });
    };
    Ok(RouteBoundBrowserObservation {
        browser_present: true,
        browser_pid: manager.browser_pid().or(attached_browser_pid),
        browser_id,
        session_id,
        runtime_profile: manager
            .runtime_profile_name()
            .map(str::to_string)
            .or(attached_runtime_profile),
        active_target_id: manager.active_target_id().ok().map(str::to_string),
        active_url: manager.get_url().await.ok(),
        active_title: manager.get_title().await.ok(),
        pages: manager.pages_list(),
    })
}
pub(crate) fn route_bound_runtime_issue(
    operation: &'static str,
    message: String,
    command: Option<&Value>,
) -> RouteBoundRuntimeIssue {
    let marker = "already in use by PID";
    if let Some(marker_index) = message.find(marker) {
        let pid = message[marker_index + marker.len()..]
            .trim_start_matches(|character: char| {
                character.is_ascii_whitespace() || matches!(character, ':' | '=')
            })
            .split(|character: char| !character.is_ascii_digit())
            .next()
            .and_then(|value| value.parse::<u32>().ok());
        if let Some(pid) = pid {
            let profile_id = command
                .and_then(|command| {
                    optional_command_string(command, "runtimeProfile")
                        .or_else(|| optional_command_string(command, "profileId"))
                        .or_else(|| optional_command_string(command, "profile"))
                })
                .unwrap_or_default();
            return RouteBoundRuntimeIssue::RequestedProfileInUseByPid {
                profile_id,
                pid,
                owner_browser_id: command
                    .and_then(|command| optional_command_string(command, "browserId")),
                owner_session_id: command
                    .and_then(|command| optional_command_string(command, "sessionName")),
                compatibility_message: message,
            };
        }
    }
    RouteBoundRuntimeIssue::EffectFailed { operation, message }
}
impl RouteBoundOpenRuntime for DaemonRouteBoundOpenRuntime<'_> {
    fn retained_process_is_live(
        &self,
        identity: &crate::process_identity::RecordedProcessIdentity,
    ) -> bool {
        crate::process_identity::recorded_process_is_running(identity).unwrap_or(false)
    }

    fn observe_browser(&mut self) -> RouteBoundOpenFuture<'_, RouteBoundBrowserObservation> {
        Box::pin(observe_daemon_browser(self.state))
    }
    fn adopt_retained_browser(
        &mut self,
        request: AdoptRetainedBrowserRequest,
    ) -> RouteBoundOpenFuture<'_, RouteBoundBrowserObservation> {
        Box::pin(async move {
            // A restarted lane retains its Ready owner. Reconnect that exact
            // handoff target without attempting an orphan ownership transfer.
            let repository = LockedServiceStateRepository::default_json().map_err(|message| {
                route_bound_runtime_issue("adopt_retained_browser", message, None)
            })?;
            let snapshot = repository.load_snapshot().map_err(|message| {
                route_bound_runtime_issue("adopt_retained_browser", message, None)
            })?;
            if let Some(handoff) = snapshot.remote_view_handoffs.get(&request.handoff_id) {
                if remote_view_handoff_ready_owner_session(&snapshot, handoff).as_deref()
                    == Some(self.state.session_id.as_str())
                    && request.source_session == self.state.session_id
                    && handoff.browser_id.as_deref() == Some(request.logical_browser_id.as_str())
                    && !remote_view_handoff_was_explicitly_closed(&snapshot, handoff)
                {
                    let browser = &snapshot.browsers[&request.logical_browser_id];
                    let profile = browser.profile_id.as_deref().ok_or_else(|| {
                        route_bound_runtime_issue(
                            "adopt_retained_browser",
                            "service_tab_recovery_identity_mismatch: profile record missing".into(),
                            None,
                        )
                    })?;
                    let target = handoff
                        .target_id
                        .as_deref()
                        .expect("Ready handoff has exact target");
                    crate::native::service_probe::reattach_verified_retained_target(
                        &request.logical_browser_id,
                        profile,
                        target,
                        self.state,
                    )
                    .await
                    .map_err(|message| {
                        route_bound_runtime_issue("adopt_retained_browser", message, None)
                    })?;
                    return observe_daemon_browser(self.state).await;
                }
            }
            handle_runtime_handoff_resume(
                &json!({
                    "sourceSession": request.source_session,
                    "logicalBrowserId": request.logical_browser_id,
                }),
                self.state,
            )
            .await
            .map_err(|message| {
                route_bound_runtime_issue("adopt_retained_browser", message, None)
            })?;
            observe_daemon_browser(self.state).await
        })
    }
    fn launch_browser(
        &mut self,
        request: LaunchBrowserRequest,
    ) -> RouteBoundOpenFuture<'_, LaunchBrowserResult> {
        Box::pin(async move {
            let command = request.command.into_value();
            let mut value = handle_launch(&command, self.state)
                .await
                .map_err(|message| {
                    route_bound_runtime_issue("launch_browser", message, Some(&command))
                })?;
            if let Some(browser_pid) = self
                .state
                .browser
                .as_ref()
                .and_then(|manager| manager.browser_pid())
                .or(self.state.attached_browser_pid)
            {
                value["browserPid"] = json!(browser_pid);
            }
            LaunchBrowserResult::from_compatibility(value)
                .map_err(|message| route_bound_runtime_issue("launch_browser", message, None))
        })
    }
    fn launch_cdp_free_browser(
        &mut self,
        request: LaunchBrowserRequest,
    ) -> RouteBoundOpenFuture<'_, LaunchBrowserResult> {
        Box::pin(async move {
            let mut command = request.command.into_value();
            command["action"] = Value::String("cdp_free_launch".to_string());
            let value = handle_cdp_free_launch(&command, self.state)
                .await
                .map_err(|message| {
                    route_bound_runtime_issue("launch_cdp_free_browser", message, Some(&command))
                })?;
            LaunchBrowserResult::from_compatibility(value).map_err(|message| {
                route_bound_runtime_issue("launch_cdp_free_browser", message, None)
            })
        })
    }
    fn refresh_targets(&mut self) -> RouteBoundOpenFuture<'_, RouteBoundBrowserObservation> {
        Box::pin(async move {
            self.state.drain_cdp_events_background().await;
            observe_daemon_browser(self.state).await
        })
    }
    fn switch_target(
        &mut self,
        request: SwitchTargetRequest,
    ) -> RouteBoundOpenFuture<'_, SwitchTargetResult> {
        Box::pin(async move {
            let manager = self.state.browser.as_mut().ok_or_else(|| {
                route_bound_runtime_issue("switch_target", "Browser not launched".to_string(), None)
            })?;
            manager
                .tab_switch_target_id(&request.target_id)
                .await
                .and_then(SwitchTargetResult::from_compatibility)
                .map_err(|message| route_bound_runtime_issue("switch_target", message, None))
        })
    }
    fn navigate_target(
        &mut self,
        request: NavigateTargetRequest,
    ) -> RouteBoundOpenFuture<'_, NavigateTargetResult> {
        Box::pin(async move {
            let manager = self.state.browser.as_mut().ok_or_else(|| {
                route_bound_runtime_issue(
                    "navigate_target",
                    "Browser not launched".to_string(),
                    None,
                )
            })?;
            manager
                .navigate(&request.url, WaitUntil::None)
                .await
                .and_then(NavigateTargetResult::from_compatibility)
                .map_err(|message| route_bound_runtime_issue("navigate_target", message, None))
        })
    }
    fn open_target(
        &mut self,
        request: OpenTargetRequest,
    ) -> RouteBoundOpenFuture<'_, OpenTargetResult> {
        Box::pin(async move {
            let command = request.command.into_value();
            let value = handle_tab_new(&command, self.state)
                .await
                .map_err(|message| {
                    route_bound_runtime_issue("open_target", message, Some(&command))
                })?;
            OpenTargetResult::from_compatibility(value)
                .map_err(|message| route_bound_runtime_issue("open_target", message, None))
        })
    }
    fn focus_target(
        &mut self,
        request: FocusTargetRequest,
    ) -> RouteBoundOpenFuture<'_, FocusTargetResult> {
        Box::pin(async move {
            let command = request.command.into_value();
            let value = handle_view_focus(&command, self.state)
                .await
                .map_err(|message| {
                    route_bound_runtime_issue("focus_target", message, Some(&command))
                })?;
            FocusTargetResult::from_compatibility(value)
                .map_err(|message| route_bound_runtime_issue("focus_target", message, None))
        })
    }
    fn close_created_target(
        &mut self,
        request: CloseCreatedTargetRequest,
    ) -> RouteBoundOpenFuture<'_, CloseCreatedTargetResult> {
        Box::pin(async move {
            let manager = self.state.browser.as_mut().ok_or_else(|| {
                route_bound_runtime_issue(
                    "close_created_target",
                    "Browser not launched".to_string(),
                    None,
                )
            })?;
            manager
                .tab_close_target_id(&request.target_id)
                .await
                .and_then(CloseCreatedTargetResult::from_compatibility)
                .map_err(|message| route_bound_runtime_issue("close_created_target", message, None))
        })
    }
    fn close_created_browser(
        &mut self,
        request: CloseCreatedBrowserRequest,
    ) -> RouteBoundOpenFuture<'_, CloseCreatedBrowserResult> {
        Box::pin(async move {
            let identity = request.browser_identity;
            let pid = identity.pid;
            let runtime_profile = identity.runtime_profile.or(identity.profile_id);
            let mut value = handle_close(self.state).await.map_err(|message| {
                route_bound_runtime_issue("close_created_browser", message, None)
            })?;
            if let Some(pid) = pid {
                let before = crate::runtime_profile::runtime_process_assessment(
                    runtime_profile.as_deref(),
                    pid,
                );
                if before.preserves_evidence() {
                    let shutdown = terminate_runtime_browser(runtime_profile.clone(), pid).await;
                    let after = crate::runtime_profile::runtime_process_assessment(
                        runtime_profile.as_deref(),
                        pid,
                    );
                    if after.preserves_evidence() {
                        return Err(route_bound_runtime_issue(
                            "close_created_browser",
                            format!(
                                "rollback_incomplete: exact browser PID {pid} survived cleanup ({})",
                                after.reason
                            ),
                            None,
                        ));
                    }
                    value["exactProcessCleanup"] = json!({
                        "pid": pid,
                        "runtimeProfile": runtime_profile,
                        "state": "closed",
                        "politeCloseAttempted": shutdown.polite_close_attempted,
                        "politeCloseSucceeded": shutdown.polite_close_succeeded,
                        "forceKillAttempted": shutdown.force_kill_attempted,
                        "forceKillSucceeded": shutdown.force_kill_succeeded,
                        "errors": shutdown.errors,
                    });
                }
            }
            CloseCreatedBrowserResult::from_compatibility(value).map_err(|message| {
                route_bound_runtime_issue("close_created_browser", message, None)
            })
        })
    }
    fn checkout_route(
        &mut self,
        request: CheckoutRouteRequest,
    ) -> RouteBoundOpenFuture<'_, CheckoutRouteResult> {
        Box::pin(async move {
            let command = request.command.into_value();
            let value = handle_service_remote_view_route_checkout(&command, self.state)
                .await
                .map_err(|message| {
                    route_bound_runtime_issue("checkout_route", message, Some(&command))
                })?;
            CheckoutRouteResult::from_compatibility(value)
                .map_err(|message| route_bound_runtime_issue("checkout_route", message, None))
        })
    }
    fn ensure_display_access(
        &mut self,
        request: DisplayAccessRequest,
    ) -> RouteBoundOpenFuture<'_, DisplayAccessResult> {
        Box::pin(async move {
            remote_view_open_ensure_display_access(&request.binding)
                .and_then(DisplayAccessResult::from_compatibility)
                .map_err(|message| {
                    route_bound_runtime_issue("ensure_display_access", message, None)
                })
        })
    }
    fn stage_visible_window(
        &mut self,
        request: StageVisibleWindowRequest,
    ) -> RouteBoundOpenFuture<'_, StageVisibleWindowResult> {
        Box::pin(async move {
            let browser_pid = request.browser_pid.ok_or_else(|| {
                route_bound_runtime_issue(
                    "stage_visible_window",
                    "operator_presentation_process_missing: manual seeding has no browser process identity"
                        .to_string(),
                    None,
                )
            })?;
            let display_name = request
                .binding
                .launch_display_name
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    route_bound_runtime_issue(
                        "stage_visible_window",
                        format!(
                            "route_display_missing: route '{}' has no launch display",
                            request.binding.route_id
                        ),
                        None,
                    )
                })?;
            let snapshot = snapshot_browser_scene_when_ready(browser_pid, display_name).await?;
            crate::native::x11_scene::stage_browser_scene(&snapshot).map_err(|message| {
                route_bound_runtime_issue("stage_visible_window", message, None)
            })?;
            StageVisibleWindowResult::from_compatibility(json!({
                "state": "staged",
                "pid": browser_pid,
                "displayName": display_name,
            }))
            .map_err(|message| route_bound_runtime_issue("stage_visible_window", message, None))
        })
    }
    fn observe_visible_window(
        &mut self,
        request: VisibleWindowRequest,
    ) -> RouteBoundOpenFuture<'_, VisibleWindowResult> {
        Box::pin(async move {
            remote_view_open_visible_window_proof(&request.binding, request.browser_pid)
                .and_then(VisibleWindowResult::from_compatibility)
                .map_err(|message| {
                    route_bound_runtime_issue("observe_visible_window", message, None)
                })
        })
    }
    fn observe_operator_access(
        &mut self,
        request: OperatorAccessRequest,
    ) -> RouteBoundOpenFuture<'_, Option<OperatorAccessResult>> {
        Box::pin(async move {
            remote_view_open_operator_access_readiness(&request.binding)
                .await
                .map(OperatorAccessResult::from_compatibility)
                .transpose()
                .map_err(|message| {
                    route_bound_runtime_issue("observe_operator_access", message, None)
                })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime_owner_transfer::{OwnerAuthorityClaim, RuntimeOwnerBinding};

    #[test]
    fn x11_scene_readiness_retries_only_transient_publication_gaps() {
        assert!(x11_scene_readiness_is_transient(
            "X11 authoritative stacking inventory is unavailable"
        ));
        assert!(x11_scene_readiness_is_transient(
            "No viewable X11 window belongs to the browser PID"
        ));
        assert!(!x11_scene_readiness_is_transient(
            "X11 display access is denied"
        ));
    }

    #[test]
    fn cdp_free_launch_identity_preserves_exact_cleanup_facts() {
        let identity = RouteBoundBrowserIdentity::from_compatibility(json!({
            "browserPid": 4242,
            "runtimeProfile": "contractor-test",
            "profileId": "contractor-test",
        }))
        .unwrap();

        assert_eq!(identity.pid, Some(4242));
        assert_eq!(identity.runtime_profile.as_deref(), Some("contractor-test"));
        assert_eq!(identity.profile_id.as_deref(), Some("contractor-test"));
    }

    #[tokio::test]
    async fn daemon_browser_observation_uses_committed_logical_browser_identity() {
        let mut state = DaemonState::new();
        state.session_id = "handoff-candidate".to_string();
        state.runtime_owner_binding =
            Some(RuntimeOwnerBinding::effect_capable(OwnerAuthorityClaim {
                owner_id: "owner-candidate".to_string(),
                profile_identity_digest: "profile-digest".to_string(),
                owner_generation: 2,
                logical_browser_id: "session:source".to_string(),
                daemon_session_route: state.session_id.clone(),
                process_instance_digest: "process-digest".to_string(),
            }));

        let observation = observe_daemon_browser(&mut state).await.unwrap();

        assert_eq!(observation.browser_id, "session:source");
        assert_eq!(observation.session_id, "handoff-candidate");
    }

    #[tokio::test]
    async fn daemon_browser_observation_rejects_binding_for_another_session_route() {
        let mut state = DaemonState::new();
        state.session_id = "handoff-candidate".to_string();
        state.runtime_owner_binding =
            Some(RuntimeOwnerBinding::effect_capable(OwnerAuthorityClaim {
                owner_id: "owner-stale".to_string(),
                profile_identity_digest: "profile-digest".to_string(),
                owner_generation: 1,
                logical_browser_id: "session:source".to_string(),
                daemon_session_route: "different-candidate".to_string(),
                process_instance_digest: "process-digest".to_string(),
            }));

        let observation = observe_daemon_browser(&mut state).await.unwrap();

        assert_eq!(observation.browser_id, "session:handoff-candidate");
    }
}
