//! Demand-driven public pool preparation, with durable request identity.
use crate::*;

/// Agent Browser's warm capacity minimum, bounded by Remote View policy.
/// This is demand, not a copy of Remote View allocation state.
pub struct RemoteViewSessionPool {
    pub name: String,
    pub desired_desktops: u32,
}

pub struct RemoteViewPreparedSessionPool {
    pub assignments: Vec<RemoteViewAssignmentRecord>,
    pub desktops: Vec<RemoteViewDesktopCandidate>,
}

const ACQUISITION_READBACK_REQUIRED: &str = "remote_view_pool_acquisition_readback_required";

pub const POOL_PROVISIONING_FAILURE: &str = "remote_view_pool_provisioning_failed: Remote View failed to provision the initial desktop and its replacement (desktop_provisioning_failed). Inspect the failed reservations in Remote View. After provisioning is available, submit a fresh browser open for the same task (use a new requestId if supplied).";

pub(crate) const POOL_PHYSICAL_CAPACITY_EXHAUSTED: &str = "remote_view_pool_capacity_exhausted: Remote View has no free desktop capacity. Release a desktop or retry when capacity becomes available.";

fn acquisition_failure(error: RemoteViewApplicationAdapterError) -> &'static str {
    match error {
        RemoteViewApplicationAdapterError::Transport(
            RemoteViewApplicationTransportError::OwnerFailure {
                status: 400,
                cause: "desktop_unavailable",
            },
        ) => "remote_view_pool_acquisition_readback_required: Remote View reported desktop_unavailable",
        RemoteViewApplicationAdapterError::Transport(RemoteViewApplicationTransportError::OwnerFailure { status: 400, cause: "desktop_provisioning_failed" }) => POOL_PROVISIONING_FAILURE,
        RemoteViewApplicationAdapterError::Transport(RemoteViewApplicationTransportError::OwnerFailure { status: 400, cause: "capacity_exhausted" }) => POOL_PHYSICAL_CAPACITY_EXHAUSTED,
        _ => ACQUISITION_READBACK_REQUIRED,
    }
}

impl<T: RemoteViewApplicationTransport> RemoteViewApplicationAdapter<T> {
    /// Read pool capacity while preserving the bounded transport or validation
    /// error. Inventory contains no acquisition or release effect to reconcile.
    pub fn pool_inventory(&mut self) -> Result<RemoteViewApplicationInventory, String> {
        self.inventory().map_err(|error| {
            let recovery = match error {
                RemoteViewApplicationAdapterError::Response(_) => {
                    "Check the Remote View inventory response against the consumer contract."
                }
                RemoteViewApplicationAdapterError::Transport(
                    RemoteViewApplicationTransportError::OwnerAccessDenied
                    | RemoteViewApplicationTransportError::OwnerAuthenticationRequired,
                ) => "Check the application credentials and access in Remote View.",
                _ => "Check the Remote View consumer endpoint and retry the same browser task.",
            };
            format!("remote_view_runtime_inventory_unavailable: {error:?}. {recovery}")
        })
    }
}

/// Background maintenance for an already-used pool. An unused environment
/// does not acquire desktops merely because its daemon is running.
pub fn replenish_remote_view_session_pool<
    T: RemoteViewApplicationTransport,
    S: RemoteViewPoolRequestStore,
>(
    adapter: &mut RemoteViewApplicationAdapter<T>,
    store: &mut S,
    pool: &RemoteViewSessionPool,
) -> Result<Option<RemoteViewPreparedSessionPool>, String> {
    let inventory = adapter.pool_inventory()?;
    let used = inventory
        .pools
        .iter()
        .find(|entry| entry.name == pool.name)
        .is_some_and(|entry| {
            inventory.assignments.iter().any(|assignment| {
                assignment.pool_id == entry.pool_id
                    && assignment.state == RemoteViewAssignmentState::Active
            })
        });
    if !used {
        return Ok(None);
    }
    prepare_pool(adapter, store, pool, false).map(Some)
}

