//! Managed CDP-free windows. Native control belongs to the Remote View owner.
use super::*;
use agent_browser_service_model::{
    BrowserIdleRetirementCustodyStore, BrowserLaunchCustodyStore, RecordedProcessIdentity,
};
use serde_json::json;

// Connection inputs stay process-local and are never included in public or
// durable browser records. The Native owner refreshes them before every effect.
#[derive(Clone)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct NativeX11Context {
    pid: u32,
    desktop: RemoteViewFixedDesktop,
    display: String,
    authority: std::path::PathBuf,
}

#[derive(Default)]
pub(super) struct ManualBrowsers {
    native_contexts: HashMap<String, NativeX11Context>,
    owned: HashMap<
        String,
        (
            super::super::cdp::chrome::ChromeProcess,
            RecordedProcessIdentity,
        ),
    >,
}

/// A valid retained Native handoff may recover its conclusively ended browser.
/// This classification grants no launch authority: the existing Native recovery
/// coordinator still proves profile absence and admits the exact replacement.
/// Tasks without a valid handoff and mode-conversion authority remain separate.
pub(super) fn retained_handoff_recovery_authorized(
    profile: &BrowserProfileCatalogEntry,
    browser: &ManagedBrowserInstance,
) -> Result<bool, String> {
    if profile.manual_login_url.is_none() || profile.id != browser.profile_id || !is_manual(browser)
    {
        return Ok(false);
    }
    let unavailable = || "manual_login_recovery_readback_required".to_owned();
    let path =
        super::super::browser_session_store::BrowserSessionSqliteStore::default_sqlite_path()?;
    let mut store =
        super::super::browser_session_store::BrowserSessionSqliteStore::open_read_only(&path)?;
    let state = store.load_session_state()?;
    if state.browsers.get(&browser.id) != Some(browser)
        || state.shared_browser_ids.contains(&browser.id)
        || state.app_browser_attachments.contains_key(&browser.id)
        || state.profile_operation_ids.contains_key(&profile.id)
        || state
            .browsers
            .values()
            .any(|other| other.id != browser.id && other.profile_id == profile.id)
    {
        return Ok(false);
    }
    let catalog = store
        .load_profile_catalog()
        .map_err(|_| unavailable())?
        .catalog;
    let published = catalog.profiles.get(&profile.id).or_else(|| {
        state
            .disposable_profiles
            .get(&profile.id)
            .map(|allocation| &allocation.profile)
    });
    if published != Some(profile) {
        return Ok(false);
    }
    let Some(identity) = store
        .published_launch_process_identity(browser)
        .map_err(|_| unavailable())?
    else {
        return Ok(false);
    };
    let records = store.idle_retirement_records().map_err(|_| unavailable())?;
    if records.iter().any(|record| {
        !record.is_terminal()
            && record
                .intent
                .scopes
                .iter()
                .any(|scope| scope.browser.profile_id == profile.id)
    }) {
        return Ok(false);
    }
    if state.idle_closed_browsers.contains_key(&browser.id) {
        let completed = records
            .iter()
            .filter(|record| {
                record.completed.is_some()
                    && record.published_state_digest.is_some()
                    && record.has_settled_browser_close(&browser.id)
                    && record.intent.scopes.len() == 1
                    && record.intent.scopes[0].browser == *browser
                    && record.intent.scopes[0].process_identity.as_ref() == Some(&identity)
            })
            .collect::<Vec<_>>();
        let [record] = completed.as_slice() else {
            return Ok(false);
        };
        let scope = &record.intent.scopes[0];
        if scope.tabs.len()
            != state
                .tabs
                .values()
                .filter(|tab| tab.browser_id == browser.id)
                .count()
            || scope.tabs.iter().any(|tab| {
                state.tabs.get(&tab.id).is_none_or(|current| {
                    let mut expected = tab.clone();
                    expected.last_activity_at_ms = current.last_activity_at_ms;
                    expected != *current
                })
            })
        {
            return Ok(false);
        }
    }
    let mut valid_link = false;
    for link in state.remote_view_tab_handoffs.values().filter(|link| {
        agent_browser_service_model::resolve_remote_view_tab_handoff(&state, &link.id)
            .is_ok_and(|target| target.browser == *browser)
    }) {
        match super::super::browser_session_remote_view::check_handoff_time(link) {
            Ok(()) => {
                valid_link = true;
                break;
            }
            Err(error) if error == "remote_view_handoff_expired" => (),
            Err(error) => return Err(error),
        }
    }
    if !valid_link {
        return Ok(false);
    }
    Ok(matches!(
        crate::process_identity::observe_process(identity.pid),
        crate::process_identity::ProcessObservation::Missing
    ))
}

