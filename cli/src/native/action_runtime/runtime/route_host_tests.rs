#![allow(unused_imports)]
use super::*;
use crate::native::action_runtime::cancellation::{cancellable, cancellation_error};
use crate::native::action_runtime::runtime::*;
use crate::native::action_runtime::DaemonState;
use crate::native::auth;
use crate::native::browser::{
    should_track_target, BrowserManager, BrowserShutdownOutcome, PageInfo, ProcessExitObservation,
    WaitUntil,
};
use crate::native::cancellation::CancellationToken;
use crate::native::cdp::chrome::{launch_chrome_detached, LaunchOptions, ManualChromeLaunch};
use crate::native::cookies;
use crate::native::network::{self, DomainFilter, EventTracker};
use crate::native::policy::{ActionPolicy, ConfirmActions, PolicyResult};
use crate::native::providers;
use crate::native::remote_view::open::*;
use crate::native::remote_view::{
    display_allocation_id_for_route_pool_entry, normalize_remote_view_open_intent,
    plan_remote_view_acquisition, readiness_state, route_binding_readiness,
    route_bound_display_content, route_display_content, visible_browser_window_proof,
    RemoteViewAcquisitionPlan, RemoteViewRouteBinding,
};
use crate::native::remote_view_handoff::{
    apply_retained_remote_view_route, begin_route_bound_handoff_failure_recovery,
    begin_route_bound_handoff_plan_acquisition, complete_route_bound_handoff_failure_cleanup,
    complete_route_bound_handoff_open, planned_route_bound_handoff_response,
    remote_view_handoff_resolution_command, remote_view_handoff_was_explicitly_closed,
    route_bound_handoff_checkout_command_with_visible_window_proof,
    route_bound_handoff_checkout_failure, route_bound_handoff_failure_cleanup_task_result,
    route_bound_handoff_focus_command, route_bound_handoff_focus_failure,
    route_bound_handoff_immediate_failure, route_bound_handoff_launch_failure_cleanup,
    route_bound_handoff_operator_visible,
    route_bound_handoff_operator_visible_failure_if_not_ready, route_bound_handoff_plan,
    route_bound_handoff_post_checkout_proof, route_bound_handoff_pre_launch_failure_cleanup,
    route_bound_handoff_reused_browser_launch_result, route_bound_handoff_tab_open_failure,
    route_bound_handoff_target_url_readiness, route_bound_handoff_visible_window_proof_failure,
    shared_profile_acquisition_result, CompleteRouteBoundHandoffOpenInput,
    RouteBoundHandoffFailureCleanupInput, RouteBoundHandoffFailureCleanupSummary,
    RouteBoundHandoffFailureCleanupTask, RouteBoundHandoffFailureRecoveryInput,
    RouteBoundHandoffImmediateFailureInput, RouteBoundHandoffPlan,
    RouteBoundHandoffPlannedResponseInput, RouteBoundHandoffPostCheckoutProofInput,
    SharedProfileAcquisitionResultInput,
};
use crate::native::service_access::*;
use crate::native::service_diagnostics::*;
use crate::native::service_file_transfer::*;
use crate::native::service_health::{
    close_health_from_outcome, recovery_policy_for_next_attempt, stale_browser_process_record,
};
use crate::native::service_lifecycle::upsert_service_profile_and_session;
use crate::native::service_profile_access_policy::ServiceProfileAccessPolicy;
use crate::native::service_profile_acquisition::authenticated_cold_session_name;

#[test]
fn exact_close_skips_launch_only_profile_lease_selection() {
    let command = json!({
        "action": "close",
        "serviceName": "development-presentation-provider",
        "runtimeProfile": "development-presentation-provider-v5-1"
    });
    let metadata = service_profile_lease_metadata_for_command(
        &command,
        Some("development-presentation-provider-v5-1"),
    )
    .unwrap();
    assert!(metadata.is_none());
}

#[test]
fn named_profile_alias_matches_active_runtime_profile() {
    let active_path = Path::new("/tmp/agent-browser-work-profile/user-data");
    assert!(active_browser_profile_mismatch_message(
        None,
        Some("work-profile"),
        Some("work-profile"),
        Some(active_path),
        "work-session",
    )
    .is_none());
    assert!(active_browser_profile_mismatch_message(
        None,
        Some("different-profile"),
        Some("work-profile"),
        Some(active_path),
        "work-session",
    )
    .is_some());
}
use crate::native::service_health::{
    persist_browser_recovery_started_in_repository, persist_closed_browser_health_in_repository,
    persist_current_browser_stale_health_in_repository,
    persist_reconciled_service_state_in_repository, persist_service_browser_record_in_repository,
    reconcile_service_state, retry_degraded_service_browser_in_state,
    retry_persisted_service_browser_in_repository, retry_service_browser_in_state,
    BrowserRecoveryPersistence, BrowserRecoveryPolicyConfig, BrowserRecoveryPolicySource,
    BrowserRecoveryPolicyValueSource, BrowserRecoveryReasonKind,
};
use crate::native::service_lifecycle::{
    profile_lease_telemetry, select_service_profile_for_request, service_profile_id,
    ProfileSelectionRequest, ServiceLaunchMetadata,
};
use crate::native::service_model::{
    assert_service_browser_capability_registry_upsert_response_contract,
    assert_service_browser_retry_response_contract, assert_service_collection_response_contract,
    assert_service_event_record_contract, assert_service_events_response_contract,
    assert_service_incident_acknowledge_response_contract,
    assert_service_incident_activity_response_contract, assert_service_incident_record_contract,
    assert_service_incident_resolve_response_contract, assert_service_incidents_response_contract,
    assert_service_job_cancel_response_contract, assert_service_job_naming_warning_contract,
    assert_service_jobs_response_contract, assert_service_monitor_delete_response_contract,
    assert_service_monitor_state_response_contract,
    assert_service_monitor_triage_response_contract,
    assert_service_monitor_upsert_response_contract,
    assert_service_profile_delete_response_contract,
    assert_service_profile_upsert_response_contract,
    assert_service_provider_delete_response_contract,
    assert_service_provider_upsert_response_contract, assert_service_reconcile_response_contract,
    assert_service_remedies_apply_response_contract,
    assert_service_session_delete_response_contract,
    assert_service_session_upsert_response_contract,
    assert_service_site_policy_delete_response_contract,
    assert_service_site_policy_upsert_response_contract, assert_service_status_response_contract,
    assert_service_trace_activity_record_contract, assert_service_trace_response_contract,
    assert_service_trace_summary_record_contract, service_job_naming_warning_values,
    BrowserCapabilityRegistry, BrowserProcess, BrowserProfile, BrowserSession, BrowserTab,
    DisplayAllocation, ProfileSeedingHandoffState, RemoteViewRoute, RoutePoolEntry, ViewStream,
    ViewerLease,
};
use crate::native::service_model::{
    retained_display_allocation_candidates, service_profile_allocations,
    service_profile_seeding_handoff, service_profile_sources, BrowserBuild,
    BrowserHealth as ServiceBrowserHealth, BrowserHost as ServiceBrowserHost, ControlInputProvider,
    JobState as ServiceJobState, MonitorState, ProfileClass, ProfileKeyringPolicy,
    ProfileLeaseDisposition, ProfileOrigin, ProfileSelectionReason, RemoteViewAcquisitionLease,
    RemoteViewHandoff, ServiceEntitySource, ServiceEvent, ServiceEventKind, ServiceState,
    ServiceTabHandle, SessionCleanupPolicy, TabLifecycle, ViewStreamProvider,
};
use crate::native::service_model::{JobState, ServiceJob};
use crate::native::service_model::{LeaseState, ProfileAllocationPolicy};
use crate::native::service_network_capture::*;
use crate::native::service_probe::*;
use crate::native::service_resources::handle_service_access_plan;
use crate::native::service_store::{JsonServiceStateStore, ServiceStateStore};
use crate::native::service_store::{LockedServiceStateRepository, ServiceStateRepository};
use crate::native::service_ui_action::*;
use crate::native::state;
use crate::test_utils::EnvGuard;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
fn unique_socket_dir(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock should be after unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "agent-browser-{label}-{}-{nanos}",
        std::process::id()
    ))
}

#[test]
fn service_browser_host_for_launch_honors_nested_remote_headed_param() {
    let command = json!(
        { "action" : "tab_new", "params" : { "browserHost" : "remote_headed", "headless"
        : false } }
    );
    assert_eq!(
        service_browser_host_for_launch(&command, false),
        ServiceBrowserHost::RemoteHeaded
    );
}
#[test]
fn apply_launch_host_hints_defaults_remote_headed_to_private_display() {
    let guard = EnvGuard::new(&["AGENT_BROWSER_REMOTE_HEADED_DISPLAY"]);
    guard.set("AGENT_BROWSER_REMOTE_HEADED_DISPLAY", ":93");
    let command = json!(
        { "action" : "tab_new", "params" : { "browserHost" : "remote_headed" } }
    );
    let mut options = LaunchOptions::default();
    let host = apply_launch_host_hints(&mut options, &command);
    assert_eq!(host, ServiceBrowserHost::RemoteHeaded);
    assert!(!options.headless);
    assert!(options.remote_headed);
    assert_eq!(
        options.remote_headed_display_isolation.as_deref(),
        Some("private_virtual_display")
    );
    assert_eq!(options.display, None);
}
#[test]
fn apply_launch_host_hints_preserves_explicit_private_over_configured_remote_display() {
    let guard = EnvGuard::new(&["AGENT_BROWSER_REMOTE_HEADED_DISPLAY"]);
    guard.set("AGENT_BROWSER_REMOTE_HEADED_DISPLAY", ":93");
    let command = json!(
        { "action" : "tab_new", "params" : { "browserHost" : "remote_headed" } }
    );
    let mut options = LaunchOptions {
        remote_headed_display_isolation: Some("private_virtual_display".to_string()),
        ..LaunchOptions::default()
    };
    let host = apply_launch_host_hints(&mut options, &command);
    assert_eq!(host, ServiceBrowserHost::RemoteHeaded);
    assert!(!options.headless);
    assert!(options.remote_headed);
    assert_eq!(
        options.remote_headed_display_isolation.as_deref(),
        Some("private_virtual_display")
    );
    assert_eq!(options.display, None);
}
#[test]
fn apply_launch_host_hints_allows_private_remote_headed_display() {
    let guard = EnvGuard::new(&["AGENT_BROWSER_REMOTE_HEADED_DISPLAY"]);
    guard.set("AGENT_BROWSER_REMOTE_HEADED_DISPLAY", ":93");
    let command = json!(
        { "action" : "tab_new", "displayIsolation" : "private_virtual_display", "params"
        : { "browserHost" : "remote_headed", "display" : ":94" } }
    );
    let mut options = LaunchOptions::default();
    let host = apply_launch_host_hints(&mut options, &command);
    assert_eq!(host, ServiceBrowserHost::RemoteHeaded);
    assert!(!options.headless);
    assert!(options.remote_headed);
    assert_eq!(
        options.remote_headed_display_isolation.as_deref(),
        Some("private_virtual_display")
    );
    assert_eq!(options.display, None);
}
#[test]
fn apply_launch_host_hints_preserves_reserved_route_private_display() {
    let command = json!(
        { "action" : "launch", "browserHost" : "remote_headed",
        "displayIsolation" : "private_virtual_display", "remoteHeadedDisplay" : ":94",
        "routeId" : "route-94", "displayAllocationId" : "display-94" }
    );
    let mut options = LaunchOptions::default();
    let host = apply_launch_host_hints(&mut options, &command);
    assert_eq!(host, ServiceBrowserHost::RemoteHeaded);
    assert!(!options.headless);
    assert!(options.remote_headed);
    assert_eq!(
        options.remote_headed_display_isolation.as_deref(),
        Some("private_virtual_display")
    );
    assert_eq!(options.display.as_deref(), Some(":94"));
}
#[test]
fn manual_login_launch_accepts_params_only_for_headed_launches() {
    let command = json!({ "params" : { "manualLoginLaunch" : true } });
    assert!(manual_login_launch_from_command(&command, false).unwrap());
    assert!(manual_login_launch_from_command(&command, true)
        .unwrap_err()
        .contains("manual_login_launch_requires_headed"));
}
#[test]
fn apply_launch_host_hints_allows_shared_remote_headed_display() {
    let command = json!(
        { "action" : "tab_new", "params" : { "browserHost" : "remote_headed",
        "displayIsolation" : "shared_display", "remoteHeadedDisplay" : ":95" } }
    );
    let mut options = LaunchOptions::default();
    let host = apply_launch_host_hints(&mut options, &command);
    assert_eq!(host, ServiceBrowserHost::RemoteHeaded);
    assert!(options.remote_headed);
    assert_eq!(
        options.remote_headed_display_isolation.as_deref(),
        Some("shared_display")
    );
    assert_eq!(options.display.as_deref(), Some(":95"));
}
#[test]
fn apply_launch_host_hints_allows_ambient_remote_headed_display() {
    let guard = EnvGuard::new(&["AGENT_BROWSER_REMOTE_HEADED_DISPLAY"]);
    guard.set("AGENT_BROWSER_REMOTE_HEADED_DISPLAY", ":93");
    let command = json!(
        { "action" : "tab_new", "params" : { "browserHost" : "remote_headed",
        "displayIsolation" : "ambient_display" } }
    );
    let mut options = LaunchOptions::default();
    let host = apply_launch_host_hints(&mut options, &command);
    assert_eq!(host, ServiceBrowserHost::RemoteHeaded);
    assert!(options.remote_headed);
    assert_eq!(
        options.remote_headed_display_isolation.as_deref(),
        Some("ambient_display")
    );
    assert_eq!(options.display, None);
}
#[test]
fn remote_headed_view_stream_defaults_to_cdp_screencast() {
    let command = json!(
        { "action" : "tab_new", "params" : { "browserHost" : "remote_headed" } }
    );
    let streams = remote_headed_view_streams_from_command(&command);
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].provider, ViewStreamProvider::CdpScreencast);
    assert_eq!(
        streams[0].control_input,
        Some(ControlInputProvider::CdpInput)
    );
    assert_eq!(streams[0].id, "remote-headed-view");
}
#[test]
fn remote_headed_view_stream_accepts_nested_provider_url_and_control_input() {
    let command = json!(
        { "action" : "tab_new", "params" : { "browserHost" : "remote_headed",
        "viewStreamProvider" : "rdp_gateway", "controlInputProvider" :
        "manual_attached_desktop", "viewStreamUrl" : "http://127.0.0.1:8080/rdp/session"
        } }
    );
    let streams = remote_headed_view_streams_from_command(&command);
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].provider, ViewStreamProvider::RdpGateway);
    assert_eq!(
        streams[0].control_input,
        Some(ControlInputProvider::ManualAttachedDesktop)
    );
    assert_eq!(
        streams[0].url.as_deref(),
        Some("http://127.0.0.1:8080/rdp/session")
    );
}
#[test]
fn remote_headed_view_stream_accepts_service_owned_route_metadata() {
    let command = json!(
        { "action" : "tab_new", "params" : { "browserHost" : "remote_headed",
        "viewStreamProvider" : "rdp_gateway", "controlInputProvider" :
        "manual_attached_desktop", "viewStreamUrl" :
        "https://agent-browser.example/guacamole/", "frameUrl" :
        "https://agent-browser.example/guacamole/#/client/browser-a", "externalUrl" :
        "https://agent-browser.example/guacamole/#/client/browser-a", "routeId" :
        "route-browser-a", "guacamoleConnectionId" : "browser-a",
        "guacamoleConnectionName" : "Browser A" } }
    );
    let streams = remote_headed_view_streams_from_command(&command);
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].provider, ViewStreamProvider::RdpGateway);
    assert_eq!(
        streams[0].url.as_deref(),
        Some("https://agent-browser.example/guacamole/")
    );
    assert_eq!(
        streams[0].frame_url.as_deref(),
        Some("https://agent-browser.example/guacamole/#/client/browser-a")
    );
    assert_eq!(
        streams[0].external_url.as_deref(),
        Some("https://agent-browser.example/guacamole/#/client/browser-a")
    );
    assert_eq!(streams[0].route_id.as_deref(), Some("route-browser-a"));
    assert_eq!(streams[0].connection_id.as_deref(), Some("browser-a"));
    assert_eq!(streams[0].connection_name.as_deref(), Some("Browser A"));
    assert_eq!(streams[0].route_source.as_deref(), Some("service_request"));
}
#[test]
fn remote_headed_view_stream_does_not_invent_guacamole_route_from_root_url() {
    let _guard = EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_URL"]);
    let command = json!(
        { "action" : "tab_new", "params" : { "browserHost" : "remote_headed",
        "viewStreamProvider" : "rdp_gateway", "viewStreamUrl" :
        "https://agent-browser.example/guacamole/" } }
    );
    let streams = remote_headed_view_streams_from_command(&command);
    assert_eq!(streams.len(), 1);
    assert_eq!(
        streams[0].url.as_deref(),
        Some("https://agent-browser.example/guacamole/")
    );
    assert!(streams[0].frame_url.is_none());
    assert!(streams[0].external_url.is_none());
    assert!(streams[0].connection_id.is_none());
}
#[test]
fn remote_headed_view_stream_derives_route_identity_from_guacamole_client_url() {
    let _guard = EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_URL"]);
    let command = json!(
        { "action" : "tab_new", "params" : { "browserHost" : "remote_headed",
        "viewStreamProvider" : "rdp_gateway", "viewStreamUrl" :
        "https://agent-browser.example/guacamole/#/client/browser-a" } }
    );
    let streams = remote_headed_view_streams_from_command(&command);
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].connection_id.as_deref(), Some("browser-a"));
    assert_eq!(streams[0].route_id.as_deref(), Some("guacamole:browser-a"));
    assert_eq!(streams[0].route_source.as_deref(), Some("service_request"));
}
#[test]
fn test_target_service_ids_from_command_accepts_singular_and_arrays() {
    let command = json!(
        { "targetServiceId" : "google", "targetServices" : ["acs", " google ", "", 7],
        "siteId" : "nih", "loginIds" : ["orcid", "acs"], "target_service_ids" :
        ["microsoft"], "login_id" : "era" }
    );
    assert_eq!(
        target_service_ids_from_command(&command),
        vec![
            "google".to_string(),
            "nih".to_string(),
            "era".to_string(),
            "acs".to_string(),
            "orcid".to_string(),
            "microsoft".to_string()
        ]
    );
}
#[test]
fn test_apply_service_profile_selection_prefers_authenticated_target() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("profile-selection-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let mut service_state = ServiceState::default();
    service_state.profiles.insert(
        "journal-default".to_string(),
        BrowserProfile {
            id: "journal-default".to_string(),
            name: "Journal default".to_string(),
            user_data_dir: Some(home.join("journal-default").display().to_string()),
            target_service_ids: vec![
                "acs".to_string(),
                "google".to_string(),
                "microsoft".to_string(),
                "orcid".to_string(),
                "nih".to_string(),
                "pubmed".to_string(),
                "crossref".to_string(),
                "scopus".to_string(),
                "wos".to_string(),
                "canvas".to_string(),
                "github".to_string(),
                "gmail".to_string(),
                "outlook".to_string(),
            ],
            shared_service_ids: vec!["JournalDownloader".to_string()],
            persistent: true,
            ..BrowserProfile::default()
        },
    );
    service_state.profiles.insert(
        "journal-auth".to_string(),
        BrowserProfile {
            id: "journal-auth".to_string(),
            name: "Journal authenticated".to_string(),
            user_data_dir: Some(home.join("journal-auth").display().to_string()),
            target_service_ids: vec!["acs".to_string()],
            authenticated_service_ids: vec!["acs".to_string()],
            shared_service_ids: vec!["JournalDownloader".to_string()],
            persistent: true,
            ..BrowserProfile::default()
        },
    );
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&service_state)
        .expect("service state should be persisted");
    let mut options = LaunchOptions::default();
    let selected = apply_service_profile_selection(
        &mut options,
        &json!(
            { "serviceName" : "JournalDownloader", "targetServiceId" : "acs",
            "targetServices" : ["google", "microsoft", "orcid", "nih", "pubmed",
            "crossref", "scopus", "wos", "canvas", "github", "gmail", "outlook"] }
        ),
        None,
    )
    .unwrap();
    assert_eq!(selected, Some(ProfileSelectionReason::AuthenticatedTarget));
    assert_eq!(options.runtime_profile.as_deref(), Some("journal-auth"));
    let expected_profile = home.join("journal-auth").display().to_string();
    assert_eq!(options.profile.as_deref(), Some(expected_profile.as_str()));
}
#[test]
fn test_apply_service_profile_selection_preserves_explicit_profile() {
    let mut options = LaunchOptions {
        profile: Some("/tmp/explicit-profile".to_string()),
        ..LaunchOptions::default()
    };
    let selected = apply_service_profile_selection(
        &mut options,
        &json!({ "serviceName" : "JournalDownloader", "targetServiceId" : "acs" }),
        None,
    )
    .unwrap();
    assert!(selected.is_none());
    assert_eq!(options.profile.as_deref(), Some("/tmp/explicit-profile"));
    assert!(options.runtime_profile.is_none());
}
#[test]
fn test_apply_service_profile_selection_resolves_explicit_runtime_profile_directory() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("explicit-runtime-profile-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let user_data_dir = home.join("paired-google-messages-profile");
    let mut service_state = ServiceState::default();
    service_state.profiles.insert(
        "google-messages-main".to_string(),
        BrowserProfile {
            id: "google-messages-main".to_string(),
            name: "Google Messages main".to_string(),
            user_data_dir: Some(user_data_dir.display().to_string()),
            browser_build: Some(BrowserBuild::StockChrome),
            persistent: true,
            ..BrowserProfile::default()
        },
    );
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&service_state)
        .expect("service state should be persisted");
    let mut options = LaunchOptions {
        runtime_profile: Some("google-messages-main".to_string()),
        executable_path: Some("/tmp/environment-browser".to_string()),
        ..LaunchOptions::default()
    };
    let selected = apply_service_profile_selection(
        &mut options,
        &json!(
            { "action" : "launch", "serviceName" : "im-receipts", "runtimeProfile" :
            "google-messages-main", "browserBuild" : "stock_chrome" }
        ),
        None,
    )
    .unwrap();
    assert_eq!(selected, Some(ProfileSelectionReason::ExplicitProfile));
    assert_eq!(
        options.profile.as_deref(),
        Some(user_data_dir.to_str().expect("path should be utf-8"))
    );
    assert_eq!(
        options.runtime_profile.as_deref(),
        Some("google-messages-main")
    );
    assert!(options.executable_path.is_none());
}

#[test]
fn test_apply_service_profile_selection_resolves_custom_directory_without_runtime_profile() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("explicit-custom-profile-home");
    let user_data_dir = home.join("custom-profile");
    fs::create_dir_all(&user_data_dir).expect("custom profile path should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let profile_id = service_profile_id(user_data_dir.to_str(), None).unwrap();
    let service_state = ServiceState {
        profiles: BTreeMap::from([(
            profile_id.clone(),
            BrowserProfile {
                id: profile_id.clone(),
                user_data_dir: Some(user_data_dir.display().to_string()),
                browser_build: Some(BrowserBuild::StockChrome),
                persistent: true,
                ..BrowserProfile::default()
            },
        )]),
        ..ServiceState::default()
    };
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&service_state)
        .expect("service state should be persisted");
    let mut options = LaunchOptions::default();

    let selected = apply_service_profile_selection(
        &mut options,
        &json!({
            "action": "launch",
            "serviceName": "custom-profile-fixture",
            "profileId": profile_id,
            "browserBuild": "stock_chrome",
        }),
        None,
    )
    .unwrap();

    assert_eq!(selected, Some(ProfileSelectionReason::ExplicitProfile));
    assert_eq!(options.profile.as_deref(), user_data_dir.to_str());
    assert!(options.runtime_profile.is_none());
    assert!(options.executable_path.is_none());
}

#[test]
fn test_apply_service_profile_selection_selects_custom_directory_without_runtime_profile() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("selected-custom-profile-home");
    let user_data_dir = home.join("custom-profile");
    fs::create_dir_all(&user_data_dir).expect("custom profile path should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let profile_id = service_profile_id(user_data_dir.to_str(), None).unwrap();
    let service_state = ServiceState {
        profiles: BTreeMap::from([(
            profile_id.clone(),
            BrowserProfile {
                id: profile_id,
                user_data_dir: Some(user_data_dir.display().to_string()),
                shared_service_ids: vec!["custom-profile-fixture".to_string()],
                persistent: true,
                ..BrowserProfile::default()
            },
        )]),
        ..ServiceState::default()
    };
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&service_state)
        .expect("service state should be persisted");
    let mut options = LaunchOptions::default();

    let selected = apply_service_profile_selection(
        &mut options,
        &json!({ "action": "launch", "serviceName": "custom-profile-fixture" }),
        None,
    )
    .unwrap();

    assert!(selected.is_some());
    assert_eq!(options.profile.as_deref(), user_data_dir.to_str());
    assert!(options.runtime_profile.is_none());
}

