//! User-scoped runtime-host identity and logical lane registry.
//!
//! Named sessions remain public identities, but host admission routes them
//! through one authenticated endpoint. Each lane owns its own serialized
//! control-plane worker, so a stalled lane cannot block unrelated lanes.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

pub(crate) const RUNTIME_HOST_ENDPOINT_KEY: &str = "runtime-host";
pub(crate) const RUNTIME_HOST_LANE_FIELD: &str = "_agentBrowserRuntimeLane";
pub(crate) const RUNTIME_HOST_LANE_CONFIG_FIELD: &str = "_agentBrowserRuntimeLaneConfig";
pub(crate) const SERVICE_REQUEST_EXPLICIT_PROFILE_ROUTING_FIELD: &str =
    "_agentBrowserServiceRequestExplicitProfileRouting";
pub(crate) const RUNTIME_HOST_ENV: &str = "AGENT_BROWSER_RUNTIME_HOST";
pub(crate) const RUNTIME_HOST_PROCESS_ENV: &str = "AGENT_BROWSER_RUNTIME_HOST_PROCESS";
pub(crate) const RECORD_PROTOCOL_FIELD: &str = "_agentBrowserRuntimeRecordProtocol";
pub(crate) const RECORD_PROTOCOL_VERSION: u64 = 10;
#[cfg(test)]
pub(crate) const DEFAULT_MAX_RUNTIME_LANES: usize = 64;

pub(crate) fn admission_enabled() -> bool {
    match std::env::var(RUNTIME_HOST_ENV) {
        Ok(value) => matches!(value.trim(), "1" | "true" | "yes"),
        Err(_) => {
            #[cfg(test)]
            {
                false
            }
            #[cfg(not(test))]
            {
                crate::runtime_host_ingress::selected_socket_dir().is_some()
            }
        }
    }
}

pub(crate) fn endpoint_key(session: &str) -> &str {
    if admission_enabled() {
        RUNTIME_HOST_ENDPOINT_KEY
    } else {
        session
    }
}

pub(crate) fn attach_lane(mut command: Value, session: &str) -> Value {
    if admission_enabled() {
        if let Some(object) = command.as_object_mut() {
            object.insert(
                RUNTIME_HOST_LANE_FIELD.to_string(),
                Value::String(session.to_string()),
            );
        }
    }
    command
}

pub(crate) fn attach_lane_config(mut command: Value, config: &RuntimeLaneConfig) -> Value {
    if admission_enabled() {
        if let Some(object) = command.as_object_mut() {
            if let Ok(value) = serde_json::to_value(config) {
                object.insert(RUNTIME_HOST_LANE_CONFIG_FIELD.to_string(), value);
            }
        }
    }
    command
}

pub(crate) fn take_lane(command: &mut Value, fallback: &str) -> Result<String, String> {
    let lane = command
        .as_object_mut()
        .and_then(|object| object.remove(RUNTIME_HOST_LANE_FIELD))
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| fallback.to_string());
    if !crate::validation::is_valid_session_name(&lane) {
        return Err(format!("runtime_host_lane_invalid: {lane}"));
    }
    Ok(lane)
}

pub(crate) fn take_lane_config(command: &mut Value) -> Result<Option<RuntimeLaneConfig>, String> {
    let Some(value) = command
        .as_object_mut()
        .and_then(|object| object.remove(RUNTIME_HOST_LANE_CONFIG_FIELD))
    else {
        return Ok(None);
    };
    serde_json::from_value(value)
        .map(Some)
        .map_err(|error| format!("runtime_host_lane_config_invalid: {error}"))
}