impl ManualBrowsers {
    pub(super) fn refresh_native_context(
        &mut self,
        browser: &ManagedBrowserInstance,
        desktop: &RemoteViewFixedDesktop,
        environment: std::collections::BTreeMap<String, String>,
    ) -> Result<(), String> {
        // A failed refresh revokes stale inputs before any further local effect.
        self.native_contexts.remove(&browser.id);
        if !is_manual(browser)
            || browser.desktop.as_ref().is_none_or(|actual| {
                actual.desktop_id != desktop.desktop_id || actual.generation != desktop.generation
            })
        {
            return Err("manual_login_native_assignment_changed".into());
        }
        if !self.verify(browser)? {
            return Err("manual_login_process_exited".into());
        }
        let display = environment
            .get("DISPLAY")
            .filter(|value| {
                !value.is_empty() && !value.chars().any(|c| c.is_control() || c.is_whitespace())
            })
            .cloned()
            .ok_or("manual_login_native_context_unavailable")?;
        let authority = environment
            .get("XAUTHORITY")
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or("manual_login_native_context_unavailable")?;
        if self
            .owned
            .get(&browser.id)
            .is_some_and(|(child, _)| child.display_name() != Some(display.as_str()))
        {
            return Err("manual_login_native_display_changed".into());
        }
        self.native_contexts.insert(
            browser.id.clone(),
            NativeX11Context {
                pid: browser.pid,
                desktop: desktop.clone(),
                display,
                authority,
            },
        );
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn native_context(&self, browser: &ManagedBrowserInstance) -> Result<NativeX11Context, String> {
        self.native_contexts
            .get(&browser.id)
            .filter(|context| {
                context.pid == browser.pid
                    && browser.desktop.as_ref().is_some_and(|desktop| {
                        desktop.desktop_id == context.desktop.desktop_id
                            && desktop.generation == context.desktop.generation
                    })
            })
            .cloned()
            .ok_or_else(|| "manual_login_native_context_unavailable".into())
    }

    /// Reap only retained owned children during idle runtime polling. A zombie
    /// must not survive because no later task command happens to verify it.
    pub(super) fn poll_owned_exits(&mut self) {
        for (child, _) in self.owned.values_mut() {
            let _ = child.poll_exit();
        }
    }

    pub(super) fn acknowledge_idle_exit(
        &mut self,
        scope: &agent_browser_service_model::BrowserIdleRetirementScope,
    ) {
        let ended = self
            .owned
            .get_mut(&scope.browser.id)
            .is_some_and(|(child, identity)| {
                scope.process_identity.as_ref() == Some(identity)
                    && child
                        .poll_exit()
                        .is_some_and(|exit| exit.poll_error.is_none())
            });
        if ended {
            self.owned.remove(&scope.browser.id);
            self.native_contexts.remove(&scope.browser.id);
        }
    }

    pub(super) fn launch(
        &mut self,
        profile: &BrowserProfileCatalogEntry,
        desktop: Option<RemoteViewFixedDesktop>,
        options: LaunchOptions,
    ) -> Result<BrowserLaunch, String> {
        if desktop.is_none() {
            return Err("manual_login_requires_native_remote_desktop".into());
        }
        let mut process = super::super::cdp::chrome::launch_chrome_manual_owned(&options)?;
        let identity = crate::process_identity::capture_launched_browser_identity(
            process.id(),
            Path::new(
                options
                    .executable_path
                    .as_deref()
                    .ok_or("manual_login_executable_missing")?,
            ),
            None,
        )
        .ok_or("manual_login_process_identity_unavailable")?;
        if process.poll_exit().is_some() {
            return Err("manual_login_process_exited".into());
        }
        process.mark_lifecycle_managed(None);
        let id = format!("browser:{}:{}", profile.id, uuid::Uuid::new_v4());
        let launch = BrowserLaunch {
            process_identity: Some(identity.clone()),
            browser_id: id.clone(),
            pid: process.id(),
            cdp_endpoint: String::new(),
            desktop,
        };
        if !options
            .args
            .iter()
            .any(|arg| arg == "--restore-last-session")
        {
            if let Some(environment) = options.private_launch_environment.as_ref() {
                super::native_tab::capture(&id, &profile.id, identity.clone(), environment);
            }
        }
        self.owned.insert(id, (process, identity));
        Ok(launch)
    }

    pub(super) fn retain_logical_identity(
        &mut self,
        physical_id: &str,
        logical_id: &str,
    ) -> Result<(), String> {
        let child = self
            .owned
            .remove(physical_id)
            .ok_or("mode_operation_launched_child_missing")?;
        self.owned.insert(logical_id.into(), child);
        if let Some(context) = self.native_contexts.remove(physical_id) {
            self.native_contexts.insert(logical_id.into(), context);
        }
        Ok(())
    }

    /// Verify the immutable original process before reads, focus or close. A
    /// missing identity never becomes permission to attach or replace a browser.
    pub(super) fn verify(&mut self, browser: &ManagedBrowserInstance) -> Result<bool, String> {
        let original = if let Some((process, identity)) = self.owned.get_mut(&browser.id) {
            if process.poll_exit().is_some() {
                return Ok(false);
            }
            identity.clone()
        } else {
            let path = super::super::browser_session_store::BrowserSessionSqliteStore::default_sqlite_path()?;
            let mut store =
                super::super::browser_session_store::BrowserSessionSqliteStore::open_read_only(
                    &path,
                )?;
            match store.published_launch_process_identity(browser) {
                Ok(Some(identity)) if identity.pid == browser.pid => identity,
                _ => {
                    let records = store
                        .unpublished_launch_records()
                        .map_err(|_| "manual_login_original_identity_unavailable")?;
                    let matches = records
                        .into_iter()
                        .filter(|record| {
                            record.intent.profile_id == browser.profile_id
                                && record.observed_browser_id.as_deref()
                                    == Some(browser.id.as_str())
                                && record.observed_pid == Some(browser.pid)
                                && browser.desktop.as_ref().is_some_and(|desktop| {
                                    desktop.desktop_id == record.intent.assignment.desktop_id
                                        && desktop.generation == record.intent.assignment.generation
                                })
                        })
                        .collect::<Vec<_>>();
                    let [record] = matches.as_slice() else {
                        return Err("manual_login_original_identity_missing".into());
                    };
                    record
                        .observed_process_identity
                        .clone()
                        .ok_or("manual_login_original_identity_missing")?
                }
            }
        };
        match crate::process_identity::observe_process(browser.pid) {
            crate::process_identity::ProcessObservation::Missing => Ok(false),
            crate::process_identity::ProcessObservation::Observed(current)
                if current.pid == original.pid
                    && current.start_token.as_deref() == Some(original.start_token.as_str())
                    && current.executable_path == original.executable_path =>
            {
                let args = current
                    .command_line
                    .ok_or("manual_login_launch_proof_unavailable")?;
                if args
                    .iter()
                    .flat_map(|arg| arg.split_whitespace())
                    .any(|arg| arg.starts_with("--remote-debugging"))
                {
                    return Err("manual_login_debugging_listener_forbidden".into());
                }
                Ok(true)
            }
            _ => Err("manual_login_original_process_changed".into()),
        }
    }

    pub(super) fn focus(&mut self, browser: &ManagedBrowserInstance) -> Result<(), String> {
        if !self.verify(browser)? {
            return Err("manual_login_process_exited".into());
        }
        #[cfg(target_os = "linux")]
        {
            // Use only freshly owner-bound connection inputs. Remote View then
            // independently verifies the assignment and foreground window.
            let context = self.native_context(browser)?;
            if !self.verify(browser)? {
                return Err("manual_login_process_exited".into());
            }
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                match super::super::browser::focus_viewable_x11_browser_window(
                    browser.pid,
                    &context.display,
                    &context.authority,
                ) {
                    Ok(_) => return Ok(()),
                    Err(reason)
                        if reason.starts_with("No X11 window found") && Instant::now() < until =>
                    {
                        if !self.verify(browser)? {
                            return Err("manual_login_process_exited".into());
                        }
                        thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => return Err("manual_login_native_window_unavailable".into()),
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        Err("manual_login_native_focus_unsupported".into())
    }

    /// Positive normal-close acknowledgement only. Unlike ordinary idempotent
    /// close, an already absent original cannot produce a dispatch receipt.
    pub(super) fn dispatch_graceful_close(
        &mut self,
        browser: &ManagedBrowserInstance,
    ) -> Result<(), String> {
        if !self.verify(browser)? {
            return Err("manual_login_process_exited".into());
        }
        #[cfg(target_os = "linux")]
        {
            let context = self.native_context(browser)?;
            if !self.verify(browser)? {
                return Err("manual_login_process_exited".into());
            }
            super::super::browser::close_x11_browser_windows(
                browser.pid,
                &context.display,
                &context.authority,
            )
            .map_err(|_| "manual_login_native_close_unavailable".into())
        }
        #[cfg(not(target_os = "linux"))]
        Err("manual_login_close_unsupported".into())
    }

    pub(super) fn close(&mut self, browser: &ManagedBrowserInstance) -> Result<(), String> {
        if !self.verify(browser)? {
            self.owned.remove(&browser.id);
            self.native_contexts.remove(&browser.id);
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        {
            let context = self.native_context(browser)?;
            if !self.verify(browser)? {
                self.owned.remove(&browser.id);
                return Ok(());
            }
            // SIGTERM can discard buffered cookies. WM_DELETE_WINDOW follows
            // normal Chrome shutdown, without CDP or a forced-close fallback.
            super::super::browser::close_x11_browser_windows(
                browser.pid,
                &context.display,
                &context.authority,
            )
            .map_err(|_| "manual_login_native_close_unavailable")?;
            let until = Instant::now() + Duration::from_secs(5);
            if let Some((mut process, identity)) = self.owned.remove(&browser.id) {
                loop {
                    if let Some(exit) = process.poll_exit() {
                        if exit.poll_error.is_none() {
                            process.relinquish_for_handoff();
                            self.native_contexts.remove(&browser.id);
                            return Ok(());
                        }
                        self.owned.insert(browser.id.clone(), (process, identity));
                        return Err("manual_login_close_readback_required".into());
                    }
                    if Instant::now() >= until {
                        self.owned.insert(browser.id.clone(), (process, identity));
                        return Err("manual_login_close_readback_required: finish any browser close prompt, then close this task again".into());
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
            loop {
                if !self.verify(browser)? {
                    self.native_contexts.remove(&browser.id);
                    return Ok(());
                }
                if Instant::now() >= until {
                    return Err("manual_login_close_readback_required".into());
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        #[cfg(not(target_os = "linux"))]
        Err("manual_login_close_unsupported".into())
    }

    pub(super) fn execute(
        &mut self,
        browser: &ManagedBrowserInstance,
        command: &Value,
    ) -> Result<Value, String> {
        if !self.verify(browser)? {
            return Err("manual_login_process_exited".into());
        }
        use super::super::browser_session_host::BrowserSessionPersistence;
        let path =
            super::super::browser_session_store::BrowserSessionSqliteStore::default_sqlite_path()?;
        let catalog =
            super::super::browser_session_store::BrowserSessionSqliteStore::open_read_only(&path)?
                .load_or_import_profile_catalog(Path::new(""))?
                .catalog;
        let requested = catalog
            .profiles
            .get(&browser.profile_id)
            .and_then(|profile| profile.manual_login_url.as_deref())
            .ok_or("manual_login_profile_mode_missing")?;
        let data = match command["action"].as_str() {
            Some("url") => json!({"url":requested,"urlObserved":false,"mode":"manual_login","authentication":"not_verified"}),
            Some("navigate") if command["url"] == requested =>
                json!({"url":requested,"urlObserved":false,"mode":"manual_login","authentication":"not_verified"}),
            _ => return Err("manual_login_automation_unavailable: use native_capture/native_input for visual control, or close and reopen this preserved profile for DOM automation".into()),
        };
        Ok(json!({"id":command["id"],"success":true,"data":data}))
    }
}

pub(super) fn is_manual(browser: &ManagedBrowserInstance) -> bool {
    browser.cdp_endpoint.is_empty()
}

pub(super) fn window_tab(browser: &ManagedBrowserInstance) -> BrowserTabAcquisition {
    BrowserTabAcquisition {
        tab_id: uuid::Uuid::new_v4().to_string(),
        target_id: format!("manual-window:{}", browser.id),
        source: BrowserTabSource::Bootstrap,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_login_guard_rejects_debugging_arguments_before_spawn() {
        let options = LaunchOptions {
            headless: false,
            manual_login: true,
            args: vec!["--remote-debugging-pipe".into()],
            ..LaunchOptions::default()
        };
        assert_eq!(
            super::super::super::cdp::chrome::launch_chrome_manual_owned(&options)
                .err()
                .unwrap(),
            "manual_login_debugging_argument_forbidden"
        );
    }
}

/// Rejoin an observed, unpublished mode replacement without opening debugging.
pub(super) fn reconcile_mode(
    profile: &BrowserProfileCatalogEntry,
    browser: &ManagedBrowserInstance,
    tabs: &[ManagedBrowserTab],
) -> Result<Option<agent_browser_service_model::BrowserRecovery>, String> {
    let path =
        super::super::browser_session_store::BrowserSessionSqliteStore::default_sqlite_path()?;
    let mut store =
        super::super::browser_session_store::BrowserSessionSqliteStore::open_read_only(&path)?;
    let records = store
        .unpublished_launch_records()
        .map_err(|_| "mode_operation_launch_readback_required")?;
    let mut candidates = Vec::new();
    for record in records.into_iter().filter(|record| {
        record.intent.profile_id == profile.id
            && record.observed_browser_id.as_deref() == Some(&browser.id)
            && record.observed_process_identity.is_some()
    }) {
        let original = record
            .observed_process_identity
            .as_ref()
            .expect("filtered identity");
        match crate::process_identity::observe_process(original.pid) {
            crate::process_identity::ProcessObservation::Missing => continue,
            crate::process_identity::ProcessObservation::Observed(current)
                if current
                    .start_token
                    .as_deref()
                    .is_some_and(|token| token != original.start_token)
                    || current
                        .executable_path
                        .as_ref()
                        .is_some_and(|path| Some(path) != original.executable_path.as_ref()) =>
            {
                continue
            }
            crate::process_identity::ProcessObservation::Observed(current)
                if current.start_token.as_deref() == Some(original.start_token.as_str())
                    && current.executable_path == original.executable_path =>
            {
                candidates.push(record)
            }
            _ => return Err("mode_operation_launch_readback_required".into()),
        }
    }
    let [record] = candidates.as_slice() else {
        return if candidates.is_empty() {
            Ok(None)
        } else {
            Err("mode_operation_launch_ambiguous".into())
        };
    };
    let original = record
        .observed_process_identity
        .as_ref()
        .ok_or("mode_operation_launch_identity_missing")?;
    let current = match crate::process_identity::observe_process(original.pid) {
        crate::process_identity::ProcessObservation::Observed(current) => current,
        _ => return Ok(None),
    };
    if current.start_token.as_deref() != Some(original.start_token.as_str())
        || current.executable_path != original.executable_path
        || current
            .command_line
            .as_ref()
            .is_none_or(|args| args.iter().any(|arg| arg.starts_with("--remote-debugging")))
    {
        return Err("mode_operation_launch_posture_changed".into());
    }
    Ok(Some(agent_browser_service_model::BrowserRecovery {
        launch: BrowserLaunch {
            process_identity: Some(original.clone()),
            browser_id: browser.id.clone(),
            pid: original.pid,
            cdp_endpoint: String::new(),
            desktop: browser.desktop.clone(),
        },
        target_ids: tabs
            .iter()
            .map(|tab| {
                (
                    tab.id.clone(),
                    format!("native-context:{}:{}", browser.id, tab.id),
                )
            })
            .collect(),
    }))
}

/// Rejoin one positively observed first launch after owner publication loss.
/// Unobserved custody and ambiguous profiles remain unresolved, never relaunched.
pub(super) fn reconcile_initial(
    profile: &BrowserProfileCatalogEntry,
) -> Result<Option<agent_browser_service_model::BrowserRecovery>, String> {
    let path =
        super::super::browser_session_store::BrowserSessionSqliteStore::default_sqlite_path()?;
    let mut store =
        super::super::browser_session_store::BrowserSessionSqliteStore::open_read_only(&path)?;
    let records = store
        .unpublished_launch_records()
        .map_err(|_| "manual_login_launch_readback_required")?;
    let candidates = records
        .into_iter()
        .filter(|record| record.intent.profile_id == profile.id)
        .collect::<Vec<_>>();
    let [record] = candidates.as_slice() else {
        return if candidates.is_empty() {
            Ok(None)
        } else {
            Err("manual_login_launch_ambiguous".into())
        };
    };
    let (Some(original), Some(browser_id)) = (
        &record.observed_process_identity,
        &record.observed_browser_id,
    ) else {
        return Err("manual_login_launch_readback_required".into());
    };
    #[cfg(target_os = "linux")]
    {
        let Some(current) =
            super::super::browser_session_profile_reuse::current_profile_browser_identity(
                Path::new(&profile.user_data_dir),
            )?
        else {
            return Err("manual_login_launch_readback_required".into());
        };
        if current.pid != original.pid
            || current.start_token.as_deref() != Some(original.start_token.as_str())
            || current.executable_path != original.executable_path
            || current
                .command_line
                .as_ref()
                .is_none_or(|args| args.iter().any(|arg| arg.starts_with("--remote-debugging")))
        {
            return Err("manual_login_launch_posture_changed".into());
        }
        Ok(Some(agent_browser_service_model::BrowserRecovery {
            launch: BrowserLaunch {
                process_identity: Some(original.clone()),
                browser_id: browser_id.clone(),
                pid: original.pid,
                cdp_endpoint: String::new(),
                desktop: Some(RemoteViewFixedDesktop {
                    desktop_id: record.intent.assignment.desktop_id.clone(),
                    generation: record.intent.assignment.generation,
                    friendly_route_label: "Recovered destination".into(),
                }),
            },
            target_ids: Default::default(),
        }))
    }
    #[cfg(not(target_os = "linux"))]
    Err("manual_login_launch_reconciliation_unsupported".into())
}