#[test]
fn test_existing_session_inherits_exact_current_owner_profile_before_default() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("existing-owner-profile-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let profile_id = "odollo-fedex";
    let session_id = "odollo-fulfillment";
    let browser_id = "browser-odollo-fedex";
    let profile_hint = profile_id;
    let user_data_dir =
        crate::runtime_profile::resolve_profile(Some(profile_hint), Some(profile_id))
            .unwrap()
            .user_data_dir;
    fs::create_dir_all(&user_data_dir).unwrap();
    let profile_digest =
        agent_browser_lease_authority::canonical_profile_identity_digest(&user_data_dir).unwrap();
    let owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "owner-odollo-fedex".to_string(),
        profile_identity_digest: profile_digest,
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation: 4,
        browser_id: browser_id.to_string(),
        daemon_session_route: session_id.to_string(),
        process_instance_digest: "1".repeat(64),
        browser_family: "chrome".to_string(),
        cdp_endpoint_identity_digest: "2".repeat(64),
        target_set_digest: "3".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    let state = ServiceState {
        profiles: BTreeMap::from([(
            profile_id.to_string(),
            BrowserProfile {
                id: profile_id.to_string(),
                user_data_dir: Some(profile_hint.to_string()),
                ..BrowserProfile::default()
            },
        )]),
        sessions: BTreeMap::from([(
            session_id.to_string(),
            BrowserSession {
                id: session_id.to_string(),
                profile_id: Some(profile_id.to_string()),
                browser_ids: vec![browser_id.to_string()],
                lease: LeaseState::Exclusive,
                ..BrowserSession::default()
            },
        )]),
        browsers: BTreeMap::from([(
            browser_id.to_string(),
            BrowserProcess {
                id: browser_id.to_string(),
                profile_id: Some(profile_id.to_string()),
                active_session_ids: vec![session_id.to_string()],
                health: ServiceBrowserHealth::Ready,
                ..BrowserProcess::default()
            },
        )]),
        runtime_owner_registry: crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
            owner,
        ),
        ..ServiceState::default()
    };
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();
    let mut options = LaunchOptions::default();

    let selected = apply_service_profile_selection(
        &mut options,
        &json!({
            "action": "launch",
            "serviceName": "OdolloFulfillment",
            "sessionName": "request-route-hint-does-not-override-daemon"
        }),
        Some(session_id),
    )
    .unwrap();

    assert_eq!(selected, Some(ProfileSelectionReason::ExistingOwner));
    assert_eq!(options.runtime_profile.as_deref(), Some(profile_id));
    assert_eq!(options.profile.as_deref(), Some(profile_hint));
    let cdp_free_plan = build_cdp_free_launch_plan(
        &json!({ "action": "cdp_free_launch", "serviceName": "OdolloFulfillment" }),
        Some(session_id),
    )
    .unwrap();
    assert_eq!(
        cdp_free_plan.launch_options.runtime_profile.as_deref(),
        Some(profile_id)
    );
    assert_eq!(
        cdp_free_plan.metadata.profile_selection_reason,
        Some(ProfileSelectionReason::ExistingOwner)
    );

    let mut inherited_default_options = LaunchOptions {
        runtime_profile: Some("development-default".to_string()),
        profile: Some(profile_id.to_string()),
        ..LaunchOptions::default()
    };
    let inherited_default_selection = apply_service_profile_selection(
        &mut inherited_default_options,
        &json!({
            "action": "navigate",
            "profile": profile_id,
            "serviceName": "OdolloFulfillment"
        }),
        Some(session_id),
    )
    .unwrap();
    assert_eq!(
        inherited_default_selection,
        Some(ProfileSelectionReason::ExistingOwner)
    );
    assert_eq!(
        inherited_default_options.runtime_profile.as_deref(),
        Some(profile_id)
    );

    let mut session_only_options = LaunchOptions {
        runtime_profile: Some("obsolete-lane-default".to_string()),
        profile: Some(home.join("unrelated-startup-profile").display().to_string()),
        ..LaunchOptions::default()
    };
    let session_only_selection = apply_service_profile_selection(
        &mut session_only_options,
        &json!({
            "action": "tab_switch",
            "sessionName": session_id,
            "serviceName": "OdolloFulfillment",
            "params": { "index": 1 }
        }),
        Some(session_id),
    )
    .unwrap();
    assert_eq!(
        session_only_selection,
        Some(ProfileSelectionReason::ExistingOwner)
    );
    assert_eq!(
        session_only_options.runtime_profile.as_deref(),
        Some(profile_id)
    );
    assert_eq!(session_only_options.profile.as_deref(), Some(profile_hint));

    let mut focus_options = LaunchOptions {
        runtime_profile: Some("obsolete-lane-default".to_string()),
        ..LaunchOptions::default()
    };
    let focus_selection = apply_service_profile_selection(
        &mut focus_options,
        &json!({
            "action": "view_focus",
            "serviceName": "OdolloFulfillment"
        }),
        Some(session_id),
    )
    .unwrap();
    assert_eq!(focus_selection, Some(ProfileSelectionReason::ExistingOwner));
    assert_eq!(focus_options.runtime_profile.as_deref(), Some(profile_id));
    assert_eq!(focus_options.profile.as_deref(), Some(profile_hint));

    // A previous generation's capability is not authority for this owner, but
    // must not veto a fresh client independently admitted by shared-local policy.
    let mut state = state;
    let digest = state
        .runtime_owner_registry
        .owners()
        .keys()
        .next()
        .unwrap()
        .clone();
    let historical = crate::runtime_owner_transfer::RuntimeOwnerPrincipalBinding {
        principal_id: "previous-client".to_string(),
        profile_id: profile_id.to_string(),
        profile_identity_digest: digest.clone(),
        capability_id: "previous-capability".to_string(),
        provenance:
            crate::native::service_principal::ServicePrincipalProvenance::RegisteredCapability,
        owner_generation: 3,
    };
    crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
        .principal_records
        .insert(digest.clone(), historical.clone());
    let shared_command = json!({
        "action": "tab_new", "sessionName": session_id,
        "clientSubjectId": "service:second-client", "identityAssurance": "self-declared"
    });
    assert_eq!(
        apply_existing_session_profile_selection(
            &mut LaunchOptions::default(),
            &shared_command,
            Some(session_id),
            &state
        )
        .unwrap(),
        Some(ProfileSelectionReason::ExistingOwner)
    );
    assert_eq!(
        state.runtime_owner_registry.principal_bindings()[&digest],
        historical
    );
    assert!(!state
        .runtime_owner_registry
        .principal_binding_is_current(Some(&historical)));
    // Neither a stale capability nor missing subject identity may borrow this path.
    for command in [
        json!({ "action": "tab_new", "sessionName": session_id }),
        json!({ "servicePrincipalProvenance": "registered_capability", "servicePrincipalId": "previous-client",
            "action": "tab_new", "sessionName": session_id, "clientSubjectId": "service:second-client", "identityAssurance": "registered-capability" }),
    ] {
        assert!(apply_existing_session_profile_selection(
            &mut LaunchOptions::default(),
            &command,
            Some(session_id),
            &state
        )
        .is_err());
    }
    crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
        .principal_records
        .get_mut(&digest)
        .unwrap()
        .owner_generation = 5;
    assert!(apply_existing_session_profile_selection(
        &mut LaunchOptions::default(),
        &shared_command,
        Some(session_id),
        &state
    )
    .is_err());
    for generation in [4, 5] {
        let mut registry_fixture =
            crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry);
        let binding = registry_fixture.principal_records.get_mut(&digest).unwrap();
        binding.owner_generation = generation;
        // A binding claiming another profile is always inconsistent, even when current.
        binding.profile_id = "different-profile".to_string();
        drop(registry_fixture);
        assert!(apply_existing_session_profile_selection(
            &mut LaunchOptions::default(),
            &shared_command,
            Some(session_id),
            &state
        )
        .is_err());
    }
    crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
        .principal_records
        .insert(digest.clone(), historical);
    state.profiles.get_mut(profile_id).unwrap().access_policy = Some(ServiceProfileAccessPolicy {
        mode: crate::native::service_profile_access_policy::ProfileAccessMode::Restricted,
        ..ServiceProfileAccessPolicy::shared_local_default(profile_id)
    });
    assert!(apply_existing_session_profile_selection(
        &mut LaunchOptions::default(),
        &shared_command,
        Some(session_id),
        &state
    )
    .is_err());
}

#[test]
fn test_existing_session_rejects_explicit_profile_conflict() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("existing-owner-conflict-home");
    fs::create_dir_all(&home).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    let owned_path = home.join("owned-profile");
    fs::create_dir_all(&owned_path).unwrap();
    let owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "owner-books".to_string(),
        profile_identity_digest: agent_browser_lease_authority::canonical_profile_identity_digest(
            &owned_path,
        )
        .unwrap(),
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation: 2,
        browser_id: "browser-books".to_string(),
        daemon_session_route: "books-receipts".to_string(),
        process_instance_digest: "4".repeat(64),
        browser_family: "chrome".to_string(),
        cdp_endpoint_identity_digest: "5".repeat(64),
        target_set_digest: "6".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&ServiceState {
            profiles: BTreeMap::from([(
                "books-bank".to_string(),
                BrowserProfile {
                    id: "books-bank".to_string(),
                    user_data_dir: Some(owned_path.display().to_string()),
                    ..BrowserProfile::default()
                },
            )]),
            sessions: BTreeMap::from([(
                "books-receipts".to_string(),
                BrowserSession {
                    id: "books-receipts".to_string(),
                    profile_id: Some("books-bank".to_string()),
                    browser_ids: vec!["browser-books".to_string()],
                    lease: LeaseState::Exclusive,
                    ..BrowserSession::default()
                },
            )]),
            browsers: BTreeMap::from([(
                "browser-books".to_string(),
                BrowserProcess {
                    id: "browser-books".to_string(),
                    profile_id: Some("books-bank".to_string()),
                    active_session_ids: vec!["books-receipts".to_string()],
                    health: ServiceBrowserHealth::Ready,
                    ..BrowserProcess::default()
                },
            )]),
            runtime_owner_registry: crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
                owner,
            ),
            ..ServiceState::default()
        })
        .unwrap();
    let mut options = LaunchOptions {
        runtime_profile: Some("default".to_string()),
        ..LaunchOptions::default()
    };

    let error = apply_service_profile_selection(
        &mut options,
        &json!({ "action": "launch", "serviceName": "BooksReceipts", "runtimeProfile": "default" }),
        Some("books-receipts"),
    )
    .unwrap_err();

    assert!(error.starts_with("explicit_profile_conflicts_with_current_owner:"));
    assert!(error.contains("field=runtimeProfile"));
    assert!(error.contains(
        "source=native/action_runtime/runtime/daemon.rs::apply_existing_session_profile_selection"
    ));
    let recourse = crate::native::service_failure::classify_service_failure(&error);
    assert_eq!(
        recourse.effect_state,
        crate::native::service_failure::ServiceEffectState::NoEffect
    );
    assert_eq!(
        recourse.phase,
        crate::native::service_failure::ServiceFailurePhase::LaunchAdmission
    );
    for selectors in [
        json!({"runtimeProfile": "books-bank", "params": {"profileId": "foreign"}}),
        json!({"profileId": "books-bank", "params": {"runtimeProfile": "foreign"}}),
        json!({"params": {"profile": "/unrelated-profile"}}),
        json!({"profileId": ""}),
        json!({"runtimeProfile": false}),
    ] {
        let mut command = selectors;
        command["action"] = json!("tab_switch");
        command["sessionName"] = json!("books-receipts");
        let mut options = LaunchOptions::default();
        let error = apply_service_profile_selection(&mut options, &command, Some("books-receipts"))
            .unwrap_err();
        assert!(
            error.starts_with("explicit_profile_conflicts_with_current_owner:"),
            "{error}"
        );
    }
}

#[test]
fn test_existing_session_rejects_retained_identity_without_current_owner() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../docs/dev/fixtures/profile-recovery/plan-0137-odollo-contractor-portal.v1.json"
    ))
    .unwrap();
    let session_id = fixture["sessionId"].as_str().unwrap();
    let browser_id = fixture["browserId"].as_str().unwrap();
    let profile_id = fixture["profileId"].as_str().unwrap();
    let service_name = fixture["serviceName"].as_str().unwrap();
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("existing-owner-unproven-home");
    fs::create_dir_all(&home).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&ServiceState {
            sessions: BTreeMap::from([(
                session_id.to_string(),
                BrowserSession {
                    id: session_id.to_string(),
                    profile_id: Some(profile_id.to_string()),
                    browser_ids: vec![browser_id.to_string()],
                    ..BrowserSession::default()
                },
            )]),
            browsers: BTreeMap::from([(
                browser_id.to_string(),
                BrowserProcess {
                    id: browser_id.to_string(),
                    profile_id: Some(profile_id.to_string()),
                    active_session_ids: vec![session_id.to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            ..ServiceState::default()
        })
        .unwrap();
    let mut options = LaunchOptions::default();

    let error = apply_service_profile_selection(
        &mut options,
        &json!({ "action": "launch", "serviceName": service_name }),
        Some(session_id),
    )
    .unwrap_err();

    assert_eq!(error, fixture["currentFailure"]);
    assert_eq!(
        fixture["expectedRecoveryClass"],
        "reconcile_exact_principal_profile_identity"
    );
    assert!(options.runtime_profile.is_none());
    assert!(options.profile.is_none());
}

#[test]
fn authenticated_principal_recovers_exact_orphaned_owner_without_foreign_bypass() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("authenticated-orphan-owner-recourse-home");
    fs::create_dir_all(&home).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    let profile_id = "odollo-fedex";
    let session_id = "principal-profile-odollo-fedex";
    let principal_id = "odollo-fulfillment";
    let profile_hint = profile_id;
    let user_data_dir =
        crate::runtime_profile::resolve_profile(Some(profile_hint), Some(profile_id))
            .unwrap()
            .user_data_dir;
    fs::create_dir_all(&user_data_dir).unwrap();
    let owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "orphaned-owner-odollo-fedex".to_string(),
        profile_identity_digest: agent_browser_lease_authority::canonical_profile_identity_digest(
            &user_data_dir,
        )
        .unwrap(),
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation: 4,
        browser_id: format!("session:{session_id}"),
        daemon_session_route: session_id.to_string(),
        process_instance_digest: "1".repeat(64),
        browser_family: "chrome".to_string(),
        cdp_endpoint_identity_digest: "2".repeat(64),
        target_set_digest: "3".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    let mut state = ServiceState {
        profiles: BTreeMap::from([(
            profile_id.to_string(),
            BrowserProfile {
                id: profile_id.to_string(),
                user_data_dir: Some(profile_hint.to_string()),
                ..BrowserProfile::default()
            },
        )]),
        runtime_owner_registry: crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
            owner,
        ),
        ..ServiceState::default()
    };
    crate::native::service_principal::register_profile_capability(
        &mut state.service_principals,
        crate::native::service_principal::ServicePrincipalRegistrationRequest {
            principal_id: principal_id.to_string(),
            display_name: Some("Odollo fulfillment".to_string()),
            profile_id: profile_id.to_string(),
            registered_at: Some("2026-08-28T00:00:00Z".to_string()),
            registered_by: Some("operator".to_string()),
        },
        "synthetic-odollo-profile-capability-more-than-thirty-two-characters",
    )
    .unwrap();
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();

    let command = json!({
        "action": "remote_view_open",
        "runtimeProfile": profile_id,
        "serviceName": "odollo-fulfillment",
        "servicePrincipalId": principal_id,
        "servicePrincipalProvenance": "registered_capability",
    });
    let mut options = LaunchOptions::default();
    let selection =
        apply_service_profile_selection(&mut options, &command, Some(session_id)).unwrap();

    assert_eq!(selection, Some(ProfileSelectionReason::ExistingOwner));
    assert_eq!(options.runtime_profile.as_deref(), Some(profile_id));
    assert_eq!(options.profile.as_deref(), Some(profile_hint));

    state.sessions.insert(
        session_id.to_string(),
        BrowserSession {
            id: session_id.to_string(),
            service_name: Some("odollo-fulfillment".to_string()),
            principal_id: Some(principal_id.to_string()),
            profile_id: Some(profile_id.to_string()),
            browser_ids: vec![format!("session:{session_id}")],
            tab_ids: vec!["prelaunch-tab".to_string()],
            lease: LeaseState::Exclusive,
            ..BrowserSession::default()
        },
    );
    state.tabs.insert(
        "prelaunch-tab".to_string(),
        BrowserTab {
            id: "prelaunch-tab".to_string(),
            browser_id: format!("session:{session_id}"),
            lifecycle: TabLifecycle::Opening,
            owner_session_id: Some(session_id.to_string()),
            principal_id: Some(principal_id.to_string()),
            ..BrowserTab::default()
        },
    );
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();
    let mut prelaunch_options = LaunchOptions::default();
    let prelaunch_selection = apply_service_profile_selection(
        &mut prelaunch_options,
        &json!({
            "action": "tab_new",
            "profileId": profile_id,
            "serviceName": "odollo-fulfillment",
            "servicePrincipalId": principal_id,
            "servicePrincipalProvenance": "registered_capability",
        }),
        Some(session_id),
    )
    .unwrap();
    assert_eq!(
        prelaunch_selection,
        Some(ProfileSelectionReason::ExistingOwner)
    );
    assert_eq!(
        prelaunch_options.runtime_profile.as_deref(),
        Some(profile_id)
    );

    let mut foreign_options = LaunchOptions::default();
    let foreign_error = apply_service_profile_selection(
        &mut foreign_options,
        &json!({
            "action": "remote_view_open",
            "runtimeProfile": profile_id,
            "serviceName": "foreign-service",
            "servicePrincipalId": "foreign-principal",
            "servicePrincipalProvenance": "registered_capability",
        }),
        Some(session_id),
    )
    .unwrap_err();
    assert_eq!(foreign_error, "existing_session_profile_identity_unproven");
}

#[test]
fn explicit_browser_session_precedes_shared_runtime_host_transport() {
    let state = ServiceState {
        sessions: BTreeMap::from([(
            "runtime-host".to_string(),
            BrowserSession {
                id: "runtime-host".to_string(),
                profile_id: Some("unrelated-runtime-host-profile".to_string()),
                ..BrowserSession::default()
            },
        )]),
        ..ServiceState::default()
    };
    let mut options = LaunchOptions::default();

    let selection =
        crate::native::action_runtime::runtime::daemon::apply_existing_session_profile_selection(
            &mut options,
            &json!({
                "action": "remote_view_open",
                "runtimeProfile": "requested-profile",
                "sessionName": "requested-browser-session",
            }),
            Some("runtime-host"),
            &state,
        )
        .unwrap();

    assert_eq!(selection, None);
}

#[test]
fn retained_dead_browser_without_current_owner_returns_typed_recovery_conflict() {
    let session_id = "retained-default";
    let browser_id = "session:retained-default";
    let state = ServiceState {
        profiles: BTreeMap::from([(
            "Default".to_string(),
            BrowserProfile {
                id: "Default".to_string(),
                persistent: true,
                ..BrowserProfile::default()
            },
        )]),
        sessions: BTreeMap::from([
            (
                session_id.to_string(),
                BrowserSession {
                    id: session_id.to_string(),
                    profile_id: Some("Default".to_string()),
                    browser_ids: vec![browser_id.to_string()],
                    ..BrowserSession::default()
                },
            ),
            (
                "unrelated-active".to_string(),
                BrowserSession {
                    id: "unrelated-active".to_string(),
                    service_name: Some("UnrelatedFixture".to_string()),
                    ..BrowserSession::default()
                },
            ),
        ]),
        browsers: BTreeMap::from([(
            browser_id.to_string(),
            BrowserProcess {
                id: browser_id.to_string(),
                profile_id: Some("Default".to_string()),
                health: ServiceBrowserHealth::ProcessExited,
                pid: None,
                active_session_ids: Vec::new(),
                ..BrowserProcess::default()
            },
        )]),
        ..ServiceState::default()
    };
    let before = state.clone();
    let mut options = LaunchOptions::default();
    let error = apply_existing_session_profile_selection(
        &mut options,
        &json!({
            "action": "launch",
            "serviceName": "RetainedProfileFixture",
            "runtimeProfile": "Default"
        }),
        Some(session_id),
        &state,
    )
    .unwrap_err();

    assert_eq!(error, "existing_session_profile_identity_unproven");
    let recourse = crate::native::service_failure::classify_service_failure(&error);
    assert_eq!(
        recourse.effect_state,
        crate::native::service_failure::ServiceEffectState::NoEffect
    );
    assert_eq!(recourse.recommended_action, "inspect_profile_recovery_plan");
    assert_eq!(
        recourse
            .executable_next_action
            .as_ref()
            .and_then(|value| value.get("action"))
            .and_then(Value::as_str),
        Some("service_profile_recovery_plan")
    );
    assert_eq!(state, before);
    assert!(state.sessions.contains_key("unrelated-active"));
}

#[test]
fn authenticated_principal_recovers_exact_released_terminal_projection() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("authenticated-terminal-owner-recourse-home");
    fs::create_dir_all(&home).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    let profile_id = "odollo-fedex";
    let session_id = "principal-profile-odollo-fedex";
    let browser_id = format!("session:{session_id}");
    let principal_id = "odollo-fulfillment";
    let user_data_dir = home.join(profile_id);
    fs::create_dir_all(&user_data_dir).unwrap();
    let owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "released-owner-odollo-fedex".to_string(),
        profile_identity_digest: agent_browser_lease_authority::canonical_profile_identity_digest(
            &user_data_dir,
        )
        .unwrap(),
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation: 5,
        browser_id: browser_id.clone(),
        daemon_session_route: session_id.to_string(),
        process_instance_digest: "1".repeat(64),
        browser_family: "chrome".to_string(),
        cdp_endpoint_identity_digest: "2".repeat(64),
        target_set_digest: "3".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    let mut state = ServiceState {
        profiles: BTreeMap::from([(
            profile_id.to_string(),
            BrowserProfile {
                id: profile_id.to_string(),
                user_data_dir: Some(user_data_dir.display().to_string()),
                ..BrowserProfile::default()
            },
        )]),
        sessions: BTreeMap::from([(
            session_id.to_string(),
            BrowserSession {
                id: session_id.to_string(),
                lease: LeaseState::Released,
                profile_id: Some(profile_id.to_string()),
                browser_ids: vec![browser_id.clone()],
                ..BrowserSession::default()
            },
        )]),
        browsers: BTreeMap::from([(
            browser_id.clone(),
            BrowserProcess {
                id: browser_id,
                profile_id: Some(profile_id.to_string()),
                health: ServiceBrowserHealth::Degraded,
                ..BrowserProcess::default()
            },
        )]),
        runtime_owner_registry: crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
            owner,
        ),
        ..ServiceState::default()
    };
    crate::native::service_principal::register_profile_capability(
        &mut state.service_principals,
        crate::native::service_principal::ServicePrincipalRegistrationRequest {
            principal_id: principal_id.to_string(),
            display_name: Some("Odollo fulfillment".to_string()),
            profile_id: profile_id.to_string(),
            registered_at: Some("2026-08-28T00:00:00Z".to_string()),
            registered_by: Some("operator".to_string()),
        },
        "synthetic-odollo-profile-capability-more-than-thirty-two-characters",
    )
    .unwrap();
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();

    let command = json!({
        "action": "remote_view_open",
        "runtimeProfile": profile_id,
        "serviceName": "odollo-fulfillment",
        "servicePrincipalId": principal_id,
        "servicePrincipalProvenance": "registered_capability",
    });
    let mut options = LaunchOptions::default();
    let selection =
        apply_service_profile_selection(&mut options, &command, Some(session_id)).unwrap();

    assert_eq!(selection, Some(ProfileSelectionReason::ExistingOwner));
    assert_eq!(options.runtime_profile.as_deref(), Some(profile_id));
    assert_eq!(options.profile.as_deref(), user_data_dir.to_str());

    state
        .browsers
        .get_mut(&format!("session:{session_id}"))
        .unwrap()
        .pid = Some(42);
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();
    let mut live_options = LaunchOptions::default();
    let live_error =
        apply_service_profile_selection(&mut live_options, &command, Some(session_id)).unwrap_err();
    assert_eq!(live_error, "existing_session_profile_identity_inconsistent");
}

