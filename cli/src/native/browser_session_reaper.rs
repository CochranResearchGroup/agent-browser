//! Bounded private readback for automatic browser maintenance, independent of stderr.
pub(super) mod timing;
use agent_browser_service_model::ReapBrowserSessionsResult;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, path::Path, rc::Rc};

use super::service_model::ServiceState;

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or_default()
}

pub(super) fn error_code(reason: &str) -> &str {
    let code = reason.split(':').next().unwrap_or_default();
    if code.len() <= 96
        && (code.starts_with("browser_")
            || code.starts_with("remote_view_")
            || code.starts_with("service_")
            || code.starts_with("tab_close_"))
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        code
    } else {
        "browser_session_reap_failed"
    }
}

fn hold_reason(reason: &str) -> &str {
    match reason {
        "automation_input_blocked"
        | "leave_open"
        | "profile_operation"
        | "active_retention_claim"
        | "retention_claim_time_unavailable"
        | "pending_human_time_unavailable"
        | "pending_human_use"
        | "tab_inactivity_time_unavailable"
        | "legacy_handoff_target_retention"
        | "active_lease"
        | "explicit_session_retention"
        | "lease_observation_invalid"
        | "session_missing"
        | "active_tab_work_lease"
        | "active_job"
        | "active_viewer_lease"
        | "unresolved_viewer_lease"
        | "explicit_view_retention"
        | "active_profile_claim"
        | "active_presentation_slot_lease"
        | "active_remote_view_acquisition" => reason,
        _ => error_code(reason),
    }
}

pub(super) fn public_retention_holds(
    holds: &[agent_browser_service_model::BrowserRetentionHold],
) -> Vec<Value> {
    let digest = |id: &str| format!("{:x}", Sha256::digest(id.as_bytes()));
    holds
        .iter()
        .take(64)
        .map(|hold| {
            json!({"scope":hold.scope, "targetIdSha256":digest(&hold.target_id),
            "browserIdSha256":digest(&hold.browser_id), "reasonCode":hold_reason(&hold.reason_code),
            "evidenceIdSha256":hold.evidence_id.as_deref().map(digest),
            "expiresAtMs":hold.expires_at_ms,"recovery":hold.recovery})
        })
        .collect()
}

/// Historical passive observation for the addressed task or containing browser.
/// Its hold records describe the prior pass and never authorize a new effect.
pub(crate) fn last_observation_for(
    browser_id: &str,
    session_id: &str,
    tab_id: Option<&str>,
) -> Option<Value> {
    use std::io::Read;
    let path = super::service_store::default_service_state_path()
        .ok()?
        .with_file_name("browser-session-reaper.json");
    let file = std::fs::File::open(path).ok()?;
    let mut raw = Vec::new();
    file.take(128 * 1024).read_to_end(&mut raw).ok()?;
    let receipt = serde_json::from_slice(&raw).ok()?;
    scoped_observation(&receipt, browser_id, session_id, tab_id)
}

fn scoped_observation(
    receipt: &Value,
    browser_id: &str,
    session_id: &str,
    tab_id: Option<&str>,
) -> Option<Value> {
    let completed_at_ms = receipt["completedAtMs"].as_u64()?;
    let digest = |id: &str| format!("{:x}", Sha256::digest(id.as_bytes()));
    let browser = digest(browser_id);
    let session = digest(session_id);
    let tab = tab_id.map(digest);
    let holds: Vec<_> = receipt["retentionHolds"]
        .as_array()?
        .iter()
        .filter(|hold| {
            if hold["browserIdSha256"].as_str() != Some(browser.as_str()) {
                return false;
            }
            let target = hold["targetIdSha256"].as_str();
            match hold["scope"].as_str() {
                Some("browser") => target == Some(browser.as_str()),
                Some("session") => target == Some(session.as_str()),
                Some("tab") => tab.as_deref().is_some_and(|id| target == Some(id)),
                // Historical broader jobs do not establish an exact task association.
                _ => false,
            }
        })
        .map(|hold| {
            json!({
                "scope": hold["scope"],
                "targetIdSha256": hold["targetIdSha256"],
                "reasonCode": hold["reasonCode"],
                "evidenceIdSha256": hold["evidenceIdSha256"],
                "expiresAtMs": hold["expiresAtMs"],
                "recovery": hold["recovery"],
            })
        })
        .collect();
    (!holds.is_empty()).then(|| json!({"receiptCompletedAtMs":completed_at_ms,"holds":holds}))
}

// Candidate selection may reuse one point-in-time service snapshot. The
// separate retirement guards always fetch current state before an effect.
#[derive(Default)]
enum IdleCandidateSnapshot {
    #[default]
    OutsidePass,
    Pending,
    Loaded(Rc<ServiceState>),
}

thread_local! {
    static IDLE_CANDIDATES: RefCell<IdleCandidateSnapshot> =
        const { RefCell::new(IdleCandidateSnapshot::OutsidePass) };
}

