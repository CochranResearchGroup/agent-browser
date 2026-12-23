//! Expiration of retained process-scoped evidence after a verified local reboot.

use super::{
    apply_browser_health_observation, mark_cdp_screencast_streams_unavailable,
    viewer_lease_is_reconcile_active, BrowserHealth, BrowserHost, BrowserProcess, LeaseState,
    ServiceState,
};
use crate::runtime_owner_transfer::{
    CleanupObligationState, RuntimeLaneLifecycleState, RuntimeLifecycleRecord,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const MAX_OBSERVED_BOOTS: usize = 32;
const BROWSER_EXIT_FAILURE: &str = "browser_previous_local_boot";
pub(crate) const PROCESS_ENDED_EVIDENCE: &str = "service_reconcile_verified_local_reboot";
const PROFILE_VACANT_EVIDENCE: &str = "service_reconcile_profile_lock_absent";

pub(super) struct BootScope {
    current: Option<String>,
    host: Option<String>,
    known_hosts: BTreeMap<String, String>,
}

impl BootScope {
    pub(super) fn observe(state: &ServiceState) -> Self {
        Self {
            current: crate::process_identity::current_boot_epoch(),
            host: crate::process_identity::current_boot_host_id(),
            known_hosts: state.boot_hosts.clone(),
        }
    }

    pub(super) fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    fn is_previous_local(&self, recorded: Option<&str>) -> bool {
        let (Some(recorded), Some(current), Some(host)) = (recorded, self.current(), &self.host)
        else {
            return false;
        };
        recorded != current
            && self.known_hosts.get(recorded) == Some(host)
            && self
                .known_hosts
                .get(current)
                .is_none_or(|prior| prior == host)
    }

    /// A different or unobservable boot cannot justify a local PID or CDP probe.
    /// Legacy records without a boot keep their existing observation path.
    pub(super) fn requires_boot_verification(&self, recorded: Option<&str>) -> bool {
        recorded.is_some_and(|recorded| {
            Some(recorded) != self.current()
                || self
                    .known_hosts
                    .get(recorded)
                    .zip(self.host.as_ref())
                    .is_some_and(|(proven, current)| proven != current)
        })
    }

    pub(super) fn has_previous_local_boot(&self) -> bool {
        self.known_hosts
            .keys()
            .any(|boot| self.is_previous_local(Some(boot)))
    }

    pub(super) fn record_current_boot(&self, boot_hosts: &mut BTreeMap<String, String>) {
        if let (Some(boot), Some(host)) = (&self.current, &self.host) {
            if boot_hosts.contains_key(boot) {
                return;
            }
            if boot_hosts.len() >= MAX_OBSERVED_BOOTS {
                // Boot identities have no time ordering. An evicted association
                // simply becomes unknown, so it cannot authorize a later expiry.
                boot_hosts.pop_first();
            }
            boot_hosts.insert(boot.clone(), host.clone());
        }
    }

    fn is_local_browser(&self, state: &ServiceState, browser: &BrowserProcess) -> bool {
        if matches!(
            browser.host,
            BrowserHost::LocalHeaded | BrowserHost::LocalHeadless
        ) {
            return true;
        }
        // Remote-headed presentation may still own a local browser process.
        // Require a recorded kernel start token from the same boot and PID.
        state
            .browser_process_identities
            .get(&browser.id)
            .is_some_and(|identity| {
                let recorded = &identity.process_identity;
                Some(recorded.pid) == browser.pid
                    && browser.boot_epoch.as_deref().is_some_and(|boot| {
                        recorded
                            .start_token
                            .rsplit_once(':')
                            .is_some_and(|(start_boot, _)| start_boot == boot)
                    })
            })
    }

    pub(super) fn reconcile(&self, state: &mut ServiceState, now: &str) -> BootRecovery {
        self.record_current_boot(&mut state.boot_hosts);
        let previous_browsers = state
            .browsers
            .iter()
            .filter(|(_, browser)| {
                self.is_previous_local(browser.boot_epoch.as_deref())
                    && (is_retired_browser(browser) || self.is_local_browser(state, browser))
            })
            .map(|(id, _)| id.clone())
            .collect::<BTreeSet<_>>();
        let expired_sessions = state
            .sessions
            .iter()
            .filter(|(_, session)| {
                !session.lease.is_inactive()
                    && self.is_previous_local(session.boot_epoch.as_deref())
                    && session.browser_ids.iter().all(|id| {
                        previous_browsers.contains(id) || !state.browsers.contains_key(id)
                    })
                    && state.browsers.iter().all(|(id, browser)| {
                        !browser.active_session_ids.contains(&session.id)
                            || previous_browsers.contains(id)
                    })
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in &expired_sessions {
            let session = state.sessions.get_mut(id).expect("selected session");
            session.lease = LeaseState::Expired;
            session.last_lease_observed_at = Some(now.to_owned());
            session
                .browser_ids
                .retain(|id| state.browsers.contains_key(id));
            session.tab_ids.retain(|id| state.tabs.contains_key(id));
        }

        let mut expired_browsers = 0;
        for id in &previous_browsers {
            let browser = state.browsers.get_mut(id).expect("selected browser");
            if is_retired_browser(browser) {
                continue;
            }
            let pid = browser.pid.take();
            browser.cdp_endpoint = None;
            browser.display_allocation_id = None;
            browser.health = BrowserHealth::ProcessExited;
            browser.last_error =
                Some("The exact runtime belonged to the previous local boot".into());
            browser.active_session_ids.retain(|session_id| {
                state
                    .sessions
                    .get(session_id)
                    .is_some_and(|session| !session.lease.is_inactive())
            });
            let details = serde_json::json!({
                "currentReasonKind": "process_exited",
                "failureClass": BROWSER_EXIT_FAILURE,
                "processExitCause": "unexpected_process_exit",
                "processExitDetection": "verified_local_reboot",
                "processExitPid": pid,
                "recourse": "acquire_profile",
            });
            apply_browser_health_observation(browser, Some(&details));
            mark_cdp_screencast_streams_unavailable(browser, BROWSER_EXIT_FAILURE, browser.health);
            state.browser_process_identities.remove(id);
            expired_browsers += 1;
        }

        let mut expired_viewers = 0;
        for lease in state.viewer_leases.values_mut() {
            if viewer_lease_is_reconcile_active(lease)
                && self.is_previous_local(lease.boot_epoch.as_deref())
            {
                lease.state = "expired".into();
                lease.last_viewer_event = Some("previous_local_boot".into());
                lease.updated_at = Some(now.to_owned());
                expired_viewers += 1;
            }
        }

        let completed_lifecycles = self.reconcile_lifecycles(state, &previous_browsers);
        BootRecovery {
            expired_browsers,
            expired_sessions,
            expired_viewers,
            completed_lifecycles,
        }
    }

    fn reconcile_lifecycles(
        &self,
        state: &mut ServiceState,
        previous_browsers: &BTreeSet<String>,
    ) -> usize {
        let candidates = state
            .runtime_owner_registry
            .lifecycle_records()
            .values()
            .filter(|row| {
                self.is_previous_local(row.boot_epoch.as_deref())
                    && matches!(
                        (row.lifecycle_state, row.cleanup_obligation_state),
                        (
                            RuntimeLaneLifecycleState::Ready | RuntimeLaneLifecycleState::Closing,
                            CleanupObligationState::Owned
                        ) | (
                            RuntimeLaneLifecycleState::Transferring,
                            CleanupObligationState::Transferring
                        )
                    )
                    && state
                        .runtime_owner_registry
                        .owner(&row.profile_identity_digest)
                        .is_some_and(|owner| {
                            owner.browser_id == row.logical_browser_id
                                && owner.owner_generation == row.owner_generation
                                && owner.pending_transfer.is_none()
                        })
                    && (previous_browsers.contains(&row.logical_browser_id)
                        || !state.browsers.contains_key(&row.logical_browser_id))
            })
            .filter_map(|row| {
                let (profile_id, root) = state.profiles.values().find_map(|profile| {
                    let root = profile_root(profile)?;
                    let digest =
                        agent_browser_lease_authority::canonical_profile_identity_digest(&root)
                            .ok()?;
                    (digest == row.profile_identity_digest).then_some((&profile.id, root))
                })?;
                // A new or unresolved live projection vetoes even when its PID equals
                // the old one. A different current process does not own the old lane.
                let another_browser = state.browsers.iter().any(|(id, browser)| {
                    browser.profile_id.as_ref() == Some(profile_id)
                        && !previous_browsers.contains(id)
                });
                let active_session = state.sessions.values().any(|session| {
                    session.profile_id.as_ref() == Some(profile_id) && !session.lease.is_inactive()
                });
                if another_browser || active_session {
                    return None;
                }
                let lock_evidence = profile_vacancy_evidence(&root, row.process_group_id)?;
                Some((row.clone(), lock_evidence))
            })
            .collect::<Vec<_>>();

        let mut count = 0;
        for (row, lock_evidence) in candidates {
            let mut registry = state.runtime_owner_registry.clone();
            if complete_prior_lifecycle(&mut registry, row, lock_evidence) {
                state.runtime_owner_registry = registry;
                count += 1;
            }
        }
        count
    }
}

pub(super) struct BootRecovery {
    expired_browsers: usize,
    pub(super) expired_sessions: Vec<String>,
    pub(super) expired_viewers: usize,
    pub(super) completed_lifecycles: usize,
}

impl BootRecovery {
    pub(super) fn changed(&self) -> bool {
        self.expired_browsers > 0
            || !self.expired_sessions.is_empty()
            || self.expired_viewers > 0
            || self.completed_lifecycles > 0
    }
}

pub(crate) fn is_retired_browser(browser: &BrowserProcess) -> bool {
    browser
        .last_health_observation
        .as_ref()
        .and_then(|observation| observation.failure_class.as_deref())
        == Some(BROWSER_EXIT_FAILURE)
}

pub(crate) fn profile_root(
    profile: &super::super::service_model::BrowserProfile,
) -> Option<PathBuf> {
    match profile.user_data_dir.as_deref() {
        Some(path) if path != profile.id => Some(PathBuf::from(path)),
        _ => crate::runtime_profile::runtime_profile_user_data_dir(&profile.id).ok(),
    }
}

/// Recheck the on-disk browser singleton at recovery and again at acquisition.
/// A lock left by the exact prior process group is stale only when its PID is
/// absent on this host. A different or unobservable current occupant blocks.
pub(crate) fn profile_vacancy_evidence(root: &Path, prior_group: Option<u32>) -> Option<String> {
    if !root.is_absolute() || !root.metadata().is_ok_and(|metadata| metadata.is_dir()) {
        return None;
    }
    if ["SingletonLock", "SingletonSocket", "SingletonCookie"]
        .into_iter()
        .all(|name| {
            std::fs::symlink_metadata(root.join(name))
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        })
    {
        return Some(PROFILE_VACANT_EVIDENCE.into());
    }
    #[cfg(target_os = "linux")]
    {
        let lock = std::fs::read_link(root.join("SingletonLock")).ok()?;
        let (lock_host, pid) = lock.to_str()?.rsplit_once('-')?;
        let pid = pid.parse::<u32>().ok().filter(|pid| *pid > 0)?;
        let host = std::fs::read_to_string("/proc/sys/kernel/hostname").ok()?;
        if prior_group == Some(pid)
            && !lock_host.is_empty()
            && lock_host == host.trim()
            && matches!(
                crate::process_identity::observe_process(pid),
                crate::process_identity::ProcessObservation::Missing
            )
        {
            return Some(format!(
                "service_reconcile_profile_lock_stale_pid_absent:{pid}"
            ));
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = prior_group;
    None
}

pub(crate) fn is_reboot_terminal_lifecycle(row: &RuntimeLifecycleRecord) -> bool {
    row.terminal_evidence
        .iter()
        .any(|evidence| evidence == PROCESS_ENDED_EVIDENCE)
}

pub(crate) fn reboot_relaunch_has_vacancy(
    state: &ServiceState,
    profile_id: &str,
    root: &Path,
    prior_group: Option<u32>,
) -> bool {
    !state.browsers.values().any(|browser| {
        browser.profile_id.as_deref() == Some(profile_id)
            && (browser.pid.is_some() || browser.cdp_endpoint.is_some())
    }) && profile_vacancy_evidence(root, prior_group).is_some()
}

fn complete_prior_lifecycle(
    registry: &mut crate::runtime_owner_transfer::RuntimeOwnerRegistry,
    row: RuntimeLifecycleRecord,
    lock_evidence: String,
) -> bool {
    use crate::native::runtime_lifecycle::{
        complete_reconciled_abandoned_ready_lane, complete_reconciled_abandoned_transfer_lane,
        complete_reconciled_close,
    };
    let transition = match row.lifecycle_state {
        RuntimeLaneLifecycleState::Ready => complete_reconciled_abandoned_ready_lane,
        RuntimeLaneLifecycleState::Transferring => complete_reconciled_abandoned_transfer_lane,
        RuntimeLaneLifecycleState::Closing => complete_reconciled_close,
        _ => return false,
    };
    let mut evidence = row.terminal_evidence;
    evidence.extend([
        "exact_process_exited".into(),
        PROCESS_ENDED_EVIDENCE.into(),
        lock_evidence,
    ]);
    transition(
        registry,
        row.logical_browser_id,
        row.profile_identity_digest,
        row.owner_generation,
        evidence,
    )
    .is_ok()
}