#[test]
fn exact_terminal_custom_profile_can_reopen_after_proven_close() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("terminal-custom-profile-relaunch-home");
    fs::create_dir_all(&home).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    let profile_id = "custom:fixture";
    let session_id = "custom-profile-session";
    let browser_id = format!("session:{session_id}");
    let user_data_dir = home.join("custom-profile");
    fs::create_dir_all(&user_data_dir).unwrap();
    let profile_identity_digest =
        agent_browser_lease_authority::canonical_profile_identity_digest(&user_data_dir).unwrap();
    let owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "terminal-provider-owner".to_string(),
        profile_identity_digest: profile_identity_digest.clone(),
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation: 5,
        browser_id: browser_id.clone(),
        daemon_session_route: session_id.to_string(),
        process_instance_digest: "1".repeat(64),
        browser_family: "chrome".to_string(),
        cdp_endpoint_identity_digest: "2".repeat(64),
        target_set_digest: "3".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    let mut runtime_owner_registry =
        crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(owner);
    crate::runtime_owner_transfer::edit_registry_fixture(&mut runtime_owner_registry)
        .lifecycle_rows
        .insert(
            browser_id.clone(),
            crate::runtime_owner_transfer::RuntimeLifecycleRecord {
                logical_browser_id: browser_id.clone(),
                profile_identity_digest,
                owner_generation: 5,
                lifecycle_state: crate::runtime_owner_transfer::RuntimeLaneLifecycleState::Terminal,
                cleanup_obligation_state:
                    crate::runtime_owner_transfer::CleanupObligationState::Satisfied,
                terminal_evidence: vec![
                    "service_reconcile_process_group_absent:62232".to_string(),
                    "service_reconcile_profile_lock_stale_pid_absent:62232".to_string(),
                ],
                ..crate::runtime_owner_transfer::RuntimeLifecycleRecord::default()
            },
        );
    let state = ServiceState {
        profiles: BTreeMap::from([(
            profile_id.to_string(),
            BrowserProfile {
                id: profile_id.to_string(),
                user_data_dir: Some(user_data_dir.to_string_lossy().into_owned()),
                ..BrowserProfile::default()
            },
        )]),
        sessions: BTreeMap::from([(
            session_id.to_string(),
            BrowserSession {
                id: session_id.to_string(),
                lease: LeaseState::Released,
                profile_id: Some(profile_id.to_string()),
                ..BrowserSession::default()
            },
        )]),
        runtime_owner_registry,
        ..ServiceState::default()
    };
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();

    // A path-backed CLI profile has no runtime-profile name. The retained
    // record is selected by its canonical directory and exact terminal owner.
    let command = json!({"action": "launch", "profile": user_data_dir});
    let mut options = LaunchOptions {
        profile: Some(user_data_dir.to_string_lossy().into_owned()),
        ..LaunchOptions::default()
    };
    let result = apply_service_profile_selection(&mut options, &command, Some(session_id));
    assert_eq!(result.unwrap(), None);
    assert!(options.runtime_profile.is_none());
    assert_eq!(options.profile.as_deref(), user_data_dir.to_str());
    let _ = fs::remove_dir_all(&home);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn previous_boot_reconciliation_restores_route_admission_only_while_profile_is_free() {
    use crate::native::service_model::{BrowserHealth, BrowserTab, TabLifecycle};
    use crate::runtime_owner_transfer::{
        CleanupObligationState, ProfileOwner, ProfileOwnerState, RuntimeLaneLifecycleState,
        RuntimeLifecycleRecord, RuntimeOwnerRegistry,
    };

    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("previous-boot-relaunch-home");
    let user_data_dir = home.join("custom-profile");
    fs::create_dir_all(&user_data_dir).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    let profile_id = "custom:fixture";
    let session_id = "previous-boot-session";
    let browser_id = format!("session:{session_id}");
    let tab_id = "closed-by-reboot";
    let previous_boot = "linux:2ff78a5b-6553-40e9-8f5d-5118f6a09179";
    let profile_digest =
        agent_browser_lease_authority::canonical_profile_identity_digest(&user_data_dir).unwrap();
    let mut runtime_owner_registry = RuntimeOwnerRegistry::from_owner(ProfileOwner {
        owner_id: "previous-boot-owner".into(),
        profile_identity_digest: profile_digest.clone(),
        state: ProfileOwnerState::Ready,
        owner_generation: 5,
        browser_id: browser_id.clone(),
        daemon_session_route: session_id.into(),
        process_instance_digest: "1".repeat(64),
        browser_family: "chrome".into(),
        cdp_endpoint_identity_digest: "2".repeat(64),
        target_set_digest: "3".repeat(64),
        pending_transfer: None,
        last_transition: None,
    });
    crate::runtime_owner_transfer::edit_registry_fixture(&mut runtime_owner_registry)
        .lifecycle_rows
        .insert(
            browser_id.clone(),
            RuntimeLifecycleRecord {
                logical_browser_id: browser_id.clone(),
                boot_epoch: Some(previous_boot.into()),
                profile_identity_digest: profile_digest,
                owner_generation: 5,
                lifecycle_state: RuntimeLaneLifecycleState::Ready,
                cleanup_obligation_state: CleanupObligationState::Owned,
                process_group_id: Some(std::process::id()),
                ..Default::default()
            },
        );
    let mut state = ServiceState {
        boot_hosts: BTreeMap::from([(
            previous_boot.into(),
            crate::process_identity::current_boot_host_id().unwrap(),
        )]),
        profiles: BTreeMap::from([(
            profile_id.into(),
            BrowserProfile {
                id: profile_id.into(),
                user_data_dir: Some(user_data_dir.to_string_lossy().into_owned()),
                ..Default::default()
            },
        )]),
        sessions: BTreeMap::from([(
            session_id.into(),
            BrowserSession {
                id: session_id.into(),
                boot_epoch: Some(previous_boot.into()),
                lease: LeaseState::Exclusive,
                browser_ids: vec![browser_id.clone()],
                tab_ids: vec![tab_id.into()],
                profile_id: Some(profile_id.into()),
                ..Default::default()
            },
        )]),
        browsers: BTreeMap::from([(
            browser_id.clone(),
            BrowserProcess {
                id: browser_id.clone(),
                boot_epoch: Some(previous_boot.into()),
                health: BrowserHealth::Launching,
                pid: Some(std::process::id()),
                active_session_ids: vec![session_id.into()],
                profile_id: Some(profile_id.into()),
                ..Default::default()
            },
        )]),
        tabs: BTreeMap::from([(
            tab_id.into(),
            BrowserTab {
                id: tab_id.into(),
                browser_id,
                owner_session_id: Some(session_id.into()),
                session_id: Some(session_id.into()),
                lifecycle: TabLifecycle::Ready,
                ..Default::default()
            },
        )]),
        runtime_owner_registry,
        ..Default::default()
    };
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    let command = json!({"action":"launch", "profile":user_data_dir});
    let apply = || {
        let mut options = LaunchOptions {
            profile: Some(user_data_dir.to_string_lossy().into_owned()),
            ..Default::default()
        };
        apply_service_profile_selection(&mut options, &command, Some(session_id))
    };

    crate::native::service_health::reconcile_service_state(&mut state).await;
    assert_eq!(state.sessions[session_id].lease, LeaseState::Expired);
    assert_eq!(state.tabs[tab_id].lifecycle, TabLifecycle::Closed);
    store.save(&state).unwrap();
    assert_eq!(apply().unwrap(), None);

    fs::write(user_data_dir.join("SingletonLock"), b"current occupancy").unwrap();
    assert_eq!(
        apply().unwrap_err(),
        "existing_session_profile_reboot_reacquisition_blocked"
    );
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn exact_terminal_owner_without_live_projection_allows_explicit_profile_relaunch() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("terminal-owner-explicit-profile-relaunch-home");
    fs::create_dir_all(&home).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    let profile_id = "development-presentation-provider-v5-1";
    let session_id = profile_id;
    let browser_id = format!("session:{session_id}");
    let user_data_dir = crate::runtime_profile::resolve_profile(Some(profile_id), Some(profile_id))
        .unwrap()
        .user_data_dir;
    fs::create_dir_all(&user_data_dir).unwrap();
    let profile_identity_digest =
        agent_browser_lease_authority::canonical_profile_identity_digest(&user_data_dir).unwrap();
    let owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "terminal-provider-owner".to_string(),
        profile_identity_digest: profile_identity_digest.clone(),
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation: 5,
        browser_id: browser_id.clone(),
        daemon_session_route: session_id.to_string(),
        process_instance_digest: "1".repeat(64),
        browser_family: "chrome".to_string(),
        cdp_endpoint_identity_digest: "2".repeat(64),
        target_set_digest: "3".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    let mut runtime_owner_registry =
        crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(owner);
    crate::runtime_owner_transfer::edit_registry_fixture(&mut runtime_owner_registry)
        .lifecycle_rows
        .insert(
            browser_id.clone(),
            crate::runtime_owner_transfer::RuntimeLifecycleRecord {
                logical_browser_id: browser_id,
                profile_identity_digest,
                owner_generation: 5,
                lifecycle_state: crate::runtime_owner_transfer::RuntimeLaneLifecycleState::Terminal,
                cleanup_obligation_state:
                    crate::runtime_owner_transfer::CleanupObligationState::Satisfied,
                terminal_evidence: vec![
                    "service_reconcile_process_group_absent:62232".to_string(),
                    "service_reconcile_profile_lock_stale_pid_absent:62232".to_string(),
                ],
                ..crate::runtime_owner_transfer::RuntimeLifecycleRecord::default()
            },
        );
    let mut state = ServiceState {
        profiles: BTreeMap::from([(
            profile_id.to_string(),
            BrowserProfile {
                id: profile_id.to_string(),
                user_data_dir: Some(profile_id.to_string()),
                ..BrowserProfile::default()
            },
        )]),
        sessions: BTreeMap::from([(
            session_id.to_string(),
            BrowserSession {
                id: session_id.to_string(),
                lease: LeaseState::Released,
                profile_id: Some(profile_id.to_string()),
                ..BrowserSession::default()
            },
        )]),
        runtime_owner_registry,
        ..ServiceState::default()
    };
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();

    let command = json!({
        "action": "navigate",
        "profile": profile_id,
        "serviceName": "development-presentation-provider",
    });
    let mut options = LaunchOptions {
        runtime_profile: Some("development-default".to_string()),
        ..LaunchOptions::default()
    };
    let selection =
        apply_service_profile_selection(&mut options, &command, Some(session_id)).unwrap();

    assert_eq!(selection, None);
    assert_eq!(options.runtime_profile.as_deref(), Some(profile_id));
    assert_eq!(options.profile.as_deref(), Some(profile_id));

    let cdp_free_command = json!({
        "action": "cdp_free_launch",
        "profile": profile_id,
        "serviceName": "development-presentation-provider",
    });
    let mut cdp_free_options = LaunchOptions {
        runtime_profile: Some("development-default".to_string()),
        ..LaunchOptions::default()
    };
    let cdp_free_selection =
        apply_service_profile_selection(&mut cdp_free_options, &cdp_free_command, Some(session_id))
            .unwrap();
    assert_eq!(cdp_free_selection, None);
    assert_eq!(
        cdp_free_options.runtime_profile.as_deref(),
        Some(profile_id)
    );
    assert_eq!(cdp_free_options.profile.as_deref(), Some(profile_id));

    let closed_tab_id = "target:closed-provider-route";
    let closed_handle = ServiceTabHandle {
        browser_id: format!("session:{session_id}"),
        session_name: Some(session_id.to_string()),
        tab_id: closed_tab_id.to_string(),
        profile_id: Some(profile_id.to_string()),
        lease_state: Some(LeaseState::Released),
        owner_session_id: Some(session_id.to_string()),
        valid: false,
        stale_reason: Some("tab_closed".to_string()),
        ..ServiceTabHandle::default()
    };
    state.sessions.get_mut(session_id).unwrap().browser_ids = vec![format!("session:{session_id}")];
    state.browsers.insert(
        format!("session:{session_id}"),
        BrowserProcess {
            id: format!("session:{session_id}"),
            profile_id: Some(profile_id.to_string()),
            tab_handles: vec![closed_handle.clone()],
            ..BrowserProcess::default()
        },
    );
    state.tabs.insert(
        closed_tab_id.to_string(),
        BrowserTab {
            id: closed_tab_id.to_string(),
            browser_id: format!("session:{session_id}"),
            lifecycle: TabLifecycle::Closed,
            owner_session_id: Some(session_id.to_string()),
            service_tab_handle: Some(closed_handle),
            ..BrowserTab::default()
        },
    );
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();
    let mut closed_projection_options = LaunchOptions {
        runtime_profile: Some("development-default".to_string()),
        ..LaunchOptions::default()
    };
    let closed_projection_selection =
        apply_service_profile_selection(&mut closed_projection_options, &command, Some(session_id))
            .unwrap();
    assert_eq!(closed_projection_selection, None);
    assert_eq!(
        closed_projection_options.runtime_profile.as_deref(),
        Some(profile_id)
    );

    let historical_tab_id = "target:closed-historical-provider-route";
    state.tabs.insert(
        historical_tab_id.to_string(),
        BrowserTab {
            id: historical_tab_id.to_string(),
            browser_id: "session:older-terminal-owner".to_string(),
            lifecycle: TabLifecycle::Closed,
            owner_session_id: Some("older-terminal-owner".to_string()),
            service_tab_handle: Some(ServiceTabHandle {
                browser_id: "session:older-terminal-owner".to_string(),
                session_name: Some("older-terminal-owner".to_string()),
                tab_id: historical_tab_id.to_string(),
                profile_id: Some(profile_id.to_string()),
                lease_state: Some(LeaseState::Released),
                owner_session_id: Some("older-terminal-owner".to_string()),
                valid: false,
                stale_reason: Some("tab_closed".to_string()),
                ..ServiceTabHandle::default()
            }),
            ..BrowserTab::default()
        },
    );
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();
    let mut historical_projection_options = LaunchOptions {
        runtime_profile: Some("development-default".to_string()),
        ..LaunchOptions::default()
    };
    let historical_projection_selection = apply_service_profile_selection(
        &mut historical_projection_options,
        &command,
        Some(session_id),
    )
    .unwrap();
    assert_eq!(historical_projection_selection, None);
    assert_eq!(
        historical_projection_options.runtime_profile.as_deref(),
        Some(profile_id)
    );

    let display_allocation_id = "development-display-1";
    let route_id = "development-route-1";
    state
        .browsers
        .get_mut(&format!("session:{session_id}"))
        .unwrap()
        .display_allocation_id = Some(display_allocation_id.to_string());
    state.display_allocations.insert(
        display_allocation_id.to_string(),
        DisplayAllocation {
            id: display_allocation_id.to_string(),
            owner_browser_id: Some(format!("session:{session_id}")),
            owner_session_id: Some(session_id.to_string()),
            profile_id: Some(profile_id.to_string()),
            state: "ready".to_string(),
            route_ids: vec![route_id.to_string()],
            ..DisplayAllocation::default()
        },
    );
    state.remote_view_acquisition_leases.insert(
        format!("remote-view-open:{session_id}:{route_id}:fixture"),
        RemoteViewAcquisitionLease {
            id: format!("remote-view-open:{session_id}:{route_id}:fixture"),
            boot_epoch: crate::process_identity::current_boot_epoch(),
            browser_id: format!("session:{session_id}"),
            session_id: session_id.to_string(),
            route_id: route_id.to_string(),
            display_allocation_id: display_allocation_id.to_string(),
            state: "pending".to_string(),
            phase: "display_ready".to_string(),
            ..RemoteViewAcquisitionLease::default()
        },
    );
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();
    // Route-bound remote-view execution normalizes its browser effect to a
    // launch command after reserving the exact display and acquisition lease.
    let remote_view_command = json!({
        "action": "launch",
        "profile": profile_id,
        "serviceName": "development-presentation-provider",
    });
    let mut route_prepared_options = LaunchOptions {
        runtime_profile: Some("development-default".to_string()),
        ..LaunchOptions::default()
    };
    let route_prepared_selection = apply_service_profile_selection(
        &mut route_prepared_options,
        &remote_view_command,
        Some(session_id),
    )
    .unwrap();
    assert_eq!(route_prepared_selection, None);
    assert_eq!(
        route_prepared_options.runtime_profile.as_deref(),
        Some(profile_id)
    );

    state
        .remote_view_acquisition_leases
        .values_mut()
        .next()
        .unwrap()
        .state = "completed".to_string();
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();
    let mut stale_route_preparation_options = LaunchOptions {
        runtime_profile: Some("development-default".to_string()),
        ..LaunchOptions::default()
    };
    assert_eq!(
        apply_service_profile_selection(
            &mut stale_route_preparation_options,
            &remote_view_command,
            Some(session_id),
        )
        .unwrap_err(),
        "existing_session_profile_identity_inconsistent"
    );

    state
        .browsers
        .get_mut(&format!("session:{session_id}"))
        .unwrap()
        .display_allocation_id = None;
    state.display_allocations.clear();
    state.remote_view_acquisition_leases.clear();

    state.sessions.get_mut(session_id).unwrap().lease = LeaseState::Exclusive;
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();
    let mut active_lease_options = LaunchOptions {
        profile: Some(profile_id.to_string()),
        ..LaunchOptions::default()
    };
    assert_eq!(
        apply_service_profile_selection(&mut active_lease_options, &command, Some(session_id))
            .unwrap_err(),
        "existing_session_profile_identity_inconsistent"
    );
    state.sessions.get_mut(session_id).unwrap().lease = LeaseState::Released;

    crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
        .lifecycle_rows
        .get_mut(&format!("session:{session_id}"))
        .unwrap()
        .terminal_evidence = vec!["service_reconcile_process_group_absent:62232".to_string()];
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();
    let mut missing_lock_options = LaunchOptions {
        profile: Some(profile_id.to_string()),
        ..LaunchOptions::default()
    };
    assert_eq!(
        apply_service_profile_selection(&mut missing_lock_options, &command, Some(session_id))
            .unwrap_err(),
        "existing_session_profile_identity_inconsistent"
    );

    crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
        .lifecycle_rows
        .get_mut(&format!("session:{session_id}"))
        .unwrap()
        .terminal_evidence = vec![
        "service_reconcile_process_group_absent:62232".to_string(),
        "service_reconcile_profile_lock_stale_pid_absent:62232".to_string(),
    ];
    state.browsers.insert(
        format!("session:{session_id}"),
        BrowserProcess {
            id: format!("session:{session_id}"),
            profile_id: Some(profile_id.to_string()),
            pid: Some(62232),
            ..BrowserProcess::default()
        },
    );
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();
    let mut live_projection_options = LaunchOptions {
        profile: Some(profile_id.to_string()),
        ..LaunchOptions::default()
    };
    assert_eq!(
        apply_service_profile_selection(&mut live_projection_options, &command, Some(session_id))
            .unwrap_err(),
        "existing_session_profile_identity_inconsistent"
    );
}

#[test]
fn terminal_legacy_route_owner_allows_stable_runtime_profile_relaunch() {
    let guard = EnvGuard::new(&[
        "HOME",
        crate::runtime_host::RUNTIME_HOST_PROCESS_ENV,
        "AGENT_BROWSER_PROFILE",
        "AGENT_BROWSER_RUNTIME_PROFILE",
    ]);
    let home = unique_socket_dir("terminal-legacy-route-profile-relaunch-home");
    fs::create_dir_all(&home).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    let profile_id = "rdp-guac-route-b-viewer";
    let session_id = profile_id;
    let browser_id = format!("session:{session_id}");
    let legacy_user_data_dir = home.join("legacy-generation-relative-route-profile");
    fs::create_dir_all(&legacy_user_data_dir).unwrap();
    let current_user_data_dir = crate::runtime_profile::resolve_profile(None, Some(profile_id))
        .unwrap()
        .user_data_dir;
    fs::create_dir_all(&current_user_data_dir).unwrap();
    let legacy_profile_digest =
        agent_browser_lease_authority::canonical_profile_identity_digest(&legacy_user_data_dir)
            .unwrap();
    let owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "terminal-legacy-route-owner".to_string(),
        profile_identity_digest: legacy_profile_digest.clone(),
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation: 1,
        browser_id: browser_id.clone(),
        daemon_session_route: session_id.to_string(),
        process_instance_digest: "1".repeat(64),
        browser_family: "chrome".to_string(),
        cdp_endpoint_identity_digest: "2".repeat(64),
        target_set_digest: "3".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    let mut runtime_owner_registry =
        crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(owner);
    crate::runtime_owner_transfer::edit_registry_fixture(&mut runtime_owner_registry)
        .lifecycle_rows
        .insert(
            browser_id.clone(),
            crate::runtime_owner_transfer::RuntimeLifecycleRecord {
                logical_browser_id: browser_id.clone(),
                profile_identity_digest: legacy_profile_digest.clone(),
                owner_generation: 1,
                lifecycle_state: crate::runtime_owner_transfer::RuntimeLaneLifecycleState::Terminal,
                cleanup_obligation_state:
                    crate::runtime_owner_transfer::CleanupObligationState::Satisfied,
                terminal_evidence: vec![
                    "exact_process_exited".to_string(),
                    "profile_lock_released".to_string(),
                ],
                ..crate::runtime_owner_transfer::RuntimeLifecycleRecord::default()
            },
        );
    let state = ServiceState {
        profiles: BTreeMap::from([(
            profile_id.to_string(),
            BrowserProfile {
                id: profile_id.to_string(),
                user_data_dir: Some(legacy_user_data_dir.to_string_lossy().into_owned()),
                ..BrowserProfile::default()
            },
        )]),
        runtime_owner_registry,
        ..ServiceState::default()
    };
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();

    // CLI command normalization may preserve the explicit global selection in
    // either LaunchOptions or the generated launch payload. Neither form needs
    // to repeat the same identity in both places.
    for (command, mut options) in [
        (
            json!({ "action": "launch" }),
            LaunchOptions {
                runtime_profile: Some(profile_id.to_string()),
                ..LaunchOptions::default()
            },
        ),
        (
            json!({ "action": "launch", "runtimeProfile": profile_id }),
            LaunchOptions::default(),
        ),
    ] {
        let selection =
            apply_service_profile_selection(&mut options, &command, Some(session_id)).unwrap();

        assert_eq!(selection, None);
        assert_eq!(options.runtime_profile.as_deref(), Some(profile_id));
        assert_eq!(options.profile.as_deref(), current_user_data_dir.to_str());
    }

    // A shared runtime host inherits process environment from the lane that
    // started it. A later lane must resolve from its own command and Service
    // State instead of accepting the first lane's process-wide profile.
    guard.set(crate::runtime_host::RUNTIME_HOST_PROCESS_ENV, "1");
    guard.set(
        "AGENT_BROWSER_PROFILE",
        home.join("route-a-profile").to_str().unwrap(),
    );
    guard.set("AGENT_BROWSER_RUNTIME_PROFILE", "rdp-guac-route-a-viewer");
    let unattributed_launch = json!({ "action": "launch" });
    assert_eq!(
        runtime_profile_from_sources(&unattributed_launch, true),
        None
    );
    assert_eq!(
        launch_profile_from_sources(&unattributed_launch, true),
        None
    );
    let command = json!({ "action": "launch", "runtimeProfile": profile_id });
    let mut options = LaunchOptions {
        profile: launch_profile_from_sources(&command, true),
        runtime_profile: runtime_profile_from_sources(&command, true),
        ..LaunchOptions::default()
    };
    let selection =
        apply_service_profile_selection(&mut options, &command, Some(session_id)).unwrap();
    assert_eq!(selection, None);
    assert_eq!(options.runtime_profile.as_deref(), Some(profile_id));
    assert_eq!(options.profile.as_deref(), current_user_data_dir.to_str());

    // Older canonical route records may retain only the runtime-profile name
    // as userDataDir. That value already resolves to the stable runtime path,
    // but its terminal owner can still name the historical physical path.
    let mut relative_profile_record = state.clone();
    relative_profile_record
        .profiles
        .get_mut(profile_id)
        .unwrap()
        .user_data_dir = Some(profile_id.to_string());
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&relative_profile_record)
        .unwrap();
    let mut options = LaunchOptions {
        runtime_profile: Some(profile_id.to_string()),
        ..LaunchOptions::default()
    };
    assert_eq!(
        apply_service_profile_selection(
            &mut options,
            &json!({ "action": "launch" }),
            Some(session_id),
        )
        .unwrap(),
        None
    );
    assert_eq!(options.runtime_profile.as_deref(), Some(profile_id));
    assert_eq!(options.profile.as_deref(), current_user_data_dir.to_str());

    let mut partially_migrated = state.clone();
    let current_profile_digest =
        agent_browser_lease_authority::canonical_profile_identity_digest(&current_user_data_dir)
            .unwrap();
    let mut current_owner = crate::runtime_owner_transfer::edit_registry_fixture(
        &mut partially_migrated.runtime_owner_registry,
    )
    .owner_records
    .remove(&legacy_profile_digest)
    .unwrap();
    current_owner.profile_identity_digest = current_profile_digest.clone();
    current_owner.owner_generation += 1;
    crate::runtime_owner_transfer::edit_registry_fixture(
        &mut partially_migrated.runtime_owner_registry,
    )
    .owner_records
    .insert(current_profile_digest.clone(), current_owner);
    let mut registry_fixture = crate::runtime_owner_transfer::edit_registry_fixture(
        &mut partially_migrated.runtime_owner_registry,
    );
    let lifecycle = registry_fixture
        .lifecycle_rows
        .get_mut(&browser_id)
        .unwrap();
    lifecycle.profile_identity_digest = current_profile_digest;
    lifecycle.owner_generation += 1;
    drop(registry_fixture);
    let mut options = LaunchOptions {
        runtime_profile: Some(profile_id.to_string()),
        ..LaunchOptions::default()
    };
    assert_eq!(
        apply_existing_session_profile_selection(
            &mut options,
            &json!({ "action": "launch" }),
            Some(session_id),
            &partially_migrated,
        )
        .unwrap(),
        None
    );
    assert_eq!(options.profile.as_deref(), current_user_data_dir.to_str());
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn legacy_terminal_profile_migration_is_limited_to_canonical_route_viewers() {
    assert!(super::daemon::canonical_route_viewer_runtime_profile(
        "rdp-guac-route-a-viewer"
    ));
    assert!(super::daemon::canonical_route_viewer_runtime_profile(
        "rdp-guac-route-z-viewer"
    ));
    for lookalike in [
        "rdp-guac-route-aa-viewer",
        "rdp-guac-route-1-viewer",
        "rdp-guac-route-A-viewer",
        "rdp-guac-route-a-viewer-extra",
        "ordinary-profile",
    ] {
        assert!(!super::daemon::canonical_route_viewer_runtime_profile(
            lookalike
        ));
    }
}

#[test]
fn exact_terminal_owner_allows_shared_local_relaunch_with_historical_principal_binding() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("terminal-owner-shared-local-relaunch-home");
    fs::create_dir_all(&home).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    let profile_id = "bill-soylei";
    let session_id = profile_id;
    let browser_id = format!("session:{session_id}");
    let user_data_dir = home.join("bill-profile");
    fs::create_dir_all(&user_data_dir).unwrap();
    let profile_identity_digest =
        agent_browser_lease_authority::canonical_profile_identity_digest(&user_data_dir).unwrap();
    let owner_generation = 17;
    let owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "terminal-bill-owner".to_string(),
        profile_identity_digest: profile_identity_digest.clone(),
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation,
        browser_id: browser_id.clone(),
        daemon_session_route: session_id.to_string(),
        process_instance_digest: "1".repeat(64),
        browser_family: "chrome".to_string(),
        cdp_endpoint_identity_digest: "2".repeat(64),
        target_set_digest: "3".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    let mut runtime_owner_registry =
        crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(owner);
    crate::runtime_owner_transfer::edit_registry_fixture(&mut runtime_owner_registry)
        .lifecycle_rows
        .insert(
            browser_id.clone(),
            crate::runtime_owner_transfer::RuntimeLifecycleRecord {
                logical_browser_id: browser_id,
                profile_identity_digest: profile_identity_digest.clone(),
                owner_generation,
                lifecycle_state: crate::runtime_owner_transfer::RuntimeLaneLifecycleState::Terminal,
                cleanup_obligation_state:
                    crate::runtime_owner_transfer::CleanupObligationState::Satisfied,
                terminal_evidence: vec![
                    "exact_process_exited".to_string(),
                    "profile_lock_released".to_string(),
                ],
                ..crate::runtime_owner_transfer::RuntimeLifecycleRecord::default()
            },
        );
    crate::runtime_owner_transfer::edit_registry_fixture(&mut runtime_owner_registry).principal_records.insert(
        profile_identity_digest,
        crate::runtime_owner_transfer::RuntimeOwnerPrincipalBinding {
            principal_id: "principal:registered-old-owner".to_string(),
            profile_id: profile_id.to_string(),
            profile_identity_digest:
                agent_browser_lease_authority::canonical_profile_identity_digest(&user_data_dir)
                    .unwrap(),
            capability_id: "profile-capability-v1:historical".to_string(),
            provenance:
                crate::native::service_principal::ServicePrincipalProvenance::RegisteredCapability,
            owner_generation,
        },
    );
    let state = ServiceState {
        profiles: BTreeMap::from([(
            profile_id.to_string(),
            BrowserProfile {
                id: profile_id.to_string(),
                user_data_dir: Some(user_data_dir.to_string_lossy().into_owned()),
                allocation: ProfileAllocationPolicy::SharedService,
                access_policy: Some(ServiceProfileAccessPolicy::shared_local_default(profile_id)),
                ..BrowserProfile::default()
            },
        )]),
        runtime_owner_registry,
        ..ServiceState::default()
    };
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();

    for action in ["remote_view_open", "tab_new"] {
        let command = json!({
            "action": action,
            "runtimeProfile": profile_id,
            "serviceName": "BooksReceipts",
            "clientSubjectId": "service:BooksReceipts/agent:codex/task:bill-live",
            "identityAssurance": "self-declared",
        });
        let mut options = LaunchOptions::default();
        let selection =
            apply_service_profile_selection(&mut options, &command, Some(session_id)).unwrap();

        assert_eq!(selection, None, "action={action}");
        assert_eq!(
            options.runtime_profile.as_deref(),
            Some(profile_id),
            "action={action}"
        );
        assert_eq!(
            options.profile.as_deref(),
            user_data_dir.to_str(),
            "action={action}"
        );
    }
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn test_registered_work_lease_preserves_profile_selection_after_owner_exit() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("registered-session-owner-exit-home");
    fs::create_dir_all(&home).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    let profile_id = "odollo-fedex";
    let session_id = "odollo-fulfillment";
    let browser_id = "browser-odollo-fedex";
    let principal_id = "principal:odollo-fulfillment";
    let user_data_dir = home.join(profile_id);
    fs::create_dir_all(&user_data_dir).unwrap();
    let profile_digest =
        agent_browser_lease_authority::canonical_profile_identity_digest(&user_data_dir).unwrap();
    let owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "owner-odollo-fedex".to_string(),
        profile_identity_digest: profile_digest.clone(),
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation: 4,
        browser_id: browser_id.to_string(),
        daemon_session_route: session_id.to_string(),
        process_instance_digest: "1".repeat(64),
        browser_family: "chrome".to_string(),
        cdp_endpoint_identity_digest: "2".repeat(64),
        target_set_digest: "3".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    let mut state = ServiceState {
        profiles: BTreeMap::from([(
            profile_id.to_string(),
            BrowserProfile {
                id: profile_id.to_string(),
                user_data_dir: Some(user_data_dir.display().to_string()),
                ..BrowserProfile::default()
            },
        )]),
        sessions: BTreeMap::from([(
            session_id.to_string(),
            BrowserSession {
                id: session_id.to_string(),
                profile_id: Some(profile_id.to_string()),
                browser_ids: vec![browser_id.to_string()],
                lease: LeaseState::Exclusive,
                ..BrowserSession::default()
            },
        )]),
        browsers: BTreeMap::from([(
            browser_id.to_string(),
            BrowserProcess {
                id: browser_id.to_string(),
                profile_id: Some(profile_id.to_string()),
                active_session_ids: vec![session_id.to_string()],
                health: ServiceBrowserHealth::ProcessExited,
                ..BrowserProcess::default()
            },
        )]),
        runtime_owner_registry: crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
            owner,
        ),
        ..ServiceState::default()
    };
    let capability = "route-host-registered-capability-with-more-than-thirty-two-characters";
    let registered = crate::native::service_principal::register_profile_capability(
        &mut state.service_principals,
        crate::native::service_principal::ServicePrincipalRegistrationRequest {
            principal_id: principal_id.to_string(),
            display_name: Some("Odollo fulfillment".to_string()),
            profile_id: profile_id.to_string(),
            registered_at: Some("2026-08-27T17:00:00Z".to_string()),
            registered_by: Some("test".to_string()),
        },
        capability,
    )
    .unwrap();
    state
        .runtime_owner_registry
        .bind_principal_authority(
            crate::runtime_owner_transfer::RuntimeOwnerPrincipalBinding {
                principal_id: principal_id.to_string(),
                profile_id: profile_id.to_string(),
                profile_identity_digest: profile_digest.clone(),
                capability_id: registered.capability.capability_id,
                provenance:
                    crate::native::service_principal::ServicePrincipalProvenance::RegisteredCapability,
                owner_generation: 4,
            },
        )
        .unwrap();
    let authority = crate::native::service_principal::authenticate_profile_capability(
        &state.service_principals,
        capability,
        Some(profile_id),
    )
    .unwrap();
    crate::native::service_principal::bind_session_work_lease(
        &mut state,
        session_id,
        &authority,
        "2099-08-27T18:00:00Z".to_string(),
    )
    .unwrap();
    crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
        .owner_records
        .get_mut(&profile_digest)
        .unwrap()
        .state = crate::runtime_owner_transfer::ProfileOwnerState::Orphaned;
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .unwrap();
    let mut options = LaunchOptions::default();

    let selected = apply_service_profile_selection(
        &mut options,
        &json!({ "action": "get_url", "sessionName": session_id }),
        Some(session_id),
    )
    .unwrap();

    assert_eq!(selected, Some(ProfileSelectionReason::ExistingOwner));
    assert_eq!(options.runtime_profile.as_deref(), Some(profile_id));
    assert_eq!(
        options.profile.as_deref(),
        Some(user_data_dir.to_str().unwrap())
    );
}

