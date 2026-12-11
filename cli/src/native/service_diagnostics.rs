#![allow(unused_imports)]
use super::action_runtime::runtime::{
    service_browser_id, validate_service_tab_handle_for_daemon, DaemonState,
    RuntimeHandoffDescriptor, TrackedRequest,
};
use super::browser_navigation::handle_reload;
use super::interaction::{
    handle_clear, handle_click, handle_dialog, handle_fill, handle_focus, handle_select,
    handle_type, handle_wait,
};
use super::network::matches_status_filter;
use super::observation_sanitizer;
use super::service_model::{LeaseState, ServiceState};
use crate::native::interaction;
use crate::native::screenshot::{self, ScreenshotOptions};
use crate::native::service_store::{LockedServiceStateRepository, ServiceStateRepository};
use crate::native::state;
use crate::runtime_owner_transfer::ProfileOwnerState;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
pub(crate) async fn handle_service_diagnostics(
    cmd: &Value,
    state: &mut DaemonState,
) -> Result<Value, String> {
    let handle = cmd
        .get("serviceTabHandle")
        .and_then(Value::as_object)
        .ok_or_else(|| "diagnostics requires serviceTabHandle".to_string())?;
    validate_service_tab_handle_for_daemon(handle, cmd, state)?;
    // A retained connection may contain only a different client's target.
    // Revalidate and attach this authorized target before observing it, while
    // preserving state-only diagnostics when no browser is connected.
    if state.browser.is_some() {
        crate::native::service_probe::ensure_retained_service_tab_browser(cmd, state).await?;
    }
    let target_id = handle.get("targetId").and_then(Value::as_str);
    let observed_at = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());
    let max_console_entries = bounded_usize(cmd, "maxConsoleEntries", 10, 50);
    let max_error_entries = bounded_usize(cmd, "maxErrorEntries", 10, 50);
    let max_request_entries = bounded_usize(cmd, "maxRequestEntries", 10, 50);
    let include_screenshot = cmd
        .get("includeScreenshot")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (url, title, active_target_id, active_session_id, screenshot) =
        if let Some(mgr) = state.browser.as_mut() {
            if let Some(target_id) = target_id {
                if mgr.active_target_id().ok() != Some(target_id) {
                    let _ = mgr.tab_switch_target_id(target_id).await?;
                }
            }
            let active_target_id = mgr.active_target_id().ok().map(ToString::to_string);
            let active_session_id = mgr.active_session_id().ok().map(ToString::to_string);
            let url = mgr.get_url().await.unwrap_or_default();
            let title = mgr.get_title().await.unwrap_or_default();
            let screenshot = if include_screenshot {
                if let Some(session_id) = active_session_id.as_deref() {
                    let options = ScreenshotOptions {
                        selector: None,
                        path: None,
                        full_page: false,
                        format: "png".to_string(),
                        quality: None,
                        annotate: false,
                        output_dir: cmd
                            .get("screenshotDir")
                            .and_then(Value::as_str)
                            .map(String::from),
                    };
                    Some(
                        capture_diagnostic_screenshot(
                            &mgr.client,
                            session_id,
                            &state.ref_map,
                            &options,
                            &state.iframe_sessions,
                        )
                        .await,
                    )
                } else {
                    None
                }
            } else {
                None
            };
            (url, title, active_target_id, active_session_id, screenshot)
        } else {
            (String::new(), String::new(), None, None, None)
        };
    let browser_id = handle
        .get("browserId")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .unwrap_or_else(|| service_browser_id(&state.session_id));
    let tab_id = handle
        .get("tabId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let profile_id = handle
        .get("profileId")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let mut service_state = LockedServiceStateRepository::default_json()
        .and_then(|repository| repository.load_snapshot())
        .ok();
    if let Some(service_state) = service_state.as_mut() {
        service_state.refresh_derived_views();
    }
    let browser_record = service_state
        .as_ref()
        .and_then(|service_state| service_state.browsers.get(&browser_id))
        .cloned();
    let tab_record = service_state
        .as_ref()
        .and_then(|service_state| service_state.tabs.get(&tab_id))
        .cloned();
    let session_name = handle
        .get("sessionName")
        .and_then(Value::as_str)
        .or(active_session_id.as_deref())
        .unwrap_or(&state.session_id)
        .to_string();
    let session_record = service_state
        .as_ref()
        .and_then(|service_state| service_state.sessions.get(&session_name))
        .cloned();
    let profile_record = session_record
        .as_ref()
        .and_then(|session| session.profile_id.as_deref())
        .or(profile_id.as_deref())
        .and_then(|profile_id| {
            service_state
                .as_ref()
                .and_then(|service_state| service_state.profiles.get(profile_id))
                .cloned()
        });
    let control_plane_attestation = service_state
        .as_ref()
        .map(|service_state| {
            service_control_plane_attestation(
                service_state,
                handle,
                &browser_id,
                &session_name,
                &tab_id,
                profile_id.as_deref(),
                &observed_at,
            )
        })
        .transpose()?
        .unwrap_or_else(|| unavailable_control_plane_attestation(&observed_at));
    let routes = service_state
        .as_ref()
        .map(|service_state| {
            service_state
                .remote_view_routes
                .values()
                .filter(|route| {
                    route.browser_id.as_deref() == Some(browser_id.as_str())
                        || route.session_id.as_deref() == Some(session_name.as_str())
                })
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let console = cap_array_items(
        state.event_tracker.get_console_json(),
        "messages",
        max_console_entries,
    );
    let errors = cap_array_items(
        state.event_tracker.get_errors_json(),
        "errors",
        max_error_entries,
    );
    let requests = recent_request_summaries(&state.tracked_requests, max_request_entries);
    let mut bundle = json!(
        { "ok" : true, "action" : "diagnostics", "observedAt" : observed_at,
        "compact" : true, "browserId" : browser_id, "sessionName" : session_name,
        "tabId" : tab_id, "targetId" : target_id.or(active_target_id.as_deref()),
        "activeSessionId" : active_session_id, "profileId" : profile_id,
        "profileOrigin" : handle.get("profileOrigin").cloned()
        .unwrap_or(Value::Null), "url" : if url.is_empty() { handle.get("url")
        .cloned().unwrap_or(Value::Null) } else { json!(url) }, "title" : if title
        .is_empty() { handle.get("title").cloned().unwrap_or(Value::Null) } else {
        json!(title) }, "serviceTabHandle" : cmd.get("serviceTabHandle").cloned()
        .unwrap_or(Value::Null), "traceFilter" : handle.get("traceFilter").cloned()
        .unwrap_or(Value::Null), "browser" : browser_record.as_ref().map(| browser |
        json!({ "id" : browser.id, "profileId" : browser.profile_id, "host" : browser
        .host, "health" : browser.health, "displayIsolation" : browser
        .display_isolation, "displayName" : browser.display_name,
        "displayAllocationId" : browser.display_allocation_id, "pid" : browser.pid,
        "activeSessionIds" : browser.active_session_ids, "viewStreams" : browser
        .view_streams, "lastError" : browser.last_error, "lastHealthObservation" :
        browser.last_health_observation, })), "session" : session_record.as_ref()
        .map(| session | json!({ "id" : session.id, "serviceName" : session
        .service_name, "agentName" : session.agent_name, "taskName" : session
        .task_name, "lease" : session.lease, "cleanup" : session.cleanup, "profileId"
        : session.profile_id, "browserIds" : session.browser_ids, "tabIds" : session
        .tab_ids, })), "tab" : tab_record.as_ref().map(| tab | json!({ "id" : tab.id,
        "browserId" : tab.browser_id, "targetId" : tab.target_id, "lifecycle" : tab
        .lifecycle, "url" : tab.url, "title" : tab.title, "ownerSessionId" : tab
        .owner_session_id, "latestSnapshotId" : tab.latest_snapshot_id,
        "latestScreenshotId" : tab.latest_screenshot_id, "challengeId" : tab
        .challenge_id, })), "profile" : profile_record.as_ref().map(| profile |
        json!({ "id" : profile.id, "name" : profile.name, "profileOrigin" : profile
        .profile_origin, "targetServiceIds" : profile.target_service_ids,
        "authenticatedServiceIds" : profile.authenticated_service_ids, "accountIds" :
        profile.account_ids, "browserBuild" : profile.browser_build, "allocation" :
        profile.allocation, "targetReadiness" : profile.target_readiness,
        "registration" : profile.registration, "browserCompatibilityEvidence" :
        profile.browser_compatibility_evidence, })), "controlPlaneAttestation" :
        control_plane_attestation, "remoteViewRoutes" : routes,
        "snapshotSummary" : { "refCount" : state.ref_map.entries_sorted().len(),
        "hasActiveFrame" : state.active_frame_id.is_some(), "latestSnapshotId" :
        tab_record.as_ref().and_then(| tab | tab.latest_snapshot_id.clone()), },
        "screenshot" : screenshot.unwrap_or_else(|| json!({ "captured" : false,
        "reason" : if include_screenshot { "unavailable" } else { "not_requested" },
        })), "console" : console, "errors" : errors, "requests" : { "count" : state
        .tracked_requests.len(), "returned" : requests.len(), "items" : requests, },
        "caller" : { "serviceName" : cmd.get("serviceName").cloned()
        .unwrap_or(Value::Null), "agentName" : cmd.get("agentName").cloned()
        .unwrap_or(Value::Null), "taskName" : cmd.get("taskName").cloned()
        .unwrap_or(Value::Null), "jobId" : cmd.get("id").cloned()
        .unwrap_or(Value::Null), }, }
    );
    let Some(sanitizer) = observation_sanitizer::load_if_enabled()? else {
        return Ok(bundle);
    };
    for pointer in [
        "/url",
        "/title",
        "/tab/url",
        "/tab/title",
        "/serviceTabHandle/url",
        "/serviceTabHandle/title",
        "/browser/host",
        "/browser/lastError",
        "/console",
        "/errors",
        "/requests/items",
        "/screenshot/error",
    ] {
        if let Some(value) = bundle.pointer_mut(pointer) {
            *value = sanitizer.sanitize_json(value.take())?;
        }
    }
    Ok(bundle)
}

pub(super) async fn capture_diagnostic_screenshot(
    client: &agent_browser_cdp::client::CdpClient,
    session: &str,
    refs: &super::element::RefMap,
    options: &ScreenshotOptions,
    iframe_sessions: &std::collections::HashMap<String, String>,
) -> Value {
    match screenshot::take_screenshot(client, session, refs, options, iframe_sessions).await {
        Ok(result) => json!({ "captured": true, "path": result.path }),
        Err(error) => json!({ "captured": false, "error": error }),
    }
}

fn unavailable_control_plane_attestation(observed_at: &str) -> Value {
    json!({
        "schemaVersion": "agent-browser.service-control-plane-attestation.v1",
        "observedAt": observed_at,
        "complete": false,
        "browserOwner": Value::Null,
        "processIdentity": Value::Null,
        "profileLease": Value::Null,
        "handoffReceipt": Value::Null,
        "ownerCustody": Value::Null,
        "missingProofs": [
            "service_state",
            "browser_owner",
            "process_identity",
            "profile_lease",
            "owner_custody",
        ],
    })
}

/// Project the exact current effect authority for one service tab handle.
///
/// Every proof is derived from the same persisted service snapshot. Missing or
/// conflicting owner, process, profile-lease, or custody evidence keeps the
/// attestation incomplete so callers can fail closed before an input action.
/// Join current lease and owner custody from one snapshot. A caller handle's
/// lease mode is historical metadata, not authority to override current state.
/// A managed launch proves custody through its exact lifecycle record; only an
/// actual owner transfer can supply a handoff receipt.
fn service_control_plane_attestation(
    service_state: &ServiceState,
    handle: &Map<String, Value>,
    browser_id: &str,
    session_name: &str,
    tab_id: &str,
    profile_id: Option<&str>,
    observed_at: &str,
) -> Result<Value, String> {
    let browser = service_state.browsers.get(browser_id);
    let session = service_state.sessions.get(session_name);
    let tab = service_state.tabs.get(tab_id);
    let requested_profile_id = profile_id;
    let profile_id = session.and_then(|session| session.profile_id.as_deref());
    // Handles can carry the runtime name from acquisition while the current
    // session uses its configured catalog ID. Accept only that exact configured
    // alias, never an unrelated name or a caller-selected replacement profile.
    let requested_profile_matches = profile_id.is_some_and(|id| {
        requested_profile_id == Some(id)
            || requested_profile_id.is_some_and(|requested| {
                service_state
                    .profiles
                    .get(id)
                    .and_then(|profile| profile.user_data_dir.as_deref())
                    == Some(requested)
            })
    });
    let runtime_authority =
        service_state.runtime_control_plane_authority(session_name, browser_id)?;
    let owner = runtime_authority.attestation;
    let current_owner = runtime_authority.current_owner;
    let lifecycle = runtime_authority.lifecycle;

    let owner_authoritative = owner.as_ref().is_some_and(|owner| {
        owner.effect_capable
            && owner.owner_state == ProfileOwnerState::Ready
            && owner.logical_browser_id == browser_id
            && owner.daemon_session_route == session_name
    });
    let browser_owner = owner.as_ref().map(|owner| {
        json!({
            "ownerId": owner.owner_id,
            "ownerGeneration": owner.owner_generation,
            "ownerState": owner.owner_state,
            "logicalBrowserId": owner.logical_browser_id,
            "daemonSessionRoute": owner.daemon_session_route,
            "processInstanceDigest": owner.process_instance_digest,
            "effectCapable": owner.effect_capable,
            "authoritative": owner_authoritative,
        })
    });

    let process_identity = service_state.browser_process_identities.get(browser_id);
    let process_projection = process_identity
        .map(|identity| {
            let serialized = serde_json::to_vec(&identity.process_identity).map_err(|error| {
                format!("could not serialize service browser process identity: {error}")
            })?;
            let process_instance_digest = format!("{:x}", Sha256::digest(serialized));
            let matches_owner = browser
                .and_then(|browser| browser.pid)
                .is_some_and(|pid| pid == identity.process_identity.pid)
                && owner
                    .as_ref()
                    .is_some_and(|owner| owner.process_instance_digest == process_instance_digest);
            Ok::<Value, String>(json!({
                "pid": identity.process_identity.pid,
                "startToken": identity.process_identity.start_token,
                "processInstanceDigest": process_instance_digest,
                "matchesOwner": matches_owner,
            }))
        })
        .transpose()?;
    let process_authoritative = process_projection
        .as_ref()
        .and_then(|projection| projection.get("matchesOwner"))
        .and_then(Value::as_bool)
        == Some(true);

    let profile_conflict = profile_id.is_some_and(|profile_id| {
        service_state
            .sessions
            .iter()
            .any(|(candidate_id, candidate)| {
                candidate_id != session_name
                    && candidate.profile_id.as_deref() == Some(profile_id)
                    && candidate.lease == LeaseState::Exclusive
            })
    });
    let current_handle = service_state.service_tab_handle(tab_id);
    let handle_identity_matches = current_handle.as_ref().is_some_and(|current| {
        current.valid
            && current.lease_state == Some(LeaseState::Exclusive)
            && handle.get("browserId").and_then(Value::as_str) == Some(browser_id)
            && handle.get("tabId").and_then(Value::as_str) == Some(tab_id)
            && handle.get("targetId").and_then(Value::as_str) == current.target_id.as_deref()
            && current.target_id.is_some()
            && current.profile_id.as_deref() == profile_id
            && handle.get("profileId").and_then(Value::as_str) == requested_profile_id
            && requested_profile_matches
            && handle.get("sessionName").and_then(Value::as_str) == Some(session_name)
    });
    let lease_active = browser.is_some()
        && tab.is_some()
        && profile_id.is_some_and(|profile_id| service_state.profiles.contains_key(profile_id))
        && session.is_some_and(|session| {
            session.id == session_name
                && session.lease == LeaseState::Exclusive
                && session.profile_id.as_deref() == profile_id
                && session.browser_ids.iter().any(|id| id == browser_id)
                && session.tab_ids.iter().any(|id| id == tab_id)
        })
        && browser.is_some_and(|browser| {
            browser.profile_id.as_deref() == profile_id
                && browser
                    .active_session_ids
                    .iter()
                    .any(|id| id == session_name)
        })
        && tab.is_some_and(|tab| {
            tab.browser_id == browser_id
                && tab
                    .owner_session_id
                    .as_deref()
                    .or(tab.session_id.as_deref())
                    == Some(session_name)
        })
        && handle.get("valid").and_then(Value::as_bool) == Some(true)
        && handle.get("leaseId").and_then(Value::as_str) == Some(session_name)
        && matches!(
            handle.get("leaseState").and_then(Value::as_str),
            Some("shared" | "exclusive")
        )
        && handle_identity_matches
        && !profile_conflict;
    let profile_lease = session.map(|session| {
        json!({
            "id": handle.get("leaseId").cloned().unwrap_or(Value::Null),
            "mode": session.lease,
            "profileId": profile_id,
            "requestedProfileId": requested_profile_id,
            "requestedProfileMatches": requested_profile_matches,
            "suppliedHandleMode": handle.get("leaseState"),
            "handleIdentityMatches": handle_identity_matches,
            "state": if lease_active { "active" } else { "unproven" },
            "holder": {
                "sessionId": session.id,
                "serviceName": session.service_name,
                "agentName": session.agent_name,
                "taskName": session.task_name,
            },
            "lastObservedAt": session.last_lease_observed_at,
            "expiresAt": session.expires_at,
            "conflictSessionIds": session.profile_lease_conflict_session_ids,
        })
    });

    let handoff_receipt = owner
        .as_ref()
        .and_then(|owner| owner.handoff_receipt.as_ref())
        .map(|receipt| {
            json!({
                "id": receipt.receipt_id,
                "sha256": receipt.receipt_sha256,
                "transitionKind": receipt.transition_kind,
                "ownerGeneration": receipt.owner_generation,
                "state": receipt.state,
            })
        });
    let handoff_accepted = handoff_receipt
        .as_ref()
        .and_then(|receipt| receipt.get("state"))
        .and_then(Value::as_str)
        == Some("accepted");

    // A fresh managed browser has no transfer receipt. Require positive launch
    // custody instead of treating missing transfer history as sufficient proof.
    let boot = crate::process_identity::current_boot_epoch();
    let launch_checks = current_owner.zip(lifecycle).map(|(current, lifecycle)| {
        json!({
            "noPendingTransfer": current.pending_transfer.is_none(),
            "noTransferHistory": current.last_transition.is_none(),
            "browserMatches": lifecycle.logical_browser_id == browser_id,
            "profileMatches": lifecycle.profile_identity_digest == current.profile_identity_digest,
            "generationMatches": lifecycle.owner_generation == current.owner_generation,
            "lifecycleReady": lifecycle.lifecycle_state == crate::runtime_owner_transfer::RuntimeLaneLifecycleState::Ready,
            "cleanupOwned": lifecycle.cleanup_obligation_state == crate::runtime_owner_transfer::CleanupObligationState::Owned,
            "bootMatches": boot.is_some() && lifecycle.boot_epoch == boot,
            "launchDigestMatches": lifecycle.package_launch_identity_digest.as_deref().is_some_and(|recorded| {
                super::runtime_lifecycle::package_launch_identity_digest(current, lifecycle.process_group_id)
                    .is_ok_and(|expected| expected == recorded)
            }),
        })
    });
    let launch_matches = launch_checks
        .as_ref()
        .and_then(Value::as_object)
        .is_some_and(|checks| checks.values().all(|value| value == &Value::Bool(true)));
    let custody_verified =
        owner_authoritative && process_authoritative && (handoff_accepted || launch_matches);
    let owner_custody = json!({
        "verified": custody_verified,
        "basis": if handoff_accepted { "owner_transfer" } else if launch_matches { "managed_launch" } else { "unproven" },
        "launchRecordMatches": launch_matches,
        "launchChecks": launch_checks,
        "handoffAccepted": handoff_accepted,
        "source": "native/service_diagnostics.rs:service_control_plane_attestation",
    });

    let display_owner = browser.map(|browser| {
        super::remote_view::display_owner::browser_display_owner(service_state, browser)
    });
    let mut missing_proofs = Vec::new();
    if display_owner
        .as_ref()
        .is_some_and(|proof| proof["verified"] != true)
    {
        missing_proofs.push("display_owner");
    }
    if !owner_authoritative {
        missing_proofs.push("browser_owner");
    }
    if !process_authoritative {
        missing_proofs.push("process_identity");
    }
    if !lease_active {
        missing_proofs.push("profile_lease");
    }
    if !custody_verified {
        missing_proofs.push("owner_custody");
    }
    Ok(json!({
        "schemaVersion": "agent-browser.service-control-plane-attestation.v1",
        "observedAt": observed_at,
        "complete": missing_proofs.is_empty(),
        "browserOwner": browser_owner,
        "processIdentity": process_projection,
        "profileLease": profile_lease,
        "handoffReceipt": handoff_receipt,
        "ownerCustody": owner_custody,
        "displayOwner": display_owner,
        "missingProofs": missing_proofs,
    }))
}
pub(crate) fn bounded_usize(
    cmd: &Value,
    key: &str,
    default_value: usize,
    max_value: usize,
) -> usize {
    cmd.get(key)
        .and_then(Value::as_u64)
        .map(|value| value as usize)
        .filter(|value| *value > 0)
        .unwrap_or(default_value)
        .min(max_value)
}
pub(crate) fn cap_array_items(mut value: Value, key: &str, limit: usize) -> Value {
    let total = value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    if let Some(items) = value.get_mut(key).and_then(Value::as_array_mut) {
        if items.len() > limit {
            let keep_from = items.len().saturating_sub(limit);
            *items = items.split_off(keep_from);
        }
    }
    let returned = value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    if let Some(obj) = value.as_object_mut() {
        obj.insert("count".to_string(), json!(total));
        obj.insert("returned".to_string(), json!(returned));
        obj.insert("truncated".to_string(), json!(total > limit));
    }
    value
}
pub(crate) fn recent_request_summaries(requests: &[TrackedRequest], limit: usize) -> Vec<Value> {
    let keep_from = requests.len().saturating_sub(limit);
    requests
        .iter()
        .skip(keep_from)
        .map(|request| {
            json!(
                { "requestId" : request.request_id, "url" : request.url, "method" :
                request.method, "status" : request.status, "resourceType" : request
                .resource_type, "mimeType" : request.mime_type, }
            )
        })
        .collect()
}
pub(crate) fn truncate_utf8(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::service_model::{
        BrowserHealth, BrowserProcess, BrowserProfile, BrowserSession, BrowserTab,
        ServiceBrowserProcessIdentity, SessionCleanupPolicy, TabLifecycle,
    };
    use crate::process_identity::RecordedProcessIdentity;
    use crate::runtime_adoption::BrowserAdoptionMode;
    use crate::runtime_owner_transfer::{
        CandidateOwnerAttachment, OwnerTransferRequest, ProfileOwner, RuntimeOwnerRegistry,
    };

    fn digest(value: impl AsRef<[u8]>) -> String {
        format!("{:x}", Sha256::digest(value))
    }

    fn process_identity() -> RecordedProcessIdentity {
        RecordedProcessIdentity {
            pid: 4242,
            start_token: "process-start-1".to_string(),
            executable_path: None,
            browser_family: Some("chromium".to_string()),
        }
    }

    fn state_with_attestation(include_handoff: bool) -> ServiceState {
        let process_identity = process_identity();
        let process_instance_digest = digest(serde_json::to_vec(&process_identity).unwrap());
        let profile_identity_digest = digest("profile-1");
        let initial_owner = ProfileOwner {
            owner_id: if include_handoff {
                "owner-old".to_string()
            } else {
                "owner-current".to_string()
            },
            profile_identity_digest: profile_identity_digest.clone(),
            state: ProfileOwnerState::Ready,
            owner_generation: 1,
            browser_id: "browser-1".to_string(),
            daemon_session_route: if include_handoff {
                "session-old".to_string()
            } else {
                "session-1".to_string()
            },
            process_instance_digest: process_instance_digest.clone(),
            browser_family: "chromium".to_string(),
            cdp_endpoint_identity_digest: digest("cdp-1"),
            target_set_digest: digest("target-set-1"),
            pending_transfer: None,
            last_transition: None,
        };
        let mut runtime_owner_registry = RuntimeOwnerRegistry::from_owner(initial_owner);
        if include_handoff {
            let request = OwnerTransferRequest {
                mode: BrowserAdoptionMode::CooperativeTransfer,
                logical_browser_id: "browser-1".to_string(),
                profile_identity_digest,
                expected_owner_id: Some("owner-old".to_string()),
                expected_owner_generation: 1,
                candidate_owner_id: "owner-current".to_string(),
                candidate_daemon_session_route: "session-1".to_string(),
                process_instance_digest: process_instance_digest.clone(),
                browser_family: "chromium".to_string(),
                cdp_endpoint_identity_digest: digest("cdp-1"),
                target_set_digest: digest("target-set-1"),
                selected_target_identity_digest: digest("target-1"),
                transfer_nonce_digest: digest("transfer-1"),
            };
            runtime_owner_registry
                .begin_transfer(request.clone())
                .unwrap();
            runtime_owner_registry
                .commit_candidate(CandidateOwnerAttachment::from_request(&request, 2))
                .unwrap();
        }

        let mut state = ServiceState {
            runtime_owner_registry,
            ..ServiceState::default()
        };
        state.profiles.insert(
            "profile-1".to_string(),
            BrowserProfile {
                id: "profile-1".to_string(),
                name: "Attestation fixture profile".to_string(),
                ..BrowserProfile::default()
            },
        );
        state.browsers.insert(
            "browser-1".to_string(),
            BrowserProcess {
                id: "browser-1".to_string(),
                profile_id: Some("profile-1".to_string()),
                health: BrowserHealth::Ready,
                pid: Some(4242),
                active_session_ids: vec!["session-1".to_string()],
                ..BrowserProcess::default()
            },
        );
        state.browser_process_identities.insert(
            "browser-1".to_string(),
            ServiceBrowserProcessIdentity {
                process_identity,
                user_data_dir: None,
                runtime_profile: Some("runtime-profile-1".to_string()),
            },
        );
        state.sessions.insert(
            "session-1".to_string(),
            BrowserSession {
                id: "session-1".to_string(),
                service_name: Some("service-1".to_string()),
                agent_name: Some("agent-1".to_string()),
                task_name: Some("task-1".to_string()),
                lease: LeaseState::Exclusive,
                profile_id: Some("profile-1".to_string()),
                cleanup: SessionCleanupPolicy::ReleaseOnly,
                browser_ids: vec!["browser-1".to_string()],
                tab_ids: vec!["tab-1".to_string()],
                last_lease_observed_at: Some("2026-08-21T22:00:00Z".to_string()),
                ..BrowserSession::default()
            },
        );
        state.tabs.insert(
            "tab-1".to_string(),
            BrowserTab {
                id: "tab-1".to_string(),
                browser_id: "browser-1".to_string(),
                target_id: Some("target-1".to_string()),
                session_id: Some("session-1".to_string()),
                lifecycle: TabLifecycle::Ready,
                owner_session_id: Some("session-1".to_string()),
                ..BrowserTab::default()
            },
        );
        state
    }

    fn handle() -> Map<String, Value> {
        json!({
            "browserId": "browser-1",
            "sessionName": "session-1",
            "tabId": "tab-1",
            "targetId": "target-1",
            "profileId": "profile-1",
            "leaseId": "session-1",
            "leaseState": "exclusive",
            "valid": true,
        })
        .as_object()
        .unwrap()
        .clone()
    }

    fn attest(state: &ServiceState, handle: &Map<String, Value>) -> Value {
        service_control_plane_attestation(
            state,
            handle,
            "browser-1",
            "session-1",
            "tab-1",
            Some("profile-1"),
            "2026-08-21T22:00:01Z",
        )
        .unwrap()
    }

    fn add_launch_custody(state: &mut ServiceState) {
        use crate::runtime_owner_transfer::{
            CleanupObligationState, RuntimeLaneLifecycleState, RuntimeLifecycleRecord,
        };
        let owner = state
            .runtime_owner_registry
            .owners()
            .values()
            .next()
            .unwrap()
            .clone();
        let record = RuntimeLifecycleRecord {
            logical_browser_id: owner.browser_id.clone(),
            profile_identity_digest: owner.profile_identity_digest.clone(),
            owner_generation: owner.owner_generation,
            lifecycle_state: RuntimeLaneLifecycleState::Ready,
            cleanup_obligation_state: CleanupObligationState::Owned,
            boot_epoch: crate::process_identity::current_boot_epoch(),
            process_group_id: Some(4242),
            package_launch_identity_digest: Some(
                super::super::runtime_lifecycle::package_launch_identity_digest(&owner, Some(4242))
                    .unwrap(),
            ),
            ..RuntimeLifecycleRecord::default()
        };
        crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
            .lifecycle_rows
            .insert(owner.browser_id.clone(), record);
    }

    #[test]
    fn remote_headed_attestation_requires_physical_display_owner_proof() {
        let mut state = state_with_attestation(true);
        let browser = state.browsers.get_mut("browser-1").unwrap();
        browser.host = super::super::service_model::BrowserHost::RemoteHeaded;
        browser.display_name = Some(":12345".to_string());
        browser.display_allocation_id = Some("display-unproven".to_string());
        let result = attest(&state, &handle());
        assert_eq!(result["complete"], false);
        assert!(result["missingProofs"]
            .as_array()
            .unwrap()
            .contains(&json!("display_owner")));
    }

    #[test]
    fn attestation_uses_current_lease_without_trusting_stale_handle_metadata() {
        let state = state_with_attestation(true);
        let mut supplied = handle();
        supplied.insert("leaseState".into(), json!("shared"));
        assert_eq!(attest(&state, &supplied)["complete"], true);
        for (field, value) in [
            ("leaseId", json!("foreign")),
            ("targetId", json!("foreign")),
            ("valid", json!(false)),
            ("leaseState", json!("released")),
        ] {
            let mut invalid = supplied.clone();
            invalid.insert(field.into(), value);
            assert_eq!(attest(&state, &invalid)["complete"], false, "{field}");
        }
        let mut released = state.clone();
        released.sessions.get_mut("session-1").unwrap().lease = LeaseState::Released;
        assert_eq!(attest(&released, &supplied)["complete"], false);
    }

    #[test]
    fn attestation_accepts_only_the_configured_runtime_profile_alias() {
        let mut state = state_with_attestation(true);
        state.profiles.get_mut("profile-1").unwrap().user_data_dir = Some("RuntimeName".into());
        for (requested, expected) in [("RuntimeName", true), ("foreign-profile", false)] {
            let mut supplied = handle();
            supplied.insert("profileId".into(), json!(requested));
            let result = service_control_plane_attestation(
                &state,
                &supplied,
                "browser-1",
                "session-1",
                "tab-1",
                Some(requested),
                "2026-08-21T22:00:01Z",
            )
            .unwrap();
            assert_eq!(result["complete"], expected, "{requested}");
        }
    }

    #[test]
    fn attestation_accepts_exact_launch_custody_without_inventing_handoff() {
        let mut state = state_with_attestation(false);
        add_launch_custody(&mut state);
        let proof = attest(&state, &handle());
        assert_eq!(proof["complete"], true);
        assert_eq!(proof["handoffReceipt"], Value::Null);
        assert_eq!(proof["ownerCustody"]["basis"], "managed_launch");
        assert_eq!(proof["ownerCustody"]["verified"], true);
        for defect in ["generation", "digest", "boot", "cleanup", "missing"] {
            let mut invalid = state.clone();
            let mut registry_fixture = crate::runtime_owner_transfer::edit_registry_fixture(
                &mut invalid.runtime_owner_registry,
            );
            let record = registry_fixture
                .lifecycle_rows
                .get_mut("browser-1")
                .unwrap();
            match defect {
                "generation" => record.owner_generation += 1,
                "digest" => record.package_launch_identity_digest = Some(digest("wrong")),
                "boot" => record.boot_epoch = Some("old-boot".into()),
                "cleanup" => {
                    record.cleanup_obligation_state =
                        crate::runtime_owner_transfer::CleanupObligationState::Unknown
                }
                "missing" => {
                    registry_fixture.lifecycle_rows.clear();
                }
                _ => unreachable!(),
            }
            drop(registry_fixture);
            assert_eq!(attest(&invalid, &handle())["complete"], false, "{defect}");
        }
    }

    #[test]
    fn control_plane_attestation_is_complete_only_for_exact_current_authority() {
        let attestation = service_control_plane_attestation(
            &state_with_attestation(true),
            &handle(),
            "browser-1",
            "session-1",
            "tab-1",
            Some("profile-1"),
            "2026-08-21T22:00:01Z",
        )
        .unwrap();

        assert_eq!(attestation["complete"], true);
        assert_eq!(attestation["missingProofs"], json!([]));
        assert_eq!(attestation["browserOwner"]["authoritative"], true);
        assert_eq!(attestation["processIdentity"]["matchesOwner"], true);
        assert_eq!(attestation["profileLease"]["state"], "active");
        assert_eq!(attestation["handoffReceipt"]["state"], "accepted");
        assert_eq!(
            attestation["handoffReceipt"]["sha256"]
                .as_str()
                .unwrap()
                .len(),
            64
        );
    }

    #[test]
    fn control_plane_attestation_reports_missing_current_handoff() {
        let attestation = service_control_plane_attestation(
            &state_with_attestation(false),
            &handle(),
            "browser-1",
            "session-1",
            "tab-1",
            Some("profile-1"),
            "2026-08-21T22:00:01Z",
        )
        .unwrap();

        assert_eq!(attestation["complete"], false);
        assert_eq!(attestation["handoffReceipt"], Value::Null);
        assert_eq!(attestation["missingProofs"], json!(["owner_custody"]));
    }

    #[test]
    fn control_plane_attestation_rejects_browser_profile_mismatch() {
        let mut state = state_with_attestation(true);
        state.browsers.get_mut("browser-1").unwrap().profile_id =
            Some("different-profile".to_string());

        let attestation = service_control_plane_attestation(
            &state,
            &handle(),
            "browser-1",
            "session-1",
            "tab-1",
            Some("profile-1"),
            "2026-08-21T22:00:01Z",
        )
        .unwrap();

        assert_eq!(attestation["complete"], false);
        assert_eq!(attestation["missingProofs"], json!(["profile_lease"]));
    }
}
