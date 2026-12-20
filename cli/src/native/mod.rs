#[allow(dead_code)]
pub(crate) mod action_runtime;
pub mod actions;
#[allow(dead_code)]
pub mod auth;
#[allow(dead_code)]
pub mod auth_workflow;
#[allow(dead_code)]
pub(crate) mod authentication_run;
#[allow(dead_code)]
pub mod browser;
#[allow(dead_code)]
pub mod browser_context;
pub(crate) mod browser_diagnostic_retention;
#[allow(dead_code)]
pub mod browser_download;
#[allow(dead_code)]
pub mod browser_emulation;
#[allow(dead_code)]
pub mod browser_frame;
pub(crate) mod browser_host_context;
pub(crate) mod browser_host_control;
pub(crate) mod browser_host_policy;
pub(crate) mod browser_host_reconnect;
mod browser_idle_retirement_store;
#[allow(dead_code)]
pub mod browser_input;
#[allow(dead_code)]
pub mod browser_inspection;
#[allow(dead_code)]
pub(crate) mod browser_launch_admission;
pub(crate) mod browser_launch_custody_store;
#[allow(dead_code)]
pub mod browser_lifecycle;
#[allow(dead_code)]
pub mod browser_locator;
#[allow(dead_code)]
pub(crate) mod browser_mode_operation;
pub(crate) mod browser_native_control;
pub(crate) mod browser_native_image;
pub(crate) mod browser_native_readiness;
#[allow(dead_code)]
pub mod browser_navigation;
#[allow(dead_code)]
pub mod browser_session_authority;
#[cfg(test)]
mod browser_session_consumer_tests;
#[allow(dead_code)]
pub(crate) mod browser_session_host;
pub(crate) mod browser_session_pool_maintenance;
#[cfg(target_os = "linux")]
mod browser_session_profile_reuse;
mod browser_session_reaper;
pub(crate) mod browser_session_remote_view;
#[allow(dead_code)]
pub(crate) mod browser_session_runtime;
#[allow(dead_code)]
pub(crate) mod browser_session_store;
#[allow(dead_code)]
pub mod browser_tabs;
pub(crate) mod browser_task_operation_retention;
pub(crate) mod browser_task_operations;
#[allow(dead_code)]
pub mod browser_wait;
#[allow(dead_code)]
pub mod cancellation;
#[allow(dead_code)]
pub mod cdp;
pub(crate) mod challenge_control_action;
#[allow(dead_code)]
pub mod clipboard;
#[allow(dead_code)]
pub mod control_plane;
pub(crate) mod controlled_x11_provider;
#[allow(dead_code)]
pub mod cookies;
#[allow(dead_code)]
pub mod daemon;
#[allow(dead_code)]
pub mod dependent_batch;
#[allow(dead_code)]
pub mod desktop_capture;
#[allow(dead_code)]
pub(crate) mod desktop_control_coordinator;
#[allow(dead_code)]
pub(crate) mod desktop_evidence;
pub(crate) mod desktop_evidence_action;
#[allow(dead_code)]
pub(crate) mod desktop_evidence_cdp;
pub(crate) mod remote_view_application_http;
mod remote_view_application_store;
mod remote_view_pool_request_store;
pub(crate) mod service_authentication_run;
pub(crate) mod service_challenge_task;
pub(crate) mod service_connection_lifetime;
pub(crate) mod service_connection_reconcile;
pub(crate) mod site_login_recipe;
// The configured episode is landing adapter by adapter so each live boundary
// can remain fail-closed until the product caller is complete.
#[allow(dead_code)]
pub(crate) mod desktop_evidence_configured;
#[allow(dead_code)]
pub(crate) mod desktop_input_provider;
pub(crate) mod desktop_input_provider_admission;
#[allow(dead_code)]
pub(crate) mod desktop_interaction;
#[allow(dead_code)]
pub mod desktop_locator;
#[allow(dead_code)]
pub(crate) mod desktop_prompt_perception;
#[allow(dead_code)]
pub mod diff;
#[allow(dead_code)]
pub mod element;
#[allow(dead_code)]
pub mod inspect_server;
#[allow(dead_code)]
pub mod interaction;
mod native_login_ocr;
pub(crate) mod native_login_perception;
#[allow(dead_code)]
pub mod network;
#[allow(dead_code)]
pub mod network_archive;
#[allow(dead_code)]
pub mod network_requests;
#[allow(dead_code)]
pub mod page_capture;
#[allow(dead_code)]
pub mod page_injection;
#[allow(dead_code)]
pub mod policy;
#[allow(dead_code)]
pub(crate) mod presentation_capacity;
pub(crate) mod presentation_inventory;
#[allow(dead_code)]
pub(crate) mod presentation_lifecycle;
#[allow(dead_code)]
pub mod providers;
#[allow(dead_code)]
pub mod recording;
#[allow(dead_code)]
pub mod remote_view;
#[allow(dead_code)]
pub mod remote_view_attachability;
#[allow(dead_code)]
pub mod remote_view_finalization;
#[allow(dead_code)]
pub mod remote_view_handoff;
#[allow(dead_code)]
pub mod remote_view_lease;
#[allow(dead_code)]
pub mod remote_view_proof;
#[allow(dead_code)]
pub(crate) mod runtime_lifecycle;
#[allow(dead_code)]
pub(crate) mod runtime_reconciliation;
#[allow(dead_code)]
pub mod screenshot;
pub(crate) mod service_abandoned_browser_retirement;
#[allow(dead_code)]
pub mod service_access;
#[allow(dead_code)]
pub mod service_activity;
mod service_boot_epoch;
pub(crate) mod service_browser_retirement;
#[allow(dead_code)]
pub mod service_config;
#[allow(dead_code)]
pub mod service_contracts;
#[allow(dead_code)] // Slice I wires effects after Slice H publishes the contract.
mod service_crash_regeneration;
#[allow(dead_code)]
pub mod service_diagnostics;
mod service_download_artifact;
#[allow(dead_code)]
pub mod service_failure;
#[allow(dead_code)]
pub mod service_failure_journal;
#[allow(dead_code)]
pub mod service_file_transfer;
#[allow(dead_code)]
pub mod service_health;
#[allow(dead_code)]
pub mod service_incidents;
#[allow(dead_code)]
pub mod service_inventory;
#[allow(dead_code)]
pub mod service_jobs;
#[allow(dead_code)]
pub(crate) mod service_lease_authority_adapter;
#[allow(dead_code)]
pub(crate) mod service_lease_mode;
#[allow(dead_code)]
pub mod service_lifecycle;
#[allow(dead_code)]
pub mod service_model;
#[allow(dead_code)]
pub mod service_monitors;
#[allow(dead_code)]
pub mod service_network_capture;
#[allow(dead_code)]
pub(crate) mod service_principal;
#[allow(dead_code)]
pub mod service_probe;
pub(crate) mod service_profile_access_policy;
#[allow(dead_code)]
pub(crate) mod service_profile_acquisition;
#[allow(dead_code)]
pub(crate) mod service_profile_lease;
pub(crate) mod service_profile_lifecycle;
#[allow(dead_code)]
pub mod service_renderer_crash;
#[allow(dead_code)]
pub mod service_request;
#[allow(dead_code)]
pub(crate) mod service_request_provenance;
#[allow(dead_code)]
pub mod service_resources;
#[allow(dead_code)]
pub mod service_retained_state;
pub(crate) mod service_runtime_backup;
pub(crate) mod service_state_migration;
pub(crate) mod service_state_source;
pub(crate) mod service_state_validation;
#[allow(dead_code)]
pub mod service_status_projection;
#[allow(dead_code)]
pub mod service_store;
pub(crate) mod service_terminal_outcome;
#[allow(dead_code)]
pub mod service_trace;
#[allow(dead_code)]
pub mod service_ui_action;
#[allow(dead_code)]
pub mod snapshot;
#[allow(dead_code)]
pub mod state;
#[allow(dead_code)]
pub mod storage;
#[allow(dead_code)]
pub mod stream;
#[allow(dead_code)]
pub mod stream_runtime;
#[allow(dead_code)]
pub mod tracing;
#[allow(dead_code)]
pub mod webdriver;
pub(crate) mod x11_scene;

#[cfg(test)]
mod e2e_tests;
#[cfg(test)]
mod parity_tests;

mod workspace_profile_library;

mod teaching_capture;
pub(crate) mod teaching_jobs;
mod workspace_siteguides;