#[test]
fn test_existing_session_rejects_contradictory_browser_profile() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("existing-owner-inconsistent-home");
    fs::create_dir_all(&home).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    let owned_path = home.join("owned-profile");
    fs::create_dir_all(&owned_path).unwrap();
    let owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "owner-odollo".to_string(),
        profile_identity_digest: agent_browser_lease_authority::canonical_profile_identity_digest(
            &owned_path,
        )
        .unwrap(),
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation: 7,
        browser_id: "browser-odollo".to_string(),
        daemon_session_route: "odollo-fulfillment".to_string(),
        process_instance_digest: "7".repeat(64),
        browser_family: "chrome".to_string(),
        cdp_endpoint_identity_digest: "8".repeat(64),
        target_set_digest: "9".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&ServiceState {
            profiles: BTreeMap::from([(
                "odollo-fedex".to_string(),
                BrowserProfile {
                    id: "odollo-fedex".to_string(),
                    user_data_dir: Some(owned_path.display().to_string()),
                    ..BrowserProfile::default()
                },
            )]),
            sessions: BTreeMap::from([(
                "odollo-fulfillment".to_string(),
                BrowserSession {
                    id: "odollo-fulfillment".to_string(),
                    profile_id: Some("odollo-fedex".to_string()),
                    browser_ids: vec!["browser-odollo".to_string()],
                    ..BrowserSession::default()
                },
            )]),
            browsers: BTreeMap::from([(
                "browser-odollo".to_string(),
                BrowserProcess {
                    id: "browser-odollo".to_string(),
                    profile_id: Some("foreign-profile".to_string()),
                    active_session_ids: vec!["odollo-fulfillment".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            runtime_owner_registry: crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
                owner,
            ),
            ..ServiceState::default()
        })
        .unwrap();
    let mut options = LaunchOptions::default();

    let error = apply_service_profile_selection(
        &mut options,
        &json!({ "action": "launch", "serviceName": "OdolloFulfillment" }),
        Some("odollo-fulfillment"),
    )
    .unwrap_err();

    assert_eq!(error, "existing_session_profile_identity_inconsistent");
}

#[test]
fn test_new_unbound_session_retains_default_profile_fallback() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("new-unbound-default-home");
    fs::create_dir_all(&home).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&ServiceState::default())
        .unwrap();
    let mut options = LaunchOptions::default();

    let selection = apply_service_profile_selection(
        &mut options,
        &json!({ "action": "launch" }),
        Some("genuinely-new-session"),
    )
    .unwrap();

    assert!(selection.is_none());
    assert!(options.runtime_profile.is_none());
    let resolved = crate::runtime_profile::resolve_profile(None, None).unwrap();
    assert_eq!(resolved.runtime_profile.as_deref(), Some("default"));
}