/// Owns a durable acquisition request head and its unresolved public requests.
/// Concurrent callers must receive the same unsubmitted/pending key. A new key
/// after completion requires an exact active acquisition or confirmed release,
/// including a matching native Released record. Observed assignments include
/// terminal records; inventory absence alone cannot retire a previous request.
pub trait RemoteViewPoolRequestStore: RemoteViewApplicationMutationStore {
    /// False retains an existing launch/retirement exclusion. It does not
    /// prevent separate bounded capacity for an independent task. Observation
    /// failures return an error rather than qualifying a placement target.
    fn pool_assignment_available(
        &mut self,
        assignment: &RemoteViewAssignmentRecord,
    ) -> Result<bool, RemoteViewApplicationMutationStoreError>;
    fn confirmed_pool_acquisitions(
        &mut self,
        application: &str,
        pool: &str,
    ) -> Result<Vec<RemoteViewAssignmentRecord>, RemoteViewApplicationMutationStoreError>;
    fn pending_pool_acquisitions(
        &mut self,
        application: &str,
        pool: &str,
    ) -> Result<Vec<RemoteViewApplicationMutationRecord>, RemoteViewApplicationMutationStoreError>;
    fn pool_acquisition_request_key(
        &mut self,
        application: &str,
        pool: &str,
        observed_assignments: &[RemoteViewAssignmentRecord],
        allow_new_after_provisioning_failure: bool,
    ) -> Result<String, RemoteViewApplicationMutationStoreError>;
}

/// Called only when a new browser needs placement. Healthy existing browsers
/// and read-only status do not invoke this path. Every acquisition is retained
/// before sending and must be visible in current inventory before launch.
pub fn prepare_remote_view_session_pool<
    T: RemoteViewApplicationTransport,
    S: RemoteViewPoolRequestStore,
>(
    adapter: &mut RemoteViewApplicationAdapter<T>,
    store: &mut S,
    pool: &RemoteViewSessionPool,
) -> Result<RemoteViewPreparedSessionPool, String> {
    prepare_pool(adapter, store, pool, true)
}