pub(super) fn idle_candidate_snapshot() -> Result<Rc<ServiceState>, String> {
    IDLE_CANDIDATES.with_borrow_mut(|scope| {
        if let IdleCandidateSnapshot::Loaded(state) = scope {
            return Ok(Rc::clone(state));
        }
        let state = Rc::new(timing::measure(
            "loadIdleServiceState",
            super::service_store::load_default_service_state_snapshot,
        )?);
        if matches!(scope, IdleCandidateSnapshot::Pending) {
            *scope = IdleCandidateSnapshot::Loaded(Rc::clone(&state));
        }
        Ok(state)
    })
}

/// Run the owner pass once. A receipt failure is observable but never retries
/// or vetoes the maintenance operation. Only bounded codes cross this boundary.
pub(super) fn run_pass(
    path: &Path,
    started_at_ms: u64,
    maintenance: impl FnOnce() -> Result<ReapBrowserSessionsResult, String>,
) -> Result<ReapBrowserSessionsResult, String> {
    let mut receipt = json!({"schemaVersion":1,"producerPid":std::process::id(),
        "startedAtMs":started_at_ms,"completedAtMs":null,"outcome":"running"});
    // A running receipt makes an interrupted or blocked pass distinguishable
    // from an old successful pass. Diagnostics must not prevent cleanup itself.
    let _ = super::browser_session_store::write_private_json_atomic(path, &receipt);
    struct CandidateScope;
    impl Drop for CandidateScope {
        fn drop(&mut self) {
            IDLE_CANDIDATES.take();
        }
    }
    let (result, stages) = timing::record(|| {
        IDLE_CANDIDATES.set(IdleCandidateSnapshot::Pending);
        let _scope = CandidateScope;
        maintenance()
    });
    receipt["stages"] = json!(stages);
    receipt["completedAtMs"] = json!(now_ms());
    match &result {
        Ok(outcome) => {
            let deferrals = outcome
                .deferred_browser_errors
                .iter()
                .take(64)
                .map(|(id, reason)| {
                    json!({"browserIdSha256":format!("{:x}", Sha256::digest(id.as_bytes())),
                    "reasonCode":error_code(reason)})
                })
                .collect::<Vec<Value>>();
            receipt["outcome"] = json!(if outcome.deferred_browser_errors.is_empty() {
                "completed"
            } else {
                "deferred"
            });
            receipt["expiredTabCount"] = json!(outcome.expired_tab_ids.len());
            receipt["expiredSessionCount"] = json!(outcome.expired_session_ids.len());
            receipt["closedBrowserCount"] = json!(outcome.closed_browser_ids.len());
            receipt["deletedDisposableProfileCount"] =
                json!(outcome.deleted_disposable_profile_ids.len());
            receipt["quotaEvictedSessionCount"] = json!(outcome.quota_evicted_session_ids.len());
            receipt["deferredBrowserCount"] = json!(outcome.deferred_browser_errors.len());
            receipt["omittedDeferredBrowserCount"] =
                json!(outcome.deferred_browser_errors.len().saturating_sub(64));
            receipt["retentionHolds"] = json!(public_retention_holds(&outcome.retention_holds));
            receipt["retentionHoldCount"] = json!(outcome.retention_holds.len());
            receipt["omittedRetentionHoldCount"] =
                json!(outcome.retention_holds.len().saturating_sub(64));
            receipt["deferredBrowsers"] = json!(deferrals);
        }
        Err(reason) => {
            receipt["outcome"] = json!("failed");
            receipt["errorCode"] = json!(error_code(reason));
        }
    }
    let written = super::browser_session_store::write_private_json_atomic(path, &receipt);
    let outcome = result?;
    written.map_err(|_| "browser_session_reap_receipt_write_failed".to_string())?;
    if !outcome.deferred_browser_errors.is_empty() {
        return Err("browser_session_reap_deferred".into());
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::cell::Cell;

    #[test]
    fn retention_observation_reports_only_the_addressed_target_and_broader_browser() {
        let make_hold = |scope: &str, id: &str, browser_id: &str| {
            agent_browser_service_model::BrowserRetentionHold {
                scope: scope.into(),
                target_id: id.into(),
                browser_id: browser_id.into(),
                reason_code: "active_lease".into(),
                evidence_id: None,
                expires_at_ms: Some(900),
                recovery: "Release the claim or wait for its expiry.".into(),
            }
        };
        let mut held_tab = make_hold("tab", "tab", "owned");
        held_tab.reason_code = "tab_close_effect_uncertain:private detail".into();
        let holds = public_retention_holds(&[
            make_hold("tab", "peer-tab", "owned"),
            make_hold("session", "peer-session", "owned"),
            held_tab,
            make_hold("session", "task", "owned"),
            make_hold("browser", "owned", "owned"),
            make_hold("browser", "other", "other"),
        ]);
        let receipt = json!({"completedAtMs": 100, "retentionHolds": holds});
        let observation = scoped_observation(&receipt, "owned", "task", Some("tab")).unwrap();
        assert_eq!(observation["receiptCompletedAtMs"], 100);
        let projected = observation["holds"].as_array().unwrap();
        assert_eq!(projected.len(), 3);
        assert_eq!(projected[0]["targetIdSha256"], holds[2]["targetIdSha256"]);
        assert_eq!(projected[0]["expiresAtMs"], 900);
        assert_eq!(projected[0]["reasonCode"], "tab_close_effect_uncertain");
        assert_eq!(projected[1]["scope"], "session");
        assert_eq!(projected[2]["scope"], "browser");
    }

    #[test]
    fn background_pass_persists_failure_and_next_success_without_replaying_effects() {
        let directory =
            std::env::temp_dir().join(format!("reaper-readback-{}", uuid::Uuid::new_v4()));
        let path = directory.join("browser-session-reaper.json");
        let calls = Cell::new(0);
        let result = run_pass(&path, 100, || {
            calls.set(calls.get() + 1);
            timing::stage("browserMaintenance");
            Err("browser_session_idle_readback_required:private detail".into())
        });
        assert!(result.is_err());
        let failed: Value = serde_json::from_slice(
            &std::fs::read(&path).expect("failed pass must remain inspectable without stderr"),
        )
        .unwrap();
        assert_eq!(failed["outcome"], "failed");
        assert_eq!(failed["startedAtMs"], 100);
        assert_eq!(failed["stages"][0]["stage"], "loadOwner");
        assert_eq!(failed["stages"][1]["stage"], "browserMaintenance");
        assert!(failed["stages"][1]["elapsedMs"].is_u64());
        assert_eq!(
            failed["errorCode"],
            "browser_session_idle_readback_required"
        );
        assert!(!failed.to_string().contains("private detail"));
        run_pass(&path, 200, || {
            calls.set(calls.get() + 1);
            Ok(ReapBrowserSessionsResult {
                expired_tab_ids: vec!["tab".into()],
                ..Default::default()
            })
        })
        .unwrap();
        let passed: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(passed["outcome"], "completed");
        assert_eq!(passed["expiredTabCount"], 1);
        assert_eq!(passed["startedAtMs"], 200);
        assert!(passed["errorCode"].is_null());
        assert_eq!(calls.get(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn deferred_readback_is_bounded_and_omits_private_browser_names() {
        let directory =
            std::env::temp_dir().join(format!("reaper-deferral-{}", uuid::Uuid::new_v4()));
        let path = directory.join("status.json");
        let result = run_pass(&path, 100, || {
            Ok(ReapBrowserSessionsResult {
                deferred_browser_errors: (0..70)
                    .map(|index| {
                        (
                            format!("private-browser-{index}"),
                            "browser_session_idle_original_identity_missing:private detail".into(),
                        )
                    })
                    .collect(),
                retention_holds: vec![agent_browser_service_model::BrowserRetentionHold {
                    scope: "tab".into(),
                    target_id: "private-tab".into(),
                    browser_id: "private-browser-1".into(),
                    reason_code: "pending_human_use".into(),
                    evidence_id: Some("private-handoff".into()),
                    expires_at_ms: Some(900),
                    recovery: "Open the handoff to complete human use.".into(),
                }],
                ..Default::default()
            })
        });
        assert_eq!(result.unwrap_err(), "browser_session_reap_deferred");
        let raw = std::fs::read_to_string(&path).unwrap();
        let receipt: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(receipt["outcome"], "deferred");
        assert_eq!(receipt["deferredBrowserCount"], 70);
        assert_eq!(receipt["deferredBrowsers"].as_array().unwrap().len(), 64);
        assert_eq!(receipt["omittedDeferredBrowserCount"], 6);
        assert!(!raw.contains("private-browser"));
        assert!(!raw.contains("private-tab"));
        assert!(!raw.contains("private-handoff"));
        assert_eq!(receipt["retentionHoldCount"], 1);
        assert_eq!(receipt["retentionHolds"][0]["scope"], "tab");
        assert_eq!(
            receipt["retentionHolds"][0]["reasonCode"],
            "pending_human_use"
        );
        assert_eq!(receipt["retentionHolds"][0]["expiresAtMs"], 900);
        assert!(!raw.contains("private detail"));
        assert_eq!(
            receipt["deferredBrowsers"][0]["reasonCode"],
            "browser_session_idle_original_identity_missing"
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn unavailable_receipt_storage_never_vetoes_or_repeats_the_owner_pass() {
        let path = std::env::temp_dir().join(format!("reaper-storage-{}", uuid::Uuid::new_v4()));
        std::fs::write(&path, "occupied by a regular file").unwrap();
        let calls = Cell::new(0);
        let result = run_pass(&path.join("status.json"), 100, || {
            calls.set(calls.get() + 1);
            Ok(ReapBrowserSessionsResult::default())
        });
        assert_eq!(
            result.unwrap_err(),
            "browser_session_reap_receipt_write_failed"
        );
        assert_eq!(calls.get(), 1);
        std::fs::remove_file(path).unwrap();
    }
}