#[test]
fn test_apply_auto_launch_command_hints_honors_planned_identity_and_capability() {
    let guard = EnvGuard::new(&["AGENT_BROWSER_EXECUTABLE_PATH"]);
    let home = unique_socket_dir("auto-launch-command-hints");
    fs::create_dir_all(&home).expect("test home should be created");
    let executable = home.join("chrome");
    let user_data_dir = home.join("stealth-profile");
    fs::write(&executable, "#!/bin/sh\n").expect("test executable should be written");
    guard.remove("AGENT_BROWSER_EXECUTABLE_PATH");
    let command = json!(
        { "action" : "tab_new", "serviceName" : "CanaryRunner", "targetServiceId" :
        "canary-site", "browserBuild" : "chromiumQ", "runtimeProfile" :
        "stealth-profile", "profile" : user_data_dir.display().to_string(), "params" : {
        "browserHost" : "remote_headed", "displayIsolation" : "private_virtual_display",
        "viewStreamProvider" : "rdp_gateway", "controlInputProvider" :
        "manual_attached_desktop", "viewStreamUrl" :
        "http://agent-browser.localhost/guacamole/" }, "serviceState" : {
        "browserCapabilityRegistry" : { "browserHosts" : [{ "id" : "linux-local",
        "hostKind" : "local", "reachable" : true, "lifecycleOwner" : "agent_browser" }],
        "browserExecutables" : [{ "id" : "stealth-current", "hostId" : "linux-local",
        "buildLabel" : "chromiumQ", "executablePath" : executable.display()
        .to_string() }], "browserCapabilities" : [{ "id" : "stealth-capability", "hostId"
        : "linux-local", "executableId" : "stealth-current", "cdpSupported" : true,
        "headedSupported" : true, "headlessSupported" : true }], "profileCompatibility" :
        [{ "id" : "stealth-profile-compatible", "profileId" : "stealth-profile", "hostId"
        : "linux-local", "executableId" : "stealth-current", "compatible" : true,
        "requiresOperatorOverride" : false }], "browserPreferenceBindings" : [{ "id" :
        "canary-stealth-default", "scope" : "site", "targetServiceIds" : ["canary-site"],
        "preferredHostId" : "linux-local", "preferredExecutableId" : "stealth-current",
        "preferredCapabilityId" : "stealth-capability", "browserBuild" :
        "chromiumQ", "priority" : 50 }], "validationEvidence" : [{ "id" :
        "stealth-launch-smoke", "hostId" : "linux-local", "executableId" :
        "stealth-current", "capabilityId" : "stealth-capability", "kind" : "launch",
        "state" : "passed" }] } } }
    );
    let mut options = LaunchOptions::default();
    let (host, selection_reason, browser_capability_launch, effective_command) =
        apply_auto_launch_command_hints(&mut options, &command, None, "test-session").unwrap();
    let metadata = ServiceLaunchMetadata::from_launch_options(
        &options,
        Some(&effective_command),
        selection_reason,
    );
    assert_eq!(host, ServiceBrowserHost::RemoteHeaded);
    assert!(!options.headless);
    assert!(options.remote_headed);
    assert_eq!(options.runtime_profile.as_deref(), Some("stealth-profile"));
    assert_eq!(
        options.profile.as_deref(),
        Some(user_data_dir.to_str().expect("path should be utf-8"))
    );
    assert_eq!(
        options.executable_path.as_deref(),
        Some(executable.to_str().expect("path should be utf-8"))
    );
    assert!(browser_capability_launch.applied);
    assert_eq!(
        browser_capability_launch.to_value()["bindingId"],
        "canary-stealth-default"
    );
    assert_eq!(metadata.profile_id.as_deref(), Some("stealth-profile"));
    assert_eq!(metadata.view_streams.len(), 1);
    assert_eq!(
        metadata.view_streams[0].provider,
        ViewStreamProvider::RdpGateway
    );
    assert_eq!(
        metadata.view_streams[0].control_input,
        Some(ControlInputProvider::ManualAttachedDesktop)
    );
    assert_eq!(
        metadata.view_streams[0].url.as_deref(),
        Some("http://agent-browser.localhost/guacamole/")
    );
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_apply_auto_launch_command_hints_preserves_explicit_runtime_profile() {
    let guard = EnvGuard::new(&["AGENT_BROWSER_EXECUTABLE_PATH"]);
    guard.remove("AGENT_BROWSER_EXECUTABLE_PATH");
    let home = unique_socket_dir("auto-launch-explicit-runtime-profile");
    fs::create_dir_all(&home).expect("test home should be created");
    let executable = home.join("chrome");
    let user_data_dir = home.join("stealthcdp-default");
    fs::write(&executable, "#!/bin/sh\n").expect("test executable should be written");
    let service_state = json!(
        { "defaultBrowserBuild" : "chromiumQ", "profiles" : {
        "stealthcdp-default" : { "id" : "stealthcdp-default", "name" : "Stealth default",
        "userDataDir" : user_data_dir.display().to_string(), "defaultBrowserHost" :
        "remote_headed", "browserBuild" : "chromiumQ", "persistent" : true } },
        "browserCapabilityRegistry" : { "browserHosts" : [{ "id" : "linux-local",
        "hostKind" : "local", "reachable" : true, "lifecycleOwner" : "agent_browser" }],
        "browserExecutables" : [{ "id" : "stealth-current", "hostId" : "linux-local",
        "buildLabel" : "chromiumQ", "executablePath" : executable.display()
        .to_string() }], "browserCapabilities" : [{ "id" : "stealth-capability", "hostId"
        : "linux-local", "executableId" : "stealth-current", "cdpSupported" : true,
        "headedSupported" : true, "headlessSupported" : true }], "profileCompatibility" :
        [{ "id" : "stealth-profile-compatible", "profileId" : "stealthcdp-default",
        "hostId" : "linux-local", "executableId" : "stealth-current", "compatible" : true
        }], "browserPreferenceBindings" : [{ "id" : "global-stealth-default", "scope" :
        "global", "preferredHostId" : "linux-local", "preferredExecutableId" :
        "stealth-current", "preferredCapabilityId" : "stealth-capability", "browserBuild"
        : "chromiumQ", "priority" : 50 }], "validationEvidence" : [{ "id" :
        "stealth-launch-smoke", "hostId" : "linux-local", "executableId" :
        "stealth-current", "capabilityId" : "stealth-capability", "kind" : "launch",
        "state" : "passed" }] } }
    );
    let command = json!(
        { "action" : "tab_new", "url" : "https://example.com/", "runtimeProfile" :
        "switch-b-profile", "serviceState" : service_state }
    );
    let mut options = LaunchOptions::default();
    let (_host, selection_reason, _browser_capability_launch, effective_command) =
        apply_auto_launch_command_hints(&mut options, &command, None, "test-session").unwrap();
    assert!(selection_reason.is_none());
    assert_eq!(options.runtime_profile.as_deref(), Some("switch-b-profile"));
    assert!(options.profile.is_none());
    assert_eq!(
        effective_command
            .get("runtimeProfile")
            .and_then(Value::as_str),
        Some("switch-b-profile")
    );
    assert!(effective_command.get("profile").is_none());
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_open_preserves_runtime_profile_when_default_profile_is_locked_shape() {
    let guard = EnvGuard::new(&["AGENT_BROWSER_EXECUTABLE_PATH"]);
    guard.remove("AGENT_BROWSER_EXECUTABLE_PATH");
    let home = unique_socket_dir("open-preserves-runtime-profile");
    fs::create_dir_all(&home).expect("test home should be created");
    let executable = home.join("chrome");
    let default_user_data_dir = home.join("stealthcdp-default");
    let requested_user_data_dir = home.join("last30days-facebook");
    fs::write(&executable, "#!/bin/sh\n").expect("test executable should be written");
    let service_state = json!(
        { "defaultBrowserBuild" : "chromiumQ", "profiles" : {
        "stealthcdp-default" : { "id" : "stealthcdp-default", "name" : "Stealth default",
        "userDataDir" : default_user_data_dir.display().to_string(), "defaultBrowserHost"
        : "remote_headed", "browserBuild" : "chromiumQ", "persistent" : true },
        "last30days-facebook" : { "id" : "last30days-facebook", "name" :
        "Last 30 Days Facebook", "userDataDir" : requested_user_data_dir.display()
        .to_string(), "defaultBrowserHost" : "remote_headed", "browserBuild" :
        "chromiumQ", "persistent" : true } }, "browserCapabilityRegistry" : {
        "browserHosts" : [{ "id" : "linux-local", "hostKind" : "local", "reachable" :
        true, "lifecycleOwner" : "agent_browser" }], "browserExecutables" : [{ "id" :
        "stealth-current", "hostId" : "linux-local", "buildLabel" :
        "chromiumQ", "executablePath" : executable.display().to_string() }],
        "browserCapabilities" : [{ "id" : "stealth-capability", "hostId" : "linux-local",
        "executableId" : "stealth-current", "cdpSupported" : true, "headedSupported" :
        true, "headlessSupported" : true }], "profileCompatibility" : [{ "id" :
        "stealth-default-compatible", "profileId" : "stealthcdp-default", "hostId" :
        "linux-local", "executableId" : "stealth-current", "compatible" : true }, { "id"
        : "last30days-compatible", "profileId" : "last30days-facebook", "hostId" :
        "linux-local", "executableId" : "stealth-current", "compatible" : true }],
        "browserPreferenceBindings" : [{ "id" : "global-stealth-default", "scope" :
        "global", "preferredHostId" : "linux-local", "preferredExecutableId" :
        "stealth-current", "preferredCapabilityId" : "stealth-capability", "browserBuild"
        : "chromiumQ", "priority" : 50 }], "validationEvidence" : [{ "id" :
        "stealth-launch-smoke", "hostId" : "linux-local", "executableId" :
        "stealth-current", "capabilityId" : "stealth-capability", "kind" : "launch",
        "state" : "passed" }] }, "browsers" : { "session:detected-profile-mirror-38305-2"
        : { "id" : "session:detected-profile-mirror-38305-2", "profileId" :
        "stealthcdp-default", "host" : "remote_headed", "health" : "live",
        "activeSessionIds" : ["detected-profile-mirror-38305-2"] } } }
    );
    let command = json!(
        { "action" : "navigate", "url" : "https://x.com/home", "runtimeProfile" :
        "last30days-facebook", "browserBuild" : "chromiumQ", "browserHost" :
        "remote_headed", "serviceState" : service_state }
    );
    let mut options = LaunchOptions::default();
    let (host, selection_reason, _browser_capability_launch, effective_command) =
        apply_auto_launch_command_hints(&mut options, &command, None, "test-session").unwrap();
    assert_eq!(host, ServiceBrowserHost::RemoteHeaded);
    assert!(selection_reason.is_none());
    assert_eq!(
        options.runtime_profile.as_deref(),
        Some("last30days-facebook")
    );
    assert!(options.profile.is_none());
    assert_eq!(
        effective_command
            .get("runtimeProfile")
            .and_then(Value::as_str),
        Some("last30days-facebook")
    );
    assert!(effective_command.get("profile").is_none());
    assert_ne!(
        effective_command.get("profile").and_then(Value::as_str),
        Some(
            default_user_data_dir
                .to_str()
                .expect("path should be utf-8")
        )
    );
    assert_eq!(effective_command["browserBuild"], "chromiumQ");
    assert_eq!(effective_command["browserHost"], "remote_headed");
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_apply_auto_launch_command_hints_preserves_explicit_profile_id() {
    let guard = EnvGuard::new(&["AGENT_BROWSER_EXECUTABLE_PATH"]);
    guard.remove("AGENT_BROWSER_EXECUTABLE_PATH");
    let home = unique_socket_dir("auto-launch-explicit-profile-id");
    fs::create_dir_all(&home).expect("test home should be created");
    let executable = home.join("chrome");
    let user_data_dir = home.join("stealthcdp-default");
    fs::write(&executable, "#!/bin/sh\n").expect("test executable should be written");
    let service_state = json!(
        { "defaultBrowserBuild" : "chromiumQ", "profiles" : {
        "stealthcdp-default" : { "id" : "stealthcdp-default", "name" : "Stealth default",
        "userDataDir" : user_data_dir.display().to_string(), "defaultBrowserHost" :
        "remote_headed", "browserBuild" : "chromiumQ", "persistent" : true } },
        "browserCapabilityRegistry" : { "browserHosts" : [{ "id" : "linux-local",
        "hostKind" : "local", "reachable" : true, "lifecycleOwner" : "agent_browser" }],
        "browserExecutables" : [{ "id" : "stealth-current", "hostId" : "linux-local",
        "buildLabel" : "chromiumQ", "executablePath" : executable.display()
        .to_string() }], "browserCapabilities" : [{ "id" : "stealth-capability", "hostId"
        : "linux-local", "executableId" : "stealth-current", "cdpSupported" : true,
        "headedSupported" : true, "headlessSupported" : true }], "profileCompatibility" :
        [{ "id" : "stealth-profile-compatible", "profileId" : "stealthcdp-default",
        "hostId" : "linux-local", "executableId" : "stealth-current", "compatible" : true
        }], "browserPreferenceBindings" : [{ "id" : "global-stealth-default", "scope" :
        "global", "preferredHostId" : "linux-local", "preferredExecutableId" :
        "stealth-current", "preferredCapabilityId" : "stealth-capability", "browserBuild"
        : "chromiumQ", "priority" : 50 }], "validationEvidence" : [{ "id" :
        "stealth-launch-smoke", "hostId" : "linux-local", "executableId" :
        "stealth-current", "capabilityId" : "stealth-capability", "kind" : "launch",
        "state" : "passed" }] } }
    );
    let command = json!(
        { "action" : "tab_new", "url" : "https://example.com/", "profileId" :
        "switch-c-profile", "serviceState" : service_state }
    );
    let mut options = LaunchOptions::default();
    let (_host, selection_reason, _browser_capability_launch, effective_command) =
        apply_auto_launch_command_hints(&mut options, &command, None, "test-session").unwrap();
    assert!(selection_reason.is_none());
    assert_eq!(options.runtime_profile.as_deref(), Some("switch-c-profile"));
    assert!(options.profile.is_none());
    assert_eq!(
        effective_command.get("profileId").and_then(Value::as_str),
        Some("switch-c-profile")
    );
    assert!(effective_command.get("runtimeProfile").is_none());
    assert!(effective_command.get("profile").is_none());
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn custom_profile_path_does_not_become_a_managed_runtime_profile() {
    let guard = EnvGuard::new(&["AGENT_BROWSER_EXECUTABLE_PATH", "HOME"]);
    guard.remove("AGENT_BROWSER_EXECUTABLE_PATH");
    let home = unique_socket_dir("auto-launch-custom-profile-path");
    let user_data_dir = home.join("custom-profile");
    fs::create_dir_all(&user_data_dir).expect("custom profile path should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&ServiceState::default())
        .unwrap();
    let profile_id = service_profile_id(user_data_dir.to_str(), None).unwrap();
    let command = json!({
        "action": "launch",
        "executablePath": "/bin/false",
        "profile": user_data_dir.display().to_string(),
        "profileId": profile_id,
        "runtimeProfile": profile_id,
    });
    let mut options = LaunchOptions::default();

    let (_host, selection_reason, _browser_capability_launch, effective_command) =
        apply_auto_launch_command_hints(&mut options, &command, None, "test-session").unwrap();

    assert!(selection_reason.is_none());
    assert_eq!(
        options.profile.as_deref(),
        Some(
            user_data_dir
                .to_str()
                .expect("custom profile path should be utf-8")
        )
    );
    assert!(
        options.runtime_profile.is_none(),
        "opaque custom service profile IDs are not managed runtime-profile names"
    );
    assert_eq!(
        effective_command.get("profileId").and_then(Value::as_str),
        Some(profile_id.as_str())
    );
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn custom_service_profile_id_does_not_become_a_runtime_profile_source() {
    let command = json!({
        "action": "launch",
        "profileId": "custom:14805924951506933012",
        "profile": "/tmp/custom-profile",
    });

    assert_eq!(runtime_profile_from_sources(&command, false), None);
    assert_eq!(
        runtime_profile_from_sources(
            &json!({
                "runtimeProfile": "custom:14805924951506933012",
                "profile": "/tmp/custom-profile",
            }),
            false,
        ),
        None
    );
    assert_eq!(
        runtime_profile_from_sources(
            &json!({"runtimeProfile": "managed-profile", "profileId": "custom:fixture"}),
            false,
        )
        .as_deref(),
        Some("managed-profile")
    );
}

#[test]
fn explicit_custom_runtime_profile_keeps_only_the_filesystem_profile_identity() {
    let mut options = LaunchOptions::default();
    apply_explicit_launch_identity_from_command(
        &mut options,
        &json!({
            "runtimeProfile": "custom:14805924951506933012",
            "profile": "/tmp/custom-profile",
        }),
    );

    assert_eq!(options.profile.as_deref(), Some("/tmp/custom-profile"));
    assert_eq!(options.runtime_profile, None);
}

#[test]
fn test_apply_auto_launch_command_hints_uses_effective_service_default() {
    let guard = EnvGuard::new(&["AGENT_BROWSER_EXECUTABLE_PATH"]);
    guard.remove("AGENT_BROWSER_EXECUTABLE_PATH");
    let home = unique_socket_dir("auto-launch-effective-default");
    fs::create_dir_all(&home).expect("test home should be created");
    let executable = home.join("chrome");
    let user_data_dir = home.join("stealthcdp-default");
    fs::write(&executable, "#!/bin/sh\n").expect("test executable should be written");
    let service_state = json!(
        { "defaultBrowserBuild" : "chromiumQ", "profiles" : {
        "stealthcdp-default" : { "id" : "stealthcdp-default", "name" : "Stealth default",
        "userDataDir" : user_data_dir.display().to_string(), "defaultBrowserHost" :
        "remote_headed", "browserBuild" : "chromiumQ", "persistent" : true } },
        "browserCapabilityRegistry" : { "browserHosts" : [{ "id" : "linux-local",
        "hostKind" : "local", "reachable" : true, "lifecycleOwner" : "agent_browser" }],
        "browserExecutables" : [{ "id" : "stealth-current", "hostId" : "linux-local",
        "buildLabel" : "chromiumQ", "executablePath" : executable.display()
        .to_string() }], "browserCapabilities" : [{ "id" : "stealth-capability", "hostId"
        : "linux-local", "executableId" : "stealth-current", "cdpSupported" : true,
        "headedSupported" : true, "headlessSupported" : true }], "profileCompatibility" :
        [{ "id" : "stealth-profile-compatible", "profileId" : "stealthcdp-default",
        "hostId" : "linux-local", "executableId" : "stealth-current", "compatible" : true
        }], "browserPreferenceBindings" : [{ "id" : "global-stealth-default", "scope" :
        "global", "preferredHostId" : "linux-local", "preferredExecutableId" :
        "stealth-current", "preferredCapabilityId" : "stealth-capability", "browserBuild"
        : "chromiumQ", "priority" : 50 }], "validationEvidence" : [{ "id" :
        "stealth-launch-smoke", "hostId" : "linux-local", "executableId" :
        "stealth-current", "capabilityId" : "stealth-capability", "kind" : "launch",
        "state" : "passed" }] } }
    );
    let command = json!(
        { "action" : "tab_new", "url" : "https://example.com/", "serviceState" :
        service_state }
    );
    let mut options = LaunchOptions::default();
    let (host, selection_reason, browser_capability_launch, effective_command) =
        apply_auto_launch_command_hints(&mut options, &command, None, "test-session").unwrap();
    let metadata = ServiceLaunchMetadata::from_launch_options(
        &options,
        Some(&effective_command),
        selection_reason,
    );
    assert_eq!(host, ServiceBrowserHost::RemoteHeaded);
    assert!(!options.headless);
    assert!(options.remote_headed);
    assert_eq!(
        options.runtime_profile.as_deref(),
        Some("stealthcdp-default")
    );
    assert_eq!(
        options.profile.as_deref(),
        Some(user_data_dir.to_str().expect("path should be utf-8"))
    );
    assert_eq!(
        options.executable_path.as_deref(),
        Some(executable.to_str().expect("path should be utf-8"))
    );
    assert!(browser_capability_launch.applied);
    assert_eq!(effective_command["browserBuild"], "chromiumQ");
    assert_eq!(effective_command["browserHost"], "remote_headed");
    assert_eq!(effective_command["viewStreamProvider"], "rdp_gateway");
    assert_eq!(
        effective_command["controlInputProvider"],
        "manual_attached_desktop"
    );
    assert_eq!(
        effective_command["displayIsolation"],
        "private_virtual_display"
    );
    assert_eq!(metadata.profile_id.as_deref(), Some("stealthcdp-default"));
    assert_eq!(metadata.view_streams.len(), 1);
    assert_eq!(
        metadata.view_streams[0].provider,
        ViewStreamProvider::RdpGateway
    );
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_manifest_executable_path_does_not_block_capability_selection() {
    let command = json!(
        { "action" : "launch", "executablePath" : "/opt/chromium-stealth/chrome",
        "executablePathSource" : "manifest" }
    );
    assert!(!executable_path_is_operator_supplied(
        Some("/opt/chromium-stealth/chrome"),
        &command
    ));
    assert!(executable_path_is_operator_supplied(
        Some("/opt/chromium-stealth/chrome"),
        &json!({ "action" : "launch", "executablePath" : "/opt/chromium-stealth/chrome",
        "executablePathSource" : "config" })
    ));
}
#[test]
fn test_apply_auto_launch_command_hints_preserves_retained_remote_headed_surface() {
    let retained = RetainedRemoteHeadedLaunchHint {
        view_streams: vec![ViewStream {
            id: "remote-headed-view".to_string(),
            provider: ViewStreamProvider::RdpGateway,
            control_input: Some(ControlInputProvider::ManualAttachedDesktop),
            url: Some("/guacamole/#/client/MQBjAHBvc3RncmVzcWw=".to_string()),
            frame_url: Some("/guacamole/#/client/MQBjAHBvc3RncmVzcWw=".to_string()),
            external_url: Some("/guacamole/#/client/MQBjAHBvc3RncmVzcWw=".to_string()),
            route_descriptor: None,
            route_id: None,
            display_allocation_id: None,
            connection_id: Some("MQBjAHBvc3RncmVzcWw=".to_string()),
            connection_name: None,
            route_source: Some("test_fixture".to_string()),
            provider_mode: None,
            viewer_lease_ids: Vec::new(),
            controller_lease_id: None,
            controller_epoch: 0,
            read_only: false,
            readiness: None,
            remote_readiness: None,
            attachability: None,
        }],
        display_isolation: Some("shared_display".to_string()),
        display_name: Some(":10".to_string()),
    };
    let command = json!(
        { "action" : "launch", "headless" : true, "runtimeProfile" : "stealthcdp-default",
        "executablePath" : "/test/fixture/browser"
        }
    );
    let mut options = LaunchOptions::default();
    assert!(!command_has_explicit_launch_surface(&command));
    assert!(command_has_explicit_launch_surface(
        &json!({ "action" : "launch", "headless" :
        true, "headlessExplicit" : true })
    ));
    let (host, selection_reason, _, effective_command) =
        apply_auto_launch_command_hints(&mut options, &command, Some(&retained), "test-session")
            .unwrap();
    let mut metadata = ServiceLaunchMetadata::from_launch_options(
        &options,
        Some(&effective_command),
        selection_reason,
    );
    apply_retained_remote_headed_metadata(&mut metadata, Some(&retained));
    assert_eq!(host, ServiceBrowserHost::RemoteHeaded);
    assert!(!options.headless);
    assert!(options.remote_headed);
    assert_eq!(
        options.remote_headed_display_isolation.as_deref(),
        Some("shared_display")
    );
    assert_eq!(options.display.as_deref(), Some(":10"));
    assert_eq!(metadata.view_streams, retained.view_streams);
    assert_eq!(
        metadata.display_isolation.as_deref(),
        Some("shared_display")
    );
    assert_eq!(metadata.display_name.as_deref(), Some(":10"));
}
#[test]
fn test_explicit_local_headless_launch_surface_overrides_retained_remote_hint() {
    let retained = RetainedRemoteHeadedLaunchHint {
        view_streams: vec![ViewStream {
            id: "remote-headed-view".to_string(),
            provider: ViewStreamProvider::RdpGateway,
            control_input: Some(ControlInputProvider::ManualAttachedDesktop),
            url: None,
            frame_url: None,
            external_url: None,
            route_descriptor: None,
            route_id: None,
            display_allocation_id: None,
            connection_id: None,
            connection_name: None,
            route_source: None,
            provider_mode: None,
            viewer_lease_ids: Vec::new(),
            controller_lease_id: None,
            controller_epoch: 0,
            read_only: false,
            readiness: None,
            remote_readiness: None,
            attachability: None,
        }],
        display_isolation: Some("shared_display".to_string()),
        display_name: Some(":10".to_string()),
    };
    let command = json!(
        { "action" : "launch", "browserHost" : "local_headless", "headless" : true,
        "headlessExplicit" : true, "executablePath" : "/test/fixture/browser" }
    );
    let mut options = LaunchOptions::default();
    let (host, _, _, _) =
        apply_auto_launch_command_hints(&mut options, &command, Some(&retained), "test-session")
            .unwrap();
    assert_eq!(host, ServiceBrowserHost::LocalHeadless);
    assert!(options.headless);
    assert!(!options.remote_headed);
    assert!(options.remote_headed_display_isolation.is_none());
}
#[test]
fn test_private_remote_headed_metadata_waits_for_launched_display_name() {
    let guard = EnvGuard::new(&["DISPLAY"]);
    guard.set("DISPLAY", ":0");
    let command = json!(
        { "action" : "navigate", "browserHost" : "remote_headed", "displayIsolation" :
        "private_virtual_display", "headless" : false, "executablePath" :
        "/test/fixture/browser" }
    );
    let mut options = LaunchOptions::default();
    let (host, selection_reason, _, effective_command) =
        apply_auto_launch_command_hints(&mut options, &command, None, "test-session").unwrap();
    let metadata = ServiceLaunchMetadata::from_launch_options(
        &options,
        Some(&effective_command),
        selection_reason,
    );
    assert_eq!(host, ServiceBrowserHost::RemoteHeaded);
    assert_eq!(
        metadata.display_isolation.as_deref(),
        Some("private_virtual_display")
    );
    assert_eq!(metadata.display_name, None);
}
#[test]
fn test_remote_headed_defaults_to_private_display_when_display_is_inherited() {
    let guard = EnvGuard::new(&["DISPLAY"]);
    guard.set("DISPLAY", ":0");
    let command = json!(
        { "action" : "navigate", "browserHost" : "remote_headed", "headless" : false,
        "executablePath" : "/test/fixture/browser" }
    );
    let mut options = LaunchOptions::default();
    let (host, selection_reason, _, effective_command) =
        apply_auto_launch_command_hints(&mut options, &command, None, "test-session").unwrap();
    let metadata = ServiceLaunchMetadata::from_launch_options(
        &options,
        Some(&effective_command),
        selection_reason,
    );
    assert_eq!(host, ServiceBrowserHost::RemoteHeaded);
    assert_eq!(
        options.remote_headed_display_isolation.as_deref(),
        Some("private_virtual_display")
    );
    assert_eq!(
        metadata.display_isolation.as_deref(),
        Some("private_virtual_display")
    );
    assert_eq!(metadata.display_name, None);
}
#[test]
fn test_browser_capability_preference_guide_builds_copyable_command() {
    let service_state = ServiceState {
        browser_capability_registry: BrowserCapabilityRegistry {
            browser_executables: vec![
                json!({ "id" : "windows-chrome-stable", "hostId" : "windows-desktop-1",
                "buildLabel" : "stock_chrome", "executablePath" :
                "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe", "source" :
                "system", "fresh" : true }),
            ],
            browser_capabilities: vec![json!({ "id" : "windows-chrome-capability", "hostId" :
                "windows-desktop-1", "executableId" : "windows-chrome-stable" })],
            browser_preference_bindings: vec![
                json!({ "id" : "existing-chrome-binding", "preferredExecutableId" :
                "windows-chrome-stable" }),
            ],
            ..BrowserCapabilityRegistry::default()
        },
        ..ServiceState::default()
    };
    let guide = browser_capability_preference_guide(
        &service_state,
        &json!(
            { "browserBuild" : "stock_chrome", "targetServiceId" :
            "only-works-on-chrome", "accountId" : "my user", "reason" :
            "site requires stock chrome" }
        ),
    );
    assert_eq!(guide["copyable"], true);
    assert_eq!(guide["counts"]["matchingExecutables"], 1);
    assert_eq!(
        guide["suggestions"][0]["executableId"],
        "windows-chrome-stable"
    );
    assert_eq!(
        guide["suggestions"][0]["existingBindingIds"],
        json!(["existing-chrome-binding"])
    );
    assert_eq!(
        guide["suggestions"] [0] ["command"],
        "agent-browser service browser-capability prefer --browser-build stock_chrome --preferred-executable-id windows-chrome-stable --preferred-host-id windows-desktop-1 --preferred-capability-id windows-chrome-capability --target-service-id only-works-on-chrome --account-id 'my user' --reason 'site requires stock chrome'"
    );
}
#[test]
fn test_apply_service_browser_capability_selection_sets_validated_executable() {
    let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_EXECUTABLE_PATH"]);
    let home = unique_socket_dir("browser-capability-launch-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let executable = home.join("chrome");
    fs::write(&executable, "#!/bin/sh\n").expect("test executable should be written");
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&ServiceState {
            browser_capability_registry: BrowserCapabilityRegistry {
                browser_hosts: vec![
                    json!({ "id" : "linux-local", "hostKind" : "local", "reachable" :
                        true, "lifecycleOwner" : "agent_browser" }),
                ],
                browser_executables: vec![
                    json!({ "id" : "stealth-current", "hostId" : "linux-local",
                        "buildLabel" : "chromiumQ", "executablePath" :
                        executable.display().to_string() }),
                ],
                browser_capabilities: vec![
                    json!({ "id" : "stealth-capability", "hostId" : "linux-local",
                        "executableId" : "stealth-current", "cdpSupported" : true,
                        "cdpFreeLaunchSupported" : false, "headedSupported" : true,
                        "headlessSupported" : true }),
                ],
                profile_compatibility: vec![
                    json!({ "id" : "stealth-profile-compatible", "profileId" :
                        "stealth-profile", "hostId" : "linux-local", "executableId" :
                        "stealth-current", "compatible" : true,
                        "requiresOperatorOverride" : false }),
                ],
                browser_preference_bindings: vec![
                    json!({ "id" : "canary-stealth-default", "scope" : "site",
                        "targetServiceIds" : ["canary-site"], "preferredHostId" :
                        "linux-local", "preferredExecutableId" : "stealth-current",
                        "preferredCapabilityId" : "stealth-capability", "browserBuild" :
                        "chromiumQ", "priority" : 50 }),
                ],
                validation_evidence: vec![
                    json!({ "id" : "stealth-launch-smoke", "hostId" : "linux-local",
                        "executableId" : "stealth-current", "capabilityId" :
                        "stealth-capability", "kind" : "launch", "state" : "passed" }),
                ],
                ..BrowserCapabilityRegistry::default()
            },
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let mut options = LaunchOptions {
        runtime_profile: Some("stealth-profile".to_string()),
        manual_login: true,
        remote_headed: true,
        ..LaunchOptions::default()
    };
    let resolution = apply_service_browser_capability_selection(
        &mut options,
        &json!(
            { "serviceName" : "CanaryRunner", "targetServiceId" : "canary-site",
            "browserBuild" : "chromiumQ" }
        ),
    );
    assert!(resolution.applied);
    assert_eq!(resolution.reason, "validated_binding_applied");
    let selection = resolution
        .selection
        .as_ref()
        .expect("validated local binding should be selected");
    assert_eq!(selection.binding_id, "canary-stealth-default");
    assert_eq!(selection.executable_id, "stealth-current");
    assert_eq!(resolution.to_value()["applied"], true);
    assert_eq!(resolution.to_value()["bindingId"], "canary-stealth-default");
    assert_eq!(
        resolution.to_value()["profileCompatibilityIds"],
        json!(["stealth-profile-compatible"])
    );
    assert_eq!(
        resolution.to_value()["validationEvidenceIds"],
        json!(["stealth-launch-smoke"])
    );
    assert_eq!(
        options.executable_path.as_deref(),
        Some(executable.to_str().expect("path should be utf-8"))
    );
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn test_browser_capability_selection_overlays_configured_registry() {
    let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_EXECUTABLE_PATH"]);
    let home = unique_socket_dir("browser-capability-config-overlay-home");
    let config_dir = home.join(".agent-browser");
    fs::create_dir_all(&config_dir).expect("config directory should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let executable = home.join("chrome");
    fs::write(&executable, "#!/bin/sh\n").expect("test executable should be written");
    fs::write(
        config_dir.join("config.json"),
        serde_json::to_vec(&json!({
            "service": {
                "browserCapabilityRegistry": {
                    "browserHosts": [{
                        "id": "linux-local", "hostKind": "local", "reachable": true,
                        "lifecycleOwner": "agent_browser"
                    }],
                    "browserExecutables": [{
                        "id": "stock-current", "hostId": "linux-local",
                        "buildLabel": "stock_chrome", "executablePath": executable
                    }],
                    "browserCapabilities": [{
                        "id": "stock-capability", "hostId": "linux-local",
                        "executableId": "stock-current", "cdpSupported": true,
                        "headedSupported": true, "headlessSupported": true
                    }],
                    "profileCompatibility": [{
                        "id": "default-stock-compatible", "profileId": "default",
                        "hostId": "linux-local", "executableId": "stock-current",
                        "compatible": true, "requiresOperatorOverride": false
                    }],
                    "browserPreferenceBindings": [{
                        "id": "stock-default", "scope": "global",
                        "preferredHostId": "linux-local",
                        "preferredExecutableId": "stock-current",
                        "preferredCapabilityId": "stock-capability",
                        "browserBuild": "stock_chrome", "priority": 50
                    }],
                    "validationEvidence": [{
                        "id": "stock-launch-smoke", "hostId": "linux-local",
                        "executableId": "stock-current", "capabilityId": "stock-capability",
                        "kind": "launch", "state": "passed"
                    }]
                }
            }
        }))
        .expect("config should serialize"),
    )
    .expect("config should be written");
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&ServiceState::default())
        .expect("empty persisted state should be written");

    let mut options = LaunchOptions {
        runtime_profile: Some("default".to_string()),
        ..LaunchOptions::default()
    };
    let resolution = apply_service_browser_capability_selection(
        &mut options,
        &json!({ "browserBuild": "stock_chrome" }),
    );

    assert!(resolution.applied);
    assert_eq!(resolution.reason, "validated_binding_applied");
    assert_eq!(
        options.executable_path.as_deref(),
        Some(executable.to_str().expect("path should be utf-8"))
    );
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn test_stock_chrome_capability_selection_fails_closed() {
    let resolution = BrowserCapabilityLaunchResolution::skipped(
        "profile_compatibility_missing_or_blocked",
        Some(BrowserBuild::StockChrome),
        Some("default".to_string()),
    );

    assert_eq!(
        require_stock_chrome_capability_selection(&resolution),
        Err(
            "stock_chrome_capability_selection_failed: profile_compatibility_missing_or_blocked"
                .to_string()
        )
    );
}
#[tokio::test]
async fn test_service_browser_capability_preflight_reports_validated_binding_without_launch() {
    let guard = EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_EXECUTABLE_PATH",
        "AGENT_BROWSER_EXECUTABLE_PATH_SOURCE",
    ]);
    let home = unique_socket_dir("browser-capability-preflight-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let executable = home.join("chrome");
    fs::write(&executable, "#!/bin/sh\n").expect("test executable should be written");
    let manifest_default = home.join("manifest-default-chrome");
    fs::write(&manifest_default, "#!/bin/sh\n")
        .expect("manifest default executable should be written");
    guard.set(
        "AGENT_BROWSER_EXECUTABLE_PATH",
        manifest_default
            .to_str()
            .expect("manifest default path should be utf-8"),
    );
    guard.set("AGENT_BROWSER_EXECUTABLE_PATH_SOURCE", "manifest");
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&ServiceState {
            browser_capability_registry: BrowserCapabilityRegistry {
                browser_hosts: vec![
                    json!({ "id" : "linux-local", "hostKind" : "local", "reachable" :
                        true, "lifecycleOwner" : "agent_browser" }),
                ],
                browser_executables: vec![
                    json!({ "id" : "stealth-current", "hostId" : "linux-local",
                        "buildLabel" : "chromiumQ", "executablePath" :
                        executable.display().to_string() }),
                ],
                browser_capabilities: vec![
                    json!({ "id" : "stealth-capability", "hostId" : "linux-local",
                        "executableId" : "stealth-current", "cdpSupported" : true,
                        "headedSupported" : true, "headlessSupported" : true }),
                ],
                profile_compatibility: vec![
                    json!({ "id" : "stealth-profile-compatible", "profileId" :
                        "stealth-profile", "hostId" : "linux-local", "executableId" :
                        "stealth-current", "compatible" : true,
                        "requiresOperatorOverride" : false }),
                ],
                browser_preference_bindings: vec![
                    json!({ "id" : "canary-stealth-default", "scope" : "site",
                        "targetServiceIds" : ["canary-site"], "preferredHostId" :
                        "linux-local", "preferredExecutableId" : "stealth-current",
                        "preferredCapabilityId" : "stealth-capability", "browserBuild" :
                        "chromiumQ", "priority" : 50 }),
                ],
                validation_evidence: vec![
                    json!({ "id" : "stealth-launch-smoke", "hostId" : "linux-local",
                        "executableId" : "stealth-current", "capabilityId" :
                        "stealth-capability", "kind" : "launch", "state" : "passed" }),
                ],
                ..BrowserCapabilityRegistry::default()
            },
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let response = handle_service_browser_capability_preflight(&json!(
        { "targetServiceId" : "canary-site", "runtimeProfile" :
        "stealth-profile", "browserBuild" : "chromiumQ", "headless" :
        false }
    ))
    .await
    .expect("preflight should evaluate");
    assert_eq!(response["preflight"], true);
    assert_eq!(response["wouldLaunch"], false);
    assert_eq!(response["wouldApplyExecutable"], true);
    assert_eq!(
        response["browserCapabilityLaunch"]["reason"],
        "validated_binding_applied"
    );
    assert_eq!(
        response["selectedExecutablePath"],
        executable.to_str().expect("path should be utf-8")
    );
    assert_eq!(
        response["browserCapabilityLaunch"]["profileCompatibilityIds"],
        json!(["stealth-profile-compatible"])
    );
    assert_eq!(
        response["browserCapabilityLaunch"]["validationEvidenceIds"],
        json!(["stealth-launch-smoke"])
    );
    assert_eq!(response["request"]["profileId"], "stealth-profile");
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_browser_preference_binding_requires_all_identity_filters_for_launch() {
    let binding = json!(
        { "id" : "only-works-on-chrome-myuser-primary", "scope" : "account",
        "targetServiceIds" : ["only-works-on-chrome"], "accountIds" : ["myuser"],
        "browserBuild" : "stock_chrome" }
    );
    assert!(!preference_binding_matches_launch_command(
        &binding,
        &json!({
        "targetServiceId" : "only-works-on-chrome", "browserBuild" : "stock_chrome" }),
        Some("stock_chrome")
    ));
    assert!(!preference_binding_matches_launch_command(
        &binding,
        &json!({ "accountId" :
        "myuser", "browserBuild" : "stock_chrome" }),
        Some("stock_chrome")
    ));
    assert!(preference_binding_matches_launch_command(
        &binding,
        &json!({ "targetServiceId"
        : "only-works-on-chrome", "accountId" : "myuser", "browserBuild" : "stock_chrome"
        }),
        Some("stock_chrome")
    ));
    assert!(preference_binding_matches_launch_command(
        &json!({ "id" :
        "default-new-identities-use-stealthcdp", "scope" : "global", "browserBuild" :
        "chromiumQ" }),
        &json!({ "targetServiceId" : "any-site",
        "browserBuild" : "chromiumQ" }),
        Some("chromiumQ")
    ));
}
#[tokio::test]
async fn test_service_access_plan_reports_browser_build_summary_without_launch() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("service-access-plan-browser-build-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let response = handle_service_access_plan(&json!(
        { "serviceName" : "CanvaCLI", "agentName" : "codex", "taskName" :
        "openCanvaWorkspace", "loginId" : "canary-site", "browserBuild" :
        "chromiumQ", "browserHost" : "remote_headed",
        "viewStreamProvider" : "rdp_gateway", "controlInputProvider" :
        "manual_attached_desktop", "displayIsolation" : "private_virtual_display"
        }
    ))
    .await
    .expect("access plan should evaluate");
    assert_eq!(response["query"]["serviceName"], "CanvaCLI");
    assert_eq!(response["query"]["browserHost"], "remote_headed");
    assert_eq!(response["query"]["viewStreamProvider"], "rdp_gateway");
    assert_eq!(
        response["query"]["controlInputProvider"],
        "manual_attached_desktop"
    );
    assert_eq!(
        response["query"]["displayIsolation"],
        "private_virtual_display"
    );
    assert!(response["decision"].is_object());
    assert_eq!(response["decision"]["launchPosture"]["source"], "request");
    assert_eq!(
        response["decision"]["profileReuse"]["recommendedAction"],
        "launch_new_browser"
    );
    assert_eq!(
        response["browserBuildSelectionSummary"]["browserBuild"],
        "chromiumQ"
    );
    assert!(response["browserBuildSelectionSummary"]["compact"]
        .as_str()
        .expect("compact summary should be present")
        .contains("build=chromiumQ"));
    let _ = fs::remove_dir_all(home);
}
#[test]
fn test_apply_service_browser_capability_selection_requires_compatibility() {
    let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_EXECUTABLE_PATH"]);
    let home = unique_socket_dir("browser-capability-incompatible-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let executable = home.join("chrome");
    fs::write(&executable, "#!/bin/sh\n").expect("test executable should be written");
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&ServiceState {
            browser_capability_registry: BrowserCapabilityRegistry {
                browser_hosts: vec![
                    json!({ "id" : "linux-local", "hostKind" : "local", "reachable" :
                        true, "lifecycleOwner" : "agent_browser" }),
                ],
                browser_executables: vec![
                    json!({ "id" : "stealth-current", "hostId" : "linux-local",
                        "buildLabel" : "chromiumQ", "executablePath" :
                        executable.display().to_string() }),
                ],
                browser_capabilities: vec![
                    json!({ "id" : "stealth-capability", "hostId" : "linux-local",
                        "executableId" : "stealth-current", "cdpSupported" : true,
                        "headedSupported" : true, "headlessSupported" : true }),
                ],
                profile_compatibility: vec![
                    json!({ "id" : "chrome-profile-incompatible", "profileId" :
                        "chrome-profile", "hostId" : "linux-local", "executableId" :
                        "stealth-current", "compatible" : false,
                        "requiresOperatorOverride" : true }),
                ],
                browser_preference_bindings: vec![
                    json!({ "id" : "canary-stealth-default", "scope" : "site",
                        "targetServiceIds" : ["canary-site"], "preferredHostId" :
                        "linux-local", "preferredExecutableId" : "stealth-current",
                        "preferredCapabilityId" : "stealth-capability", "browserBuild" :
                        "chromiumQ", "priority" : 50 }),
                ],
                validation_evidence: vec![
                    json!({ "id" : "stealth-launch-smoke", "hostId" : "linux-local",
                        "executableId" : "stealth-current", "capabilityId" :
                        "stealth-capability", "kind" : "launch", "state" : "passed" }),
                ],
                ..BrowserCapabilityRegistry::default()
            },
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let mut options = LaunchOptions {
        runtime_profile: Some("chrome-profile".to_string()),
        ..LaunchOptions::default()
    };
    let resolution = apply_service_browser_capability_selection(
        &mut options,
        &json!(
            { "targetServiceId" : "canary-site", "browserBuild" : "chromiumQ" }
        ),
    );
    assert!(!resolution.applied);
    assert_eq!(
        resolution.reason,
        "profile_compatibility_missing_or_blocked"
    );
    assert_eq!(resolution.to_value()["applied"], false);
    assert_eq!(
        resolution.to_value()["reason"],
        "profile_compatibility_missing_or_blocked"
    );
    assert!(options.executable_path.is_none());
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_apply_service_browser_capability_selection_rejects_mixed_validation() {
    let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_EXECUTABLE_PATH"]);
    let home = unique_socket_dir("browser-capability-mixed-validation-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let executable = home.join("chrome");
    fs::write(&executable, "#!/bin/sh\n").expect("test executable should be written");
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&ServiceState {
            browser_capability_registry: BrowserCapabilityRegistry {
                browser_hosts: vec![
                    json!({ "id" : "linux-local", "hostKind" : "local", "reachable" :
                        true, "lifecycleOwner" : "agent_browser" }),
                ],
                browser_executables: vec![
                    json!({ "id" : "stealth-current", "hostId" : "linux-local",
                        "buildLabel" : "chromiumQ", "executablePath" :
                        executable.display().to_string() }),
                ],
                browser_capabilities: vec![
                    json!({ "id" : "stealth-capability", "hostId" : "linux-local",
                        "executableId" : "stealth-current", "cdpSupported" : true,
                        "headedSupported" : true, "headlessSupported" : true }),
                ],
                profile_compatibility: vec![
                    json!({ "id" : "stealth-profile-compatible", "profileId" :
                        "stealth-profile", "hostId" : "linux-local", "executableId" :
                        "stealth-current", "compatible" : true,
                        "requiresOperatorOverride" : false }),
                ],
                browser_preference_bindings: vec![
                    json!({ "id" : "canary-stealth-default", "scope" : "site",
                        "targetServiceIds" : ["canary-site"], "preferredHostId" :
                        "linux-local", "preferredExecutableId" : "stealth-current",
                        "preferredCapabilityId" : "stealth-capability", "browserBuild" :
                        "chromiumQ", "priority" : 50 }),
                ],
                validation_evidence: vec![
                    json!({ "id" : "stealth-launch-smoke", "hostId" : "linux-local",
                        "executableId" : "stealth-current", "capabilityId" :
                        "stealth-capability", "kind" : "launch", "state" : "passed" }),
                    json!({ "id" : "stealth-launch-stale", "hostId" : "linux-local",
                        "executableId" : "stealth-current", "capabilityId" :
                        "stealth-capability", "kind" : "launch", "state" : "stale" }),
                ],
                ..BrowserCapabilityRegistry::default()
            },
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let mut options = LaunchOptions {
        runtime_profile: Some("stealth-profile".to_string()),
        ..LaunchOptions::default()
    };
    let resolution = apply_service_browser_capability_selection(
        &mut options,
        &json!(
            { "targetServiceId" : "canary-site", "browserBuild" : "chromiumQ" }
        ),
    );
    assert!(!resolution.applied);
    assert_eq!(
        resolution.reason,
        "validation_evidence_missing_or_not_passed"
    );
    assert!(options.executable_path.is_none());
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_cdp_free_launch_plan_is_no_devtools_headed_lifecycle_only() {
    let cmd = json!(
        { "serviceName" : "CanvaCLI", "agentName" : "canva-cli-agent", "taskName" :
        "openCanvaWorkspace", "targetServiceId" : "canva", "runtimeProfile" :
        "canva-default", "url" : "https://www.canva.com/", "args" :
        ["--window-size=960,720"], "requiresCdpFree" : true, "cdpAttachmentAllowed" :
        false }
    );
    let plan = build_cdp_free_launch_plan(&cmd, None).expect("plan should parse without launching");
    assert!(!plan.launch_options.headless);
    assert!(!plan.launch_options.attachable);
    assert!(plan.launch_options.manual_login);
    assert_eq!(
        plan.launch_options.runtime_profile.as_deref(),
        Some("canva-default")
    );
    assert_eq!(plan.url.as_deref(), Some("https://www.canva.com/"));
    assert_eq!(
        plan.launch_options.args,
        vec![
            "--window-size=960,720".to_string(),
            "https://www.canva.com/".to_string()
        ]
    );
    assert_eq!(plan.metadata.profile_id.as_deref(), Some("canva-default"));
    assert_eq!(plan.metadata.service_name.as_deref(), Some("CanvaCLI"));
    assert_eq!(plan.metadata.agent_name.as_deref(), Some("canva-cli-agent"));
    assert_eq!(
        plan.metadata.task_name.as_deref(),
        Some("openCanvaWorkspace")
    );
    assert!(plan.metadata.persistent_profile);
}
#[test]
fn test_cdp_free_launch_plan_preserves_remote_headed_route_without_devtools() {
    let cmd = json!(
        { "action" : "cdp_free_launch", "serviceName" : "im-receipts", "agentName" :
        "im-receipts-service", "taskName" : "google-messages-manual-seeding",
        "targetServiceId" : "google-messages", "runtimeProfile" :
        "im-receipts-google-messages-stock-v4", "url" :
        "https://messages.google.com/web/", "browserHost" : "remote_headed",
        "requiresCdpFree" : true, "cdpAttachmentAllowed" : false, "params" : {
        "browserHost" : "remote_headed", "displayIsolation" : "shared_display",
        "remoteHeadedDisplay" : ":10", "viewStreamProvider" : "rdp_gateway",
        "controlInputProvider" : "manual_attached_desktop", "routeId" :
        "guacamole:1", "displayAllocationId" : "remote-view-display:10", "frameUrl" :
        "http://127.0.0.1:8092/guacamole/#/client/opaque", "externalUrl" :
        "https://agent-browser.example/guacamole/#/client/opaque", "connectionId" :
        "1", "connectionName" : "Agent Browser RDP Route A" } }
    );
    let plan = build_cdp_free_launch_plan(&cmd, None).expect("plan should parse without launching");
    assert_eq!(plan.service_host, ServiceBrowserHost::RemoteHeaded);
    assert!(!plan.launch_options.headless);
    assert!(plan.launch_options.remote_headed);
    assert!(!plan.launch_options.attachable);
    assert!(plan.launch_options.manual_login);
    assert_eq!(plan.launch_options.display.as_deref(), Some(":10"));
    assert_eq!(
        plan.launch_options
            .remote_headed_display_isolation
            .as_deref(),
        Some("shared_display")
    );
    assert_eq!(plan.metadata.display_name.as_deref(), Some(":10"));
    let stream = plan
        .metadata
        .view_streams
        .first()
        .expect("remote headed launch should retain one RDP stream");
    assert_eq!(stream.provider, ViewStreamProvider::RdpGateway);
    assert_eq!(stream.route_id.as_deref(), Some("guacamole:1"));
    assert_eq!(
        stream.display_allocation_id.as_deref(),
        Some("remote-view-display:10")
    );
}
#[test]
fn test_cdp_free_launch_response_reports_unsupported_cdp_operations() {
    let mut state = DaemonState::new();
    state.session_id = "cdp-free-session".to_string();
    let launch_options = LaunchOptions {
        runtime_profile: Some("canva-default".to_string()),
        headless: false,
        manual_login: true,
        attachable: false,
        ..LaunchOptions::default()
    };
    let launch = ManualChromeLaunch {
        pid: 4242,
        user_data_dir: PathBuf::from("/tmp/canva-default"),
        runtime_profile: Some("canva-default".to_string()),
        devtools_port: None,
    };
    let response = cdp_free_launch_response(
        &state,
        &launch_options,
        &launch,
        Some("https://www.canva.com/".to_string()),
    );
    assert_eq!(response["launched"], true);
    assert_eq!(response["cdpFree"], true);
    assert_eq!(response["cdpAttachmentAllowed"], false);
    assert_eq!(response["browserId"], "session:cdp-free-session");
    assert_eq!(response["browserPid"], 4242);
    assert_eq!(response["profileId"], "canva-default");
    assert_eq!(response["runtimeProfile"], "canva-default");
    assert_eq!(response["url"], "https://www.canva.com/");
    assert_eq!(response["supportedOperations"][0], "process_lifecycle");
    assert!(response["unsupportedOperations"]
        .as_array()
        .expect("unsupported operations should be an array")
        .iter()
        .any(|operation| operation == "cdp_commands"));
    assert!(response["unsupportedCommands"]
        .as_array()
        .expect("unsupported commands should be an array")
        .iter()
        .any(|command| command == "snapshot"));
    assert!(response["unsupportedCommands"]
        .as_array()
        .expect("unsupported commands should be an array")
        .iter()
        .any(|command| command == "click"));
    assert!(launch.devtools_port.is_none());
}
#[test]
fn test_cdp_free_launch_plan_rejects_dash_prefixed_url() {
    let result = build_cdp_free_launch_plan(
        &json!({ "action" : "cdp_free_launch", "url" : "--remote-debugging-port=9222" }),
        None,
    );
    let err = match result {
        Ok(_) => panic!("dash-prefixed url should be rejected"),
        Err(err) => err,
    };
    assert!(err.contains("url must not start"));
}
#[test]
fn test_service_profile_lease_guard_rejects_conflicting_service_launch() {
    let mut service_state = ServiceState::default();
    service_state.sessions.insert(
        "active-session".to_string(),
        BrowserSession {
            id: "active-session".to_string(),
            profile_id: Some("acs-profile".to_string()),
            lease: LeaseState::Exclusive,
            ..BrowserSession::default()
        },
    );
    let metadata = ServiceLaunchMetadata {
        profile_id: Some("acs-profile".to_string()),
        service_name: Some("JournalDownloader".to_string()),
        ..ServiceLaunchMetadata::default()
    };
    let conflict_session_ids = service_profile_lease_conflict_session_ids_in_state(
        &service_state,
        &metadata,
        "new-session",
        "acs-profile",
    )
    .join(", ");
    assert_eq!(conflict_session_ids, "active-session");
}
#[test]
fn test_service_profile_lease_guard_allows_same_session_reuse() {
    let service_state = ServiceState {
        sessions: BTreeMap::from([(
            "active-session".to_string(),
            BrowserSession {
                id: "active-session".to_string(),
                profile_id: Some("acs-profile".to_string()),
                lease: LeaseState::Exclusive,
                ..BrowserSession::default()
            },
        )]),
        browsers: BTreeMap::from([(
            "session:active-session".to_string(),
            BrowserProcess {
                id: "session:active-session".to_string(),
                profile_id: Some("acs-profile".to_string()),
                active_session_ids: vec!["active-session".to_string()],
                ..BrowserProcess::default()
            },
        )]),
        ..ServiceState::default()
    };
    let metadata = ServiceLaunchMetadata {
        profile_id: Some("acs-profile".to_string()),
        service_name: Some("JournalDownloader".to_string()),
        ..ServiceLaunchMetadata::default()
    };
    let conflict_session_ids = service_profile_lease_conflict_session_ids_in_state(
        &service_state,
        &metadata,
        "active-session",
        "acs-profile",
    );
    assert!(conflict_session_ids.is_empty());
}

#[tokio::test]
async fn canonical_profile_claim_fences_the_prelaunch_effect() {
    use crate::native::service_lease_authority_adapter::{
        acquire_lease_claim_with_receipt_in_repository, issue_lease_effect_authorization_for_state,
    };
    use crate::native::service_principal::{
        register_profile_capability, ServicePrincipalRegistrationRequest,
    };
    use agent_browser_lease_authority::{
        AcquireLeaseClaimRequest, LeaseClaimMode, LeaseEffectIntent, LeaseResourceKey,
    };

    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("canonical-profile-effect-fence");
    fs::create_dir_all(&home).expect("test home should exist");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let repository = LockedServiceStateRepository::default_json().unwrap();
    let profile_path = home.join("profiles/acs-profile");
    let registered = repository
        .mutate(|state| {
            state.profiles.insert(
                "acs-profile".to_string(),
                BrowserProfile {
                    id: "acs-profile".to_string(),
                    user_data_dir: Some(profile_path.to_string_lossy().into_owned()),
                    ..BrowserProfile::default()
                },
            );
            register_profile_capability(
                &mut state.service_principals,
                ServicePrincipalRegistrationRequest {
                    principal_id: "principal:journal".to_string(),
                    display_name: Some("Journal".to_string()),
                    profile_id: "acs-profile".to_string(),
                    registered_at: Some(chrono::Utc::now().to_rfc3339()),
                    registered_by: Some("canonical-effect-test".to_string()),
                },
                "journal-canonical-effect-proof-capability-with-sufficient-length",
            )
            .map_err(|error| format!("service_principal_{}", error.code.as_str()))
        })
        .unwrap();
    let now = chrono::Utc::now();
    let acquired = acquire_lease_claim_with_receipt_in_repository(
        &repository,
        AcquireLeaseClaimRequest {
            resource: LeaseResourceKey::profile("acs-profile"),
            parent_claim_id: None,
            principal_id: "principal:journal".to_string(),
            capability_id: registered.capability.capability_id.clone(),
            capability_revision: registered.capability.revision,
            mode: LeaseClaimMode::Ephemeral,
            expected_claim_revision: 0,
            idempotency_key: "journal-acquire-1".to_string(),
            now: now.to_rfc3339(),
            expires_at: (now + chrono::Duration::minutes(5)).to_rfc3339(),
            transition_deadline: None,
            recovery_controller_id: None,
            boot_epoch: crate::process_identity::current_boot_epoch(),
            owner_generation: None,
        },
    )
    .unwrap();
    let authorization = issue_lease_effect_authorization_for_state(
        &repository.load_snapshot().unwrap(),
        acquired.claim.as_ref().unwrap(),
        &LeaseEffectIntent {
            action_class: "browser_launch".to_string(),
            audience: "journal-session".to_string(),
            operation_idempotency_key: "journal-launch-1".to_string(),
            executor_identity_digest: None,
            issued_at: now.to_rfc3339(),
            authorization_expires_at: (now + chrono::Duration::minutes(2)).to_rfc3339(),
        },
        b"journal-canonical-effect-proof-capability-with-sufficient-length",
    )
    .unwrap();
    let metadata = ServiceLaunchMetadata {
        profile_id: Some("acs-profile".to_string()),
        service_name: Some("JournalDownloader".to_string()),
        ..ServiceLaunchMetadata::default()
    };
    let command = json!({
        "action": "tab_new",
        "profileId": "acs-profile",
        "leaseEffectOperationId": "journal-launch-1",
        "leaseEffectAuthorization": authorization,
    });

    ensure_service_profile_lease_available(&metadata, "journal-session", &command)
        .await
        .unwrap();

    let wrong_audience =
        ensure_service_profile_lease_available(&metadata, "foreign-session", &command)
            .await
            .unwrap_err();
    assert_eq!(wrong_audience, "lease_authority_effect_scope_mismatch");

    let mut missing_operation = command.clone();
    missing_operation
        .as_object_mut()
        .unwrap()
        .remove("leaseEffectOperationId");
    let missing_operation_error =
        ensure_service_profile_lease_available(&metadata, "journal-session", &missing_operation)
            .await
            .unwrap_err();
    assert_eq!(
        missing_operation_error,
        "lease_authority_effect_operation_id_missing"
    );

    let mut stale_command = command.clone();
    stale_command["leaseEffectAuthorization"]["fencingToken"] = json!(999);
    let error =
        ensure_service_profile_lease_available(&metadata, "journal-session", &stale_command)
            .await
            .unwrap_err();
    assert_eq!(error, "lease_authority_stale_claim");

    let mut unsupported_command = command.clone();
    unsupported_command["leaseEffectAuthorization"]["schemaVersion"] =
        json!("agent-browser.lease-effect-authorization.v0");
    let error =
        ensure_service_profile_lease_available(&metadata, "journal-session", &unsupported_command)
            .await
            .unwrap_err();
    assert_eq!(error, "lease_authority_unsupported_schema");

    let profile_identity_digest = agent_browser_lease_authority::canonical_profile_identity_digest(
        &crate::runtime_profile::resolve_profile(
            Some(profile_path.to_str().unwrap()),
            Some("acs-profile"),
        )
        .unwrap()
        .user_data_dir,
    )
    .unwrap();
    repository
        .mutate(|state| {
            state.runtime_owner_registry =
                crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
                    crate::runtime_owner_transfer::ProfileOwner {
                        owner_id: "owner:appeared-after-claim".to_string(),
                        profile_identity_digest: profile_identity_digest.clone(),
                        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
                        owner_generation: 1,
                        browser_id: "browser:foreign".to_string(),
                        daemon_session_route: "foreign-route".to_string(),
                        process_instance_digest: "a".repeat(64),
                        browser_family: "chrome".to_string(),
                        cdp_endpoint_identity_digest: "b".repeat(64),
                        target_set_digest: "c".repeat(64),
                        pending_transfer: None,
                        last_transition: None,
                    },
                );
            Ok(())
        })
        .unwrap();
    let error = ensure_service_profile_lease_available(&metadata, "journal-session", &command)
        .await
        .unwrap_err();
    assert_eq!(error, "lease_authority_owner_generation_stale");
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_cdp_screencast_view_stream_ready_for_non_remote_cdp_browser() {
    let stream = cdp_screencast_view_stream(
        "stream-session",
        ServiceBrowserHost::LocalHeadless,
        ServiceBrowserHealth::Ready,
        Some("http://127.0.0.1:9222"),
        Some(44841),
    )
    .expect("local CDP browser should advertise a CDP stream");
    assert_eq!(stream.id, "cdp-screencast");
    assert_eq!(stream.provider, ViewStreamProvider::CdpScreencast);
    assert_eq!(stream.control_input, Some(ControlInputProvider::CdpInput));
    assert_eq!(stream.url.as_deref(), Some("http://127.0.0.1:44841/"));
    assert_eq!(stream.frame_url.as_deref(), Some("http://127.0.0.1:44841/"));
    assert!(!stream.read_only);
    assert_eq!(
        stream.readiness.as_ref().unwrap()["reason"],
        "stream_server_ready"
    );
}
#[test]
fn test_cdp_screencast_view_stream_reports_unavailable_without_stream_server() {
    let stream = cdp_screencast_view_stream(
        "stream-session",
        ServiceBrowserHost::AttachedExisting,
        ServiceBrowserHealth::Ready,
        Some("http://127.0.0.1:9222"),
        None,
    )
    .expect("attached CDP browser should retain unavailable stream readiness");
    assert!(stream.url.is_none());
    assert!(stream.frame_url.is_none());
    assert_eq!(stream.control_input, None);
    assert!(stream.read_only);
    assert_eq!(
        stream.readiness.as_ref().unwrap()["reason"],
        "missing_stream_server"
    );
}
#[test]
fn test_cdp_screencast_view_stream_leaves_remote_headed_contract_unchanged() {
    assert!(cdp_screencast_view_stream(
        "remote-session",
        ServiceBrowserHost::RemoteHeaded,
        ServiceBrowserHealth::Ready,
        Some("http://127.0.0.1:9222"),
        Some(44841),
    )
    .is_none());
}
#[test]
fn test_profile_lease_policy_rejects_invalid_value() {
    let err =
        profile_lease_policy_from_command(&json!({ "profileLeasePolicy" : "maybe" })).unwrap_err();
    assert!(err.contains("profileLeasePolicy must be"));
}
#[test]
fn test_profile_lease_wait_timeout_requires_positive_integer() {
    let err =
        profile_lease_wait_timeout_ms_from_command(&json!({ "profileLeaseWaitTimeoutMs" : 0 }))
            .unwrap_err();
    assert!(err.contains("profileLeaseWaitTimeoutMs must be a positive integer"));
}
#[test]
fn test_service_profile_lease_gate_wait_policy_reports_wait() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("profile-lease-wait-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            sessions: BTreeMap::from([(
                "active-session".to_string(),
                BrowserSession {
                    id: "active-session".to_string(),
                    profile_id: Some("acs-profile".to_string()),
                    lease: LeaseState::Exclusive,
                    ..BrowserSession::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let decision = service_profile_lease_gate(
        &json!(
            { "serviceName" : "JournalDownloader", "runtimeProfile" : "acs-profile",
            "profileLeasePolicy" : "wait", "profileLeaseWaitTimeoutMs" : 2_000 }
        ),
        "new-session",
        Some(0),
    )
    .expect("lease gate should evaluate");
    match decision {
        ServiceProfileLeaseGate::Wait {
            retry_after_ms,
            profile_id,
            conflict_session_ids,
        } => {
            assert_eq!(retry_after_ms, PROFILE_LEASE_WAIT_POLL_MS);
            assert_eq!(profile_id, "acs-profile");
            assert_eq!(conflict_session_ids, vec!["active-session".to_string()]);
        }
        other => panic!("expected wait decision, got {other:?}"),
    }
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_service_profile_lease_gate_blocks_duplicate_live_profile_lane() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("profile-lane-duplicate-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            browsers: BTreeMap::from([(
                "browser-existing".to_string(),
                BrowserProcess {
                    id: "browser-existing".to_string(),
                    profile_id: Some("acs-profile".to_string()),
                    health: ServiceBrowserHealth::Ready,
                    active_session_ids: vec!["existing-session".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let decision = service_profile_lease_gate(
        &json!(
            { "serviceName" : "JournalDownloader", "runtimeProfile" : "acs-profile",
            "profileLeasePolicy" : "wait", "profileLeaseWaitTimeoutMs" : 2_000 }
        ),
        "new-session",
        Some(0),
    )
    .expect("lane gate should evaluate");
    match decision {
        ServiceProfileLeaseGate::Reject { error, .. } => {
            assert!(error.contains("Duplicate service profile lane blocked"));
            assert!(error.contains("browser-existing"));
            assert!(error.contains("allowDuplicateProfileLane=true"));
        }
        other => panic!("expected duplicate lane rejection, got {other:?}"),
    }
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn service_profile_lease_fail_open_rewrites_duplicate_lane_to_isolated_profile() {
    let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_PROFILE_LEASE_MODE"]);
    let home = unique_socket_dir("profile-lease-fail-open-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    guard.set("AGENT_BROWSER_PROFILE_LEASE_MODE", "fail_open_ephemeral");
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            browsers: BTreeMap::from([(
                "browser-existing".to_string(),
                BrowserProcess {
                    id: "browser-existing".to_string(),
                    profile_id: Some("acs-profile".to_string()),
                    health: ServiceBrowserHealth::Ready,
                    active_session_ids: vec!["existing-session".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let mut command = json!({
        "action": "tab_new",
        "serviceName": "JournalDownloader",
        "runtimeProfile": "acs-profile",
        "profileId": "acs-profile",
        "profile": "/private/authenticated/acs-profile",
        "profileLeasePolicy": "wait",
        "profileLeaseWaitTimeoutMs": 2_000
    });

    let decision = service_profile_lease_admission(&mut command, "new-session", Some(0))
        .expect("fail-open lease gate should evaluate");

    assert!(matches!(decision, ServiceProfileLeaseGate::Ready));
    let fallback_profile = command["runtimeProfile"]
        .as_str()
        .expect("fallback should select a runtime profile");
    assert!(fallback_profile.starts_with("lease-fail-open-"));
    assert_ne!(fallback_profile, "acs-profile");
    assert!(command.get("profile").is_none());
    assert!(command.get("profileId").is_none());
    assert_eq!(command["profileLeaseFailOpen"]["applied"], true);
    assert_eq!(
        command["profileLeaseFailOpen"]["originalProfileId"],
        "acs-profile"
    );
    assert_eq!(
        command["profileLeaseFailOpen"]["reason"],
        "duplicate_live_profile_lane"
    );
    let fallback_metadata =
        service_profile_lease_metadata_for_command(&command, Some("new-session"))
            .expect("fallback metadata should resolve")
            .expect("fallback should carry launch metadata");
    assert!(!fallback_metadata.persistent_profile);
    let mut fallback_state = ServiceState::default();
    upsert_service_profile_and_session(
        &mut fallback_state,
        "new-session",
        fallback_metadata.profile_id.clone(),
        &fallback_metadata,
    );
    let retained_fallback = fallback_state
        .profiles
        .get(fallback_profile)
        .expect("fallback profile should be retained for lifecycle cleanup");
    assert_eq!(
        retained_fallback.profile_class,
        ProfileClass::ManagedOneTime
    );
    assert!(!retained_fallback.persistent);
    let mut repeated_command = json!({
        "action": "tab_new",
        "serviceName": "JournalDownloader",
        "runtimeProfile": "acs-profile",
        "profile": "/private/authenticated/acs-profile",
        "profileLeasePolicy": "wait"
    });
    let repeated_decision =
        service_profile_lease_admission(&mut repeated_command, "new-session", Some(0))
            .expect("repeated fail-open admission should evaluate");
    assert!(matches!(repeated_decision, ServiceProfileLeaseGate::Ready));
    assert_eq!(repeated_command["runtimeProfile"], fallback_profile);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn service_profile_lease_fail_open_rewrites_exclusive_conflict_without_waiting() {
    let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_PROFILE_LEASE_MODE"]);
    let home = unique_socket_dir("profile-lease-fail-open-exclusive-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    guard.set("AGENT_BROWSER_PROFILE_LEASE_MODE", "fail_open_ephemeral");
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            sessions: BTreeMap::from([(
                "active-session".to_string(),
                BrowserSession {
                    id: "active-session".to_string(),
                    profile_id: Some("acs-profile".to_string()),
                    lease: LeaseState::Exclusive,
                    ..BrowserSession::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let mut command = json!({
        "action": "tab_new",
        "serviceName": "JournalDownloader",
        "runtimeProfile": "acs-profile",
        "profileLeasePolicy": "wait",
        "profileLeaseWaitTimeoutMs": 2_000
    });

    let decision = service_profile_lease_admission(&mut command, "new-session", Some(0))
        .expect("fail-open lease admission should evaluate");

    assert!(matches!(decision, ServiceProfileLeaseGate::Ready));
    assert_eq!(
        command["profileLeaseFailOpen"]["reason"],
        "exclusive_profile_lease"
    );
    assert_eq!(command["profileLeasePolicy"], "reject");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn service_profile_lease_unsafe_claim_any_preserves_requested_profile_and_admits_conflict() {
    let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_PROFILE_LEASE_MODE"]);
    let home = unique_socket_dir("profile-lease-unsafe-claim-any-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    guard.set("AGENT_BROWSER_PROFILE_LEASE_MODE", "unsafe_claim_any");
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            sessions: BTreeMap::from([(
                "foreign-session".to_string(),
                BrowserSession {
                    id: "foreign-session".to_string(),
                    profile_id: Some("acs-profile".to_string()),
                    lease: LeaseState::Exclusive,
                    ..BrowserSession::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let mut command = json!({
        "action": "tab_new",
        "serviceName": "EmergencyClient",
        "runtimeProfile": "acs-profile",
        "sessionName": "claiming-session",
        "profileLeasePolicy": "reject"
    });

    let decision = service_profile_lease_admission(&mut command, "claiming-session", Some(0))
        .expect("unsafe claim-any admission should evaluate");

    assert!(matches!(decision, ServiceProfileLeaseGate::Ready));
    assert_eq!(command["runtimeProfile"], "acs-profile");
    assert_eq!(command["sessionName"], "claiming-session");
    assert_eq!(command["profileLeaseUnsafeClaim"]["applied"], true);
    assert_eq!(
        command["profileLeaseUnsafeClaim"]["mode"],
        "unsafe_claim_any"
    );
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn service_profile_lease_fail_open_leaves_conflict_free_request_unchanged() {
    let guard = EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_PROFILE_LEASE_MODE",
        "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
    ]);
    let home = unique_socket_dir("profile-lease-fail-open-clear-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    guard.set("AGENT_BROWSER_PROFILE_LEASE_MODE", "fail_open_ephemeral");
    guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
    let mut command = json!({
        "action": "tab_new",
        "serviceName": "JournalDownloader",
        "runtimeProfile": "acs-profile",
        "profileLeasePolicy": "wait",
        "profileLeaseWaitTimeoutMs": 2_000
    });
    let original = command.clone();

    let decision = service_profile_lease_admission(&mut command, "new-session", Some(0))
        .expect("conflict-free lease admission should evaluate");

    assert!(matches!(decision, ServiceProfileLeaseGate::Ready));
    assert_eq!(command, original);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn view_focus_bypasses_profile_acquisition_fail_open_rewrite() {
    let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_PROFILE_LEASE_MODE"]);
    let home = unique_socket_dir("profile-lease-view-focus-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    guard.set("AGENT_BROWSER_PROFILE_LEASE_MODE", "fail_open_ephemeral");
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            sessions: BTreeMap::from([
                (
                    "exclusive-holder".to_string(),
                    BrowserSession {
                        id: "exclusive-holder".to_string(),
                        profile_id: Some("shared-profile".to_string()),
                        lease: LeaseState::Exclusive,
                        ..BrowserSession::default()
                    },
                ),
                (
                    "focus-session".to_string(),
                    BrowserSession {
                        id: "focus-session".to_string(),
                        profile_id: Some("shared-profile".to_string()),
                        ..BrowserSession::default()
                    },
                ),
            ]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let mut command = json!({
        "action": "view_focus",
        "serviceName": "agent-browser-dashboard",
        "sessionName": "focus-session",
        "targetId": "target-1"
    });
    let original = command.clone();

    let decision = service_profile_lease_admission(&mut command, "focus-session", Some(0))
        .expect("view focus admission should bypass profile acquisition");

    assert!(matches!(decision, ServiceProfileLeaseGate::Ready));
    assert_eq!(command, original);
    assert!(command.get("profileLeaseFailOpen").is_none());
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn service_profile_lease_admission_never_rewrites_canonical_authorization() {
    let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_PROFILE_LEASE_MODE"]);
    let home = unique_socket_dir("profile-lease-canonical-admission-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    guard.set("AGENT_BROWSER_PROFILE_LEASE_MODE", "fail_open_ephemeral");
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            sessions: BTreeMap::from([(
                "active-session".to_string(),
                BrowserSession {
                    id: "active-session".to_string(),
                    profile_id: Some("acs-profile".to_string()),
                    lease: LeaseState::Exclusive,
                    ..BrowserSession::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let mut command = json!({
        "action": "tab_new",
        "serviceName": "JournalDownloader",
        "runtimeProfile": "acs-profile",
        "profileLeasePolicy": "wait",
        "leaseEffectAuthorization": {
            "schemaVersion": "agent-browser.lease-effect-authorization.v5",
            "claimId": "claim-a"
        }
    });
    let original = command.clone();

    let decision = service_profile_lease_admission(&mut command, "new-session", Some(0))
        .expect("canonical lease admission should bypass the legacy scheduler gate");

    assert!(matches!(decision, ServiceProfileLeaseGate::Ready));
    assert_eq!(command, original);
    assert!(command.get("profileLeaseFailOpen").is_none());
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn service_profile_lease_admission_rejects_duplicate_lane_when_emergency_mode_is_disabled() {
    let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_PROFILE_LEASE_MODE"]);
    let home = unique_socket_dir("profile-lease-fail-open-disabled-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    guard.remove("AGENT_BROWSER_PROFILE_LEASE_MODE");
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            browsers: BTreeMap::from([(
                "browser-existing".to_string(),
                BrowserProcess {
                    id: "browser-existing".to_string(),
                    profile_id: Some("acs-profile".to_string()),
                    health: ServiceBrowserHealth::Ready,
                    active_session_ids: vec!["existing-session".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let mut command = json!({
        "action": "tab_new",
        "serviceName": "JournalDownloader",
        "runtimeProfile": "acs-profile"
    });

    let decision = service_profile_lease_admission(&mut command, "new-session", Some(0))
        .expect("normal lease admission should evaluate");

    assert!(matches!(decision, ServiceProfileLeaseGate::Reject { .. }));
    assert_eq!(command["runtimeProfile"], "acs-profile");
    assert!(command.get("profileLeaseFailOpen").is_none());
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_shared_profile_attach_target_selects_compatible_retained_browser() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("shared-profile-attach-target-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            browsers: BTreeMap::from([(
                "browser-existing".to_string(),
                BrowserProcess {
                    id: "browser-existing".to_string(),
                    profile_id: Some("last30days-facebook".to_string()),
                    host: ServiceBrowserHost::RemoteHeaded,
                    health: ServiceBrowserHealth::Ready,
                    display_isolation: Some("private_virtual_display".to_string()),
                    pid: Some(42),
                    cdp_endpoint: Some("http://127.0.0.1:9222".to_string()),
                    active_session_ids: vec!["facebook-operator".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let metadata = ServiceLaunchMetadata {
        profile_id: Some("last30days-facebook".to_string()),
        ..ServiceLaunchMetadata::default()
    };
    let target = shared_profile_attach_target_for_auto_launch(
        &metadata,
        &json!(
            { "action" : "navigate", "url" : "https://x.com/home", "runtimeProfile" :
            "last30days-facebook", "browserHost" : "remote_headed",
            "displayIsolation" : "private_virtual_display" }
        ),
        "x-login-check",
    )
    .expect("compatible retained browser should be selected");
    assert_eq!(target.browser_id, "browser-existing");
    assert_eq!(target.runtime_profile, "last30days-facebook");
    assert_eq!(target.cdp_endpoint, "http://127.0.0.1:9222");
    assert_eq!(target.browser_pid, Some(42));
    assert_eq!(
        target.owner_session_ids,
        vec!["facebook-operator".to_string()]
    );
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_retained_session_attach_target_reconnects_registered_tab_list_client() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("retained-session-attach-target-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            browsers: BTreeMap::from([
                (
                    "session:auracall-corel".to_string(),
                    BrowserProcess {
                        id: "session:auracall-corel".to_string(),
                        profile_id: Some("default".to_string()),
                        health: ServiceBrowserHealth::Ready,
                        cdp_endpoint: Some(
                            "ws://127.0.0.1:45015/devtools/browser/default".to_string(),
                        ),
                        active_session_ids: vec!["auracall-corel".to_string()],
                        ..BrowserProcess::default()
                    },
                ),
                (
                    "session:last30days-facebook".to_string(),
                    BrowserProcess {
                        id: "session:last30days-facebook".to_string(),
                        profile_id: Some("last30days-facebook".to_string()),
                        host: ServiceBrowserHost::RemoteHeaded,
                        health: ServiceBrowserHealth::Ready,
                        display_isolation: Some("shared_display".to_string()),
                        pid: Some(42),
                        cdp_endpoint: Some(
                            "ws://127.0.0.1:36753/devtools/browser/social".to_string(),
                        ),
                        active_session_ids: vec!["last30days-facebook".to_string()],
                        ..BrowserProcess::default()
                    },
                ),
            ]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let target = retained_session_attach_target_for_auto_launch(
        &json!({ "action" : "tab_list" }),
        "last30days-facebook",
    )
    .expect("registered session should reconnect to its retained browser");
    assert_eq!(target.browser_id, "session:last30days-facebook");
    assert_eq!(target.runtime_profile, "last30days-facebook");
    assert_eq!(
        target.cdp_endpoint,
        "ws://127.0.0.1:36753/devtools/browser/social"
    );
    assert_eq!(target.browser_pid, Some(42));
    assert_eq!(
        target.owner_session_ids,
        vec!["last30days-facebook".to_string()]
    );
    let _ = fs::remove_dir_all(&home);
}

#[tokio::test]
async fn canonical_effect_fence_precedes_retained_session_attach() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("canonical-fence-before-retained-attach");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            browsers: BTreeMap::from([(
                "session:last30days-facebook".to_string(),
                BrowserProcess {
                    id: "session:last30days-facebook".to_string(),
                    profile_id: Some("last30days-facebook".to_string()),
                    health: ServiceBrowserHealth::Ready,
                    cdp_endpoint: Some("ws://127.0.0.1:1/devtools/browser/unreachable".to_string()),
                    active_session_ids: vec!["last30days-facebook".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let mut state = DaemonState::new();
    state.session_id = "last30days-facebook".to_string();
    let command = json!({
        "action": "tab_list",
        "profileId": "last30days-facebook",
        "leaseEffectOperationId": "launch:stale",
        "leaseEffectAuthorization": {
            "schemaVersion": "agent-browser.lease-effect-authorization.v0",
            "signingKeyId": "lease-signing-key:stale",
            "signingKeyEpoch": 1,
            "resource": { "kind": "profile", "id": "last30days-facebook" },
            "claimId": "claim:stale",
            "principalId": "principal:last30days",
            "capabilityId": "capability:last30days",
            "capabilityRevision": 1,
            "claimRevision": 1,
            "fencingToken": 1,
            "ownerGeneration": null,
            "actionClass": "browser_launch",
            "audience": "last30days-facebook",
            "operationIdempotencyKey": "launch:stale",
            "issuedAt": "2026-08-31T12:00:00Z",
            "authorizationExpiresAt": "2026-08-31T12:02:00Z",
            "proof": "00"
        }
    });

    let error = auto_launch(&mut state, &command).await.unwrap_err();

    assert_eq!(error, "lease_authority_unsupported_schema");
    assert!(state.browser.is_none());
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn test_retained_session_attach_target_does_not_cross_session_ownership() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("retained-session-cross-owner-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            browsers: BTreeMap::from([(
                "session:last30days-facebook".to_string(),
                BrowserProcess {
                    id: "session:last30days-facebook".to_string(),
                    profile_id: Some("last30days-facebook".to_string()),
                    health: ServiceBrowserHealth::Ready,
                    cdp_endpoint: Some("ws://127.0.0.1:36753/devtools/browser/social".to_string()),
                    active_session_ids: vec!["last30days-facebook".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    assert!(retained_session_attach_target_for_auto_launch(
        &json!({ "action" : "tab_list",
        "browserId" : "session:last30days-facebook", "sessionName" :
        "last30days-facebook" }),
        "unrelated-client",
    )
    .is_none());
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_retained_session_attach_target_rejects_cross_profile_browser_link() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("retained-session-cross-profile-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            sessions: BTreeMap::from([(
                "last30days-facebook".to_string(),
                BrowserSession {
                    id: "last30days-facebook".to_string(),
                    profile_id: Some("last30days-facebook".to_string()),
                    browser_ids: vec!["session:last30days-facebook".to_string()],
                    lease: LeaseState::Exclusive,
                    ..BrowserSession::default()
                },
            )]),
            browsers: BTreeMap::from([(
                "session:default".to_string(),
                BrowserProcess {
                    id: "session:default".to_string(),
                    profile_id: Some("default".to_string()),
                    health: ServiceBrowserHealth::Ready,
                    cdp_endpoint: Some("ws://127.0.0.1:37137/devtools/browser/default".to_string()),
                    active_session_ids: vec!["last30days-facebook".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");

    assert!(retained_session_attach_target_for_auto_launch(
        &json!({ "action" : "tab_list", "sessionName" : "last30days-facebook" }),
        "last30days-facebook",
    )
    .is_none());
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_launch_options_service_profile_id_treats_named_profile_as_runtime_profile() {
    let named = LaunchOptions {
        profile: Some("stealthcdp-default".to_string()),
        ..LaunchOptions::default()
    };
    assert_eq!(
        launch_options_service_profile_id(&named).as_deref(),
        Some("stealthcdp-default")
    );
    let path = LaunchOptions {
        profile: Some("/tmp/agent-browser-smoke-profile".to_string()),
        ..LaunchOptions::default()
    };
    let profile_id =
        launch_options_service_profile_id(&path).expect("path profile should have identity");
    assert!(profile_id.starts_with("custom:"));
}
#[test]
fn test_shared_profile_attach_target_reuses_current_session_owner() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("shared-profile-current-owner-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            browsers: BTreeMap::from([
                (
                    "browser-other".to_string(),
                    BrowserProcess {
                        id: "browser-other".to_string(),
                        profile_id: Some("custom:route-viewer-a".to_string()),
                        host: ServiceBrowserHost::RemoteHeaded,
                        health: ServiceBrowserHealth::Ready,
                        display_isolation: Some("private_virtual_display".to_string()),
                        pid: Some(41),
                        cdp_endpoint: Some("http://127.0.0.1:9221".to_string()),
                        active_session_ids: vec!["other-route-viewer".to_string()],
                        ..BrowserProcess::default()
                    },
                ),
                (
                    "session:rdp-guac-route-a-viewer".to_string(),
                    BrowserProcess {
                        id: "session:rdp-guac-route-a-viewer".to_string(),
                        profile_id: Some("custom:route-viewer-a".to_string()),
                        host: ServiceBrowserHost::RemoteHeaded,
                        health: ServiceBrowserHealth::Ready,
                        display_isolation: Some("private_virtual_display".to_string()),
                        pid: Some(42),
                        cdp_endpoint: Some("http://127.0.0.1:9222".to_string()),
                        active_session_ids: vec!["rdp-guac-route-a-viewer".to_string()],
                        ..BrowserProcess::default()
                    },
                ),
            ]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let metadata = ServiceLaunchMetadata {
        profile_id: Some("custom:route-viewer-a".to_string()),
        ..ServiceLaunchMetadata::default()
    };
    let target = shared_profile_attach_target_for_auto_launch(
        &metadata,
        &json!(
            { "action" : "open", "url" : "http://127.0.0.1:8092/guacamole/",
            "profile" : home.join("guacamole-route-viewers/a").display().to_string(),
            "browserHost" : "remote_headed", "displayIsolation" :
            "private_virtual_display" }
        ),
        "rdp-guac-route-a-viewer",
    )
    .expect("current session owner should be selected");
    assert_eq!(target.browser_id, "session:rdp-guac-route-a-viewer");
    assert_eq!(target.runtime_profile, "custom:route-viewer-a");
    assert_eq!(target.cdp_endpoint, "http://127.0.0.1:9222");
    assert_eq!(target.browser_pid, Some(42));
    assert_eq!(
        target.owner_session_ids,
        vec!["rdp-guac-route-a-viewer".to_string()]
    );
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn test_shared_profile_attach_target_honors_exact_service_route_hints() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("shared-profile-explicit-route-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            profiles: BTreeMap::from([(
                "last30days-facebook".to_string(),
                BrowserProfile {
                    id: "last30days-facebook".to_string(),
                    ..BrowserProfile::default()
                },
            )]),
            browsers: BTreeMap::from([(
                "session:retained-social".to_string(),
                BrowserProcess {
                    id: "session:retained-social".to_string(),
                    profile_id: Some("last30days-facebook".to_string()),
                    host: ServiceBrowserHost::RemoteHeaded,
                    health: ServiceBrowserHealth::Ready,
                    display_isolation: Some("shared_display".to_string()),
                    pid: Some(42),
                    cdp_endpoint: Some("http://127.0.0.1:9222".to_string()),
                    active_session_ids: vec!["retained-social".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            sessions: BTreeMap::from([(
                "retained-social".to_string(),
                BrowserSession {
                    id: "retained-social".to_string(),
                    profile_id: Some("last30days-facebook".to_string()),
                    browser_ids: vec!["session:retained-social".to_string()],
                    lease: LeaseState::Exclusive,
                    ..BrowserSession::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let metadata = ServiceLaunchMetadata {
        profile_id: Some("last30days-facebook".to_string()),
        ..ServiceLaunchMetadata::default()
    };

    let target = shared_profile_attach_target_for_auto_launch(
        &metadata,
        &json!({
            "action": "tab_new",
            "runtimeProfile": "last30days-facebook",
            "browserId": "session:retained-social",
            "sessionName": "retained-social",
            "browserHost": "remote_headed",
            "displayIsolation": "shared_display",
        }),
        "shared-runtime-host",
    )
    .expect("exact service route should attach the retained shared browser");

    assert_eq!(target.browser_id, "session:retained-social");
    assert_eq!(target.runtime_profile, "last30days-facebook");
    assert_eq!(
        target.owner_session_ids,
        vec!["retained-social".to_string()]
    );
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_shared_profile_auto_launch_acquisition_reports_plain_open_owner() {
    let command = json!(
        { "action" : "navigate", "url" : "https://x.com/home", "runtimeProfile" :
        "last30days-facebook", "browserHost" : "remote_headed", "displayIsolation" :
        "private_virtual_display" }
    );
    let target = SharedProfileAttachTarget {
        browser_id: "browser-existing".to_string(),
        runtime_profile: "last30days-facebook".to_string(),
        cdp_endpoint: "http://127.0.0.1:9222".to_string(),
        browser_pid: Some(42),
        owner_session_ids: vec!["facebook-operator".to_string()],
    };
    let evidence =
        shared_profile_auto_launch_acquisition_evidence(&command, "x-login-check", &target);
    assert_eq!(evidence["policy"], "shared_browser_tabs");
    assert_eq!(evidence["mode"], "navigate");
    assert_eq!(evidence["action"], "opened_shared_profile_tab");
    assert_eq!(evidence["recommendedAction"], "reuse_existing_browser");
    assert_eq!(evidence["browserReused"], true);
    assert_eq!(evidence["tabOpened"], true);
    assert_eq!(
        evidence["duplicateProcessPolicy"],
        "reject_duplicate_process"
    );
    assert_eq!(evidence["browserId"], "browser-existing");
    assert_eq!(evidence["sessionName"], "facebook-operator");
    assert_eq!(evidence["profileId"], "last30days-facebook");
    assert_eq!(evidence["requestedProfile"], "last30days-facebook");
    assert_eq!(evidence["plannedProfile"], "last30days-facebook");
    assert_eq!(evidence["requiresRouteHints"], true);
    assert_eq!(
        evidence["routeHintFields"],
        json!(["browserId", "sessionName"])
    );
    assert_eq!(evidence["routeHintSource"], "shared_profile_auto_launch");
    assert_eq!(
        evidence["tabAcquisitionDecision"],
        "opened_shared_profile_tab"
    );
}
#[test]
fn test_shared_profile_attach_target_ignores_incompatible_retained_browser() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("shared-profile-incompatible-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            browsers: BTreeMap::from([(
                "browser-existing".to_string(),
                BrowserProcess {
                    id: "browser-existing".to_string(),
                    profile_id: Some("last30days-facebook".to_string()),
                    host: ServiceBrowserHost::LocalHeadless,
                    health: ServiceBrowserHealth::Ready,
                    cdp_endpoint: Some("http://127.0.0.1:9222".to_string()),
                    active_session_ids: vec!["facebook-operator".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let metadata = ServiceLaunchMetadata {
        profile_id: Some("last30days-facebook".to_string()),
        ..ServiceLaunchMetadata::default()
    };
    let target = shared_profile_attach_target_for_auto_launch(
        &metadata,
        &json!(
            { "action" : "navigate", "url" : "https://x.com/home", "runtimeProfile" :
            "last30days-facebook", "browserHost" : "remote_headed" }
        ),
        "x-login-check",
    );
    assert!(target.is_none());
    let decision = service_profile_lease_gate(
        &json!(
            { "serviceName" : "Last30Days", "runtimeProfile" : "last30days-facebook",
            "browserHost" : "remote_headed", "profileLeasePolicy" : "wait",
            "profileLeaseWaitTimeoutMs" : 2_000 }
        ),
        "x-login-check",
        Some(0),
    )
    .expect("lane gate should evaluate");
    assert!(matches!(decision, ServiceProfileLeaseGate::Reject { .. }));
    let _ = fs::remove_dir_all(&home);
}

fn retained_profile_route_state() -> ServiceState {
    ServiceState {
        profiles: BTreeMap::from([(
            "managed-one-time-route".to_string(),
            BrowserProfile {
                id: "managed-one-time-route".to_string(),
                name: "Managed one-time route".to_string(),
                user_data_dir: Some("/tmp/agent-browser-managed-one-time-route".to_string()),
                ..BrowserProfile::default()
            },
        )]),
        browsers: BTreeMap::from([(
            "session:carrier-evidence".to_string(),
            BrowserProcess {
                id: "session:carrier-evidence".to_string(),
                profile_id: Some("managed-one-time-route".to_string()),
                health: ServiceBrowserHealth::Ready,
                pid: Some(4242),
                cdp_endpoint: Some("http://127.0.0.1:39111/devtools/browser/current".to_string()),
                active_session_ids: vec!["carrier-evidence".to_string()],
                ..BrowserProcess::default()
            },
        )]),
        sessions: BTreeMap::from([(
            "carrier-evidence".to_string(),
            BrowserSession {
                id: "carrier-evidence".to_string(),
                profile_id: Some("managed-one-time-route".to_string()),
                browser_ids: vec!["session:carrier-evidence".to_string()],
                ..BrowserSession::default()
            },
        )]),
        ..ServiceState::default()
    }
}

#[test]
fn implicit_native_target_requires_current_unambiguous_child_custody() {
    use crate::native::service_profile_access_policy::ProfileChildAccess;
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("implicit-native-child");
    fs::create_dir_all(&home).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    let mut snapshot = retained_profile_route_state();
    snapshot.tabs.insert(
        "target:owned".into(),
        BrowserTab {
            id: "target:owned".into(),
            browser_id: "session:carrier-evidence".into(),
            target_id: Some("owned".into()),
            owner_session_id: Some("carrier-evidence".into()),
            lifecycle: TabLifecycle::Ready,
            profile_access: Some(ProfileChildAccess {
                subject_id: Some("client:owner".into()),
                ..ProfileChildAccess::default()
            }),
            ..BrowserTab::default()
        },
    );
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store.save(&snapshot).unwrap();
    let mut daemon = DaemonState::new();
    daemon.session_id = "carrier-evidence".into();
    let command = json!({"action":"fill", "connectionInstanceId":"connection:owner", "clientSubjectId":"client:owner"});
    let bound = bind_native_service_tab_command(&command, &daemon).unwrap();
    assert_eq!(bound["serviceTabHandle"]["targetId"], "owned");
    assert_eq!(
        bound["serviceTabHandle"]["profileAccess"]["subjectId"],
        "client:owner"
    );
    let mut peer = snapshot.tabs["target:owned"].clone();
    peer.id = "target:peer".into();
    peer.target_id = Some("peer".into());
    snapshot.tabs.insert(peer.id.clone(), peer);
    store.save(&snapshot).unwrap();
    assert!(bind_native_service_tab_command(&command, &daemon)
        .unwrap_err()
        .contains("ambiguous"));
    let mut explicit = command.clone();
    explicit["targetId"] = json!("owned");
    assert_eq!(
        bind_native_service_tab_command(&explicit, &daemon).unwrap()["serviceTabHandle"]
            ["targetId"],
        "owned"
    );
    explicit["tabId"] = json!("target:peer");
    assert!(bind_native_service_tab_command(&explicit, &daemon).is_err());
    explicit.as_object_mut().unwrap().remove("tabId");
    snapshot
        .tabs
        .get_mut("target:owned")
        .unwrap()
        .profile_access = None;
    store.save(&snapshot).unwrap();
    let error = bind_native_service_tab_command(&explicit, &daemon).unwrap_err();
    assert!(error.contains("child access record is missing"));
    assert_eq!(
        crate::native::service_failure::classify_service_failure(&error).effect_state,
        crate::native::service_failure::ServiceEffectState::NoEffect
    );
}

#[test]
fn cold_native_navigation_acquires_child_permission_before_target_binding() {
    let guard = EnvGuard::new(&["HOME", "AGENT_BROWSER_HOME"]);
    let home = unique_socket_dir("cold-native-admission");
    fs::create_dir_all(&home).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    guard.remove("AGENT_BROWSER_HOME");
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store.save(&ServiceState::default()).unwrap();
    let mut daemon = DaemonState::new();
    daemon.session_id = "cold-native".into();
    let command = json!({
        "action": "navigate", "url": "about:blank",
        "runtimeProfile": "cold-native", "profile": home.join("profile"),
        "clientSubjectId": "cli-session:cold-native", "identityAssurance": "self-declared",
        "connectionInstanceId": "connection:cold-native",
        "executablePath": "/test/fixture/browser"
    });
    let admitted = bind_native_service_tab_command(&command, &daemon).unwrap();
    assert_eq!(
        admitted["profileChildAccess"]["subjectId"],
        command["clientSubjectId"]
    );
    assert_eq!(
        admitted["profileChildAccess"]["connectionInstanceId"],
        command["connectionInstanceId"]
    );
    assert_eq!(admitted["runtimeProfile"], "cold-native");
    assert!(admitted.get("serviceTabHandle").is_none());
    assert!(admitted.get("sessionName").is_none());
    assert!(store.load().unwrap().browsers.is_empty());
    for (field, value) in [
        ("targetId", "missing"),
        ("browserId", "session:peer"),
        ("sessionName", "peer"),
    ] {
        let mut conflicting = command.clone();
        conflicting[field] = json!(value);
        assert!(
            bind_native_service_tab_command(&conflicting, &daemon).is_err(),
            "{field}"
        );
    }
    let mut snapshot = ServiceState::default();
    let policy = ServiceProfileAccessPolicy::shared_local_default("cold-native");
    snapshot.profiles.insert(
        "cold-native".into(),
        BrowserProfile {
            id: "cold-native".into(),
            user_data_dir: Some(home.join("profile").display().to_string()),
            access_policy: Some(policy.clone()),
            ..BrowserProfile::default()
        },
    );
    use crate::native::service_profile_access_policy::{
        ProfileAccessMode, ProfileAccessPolicyState, ProfilePermission,
    };
    let mut restricted = policy.clone();
    restricted.mode = ProfileAccessMode::Restricted;
    let mut draining = policy.clone();
    draining.state = ProfileAccessPolicyState::Draining;
    let mut no_create = policy.clone();
    no_create
        .default_permissions
        .retain(|permission| *permission != ProfilePermission::TabCreate);
    let mut no_use = policy.clone();
    no_use
        .default_permissions
        .retain(|permission| *permission != ProfilePermission::ProfileUse);
    for denied_policy in [restricted, draining, no_create, no_use] {
        snapshot
            .profiles
            .get_mut("cold-native")
            .unwrap()
            .access_policy = Some(denied_policy);
        store.save(&snapshot).unwrap();
        let mut forged = command.clone();
        forged["identityAssurance"] = json!("operator");
        let error = bind_native_service_tab_command(&forged, &daemon).unwrap_err();
        assert!(error.contains("profile_access_denied"), "{error}");
        assert!(store.load().unwrap().browsers.is_empty());
    }
    snapshot
        .profiles
        .get_mut("cold-native")
        .unwrap()
        .access_policy = Some(policy);
    snapshot.browsers.insert(
        "session:peer".into(),
        BrowserProcess {
            id: "session:peer".into(),
            profile_id: Some("cold-native".into()),
            health: ServiceBrowserHealth::Ready,
            ..BrowserProcess::default()
        },
    );
    store.save(&snapshot).unwrap();
    assert!(bind_native_service_tab_command(&command, &daemon)
        .unwrap_err()
        .contains("service_tab_target_unproven"));
    assert_eq!(store.load().unwrap().browsers.len(), 1);
    snapshot.browsers.clear();
    use crate::runtime_owner_transfer::{
        CleanupObligationState, ProfileOwner, ProfileOwnerState, RuntimeLaneLifecycleState,
        RuntimeLifecycleRecord, RuntimeOwnerRegistry,
    };
    let digest =
        agent_browser_lease_authority::canonical_profile_identity_digest(&home.join("profile"))
            .unwrap();
    snapshot.runtime_owner_registry = RuntimeOwnerRegistry::from_owner(ProfileOwner {
        owner_id: "closed-owner".into(),
        profile_identity_digest: digest.clone(),
        state: ProfileOwnerState::Ready,
        owner_generation: 1,
        browser_id: "session:cold-native".into(),
        daemon_session_route: "cold-native".into(),
        process_instance_digest: "1".repeat(64),
        browser_family: "chrome".into(),
        cdp_endpoint_identity_digest: "2".repeat(64),
        target_set_digest: "3".repeat(64),
        pending_transfer: None,
        last_transition: None,
    });
    crate::runtime_owner_transfer::edit_registry_fixture(&mut snapshot.runtime_owner_registry)
        .lifecycle_rows
        .insert(
            "session:cold-native".into(),
            RuntimeLifecycleRecord {
                logical_browser_id: "session:cold-native".into(),
                profile_identity_digest: digest,
                owner_generation: 1,
                lifecycle_state: RuntimeLaneLifecycleState::Terminal,
                cleanup_obligation_state: CleanupObligationState::Satisfied,
                terminal_evidence: vec![
                    "exact_process_exited".into(),
                    "profile_lock_released".into(),
                ],
                ..RuntimeLifecycleRecord::default()
            },
        );
    store.save(&snapshot).unwrap();
    assert!(
        bind_native_service_tab_command(&command, &daemon).is_ok(),
        "terminal history must allow permission-checked reopen"
    );
    let mut session_only = command.clone();
    session_only.as_object_mut().unwrap().remove("profile");
    session_only
        .as_object_mut()
        .unwrap()
        .remove("runtimeProfile");
    let reopened = bind_native_service_tab_command(&session_only, &daemon)
        .expect("session-only reopen must recover the exact terminal profile identity");
    assert_eq!(reopened["runtimeProfile"], "cold-native");
    assert_eq!(reopened["profile"], json!(home.join("profile")));
    // Exercise the CLI's preliminary launch, not just the later navigate path.
    let mut flags = crate::flags::parse_flags(&[
        "agent-browser".into(),
        "--session".into(),
        "cold-native".into(),
    ]);
    assert_eq!(
        crate::runtime_profile_name_for_launch(&flags).as_deref(),
        Some("default")
    );
    crate::apply_existing_lane_profile_to_flags(&mut flags, &session_only, &snapshot).unwrap();
    let mut prestart = json!({
        "action": "launch",
        "runtimeProfile": flags.runtime_profile,
        "profile": flags.profile,
        "executablePath": "/test/fixture/browser"
    });
    crate::attribute_prestart_launch(&mut prestart, &session_only, &flags.session);
    let metadata = service_profile_lease_metadata_for_command(&prestart, Some(&flags.session))
        .unwrap()
        .expect("prestart attribution must retain profile lease metadata");
    assert_eq!(metadata.profile_id.as_deref(), Some("cold-native"));
    prestart["connectionInstanceId"] = json!("prestart-connection");
    let admitted_launch =
        super::native_acquisition::admit_cold_navigation(&prestart, &daemon, &snapshot)
            .unwrap()
            .expect("native preliminary launch must acquire first-tab custody");
    assert_eq!(
        admitted_launch["profileChildAccess"]["subjectId"],
        session_only["clientSubjectId"]
    );
    let mut duplicate = snapshot.profiles["cold-native"].clone();
    duplicate.id = "same-directory".into();
    snapshot.profiles.insert(duplicate.id.clone(), duplicate);
    store.save(&snapshot).unwrap();
    assert!(bind_native_service_tab_command(&session_only, &daemon).is_err());
    snapshot.profiles.remove("same-directory");
    crate::runtime_owner_transfer::edit_registry_fixture(&mut snapshot.runtime_owner_registry)
        .lifecycle_rows
        .get_mut("session:cold-native")
        .unwrap()
        .cleanup_obligation_state = CleanupObligationState::Owned;
    store.save(&snapshot).unwrap();
    assert!(bind_native_service_tab_command(&session_only, &daemon).is_err());
    assert!(
        bind_native_service_tab_command(&command, &daemon).is_err(),
        "unsettled cleanup still blocks reopen"
    );
    let _ = fs::remove_dir_all(home);
}

#[test]
fn configured_runtime_alias_preserves_exact_owner_selection() {
    use sha2::Digest;
    let endpoint = "ws://127.0.0.1:39111/devtools/browser/current";
    let mut state = retained_profile_route_state();
    let profile_id = "managed-one-time-route";
    let runtime_name = "p160-distinct-runtime-name";
    state.profiles.get_mut(profile_id).unwrap().user_data_dir = Some(runtime_name.into());
    let path = crate::runtime_profile::resolve_profile(Some(runtime_name), Some(profile_id))
        .unwrap()
        .user_data_dir;
    let owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "p160-alias-owner".into(),
        profile_identity_digest: agent_browser_lease_authority::canonical_profile_identity_digest(
            &path,
        )
        .unwrap(),
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation: 4,
        browser_id: "session:carrier-evidence".into(),
        daemon_session_route: "carrier-evidence".into(),
        process_instance_digest: "1".repeat(64),
        browser_family: "chrome".into(),
        cdp_endpoint_identity_digest: format!("{:x}", sha2::Sha256::digest(endpoint.as_bytes())),
        target_set_digest: "3".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    state.runtime_owner_registry =
        crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(owner);
    for selector in [profile_id, runtime_name] {
        let command = json!({"action":"tab_switch", "runtimeProfile":selector,
            "browserId":"session:carrier-evidence", "sessionName":"carrier-evidence"});
        let accepts = |cmd: &Value,
                       candidate_path: &Path,
                       pid: Option<u32>,
                       url: &str,
                       state: &ServiceState| {
            super::profile_lease::configured_profile_alias_matches_active_browser(
                cmd,
                "carrier-evidence",
                candidate_path,
                pid,
                url,
                state,
            )
        };
        assert!(accepts(&command, &path, Some(4242), endpoint, &state));
        assert!(!accepts(&command, &path, Some(9999), endpoint, &state));
        assert!(!accepts(
            &command,
            Path::new("/tmp/foreign-profile"),
            Some(4242),
            endpoint,
            &state
        ));
        assert!(!accepts(
            &command,
            &path,
            Some(4242),
            "ws://127.0.0.1:39111/devtools/browser/foreign",
            &state
        ));
        for field in ["runtimeProfile", "profile", "sessionName", "browserId"] {
            let mut foreign = command.clone();
            foreign[field] = json!("foreign");
            assert!(
                !accepts(&foreign, &path, Some(4242), endpoint, &state),
                "{field}"
            );
        }
        let mut unowned = state.clone();
        crate::runtime_owner_transfer::edit_registry_fixture(&mut unowned.runtime_owner_registry)
            .owner_records
            .clear();
        assert!(!accepts(&command, &path, Some(4242), endpoint, &unowned));
        let mut options = LaunchOptions {
            runtime_profile: Some(selector.into()),
            ..LaunchOptions::default()
        };
        assert_eq!(
            apply_existing_session_profile_selection(
                &mut options,
                &command,
                Some("carrier-evidence"),
                &state
            )
            .unwrap(),
            Some(ProfileSelectionReason::ExistingOwner)
        );
    }
}

#[test]
fn existing_session_selection_recovers_stable_browser_from_legacy_owner_alias() {
    use crate::native::service_model::ServiceBrowserProcessIdentity;
    use crate::process_identity::RecordedProcessIdentity;

    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("legacy-owner-browser-alias");
    let profile_path = home.join("managed-profile");
    fs::create_dir_all(&profile_path).unwrap();
    guard.set("HOME", home.to_str().unwrap());

    let route = "carrier-evidence";
    let stable_browser_id = "session:stable-browser";
    let process_identity = RecordedProcessIdentity {
        pid: 4242,
        start_token: "linux:boot:42".to_string(),
        executable_path: Some("/opt/chrome/chrome".to_string()),
        browser_family: Some("chrome".to_string()),
    };
    let process_digest = crate::native::runtime_lifecycle::digest_json(&process_identity).unwrap();
    let profile_digest =
        agent_browser_lease_authority::canonical_profile_identity_digest(&profile_path).unwrap();
    let owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "owner-legacy-alias".to_string(),
        profile_identity_digest: profile_digest.clone(),
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation: 7,
        browser_id: "session:historical-route".to_string(),
        daemon_session_route: route.to_string(),
        process_instance_digest: process_digest,
        browser_family: "chrome".to_string(),
        cdp_endpoint_identity_digest: "2".repeat(64),
        target_set_digest: "3".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    let state = ServiceState {
        profiles: BTreeMap::from([(
            "managed-profile".to_string(),
            BrowserProfile {
                id: "managed-profile".to_string(),
                user_data_dir: Some(profile_path.display().to_string()),
                ..BrowserProfile::default()
            },
        )]),
        sessions: BTreeMap::from([(
            route.to_string(),
            BrowserSession {
                id: route.to_string(),
                profile_id: Some("managed-profile".to_string()),
                browser_ids: vec![stable_browser_id.to_string()],
                ..BrowserSession::default()
            },
        )]),
        browsers: BTreeMap::from([(
            stable_browser_id.to_string(),
            BrowserProcess {
                id: stable_browser_id.to_string(),
                profile_id: Some("managed-profile".to_string()),
                pid: Some(4242),
                active_session_ids: vec![route.to_string()],
                ..BrowserProcess::default()
            },
        )]),
        browser_process_identities: BTreeMap::from([(
            stable_browser_id.to_string(),
            ServiceBrowserProcessIdentity {
                process_identity,
                user_data_dir: Some(profile_path.display().to_string()),
                runtime_profile: Some("managed-profile".to_string()),
            },
        )]),
        runtime_owner_registry: crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
            owner,
        ),
        ..ServiceState::default()
    };
    let mut options = LaunchOptions::default();
    let selection = apply_existing_session_profile_selection(
        &mut options,
        &json!({"action": "navigate", "sessionName": route}),
        Some(route),
        &state,
    )
    .unwrap();

    assert_eq!(selection, Some(ProfileSelectionReason::ExistingOwner));
    assert_eq!(options.runtime_profile.as_deref(), Some("managed-profile"));
    let _ = fs::remove_dir_all(home);
}

#[test]
fn test_retained_profile_route_accepts_exact_current_owner() {
    let state = retained_profile_route_state();
    let command = json!({
        "action": "tab_new",
        "runtimeProfile": "managed-one-time-route",
        "profile": "/tmp/agent-browser-managed-one-time-route",
        "browserId": "session:carrier-evidence",
        "sessionName": "carrier-evidence"
    });
    assert!(retained_route_matches_selected_profile(
        &command,
        "carrier-evidence",
        Some(4242),
        "ws://127.0.0.1:39111/devtools/browser/current",
        &state,
    ));
}

#[test]
fn test_retained_profile_route_rejects_unproven_owner() {
    let state = retained_profile_route_state();
    let command = json!({
        "action": "tab_new",
        "runtimeProfile": "managed-one-time-route",
        "profile": "/tmp/agent-browser-managed-one-time-route",
        "browserId": "session:carrier-evidence",
        "sessionName": "carrier-evidence"
    });
    for (field, value) in [
        ("browserId", "session:other-browser"),
        ("sessionName", "other-session"),
        ("runtimeProfile", "other-profile"),
        ("profile", "/tmp/other-profile"),
    ] {
        let mut mismatched = command.clone();
        mismatched[field] = json!(value);
        assert!(!retained_route_matches_selected_profile(
            &mismatched,
            "carrier-evidence",
            Some(4242),
            "ws://127.0.0.1:39111/devtools/browser/current",
            &state,
        ));
    }
    assert!(!retained_route_matches_selected_profile(
        &command,
        "carrier-evidence",
        Some(9999),
        "ws://127.0.0.1:49999/devtools/browser/wrong",
        &state,
    ));
}

#[test]
fn shared_local_session_continuity_does_not_require_runtime_owner_proof() {
    let profile_id = "ephemeral-debug-profile";
    let session_id = "ephemeral-debug-session";
    let browser_id = "session:ephemeral-debug-session";
    let state = ServiceState {
        profiles: BTreeMap::from([(
            profile_id.to_string(),
            BrowserProfile {
                id: profile_id.to_string(),
                name: "Ephemeral debug profile".to_string(),
                access_policy: Some(ServiceProfileAccessPolicy::shared_local_default(profile_id)),
                ..BrowserProfile::default()
            },
        )]),
        sessions: BTreeMap::from([(
            session_id.to_string(),
            BrowserSession {
                id: session_id.to_string(),
                profile_id: Some(profile_id.to_string()),
                browser_ids: vec![browser_id.to_string()],
                ..BrowserSession::default()
            },
        )]),
        browsers: BTreeMap::from([(
            browser_id.to_string(),
            BrowserProcess {
                id: browser_id.to_string(),
                profile_id: Some(profile_id.to_string()),
                health: ServiceBrowserHealth::ProcessExited,
                active_session_ids: vec![session_id.to_string()],
                ..BrowserProcess::default()
            },
        )]),
        ..ServiceState::default()
    };
    let mut options = LaunchOptions::default();
    let reason = apply_existing_session_profile_selection(
        &mut options,
        &json!({
            "action": "navigate",
            "clientSubjectId": "client:debugger",
            "identityAssurance": "self-declared"
        }),
        Some(session_id),
        &state,
    )
    .expect("shared-local continuity should remain usable without a strict owner binding");

    assert_eq!(reason, Some(ProfileSelectionReason::ExistingOwner));
    assert_eq!(options.runtime_profile.as_deref(), Some(profile_id));
}

#[test]
fn shared_local_session_continuity_ignores_ambiguous_historical_owners() {
    let profile_id = "available-profile";
    let session_id = "available-session";
    let mut state = ServiceState::default();
    state.profiles.insert(
        profile_id.into(),
        BrowserProfile {
            id: profile_id.into(),
            access_policy: Some(ServiceProfileAccessPolicy::shared_local_default(profile_id)),
            ..BrowserProfile::default()
        },
    );
    state.sessions.insert(
        session_id.into(),
        BrowserSession {
            id: session_id.into(),
            profile_id: Some(profile_id.into()),
            ..BrowserSession::default()
        },
    );
    let owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "old-a".into(),
        profile_identity_digest: "a".repeat(64),
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation: 1,
        browser_id: "old-browser-a".into(),
        daemon_session_route: session_id.into(),
        process_instance_digest: "1".repeat(64),
        browser_family: "chrome".into(),
        cdp_endpoint_identity_digest: "2".repeat(64),
        target_set_digest: "3".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    let mut other = owner.clone();
    other.owner_id = "old-b".into();
    other.profile_identity_digest = "b".repeat(64);
    other.browser_id = "old-browser-b".into();
    let registry = crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(owner.clone());
    let mut encoded = serde_json::to_value(registry).unwrap();
    encoded["owners"] = json!({owner.profile_identity_digest.clone(): owner, other.profile_identity_digest.clone(): other});
    state.runtime_owner_registry = serde_json::from_value(encoded).unwrap();
    assert!(state.runtime_owner_binding_for_session(session_id).is_err());
    let selected = apply_existing_session_profile_selection(
        &mut LaunchOptions::default(),
        &json!({"action":"navigate", "clientSubjectId":"client:alice", "identityAssurance":"self-declared"}),
        Some(session_id), &state,
    ).expect("current profile permission must not depend on historical owner uniqueness");
    assert_eq!(selected, Some(ProfileSelectionReason::ExistingOwner));
    assert!(
        apply_existing_session_profile_selection(
            &mut LaunchOptions::default(),
            &json!({"action":"navigate"}),
            Some(session_id),
            &state,
        )
        .is_err(),
        "owner history cannot grant a caller profile permission"
    );
    let mut conflicting = LaunchOptions {
        runtime_profile: Some("different-profile".into()),
        ..LaunchOptions::default()
    };
    assert!(apply_existing_session_profile_selection(
        &mut conflicting,
        &json!({"action":"navigate", "clientSubjectId":"client:alice", "identityAssurance":"self-declared"}),
        Some(session_id), &state,
    ).is_err(), "current conflicting profile selectors still fail");
}

#[test]
fn test_service_profile_lease_gate_defers_to_attributed_tab_handle() {
    let command = json!({
        "action": "cdp_attach",
        "serviceName": "Odollo",
        "runtimeProfile": "default",
        "serviceTabHandle": {
            "browserId": "browser-existing",
            "tabId": "tab:carrier-evidence",
            "targetId": "target-carrier-evidence"
        }
    });
    assert!(
        service_profile_lease_metadata_for_command(&command, Some("test-session"))
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        service_profile_lease_gate(&command, "existing-session", Some(0))
            .expect("attributed tab handle should bypass launch-profile leasing"),
        ServiceProfileLeaseGate::Ready
    ));
}

#[test]
fn test_service_profile_lease_gate_allows_duplicate_lane_route_hints() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("profile-lane-route-hint-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            browsers: BTreeMap::from([(
                "browser-existing".to_string(),
                BrowserProcess {
                    id: "browser-existing".to_string(),
                    profile_id: Some("acs-profile".to_string()),
                    health: ServiceBrowserHealth::Ready,
                    active_session_ids: vec!["existing-session".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let decision = service_profile_lease_gate(
        &json!(
            { "serviceName" : "JournalDownloader", "runtimeProfile" : "acs-profile",
            "browserId" : "browser-existing", "sessionName" : "existing-session",
            "profileLeasePolicy" : "wait", "profileLeaseWaitTimeoutMs" : 2_000 }
        ),
        "new-session",
        Some(0),
    )
    .expect("lane gate should evaluate");
    assert!(matches!(decision, ServiceProfileLeaseGate::Ready));

    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_service_profile_lease_gate_allows_duplicate_lane_override() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("profile-lane-override-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
    store
        .save(&ServiceState {
            browsers: BTreeMap::from([(
                "browser-existing".to_string(),
                BrowserProcess {
                    id: "browser-existing".to_string(),
                    profile_id: Some("acs-profile".to_string()),
                    health: ServiceBrowserHealth::Ready,
                    active_session_ids: vec!["existing-session".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            ..ServiceState::default()
        })
        .expect("service state should be persisted");
    let decision = service_profile_lease_gate(
        &json!(
            { "serviceName" : "JournalDownloader", "runtimeProfile" : "acs-profile",
            "allowDuplicateProfileLane" : true, "profileLeasePolicy" : "wait",
            "profileLeaseWaitTimeoutMs" : 2_000 }
        ),
        "new-session",
        Some(0),
    )
    .expect("lane gate should evaluate");
    assert!(matches!(decision, ServiceProfileLeaseGate::Ready));
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn authenticated_cold_access_plan_route_without_preexisting_session_passes_profile_lease_gate() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("authenticated-cold-profile-lease-gate-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let profile_id = "last30days-facebook";
    let principal_id = "last30days-social";
    let raw_capability = "synthetic-last30days-capability-more-than-thirty-two-characters";
    let user_data_dir = home.join("last30days-facebook-user-data");
    fs::create_dir_all(&user_data_dir).expect("profile directory should be created");
    let profile = BrowserProfile {
        id: profile_id.to_string(),
        user_data_dir: Some(user_data_dir.display().to_string()),
        ..BrowserProfile::default()
    };
    let mut state = ServiceState {
        profiles: BTreeMap::from([(profile_id.to_string(), profile.clone())]),
        ..ServiceState::default()
    };
    crate::native::service_principal::register_profile_capability(
        &mut state.service_principals,
        crate::native::service_principal::ServicePrincipalRegistrationRequest {
            principal_id: principal_id.to_string(),
            display_name: Some("Last30days social".to_string()),
            profile_id: profile_id.to_string(),
            registered_at: Some("2026-08-30T12:00:00Z".to_string()),
            registered_by: Some("operator".to_string()),
        },
        raw_capability,
    )
    .expect("profile capability should register");
    let authority = crate::native::service_principal::authenticate_profile_capability(
        &state.service_principals,
        raw_capability,
        Some(profile_id),
    )
    .expect("profile capability should authenticate");
    let session_id = authenticated_cold_session_name(&authority, &profile)
        .expect("authenticated profile should have a deterministic cold route");
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .expect("service state should be persisted");

    let mut command = json!({
        "action": "tab_new",
        "serviceName": "Last30days",
        "runtimeProfile": profile_id,
        "profile": user_data_dir.display().to_string(),
        "sessionName": session_id,
        "servicePrincipalId": authority.principal_id,
        "servicePrincipalProvenance": authority.provenance.as_str(),
        "serviceProfileCapabilityId": authority.capability_id,
        "serviceProfileCapabilityRevision": authority.capability_revision,
        "serviceProfileRouteAuthorization": {
            "schemaVersion": "agent-browser.profile-launch-route-authorization.v1",
            "kind": "authenticated_cold",
            "sessionName": session_id,
            "profileId": profile_id,
            "principalId": authority.principal_id,
            "capabilityId": authority.capability_id,
            "capabilityRevision": authority.capability_revision,
            "runtimeOwnerRegistryRevision": 0,
            "ownerId": null,
            "ownerGeneration": null
        },
        "profileLeasePolicy": "wait"
    });
    let mut launch_options = LaunchOptions::default();
    assert!(apply_authenticated_access_plan_profile_selection(
        &mut launch_options,
        &command,
        &session_id,
        &state,
    )
    .expect("the authenticated route should be evaluated"));

    let decision = service_profile_lease_gate(&command, &session_id, Some(0))
        .expect("the authenticated access-plan route should be executable");

    assert!(matches!(decision, ServiceProfileLeaseGate::Ready));

    let profile_identity_digest =
        agent_browser_lease_authority::canonical_profile_identity_digest(&user_data_dir).unwrap();
    let retained_owner = crate::runtime_owner_transfer::ProfileOwner {
        owner_id: "owner-stale-transfer-generation-57".to_string(),
        profile_identity_digest: profile_identity_digest.clone(),
        state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
        owner_generation: 57,
        browser_id: "session:last30days-social-direct-20260830-c13".to_string(),
        daemon_session_route: "last30days-social-direct-20260830-c13".to_string(),
        process_instance_digest: "a".repeat(64),
        browser_family: "chrome".to_string(),
        cdp_endpoint_identity_digest: "b".repeat(64),
        target_set_digest: "c".repeat(64),
        pending_transfer: None,
        last_transition: None,
    };
    state.runtime_owner_registry =
        crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(retained_owner.clone());
    crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
        .lifecycle_rows
        .insert(
            retained_owner.browser_id.clone(),
            crate::runtime_owner_transfer::RuntimeLifecycleRecord {
                logical_browser_id: retained_owner.browser_id.clone(),
                boot_epoch: None,
                profile_identity_digest,
                owner_generation: retained_owner.owner_generation,
                lifecycle_state: crate::runtime_owner_transfer::RuntimeLaneLifecycleState::Terminal,
                cleanup_obligation_state:
                    crate::runtime_owner_transfer::CleanupObligationState::Satisfied,
                process_group_id: None,
                package_launch_identity_digest: None,
                terminal_evidence: vec![
                    "exact_process_exited".to_string(),
                    "profile_lock_released".to_string(),
                ],
            },
        );
    crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
        .principal_records
        .insert(
            retained_owner.profile_identity_digest.clone(),
            crate::runtime_owner_transfer::RuntimeOwnerPrincipalBinding {
                principal_id: authority.principal_id.clone(),
                profile_id: profile_id.to_string(),
                profile_identity_digest: retained_owner.profile_identity_digest.clone(),
                capability_id: authority.capability_id.clone(),
                provenance: authority.provenance,
                owner_generation: retained_owner.owner_generation - 1,
            },
        );
    command["serviceProfileRouteAuthorization"]["runtimeOwnerRegistryRevision"] =
        json!(state.runtime_owner_registry.revision());
    command["serviceProfileRouteAuthorization"]["ownerId"] = json!(retained_owner.owner_id);
    command["serviceProfileRouteAuthorization"]["ownerGeneration"] =
        json!(retained_owner.owner_generation);
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .expect("stale projection fixture should be persisted");

    let access_plan = service_access_plan_for_state_with_principal(
        &state,
        ServiceAccessPlanRequest {
            runtime_profile: Some(profile_id.to_string()),
            target_service_ids: vec!["social".to_string()],
            ..ServiceAccessPlanRequest::default()
        },
        Some(&authority),
    );
    let mut terminal_replacement_command =
        access_plan["decision"]["serviceRequest"]["request"].clone();
    let terminal_replacement_session = terminal_replacement_command["sessionName"]
        .as_str()
        .expect("terminal replacement should expose a launch session")
        .to_string();
    assert_ne!(
        terminal_replacement_session,
        retained_owner.daemon_session_route
    );
    apply_shared_profile_route_hints_for_service_request_with_principal(
        &state,
        &mut terminal_replacement_command,
        Some(&authority),
    )
    .expect("the copied terminal replacement request should remain admissible");
    terminal_replacement_command["servicePrincipalId"] = json!(authority.principal_id);
    terminal_replacement_command["servicePrincipalProvenance"] =
        json!(authority.provenance.as_str());
    terminal_replacement_command["serviceProfileCapabilityId"] = json!(authority.capability_id);
    terminal_replacement_command["serviceProfileCapabilityRevision"] =
        json!(authority.capability_revision);
    let mut terminal_replacement_options = LaunchOptions::default();
    assert!(apply_authenticated_access_plan_profile_selection(
        &mut terminal_replacement_options,
        &terminal_replacement_command,
        &terminal_replacement_session,
        &state,
    )
    .expect("the executor should admit the exact fresh terminal replacement lane"));
    assert!(matches!(
        service_profile_lease_gate(
            &terminal_replacement_command,
            &terminal_replacement_session,
            Some(0),
        )
        .unwrap(),
        ServiceProfileLeaseGate::Ready
    ));

    state.sessions.insert(
        "historical-exclusive-session".to_string(),
        BrowserSession {
            id: "historical-exclusive-session".to_string(),
            profile_id: Some(profile_id.to_string()),
            lease: LeaseState::Exclusive,
            ..BrowserSession::default()
        },
    );
    JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap())
        .save(&state)
        .expect("historical projection fixture should be persisted");

    let mut stale_projection_options = LaunchOptions::default();
    assert!(apply_authenticated_access_plan_profile_selection(
        &mut stale_projection_options,
        &command,
        &session_id,
        &state,
    )
    .expect("exact stale projection route should be evaluated"));
    assert!(matches!(
        service_profile_lease_gate(&command, &session_id, Some(0)).unwrap(),
        ServiceProfileLeaseGate::Ready
    ));
    let mut tampered_command = command.clone();
    tampered_command["serviceProfileRouteAuthorization"]["ownerGeneration"] = json!(58);
    assert!(matches!(
        service_profile_lease_gate(&tampered_command, &session_id, Some(0)).unwrap(),
        ServiceProfileLeaseGate::Wait { .. }
    ));
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn authenticated_cold_custom_profile_keeps_path_identity() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("authenticated-cold-custom-profile-home");
    let user_data_dir = home.join("runtime-profiles/default/user-data");
    fs::create_dir_all(&user_data_dir).unwrap();
    guard.set("HOME", home.to_str().unwrap());
    let profile_id = service_profile_id(user_data_dir.to_str(), None).unwrap();
    let principal_id = "freshroof-registry";
    let raw_capability = "synthetic-freshroof-capability-more-than-thirty-two-characters";
    let profile = BrowserProfile {
        id: profile_id.clone(),
        user_data_dir: Some(user_data_dir.display().to_string()),
        ..BrowserProfile::default()
    };
    let mut state = ServiceState {
        profiles: BTreeMap::from([(profile_id.clone(), profile.clone())]),
        ..ServiceState::default()
    };
    crate::native::service_principal::register_profile_capability(
        &mut state.service_principals,
        crate::native::service_principal::ServicePrincipalRegistrationRequest {
            principal_id: principal_id.to_string(),
            display_name: Some("Fresh Roof registry".to_string()),
            profile_id: profile_id.clone(),
            registered_at: Some("2026-09-12T00:00:00Z".to_string()),
            registered_by: Some("operator".to_string()),
        },
        raw_capability,
    )
    .unwrap();
    let authority = crate::native::service_principal::authenticate_profile_capability(
        &state.service_principals,
        raw_capability,
        Some(&profile_id),
    )
    .unwrap();
    let session_id = authenticated_cold_session_name(&authority, &profile).unwrap();
    let command = json!({
        "action": "launch",
        "profileId": profile_id,
        "profile": user_data_dir.display().to_string(),
        "sessionName": session_id,
        "servicePrincipalId": authority.principal_id,
        "servicePrincipalProvenance": authority.provenance.as_str(),
        "serviceProfileCapabilityId": authority.capability_id,
        "serviceProfileCapabilityRevision": authority.capability_revision,
        "serviceProfileRouteAuthorization": {
            "schemaVersion": "agent-browser.profile-launch-route-authorization.v1",
            "kind": "authenticated_cold",
            "sessionName": session_id,
            "profileId": profile_id,
            "principalId": authority.principal_id,
            "capabilityId": authority.capability_id,
            "capabilityRevision": authority.capability_revision,
            "runtimeOwnerRegistryRevision": 0,
            "ownerId": null,
            "ownerGeneration": null
        }
    });
    let mut options = LaunchOptions {
        profile: Some(user_data_dir.display().to_string()),
        ..LaunchOptions::default()
    };

    assert!(apply_authenticated_access_plan_profile_selection(
        &mut options,
        &command,
        &session_id,
        &state,
    )
    .unwrap());
    assert!(options.runtime_profile.is_none());
    assert_eq!(options.profile.as_deref(), user_data_dir.to_str());
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn test_runtime_handoff_descriptor_accepts_legacy_schema_v1_without_active_target() {
    let descriptor: RuntimeHandoffDescriptor = serde_json::from_value(json!(
        { "schemaVersion" : 1, "sessionName" : "legacy-session", "cdpUrl" :
        "ws://127.0.0.1:9222/devtools/browser/example", "browserPid" : 42,
        "runtimeProfile" : "legacy-profile", "engine" : "chrome", "host" :
        "attached_existing", "closeBrowserOnClose" : false, "preparedAt" :
        "2026-08-08T12:00:00Z" }
    ))
    .expect("schema-v1 handoff descriptor should remain readable");
    assert_eq!(descriptor.active_target_id, None);
    assert_eq!(descriptor.process_identity, None);
}

#[cfg(unix)]
#[test]
fn test_no_runtime_profile_handoff_identity_matches_at_resume_boundary() {
    let root = unique_socket_dir("no-runtime-handoff-identity");
    fs::create_dir_all(&root).unwrap();
    let executable = root.join("handoff-chrome");
    fs::copy("/bin/sleep", &executable).unwrap();
    let mut child = std::process::Command::new(&executable)
        .arg("30")
        .spawn()
        .unwrap();
    let process_identity = crate::process_identity::capture_process_identity(
        child.id(),
        Some(&executable),
        Some("chrome"),
    )
    .unwrap();
    let descriptor = RuntimeHandoffDescriptor {
        schema_version: 1,
        session_name: "no-runtime-profile".to_string(),
        cdp_url: "ws://127.0.0.1:9222/devtools/browser/example".to_string(),
        browser_pid: Some(child.id()),
        runtime_profile: None,
        process_identity: Some(process_identity),
        engine: "chrome".to_string(),
        host: ServiceBrowserHost::AttachedExisting,
        close_browser_on_close: false,
        active_target_id: None,
        owner_transfer: None,
        prepared_at: "2026-08-10T12:00:00Z".to_string(),
    };

    assert!(runtime_handoff_process_assessment(&descriptor, child.id()).authorizes_adoption());

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn test_no_runtime_profile_handoff_identity_mismatch_is_rejected_before_resume() {
    let root = unique_socket_dir("no-runtime-handoff-mismatch");
    fs::create_dir_all(&root).unwrap();
    let executable = root.join("handoff-chrome");
    fs::copy("/bin/sleep", &executable).unwrap();
    let mut child = std::process::Command::new(&executable)
        .arg("30")
        .spawn()
        .unwrap();
    let mut process_identity = crate::process_identity::capture_process_identity(
        child.id(),
        Some(&executable),
        Some("chrome"),
    )
    .unwrap();
    process_identity.start_token.push_str(":reused");
    let descriptor = RuntimeHandoffDescriptor {
        schema_version: 1,
        session_name: "no-runtime-profile".to_string(),
        cdp_url: "ws://127.0.0.1:9222/devtools/browser/example".to_string(),
        browser_pid: Some(child.id()),
        runtime_profile: None,
        process_identity: Some(process_identity),
        engine: "chrome".to_string(),
        host: ServiceBrowserHost::AttachedExisting,
        close_browser_on_close: false,
        active_target_id: None,
        owner_transfer: None,
        prepared_at: "2026-08-10T12:00:00Z".to_string(),
    };

    assert_eq!(
        runtime_handoff_process_assessment(&descriptor, child.id()).ownership,
        crate::process_identity::RuntimeProcessOwnership::ReusedUnrelated
    );

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(root);
}
#[cfg(unix)]
#[test]
fn test_managed_runtime_attach_target_uses_runtime_state() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("managed-runtime-attach-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let runtime_profile = "managed-attach-test";
    let user_data_dir = home.join("managed-user-data");
    fs::create_dir_all(&user_data_dir).expect("user data dir should be created");
    let executable = home.join("managed-chrome");
    fs::copy("/bin/sleep", &executable).expect("browser-looking fixture should be copied");
    let mut child = std::process::Command::new(&executable)
        .arg("30")
        .spawn()
        .expect("browser-looking fixture should start");
    crate::runtime_profile::write_runtime_state(&crate::runtime_profile::RuntimeState {
        runtime_profile: runtime_profile.to_string(),
        user_data_dir: user_data_dir.display().to_string(),
        browser_pid: child.id(),
        process_identity: crate::process_identity::capture_process_identity(
            child.id(),
            Some(&executable),
            Some("chrome"),
        ),
        headed: true,
        launch_mode: "automation".to_string(),
        devtools_port: Some(9333),
        ws_url: Some("ws://127.0.0.1:9333/devtools/browser/test".to_string()),
        launch_record: None,
    })
    .expect("runtime state should be written");
    let target = managed_runtime_attach_target(Some(runtime_profile))
        .expect("live runtime state should produce attach target");
    assert_eq!(target.runtime_profile, runtime_profile);
    assert_eq!(target.browser_pid, child.id());
    assert_eq!(target.cdp_port, 9333);
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&home);
}
#[cfg(unix)]
#[test]
fn test_managed_runtime_attach_target_reads_devtools_active_port() {
    let guard = EnvGuard::new(&["HOME"]);
    let home = unique_socket_dir("managed-runtime-devtools-file-home");
    fs::create_dir_all(&home).expect("test home should be created");
    guard.set("HOME", home.to_str().expect("test home should be utf-8"));
    let runtime_profile = "managed-devtools-file-test";
    let user_data_dir = home.join("managed-user-data");
    fs::create_dir_all(&user_data_dir).expect("user data dir should be created");
    fs::write(
        user_data_dir.join("DevToolsActivePort"),
        "9444\n/devtools/browser/test",
    )
    .expect("DevToolsActivePort should be written");
    let executable = home.join("managed-chrome");
    fs::copy("/bin/sleep", &executable).expect("browser-looking fixture should be copied");
    let mut child = std::process::Command::new(&executable)
        .arg("30")
        .spawn()
        .expect("browser-looking fixture should start");
    crate::runtime_profile::write_runtime_state(&crate::runtime_profile::RuntimeState {
        runtime_profile: runtime_profile.to_string(),
        user_data_dir: user_data_dir.display().to_string(),
        browser_pid: child.id(),
        process_identity: crate::process_identity::capture_process_identity(
            child.id(),
            Some(&executable),
            Some("chrome"),
        ),
        headed: true,
        launch_mode: "automation".to_string(),
        devtools_port: None,
        ws_url: None,
        launch_record: None,
    })
    .expect("runtime state should be written");
    let target = managed_runtime_attach_target(Some(runtime_profile))
        .expect("DevToolsActivePort should produce attach target");
    assert_eq!(target.runtime_profile, runtime_profile);
    assert_eq!(target.browser_pid, child.id());
    assert_eq!(target.cdp_port, 9444);
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&home);
}
#[test]
fn test_managed_runtime_attach_is_only_for_compatible_headless_launches() {
    let headless = LaunchOptions::default();
    assert!(can_attach_managed_runtime_for_launch(&headless));
    let headed = LaunchOptions {
        headless: false,
        ..LaunchOptions::default()
    };
    assert!(!can_attach_managed_runtime_for_launch(&headed));
    let remote_headed = LaunchOptions {
        headless: false,
        remote_headed: true,
        remote_headed_display_isolation: Some("shared_display".to_string()),
        ..LaunchOptions::default()
    };
    assert!(!can_attach_managed_runtime_for_launch(&remote_headed));
}

#[test]
fn planned_runtime_profile_does_not_override_explicit_custom_directory() {
    let planned = json!({"runtimeProfile": "managed-ephemeral-planned", "profile": "/tmp/planned"});
    for command in [
        json!({"action": "launch", "profile": "/tmp/requested"}),
        json!({"action": "navigate", "profile": "/tmp/requested"}),
    ] {
        let options = LaunchOptions {
            profile: Some("/tmp/requested".to_string()),
            ..LaunchOptions::default()
        };
        let effective =
            crate::native::action_runtime::runtime::daemon::apply_planned_launch_defaults(
                &command,
                &json!({}),
                &planned,
                &options,
            );
        assert_eq!(effective["profile"], "/tmp/requested");
        assert!(effective.get("runtimeProfile").is_none());
    }
}