fn prepare_pool<T: RemoteViewApplicationTransport, S: RemoteViewPoolRequestStore>(
    adapter: &mut RemoteViewApplicationAdapter<T>,
    store: &mut S,
    pool: &RemoteViewSessionPool,
    browser_open: bool,
) -> Result<RemoteViewPreparedSessionPool, String> {
    if pool.name.is_empty() || pool.desired_desktops == 0 {
        return Err("remote_view_session_pool_invalid".into());
    }
    let pending = store
        .pending_pool_acquisitions(&adapter.application, &pool.name)
        .map_err(|_| "remote_view_pool_custody_unavailable".to_string())?;
    let mut pending_failure = None;
    for record in pending {
        if !matches!(&record.envelope.request,
            RemoteViewApplicationRequest::Acquire { pool_name, .. } if pool_name == &pool.name)
        {
            return Err("remote_view_pool_acquisition_readback_required".into());
        }
        if let Err(error) = adapter.reconcile_acquisition(&record, store) {
            // This same-key replay has durably closed the old request. A new
            // browser open can now consider every currently observed desktop.
            if matches!(
                &error,
                RemoteViewApplicationAdapterError::Transport(
                    RemoteViewApplicationTransportError::OwnerFailure {
                        status: 400,
                        cause: "capacity_exhausted"
                    }
                )
            ) {
                continue;
            }
            let failure = acquisition_failure(error);
            if pending_failure.is_none() || failure != ACQUISITION_READBACK_REQUIRED {
                pending_failure = Some(failure);
            }
        }
    }
    let unresolved = pending_failure.is_some();
    let confirmed = if unresolved {
        store
            .confirmed_pool_acquisitions(&adapter.application, &pool.name)
            .map_err(|_| "remote_view_pool_custody_unavailable".to_string())?
    } else {
        Vec::new()
    };
    let mut inventory = adapter.pool_inventory()?;
    let pool_id = inventory
        .pools
        .iter()
        .find(|entry| entry.name == pool.name)
        .ok_or_else(|| "remote_view_runtime_pool_missing".to_string())?
        .pool_id
        .clone();
    let maximum = inventory
        .policy
        .pools
        .get(&pool.name)
        .ok_or_else(|| "remote_view_runtime_pool_missing".to_string())?
        .maximum_reserved;
    if pool.desired_desktops > maximum {
        return Err("remote_view_pool_demand_exceeds_policy".into());
    }
    let active = |inventory: &RemoteViewApplicationInventory| {
        inventory
            .assignments
            .iter()
            .filter(|assignment| {
                assignment.pool_id == pool_id
                    && assignment.state == RemoteViewAssignmentState::Active
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut assignments = active(&inventory);
    let initial_assignments = assignments
        .iter()
        .map(|assignment| assignment.assignment_id.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let mut unavailable = std::collections::BTreeSet::new();
    let mut transient = std::collections::BTreeSet::new();
    let mut final_observation = false;
    let mut readiness_waits_ms = [50, 100, 250, 500].into_iter();
    let mut awaiting_verification = std::collections::BTreeSet::new();
    let mut acquired_targets = std::collections::BTreeSet::new();
    let mut acquisition_limit_reached = false;
    let mut physical_capacity_exhausted = false;
    loop {
        let mut desktop_ids = std::collections::BTreeSet::new();
        let mut candidates = Vec::new();
        let mut observed = Vec::new();
        let mut capacity_in_use = false;
        let mut new_observation_failed = false;
        for assignment in &assignments {
            if !desktop_ids.insert(assignment.desktop_id.clone()) {
                return Err("remote_view_session_assignment_invalid".into());
            }
            // A separate uncertain acquisition cannot invalidate an already
            // confirmed free destination, nor qualify its own unknown result.
            if unresolved && !confirmed.contains(assignment) {
                continue;
            }
            if !store
                .pool_assignment_available(assignment)
                .map_err(|_| "remote_view_pool_custody_unavailable".to_string())?
            {
                // An existing custody exclusion is positive capacity demand,
                // not an observation failure. Preserve it and grow elsewhere.
                capacity_in_use = true;
                continue;
            }
            // A failed observation never qualifies a desktop as free.
            let identity = (assignment.assignment_id.clone(), assignment.generation);
            if unavailable.contains(&identity) {
                continue;
            }
            awaiting_verification.remove(&identity);
            let windows = match adapter.windows(assignment) {
                Ok(windows) => windows,
                Err(error) => {
                    if matches!(
                        &error,
                        RemoteViewApplicationAdapterError::Transport(
                            RemoteViewApplicationTransportError::OwnerFailure {
                                status: 400,
                                cause: "verification_overdue",
                            }
                        )
                    ) {
                        awaiting_verification.insert(identity.clone());
                    }
                    if matches!(
                        error,
                        RemoteViewApplicationAdapterError::Transport(
                            RemoteViewApplicationTransportError::Unavailable
                                | RemoteViewApplicationTransportError::OutcomeUnknown
                                | RemoteViewApplicationTransportError::OwnerFailure {
                                    status: 400,
                                    cause: "verification_overdue",
                                }
                                | RemoteViewApplicationTransportError::OwnerFailure {
                                    status: 500..=599,
                                    ..
                                }
                        )
                    ) {
                        transient.insert(identity.clone());
                    }
                    unavailable.insert(identity);
                    new_observation_failed |=
                        !initial_assignments.contains(&assignment.assignment_id);
                    continue;
                }
            };
            let candidate = RemoteViewDesktopCandidate {
                ready: true,
                desktop: RemoteViewFixedDesktop {
                    desktop_id: assignment.desktop_id.clone(),
                    generation: assignment.generation,
                    friendly_route_label: assignment.desktop_id.clone(),
                },
            };
            observed.push(candidate.clone());
            if !windows.windows.is_empty() {
                capacity_in_use = true;
                continue;
            }
            candidates.push(candidate);
        }
        let warm_minimum_met = assignments.len() >= pool.desired_desktops as usize;
        let growth_limit_reached = assignments.len() >= maximum as usize
            || acquisition_limit_reached
            || physical_capacity_exhausted;
        let stop_growth = unresolved || (!browser_open && new_observation_failed);
        if !candidates.is_empty() && (warm_minimum_met || stop_growth) {
            return Ok(RemoteViewPreparedSessionPool {
                assignments,
                desktops: candidates,
            });
        }
        // Only the growth limit permits wrap-around onto an occupied desktop.
        // An unknown desktop is never a placement candidate.
        if growth_limit_reached && !observed.is_empty() {
            return Ok(RemoteViewPreparedSessionPool {
                assignments,
                desktops: observed,
            });
        }
        if browser_open
            && (growth_limit_reached || stop_growth)
            && !final_observation
            && !transient.is_empty()
        {
            unavailable.retain(|identity| !transient.contains(identity));
            final_observation = true;
            continue;
        }
        // A newly allocated desktop can precede its first provider observation.
        // Only repeat an addressed read. Healthy placements return above, and
        // no acquisition is replayed while waiting for this generation.
        if browser_open && growth_limit_reached && !awaiting_verification.is_empty() {
            if let Some(delay) = readiness_waits_ms.next() {
                std::thread::sleep(std::time::Duration::from_millis(delay));
                unavailable.retain(|identity| !awaiting_verification.contains(identity));
                continue;
            }
            return Err("remote_view_runtime_assignment_unavailable: Remote View assigned a desktop and its first viewing verification is still pending. Retry opening the same task.".into());
        }
        if stop_growth {
            return Err(pending_failure
                .unwrap_or("remote_view_runtime_assignment_unavailable")
                .into());
        }
        if physical_capacity_exhausted {
            return Err(POOL_PHYSICAL_CAPACITY_EXHAUSTED.into());
        }
        if acquisition_limit_reached && assignments.len() < maximum as usize {
            return Err("remote_view_runtime_assignment_unavailable: Desktop assignments changed during placement and none of the attempted targets is usable. Inspect the pool targets and retry the open.".into());
        }
        if growth_limit_reached {
            return Err(if capacity_in_use {
                "remote_view_pool_capacity_exhausted"
            } else {
                "remote_view_runtime_assignment_unavailable: No assigned desktop has a usable viewing target and the pool limit leaves no room for a replacement. Restore a viewing target or make capacity available, then open the browser again."
            }
            .into());
        }
        // Only explicit demand grows past the warm minimum for unavailable desktops.
        if !browser_open && warm_minimum_met && !capacity_in_use {
            return Err("remote_view_runtime_assignment_unavailable".into());
        }
        let key = store
            .pool_acquisition_request_key(
                &adapter.application,
                &pool.name,
                &inventory.assignments,
                browser_open,
            )
            .map_err(|_| "remote_view_pool_acquisition_readback_required".to_string())?;
        let acquired = match adapter.acquire(pool.name.clone(), key, store) {
            Ok(acquired) => acquired,
            Err(RemoteViewApplicationAdapterError::Transport(
                RemoteViewApplicationTransportError::OwnerFailure {
                    status: 400,
                    cause: "capacity_exhausted",
                },
            )) if observed.is_empty()
                && browser_open
                && !final_observation
                && !transient.is_empty() =>
            {
                // Growth is physically exhausted. Recheck transient assignments
                // once before reporting that none can accept the browser.
                unavailable.retain(|identity| !transient.contains(identity));
                final_observation = true;
                physical_capacity_exhausted = true;
                continue;
            }
            Err(RemoteViewApplicationAdapterError::Transport(
                RemoteViewApplicationTransportError::OwnerFailure {
                    status: 400,
                    cause: "capacity_exhausted",
                },
            )) if !observed.is_empty() => {
                return Ok(RemoteViewPreparedSessionPool {
                    assignments,
                    desktops: if candidates.is_empty() {
                        observed
                    } else {
                        candidates
                    },
                });
            }
            Err(error) => return Err(acquisition_failure(error).into()),
        };
        inventory = adapter.pool_inventory()?;
        let refreshed = active(&inventory);
        if !refreshed.contains(&acquired) {
            return Err("remote_view_pool_acquisition_readback_required".into());
        }
        // Peer releases can keep the count flat. Inspect the confirmed target,
        // bounding further acquisitions if turnover persists or a target repeats.
        acquisition_limit_reached = !acquired_targets
            .insert((acquired.desktop_id, acquired.generation))
            || acquired_targets.len() >= maximum as usize;
        assignments = refreshed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct InventoryReply(Result<serde_json::Value, RemoteViewApplicationTransportError>);

    impl RemoteViewApplicationTransport for InventoryReply {
        fn request(
            &mut self,
            envelope: &RemoteViewApplicationEnvelope,
        ) -> Result<serde_json::Value, RemoteViewApplicationTransportError> {
            assert!(matches!(
                envelope.request,
                RemoteViewApplicationRequest::Inventory {}
            ));
            self.0.clone()
        }
    }

    #[test]
    fn pool_inventory_keeps_healthy_desktops_when_a_peer_has_a_readiness_error() {
        let reply = serde_json::json!({
            "schemaVersion":1,
            "registration":{"registrationId":"fixture","consumerKey":"agent-browser","applicationShape":"external"},
            "policy":{"display_name":"fixture","enabled":true,"pools":{},"root_visibility":"hidden",
                "capabilities":[],"application_mode":"external","max_grant_seconds":30},
            "pools":[],"assignments":[],
            "desktops":[
                {"desktopId":"00000000-0000-4000-a000-000000000001","lifecycle":{
                    "generation":1,"state":"unhealthy","allocated":true,"readinessScope":"live_resource",
                    "readinessError":{"schema_version":1,"code":"verification_overdue","retryable":true,
                        "message":"Desktop viewing verification is overdue."}}},
                {"desktopId":"00000000-0000-4000-a000-000000000002","lifecycle":{
                    "generation":2,"state":"ready","allocated":true,"readinessScope":"live_resource"}}
            ]
        });
        let mut missing_generation = reply.clone();
        missing_generation["desktops"][0]["lifecycle"]
            .as_object_mut()
            .unwrap()
            .remove("generation");
        let mut incomplete = RemoteViewApplicationAdapter::new(
            "agent-browser".into(),
            InventoryReply(Ok(missing_generation)),
        )
        .unwrap();
        assert!(incomplete
            .pool_inventory()
            .unwrap_err()
            .contains("InvalidShape"));
        let mut adapter =
            RemoteViewApplicationAdapter::new("agent-browser".into(), InventoryReply(Ok(reply)))
                .unwrap();
        let inventory = adapter.pool_inventory().unwrap();
        assert_eq!(inventory.desktops.len(), 2);
        assert_eq!(
            inventory.desktops[0].lifecycle.as_ref().unwrap().state,
            crate::RemoteViewResourceState::Unhealthy
        );
        assert_eq!(
            inventory.desktops[1].lifecycle.as_ref().unwrap().state,
            crate::RemoteViewResourceState::Ready
        );
    }

    #[test]
    fn pool_inventory_distinguishes_provider_failure_from_invalid_response() {
        for (reply, cause, recovery) in [
            (
                Err(RemoteViewApplicationTransportError::OwnerFailure {
                    status: 503,
                    cause: "service_unavailable",
                }),
                "503",
                "retry the same browser task",
            ),
            (
                Ok(serde_json::json!({"privateField":"fixture-private-value"})),
                "InvalidShape",
                "consumer contract",
            ),
        ] {
            let mut adapter =
                RemoteViewApplicationAdapter::new("agent-browser".into(), InventoryReply(reply))
                    .unwrap();
            let failure = adapter
                .pool_inventory()
                .err()
                .expect("inventory should fail");
            assert!(failure.starts_with("remote_view_runtime_inventory_unavailable:"));
            assert!(
                failure.contains(cause) && failure.contains(recovery),
                "{failure}"
            );
            assert!(!failure.contains("fixture-private-value"));
        }
    }
}