/// Whether daemon-lane profile defaults may be projected into this command.
///
/// Desktop observation and interaction actions resolve an already retained
/// service browser by opaque identity. Their bounded contracts deliberately
/// reject profile and runtime-profile routing, so lane defaults must remain
/// control-plane metadata instead of becoming caller-visible action fields.
pub(crate) fn command_accepts_lane_profile_defaults(command: &Value) -> bool {
    let action = command.get("action").and_then(Value::as_str).unwrap_or("");
    // Native managed admission owns disposable selection and name-based reuse.
    // Cached daemon defaults must not become an implicit catalog constraint.
    if crate::native::browser_session_remote_view::remote_view_settings_present()
        && (matches!(
            action,
            "remote_view_open"
                | "browser_session_navigate"
                | "browser_session_close"
                | "browser_session_tab_new"
                | "browser_session_tab_close"
                | "batch"
        ) || (command.get("sessionName").is_some()
            && crate::native::browser_session_host::ordinary_managed_action(action)
            && !matches!(action, "launch" | "connect")))
    {
        return false;
    }
    !matches!(
        command.get("action").and_then(Value::as_str),
        Some(
            "desktop_capture"
                | "desktop_locate"
                | "desktop_evidence_observe"
                | "desktop_prompt_observe"
                | "desktop_interact"
                | "view_focus"
        )
    )
}

/// Reconcile profile fields at the final shared-host boundary.
///
/// Service-request normalization records whether profile routing came from
/// the caller before any cached lane default can be attached. A retained
/// `view_focus` without caller-authored profile routing must follow its proven
/// browser/session owner, so discard defaults inherited from another lane.
/// Direct commands and explicitly profiled service requests stay fail-closed.
pub(crate) fn reconcile_lane_profile_defaults(command: &mut Value, config: &RuntimeLaneConfig) {
    let explicit_service_profile_routing = command
        .as_object_mut()
        .and_then(|object| object.remove(SERVICE_REQUEST_EXPLICIT_PROFILE_ROUTING_FIELD))
        .and_then(|value| value.as_bool());
    let inherited_service_routing = !command_accepts_lane_profile_defaults(command)
        && explicit_service_profile_routing == Some(false);
    if inherited_service_routing {
        if let Some(object) = command.as_object_mut() {
            object.remove("runtimeProfile");
            object.remove("profileId");
            object.remove("profile");
        }
    }
    if !command_accepts_lane_profile_defaults(command) {
        return;
    }
    if let Some(object) = command.as_object_mut() {
        if let Some(runtime_profile) = config.runtime_profile.as_ref() {
            object
                .entry("runtimeProfile".to_string())
                .or_insert_with(|| Value::String(runtime_profile.clone()));
        }
        if let Some(profile) = config.profile.as_ref() {
            object
                .entry("profile".to_string())
                .or_insert_with(|| Value::String(profile.clone()));
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RuntimeLaneConfig {
    pub(crate) runtime_profile: Option<String>,
    pub(crate) profile: Option<String>,
    pub(crate) session_name: Option<String>,
    pub(crate) allowed_domains: Option<String>,
    pub(crate) action_policy: Option<String>,
    pub(crate) confirm_actions: Option<String>,
    pub(crate) no_auto_dialog: bool,
    pub(crate) engine: Option<String>,
    pub(crate) default_timeout_ms: Option<u64>,
    pub(crate) stream_port: Option<u16>,
    pub(crate) service_reconcile_interval_ms: Option<u64>,
    pub(crate) service_job_timeout_ms: Option<u64>,
    pub(crate) service_monitor_interval_ms: Option<u64>,
    pub(crate) recovery_retry_budget: u64,
    pub(crate) recovery_base_backoff_ms: u64,
    pub(crate) recovery_max_backoff_ms: u64,
    pub(crate) recovery_retry_budget_source: String,
    pub(crate) recovery_base_backoff_ms_source: String,
    pub(crate) recovery_max_backoff_ms_source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RuntimeHostManifest {
    pub(crate) schema_version: String,
    pub(crate) host_id: String,
    pub(crate) pid: u32,
    pub(crate) executable_generation: String,
    pub(crate) socket_identity: String,
    pub(crate) authentication_record: String,
    /// Informational startup snapshot; live admission reads system defaults.
    pub(crate) max_lanes: usize,
    #[serde(default = "startup_capacity_scope")]
    pub(crate) max_lanes_scope: String,
}
fn startup_capacity_scope() -> String {
    "startup_snapshot".into()
}
/// Global host capacity deliberately ignores per-task overrides.
pub(crate) fn current_lane_capacity() -> Result<(usize, &'static str), String> {
    crate::native::browser_session_store::BrowserSessionSqliteStore::default_sqlite()?
        .runtime_lane_capacity_policy()
}

pub(crate) fn write_manifest(
    socket_dir: &Path,
    executable_generation: String,
) -> Result<(PathBuf, RuntimeHostManifest), String> {
    let path = socket_dir.join("runtime-host.json");
    let socket_path = socket_dir.join(format!("{RUNTIME_HOST_ENDPOINT_KEY}.sock"));
    let manifest = RuntimeHostManifest {
        schema_version: "agent-browser.runtime-host.v1".to_string(),
        host_id: format!("runtime-host:{}", std::process::id()),
        pid: std::process::id(),
        executable_generation,
        socket_identity: runtime_host_socket_identity(&socket_path)?,
        authentication_record: format!("{RUNTIME_HOST_ENDPOINT_KEY}.token"),
        max_lanes: current_lane_capacity()?.0,
        max_lanes_scope: startup_capacity_scope(),
    };
    let bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| format!("runtime_host_manifest_encode_failed: {error}"))?;
    fs::write(&path, bytes)
        .map_err(|error| format!("runtime_host_manifest_write_failed: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("runtime_host_manifest_permissions_failed: {error}"))?;
    }
    Ok((path, manifest))
}

#[cfg(unix)]
fn runtime_host_socket_identity(path: &Path) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::metadata(path)
        .map_err(|error| format!("runtime_host_socket_identity_failed: {error}"))?;
    Ok(format!("unix:{}:{}", metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn runtime_host_socket_identity(path: &Path) -> Result<String, String> {
    Ok(path.display().to_string())
}

pub(crate) fn remove_manifest_if_owned(path: &Path) {
    let owned = fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<RuntimeHostManifest>(&bytes).ok())
        .is_some_and(|manifest| manifest.pid == std::process::id());
    if owned {
        let _ = fs::remove_file(path);
    }
}

#[derive(Debug)]
pub(crate) struct RuntimeLaneRegistry<T> {
    max_lanes: usize,
    lanes: RwLock<BTreeMap<String, T>>,
}

/// Admission is minted before lane construction under the router creation lock.
/// A later policy reduction cannot discard an already constructed owner lane.
pub(crate) struct RuntimeLaneAdmission {
    lane: String,
}

impl<T: Clone> RuntimeLaneRegistry<T> {
    pub(crate) fn new(max_lanes: usize) -> Self {
        Self {
            max_lanes,
            lanes: RwLock::new(BTreeMap::new()),
        }
    }

    pub(crate) fn get(&self, lane: &str) -> Option<T> {
        self.lanes.read().ok()?.get(lane).cloned()
    }

    pub(crate) fn insert(&self, lane: String, value: T) -> Result<T, String> {
        let mut lanes = self
            .lanes
            .write()
            .map_err(|_| "runtime_host_lane_registry_poisoned".to_string())?;
        if let Some(existing) = lanes.get(&lane) {
            return Ok(existing.clone());
        }
        if lanes.len() >= self.max_lanes {
            return Err("runtime_host_lane_capacity_exhausted".to_string());
        }
        lanes.insert(lane, value.clone());
        Ok(value)
    }

    pub(crate) fn admit_new_lane(
        &self,
        lane: &str,
        limit: usize,
        policy_source: &str,
    ) -> Result<RuntimeLaneAdmission, String> {
        let lanes = self
            .lanes
            .read()
            .map_err(|_| "runtime_host_lane_registry_poisoned".to_string())?;
        if !lanes.contains_key(lane) && lanes.len() >= limit {
            return Err(format!("runtime_host_lane_capacity_exhausted:activeCount={};limit={limit};policySource={policy_source}; inspect task_operation capacity scope=defaults and increase maximumRuntimeLanes, or explicitly close an owned lane; existing lanes retained; no new lane constructed",lanes.len()));
        }
        Ok(RuntimeLaneAdmission {
            lane: lane.to_owned(),
        })
    }

    /// Reconfiguring an existing lane does not consume new lane capacity.
    pub(crate) fn admit_existing_lane(&self, lane: &str) -> Result<RuntimeLaneAdmission, String> {
        let lanes = self
            .lanes
            .read()
            .map_err(|_| "runtime_host_lane_registry_poisoned".to_string())?;
        if !lanes.contains_key(lane) {
            return Err("runtime_host_bootstrap_lane_disappeared".to_string());
        }
        Ok(RuntimeLaneAdmission {
            lane: lane.to_owned(),
        })
    }

    /// Consume an admitted snapshot, without a post-construction policy veto.
    pub(crate) fn insert_admitted(
        &self,
        admission: RuntimeLaneAdmission,
        value: T,
    ) -> Result<T, String> {
        let mut lanes = self
            .lanes
            .write()
            .map_err(|_| "runtime_host_lane_registry_poisoned".to_string())?;
        Ok(lanes.entry(admission.lane).or_insert(value).clone())
    }

    pub(crate) fn remove(&self, lane: &str) -> Option<T> {
        self.lanes.write().ok()?.remove(lane)
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.lanes
            .read()
            .map(|lanes| lanes.is_empty())
            .unwrap_or(false)
    }

    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> Vec<String> {
        self.lanes
            .read()
            .map(|lanes| lanes.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub(crate) fn lanes_for_shutdown(&self) -> Result<Vec<T>, String> {
        self.lanes
            .read()
            .map(|lanes| lanes.values().cloned().collect())
            .map_err(|_| "runtime_host_lane_registry_poisoned".into())
    }

    pub(crate) fn take_all(&self) -> Vec<T> {
        self.lanes
            .write()
            .map(|mut lanes| std::mem::take(&mut *lanes).into_values().collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::EnvGuard;
    use std::sync::Arc;

    #[test]
    fn host_admission_maps_named_sessions_to_one_endpoint() {
        let guard = EnvGuard::new(&[RUNTIME_HOST_ENV]);
        guard.set(RUNTIME_HOST_ENV, "1");
        assert_eq!(endpoint_key("alpha"), RUNTIME_HOST_ENDPOINT_KEY);
        assert_eq!(endpoint_key("beta"), RUNTIME_HOST_ENDPOINT_KEY);
        let command = attach_lane(serde_json::json!({"action": "get_url"}), "beta");
        assert_eq!(command[RUNTIME_HOST_LANE_FIELD], "beta");
    }

    #[test]
    fn disabled_admission_preserves_the_forwarding_only_legacy_endpoint() {
        let guard = EnvGuard::new(&[RUNTIME_HOST_ENV]);
        guard.set(RUNTIME_HOST_ENV, "0");
        assert_eq!(endpoint_key("alpha"), "alpha");
        assert!(attach_lane(serde_json::json!({}), "alpha")
            .get(RUNTIME_HOST_LANE_FIELD)
            .is_none());
    }

    #[test]
    fn lane_admission_rejects_invalid_or_injected_names() {
        let mut command = serde_json::json!({
            RUNTIME_HOST_LANE_FIELD: "../other-user"
        });
        assert_eq!(
            take_lane(&mut command, "default").unwrap_err(),
            "runtime_host_lane_invalid: ../other-user"
        );
        assert!(command.get(RUNTIME_HOST_LANE_FIELD).is_none());
    }

    #[test]
    fn lane_configuration_round_trips_and_is_removed_before_dispatch() {
        let guard = EnvGuard::new(&[RUNTIME_HOST_ENV]);
        guard.set(RUNTIME_HOST_ENV, "1");
        let config = RuntimeLaneConfig {
            runtime_profile: Some("profile-a".to_string()),
            profile: Some("/tmp/profile-a".to_string()),
            session_name: Some("durable-auth".to_string()),
            allowed_domains: Some("example.com,*.example.com".to_string()),
            action_policy: Some("/tmp/policy.json".to_string()),
            confirm_actions: Some("click,fill".to_string()),
            no_auto_dialog: true,
            engine: Some("chrome".to_string()),
            default_timeout_ms: Some(12_345),
            stream_port: Some(39_716),
            service_reconcile_interval_ms: Some(1_000),
            service_job_timeout_ms: Some(2_000),
            service_monitor_interval_ms: Some(3_000),
            recovery_retry_budget: 4,
            recovery_base_backoff_ms: 500,
            recovery_max_backoff_ms: 5_000,
            recovery_retry_budget_source: "cli".to_string(),
            recovery_base_backoff_ms_source: "config".to_string(),
            recovery_max_backoff_ms_source: "env".to_string(),
        };
        let mut command = attach_lane_config(serde_json::json!({"action": "status"}), &config);
        assert_eq!(take_lane_config(&mut command).unwrap(), Some(config));
        assert!(command.get(RUNTIME_HOST_LANE_CONFIG_FIELD).is_none());
    }

    #[test]
    fn native_managed_requests_do_not_inherit_cached_lane_profiles() {
        let guard = EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_ORIGIN"]);
        guard.set("AGENT_BROWSER_REMOTE_VIEW_ORIGIN", "http://127.0.0.1:19103");
        let config = RuntimeLaneConfig {
            runtime_profile: Some("default".into()),
            profile: Some("/startup/default/user-data".into()),
            ..RuntimeLaneConfig::default()
        };
        for action in [
            "remote_view_open",
            "navigate",
            "get_url",
            "browser_session_close",
            "browser_session_navigate",
            "browser_session_tab_new",
            "browser_session_tab_close",
            "batch",
        ] {
            let mut command = serde_json::json!({"action":action,"sessionName":"task"});
            reconcile_lane_profile_defaults(&mut command, &config);
            assert!(command.get("runtimeProfile").is_none(), "{action}");
            assert!(command.get("profile").is_none(), "{action}");

            command["runtimeProfile"] = serde_json::json!("explicit");
            reconcile_lane_profile_defaults(&mut command, &config);
            assert_eq!(command["runtimeProfile"], "explicit");

            command[SERVICE_REQUEST_EXPLICIT_PROFILE_ROUTING_FIELD] = serde_json::json!(false);
            reconcile_lane_profile_defaults(&mut command, &config);
            assert!(command.get("runtimeProfile").is_none(), "{action}");
        }
    }

    #[test]
    fn bounded_desktop_commands_do_not_accept_lane_profile_defaults() {
        let guard = EnvGuard::new(&["AGENT_BROWSER_REMOTE_VIEW_ORIGIN"]);
        guard.remove("AGENT_BROWSER_REMOTE_VIEW_ORIGIN");
        for action in [
            "desktop_capture",
            "desktop_locate",
            "desktop_evidence_observe",
            "desktop_prompt_observe",
            "desktop_interact",
        ] {
            assert!(!command_accepts_lane_profile_defaults(
                &serde_json::json!({"action": action})
            ));
        }
        assert!(command_accepts_lane_profile_defaults(
            &serde_json::json!({"action": "navigate"})
        ));
        assert!(command_accepts_lane_profile_defaults(
            &serde_json::json!({"action": "remote_view_open"})
        ));
    }

    #[test]
    fn exact_lane_view_focus_does_not_accept_stale_lane_profile_defaults() {
        assert!(!command_accepts_lane_profile_defaults(
            &serde_json::json!({"action": "view_focus"})
        ));

        assert!(!command_accepts_lane_profile_defaults(
            &serde_json::json!({"action": "view_focus", "runtimeProfile": "explicit-profile"})
        ));
    }

    #[test]
    fn normalized_view_focus_strips_only_inherited_profile_routing() {
        let config = RuntimeLaneConfig {
            runtime_profile: Some("obsolete-lane-default".to_string()),
            profile: Some("/tmp/obsolete-lane-default".to_string()),
            ..RuntimeLaneConfig::default()
        };
        let mut inherited = serde_json::json!({
            "action": "view_focus",
            "runtimeProfile": "obsolete-lane-default",
            "profile": "/tmp/obsolete-lane-default",
            SERVICE_REQUEST_EXPLICIT_PROFILE_ROUTING_FIELD: false
        });
        reconcile_lane_profile_defaults(&mut inherited, &config);
        assert!(inherited.get("runtimeProfile").is_none());
        assert!(inherited.get("profile").is_none());
        assert!(inherited
            .get(SERVICE_REQUEST_EXPLICIT_PROFILE_ROUTING_FIELD)
            .is_none());

        let mut explicit = serde_json::json!({
            "action": "view_focus",
            "runtimeProfile": "caller-selected-profile",
            SERVICE_REQUEST_EXPLICIT_PROFILE_ROUTING_FIELD: true
        });
        reconcile_lane_profile_defaults(&mut explicit, &config);
        assert_eq!(explicit["runtimeProfile"], "caller-selected-profile");

        let mut direct = serde_json::json!({
            "action": "view_focus",
            "runtimeProfile": "direct-command-profile"
        });
        reconcile_lane_profile_defaults(&mut direct, &config);
        assert_eq!(direct["runtimeProfile"], "direct-command-profile");
    }

    #[tokio::test]
    async fn three_lanes_share_one_registry_and_a_stalled_lane_does_not_starve_another() {
        let registry = RuntimeLaneRegistry::new(3);
        let alpha = registry
            .insert("alpha".to_string(), Arc::new(tokio::sync::Mutex::new(())))
            .unwrap();
        registry
            .insert("beta".to_string(), Arc::new(tokio::sync::Mutex::new(())))
            .unwrap();
        let gamma = registry
            .insert("gamma".to_string(), Arc::new(tokio::sync::Mutex::new(())))
            .unwrap();
        let _alpha_stalled = alpha.lock().await;
        let _gamma_available =
            tokio::time::timeout(std::time::Duration::from_millis(50), gamma.lock())
                .await
                .expect("an unrelated lane must remain schedulable");
        assert_eq!(registry.snapshot(), vec!["alpha", "beta", "gamma"]);
        assert_eq!(
            registry
                .insert("delta".to_string(), Arc::new(tokio::sync::Mutex::new(())))
                .unwrap_err(),
            "runtime_host_lane_capacity_exhausted"
        );
    }

    #[test]
    fn duplicate_lane_admission_is_idempotent_and_lane_close_is_scoped() {
        let registry = RuntimeLaneRegistry::new(3);
        assert_eq!(registry.insert("alpha".to_string(), 1).unwrap(), 1);
        assert_eq!(registry.insert("alpha".to_string(), 2).unwrap(), 1);
        assert_eq!(registry.insert("beta".to_string(), 3).unwrap(), 3);
        assert_eq!(registry.snapshot(), vec!["alpha", "beta"]);
        assert_eq!(registry.remove("alpha"), Some(1));
        assert_eq!(registry.get("beta"), Some(3));
    }

    #[test]
    fn live_lane_admission_extends_and_lowering_preserves_originals() {
        let registry = RuntimeLaneRegistry::new(1);
        let first = registry
            .admit_new_lane("original", 1, "system_default")
            .unwrap();
        registry.insert_admitted(first, 1).unwrap();
        let refusal = registry
            .admit_new_lane("next", 1, "system_default")
            .err()
            .unwrap();
        assert!(refusal.contains("activeCount=1;limit=1;policySource=system_default"));
        let admitted = registry
            .admit_new_lane("next", 2, "system_default")
            .unwrap();
        // A subsequent lower policy does not invalidate the pre-effect admission.
        assert!(registry
            .admit_new_lane("third", 1, "system_default")
            .is_err());
        registry.insert_admitted(admitted, 2).unwrap();
        let duplicate = registry
            .admit_new_lane("original", 1, "system_default")
            .unwrap();
        assert_eq!(registry.insert_admitted(duplicate, 99).unwrap(), 1);
        assert_eq!(registry.get("next"), Some(2));
        assert_eq!(registry.snapshot(), vec!["next", "original"]);
    }

    #[test]
    fn taking_all_lanes_is_an_idempotent_host_shutdown_boundary() {
        let registry = RuntimeLaneRegistry::new(2);
        registry.insert("alpha".to_string(), 1).unwrap();
        registry.insert("beta".to_string(), 2).unwrap();
        assert_eq!(registry.take_all(), vec![1, 2]);
        assert!(registry.take_all().is_empty());
        assert!(registry.snapshot().is_empty());
    }
}
