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

fn acquisition_failure(error: RemoteViewApplicationAdapterError) -> &'static str {
    match error {
        RemoteViewApplicationAdapterError::Transport(
            RemoteViewApplicationTransportError::OwnerFailure {
                status: 400,
                cause: "desktop_unavailable",
            },
        ) => "remote_view_pool_acquisition_readback_required: Remote View reported desktop_unavailable",
        RemoteViewApplicationAdapterError::Transport(RemoteViewApplicationTransportError::OwnerFailure { status: 400, cause: "desktop_provisioning_failed" }) => POOL_PROVISIONING_FAILURE,
        _ => ACQUISITION_READBACK_REQUIRED,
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
    let inventory = adapter
        .inventory()
        .map_err(|_| "remote_view_runtime_inventory_unavailable".to_string())?;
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
    let mut inventory = adapter
        .inventory()
        .map_err(|_| "remote_view_runtime_inventory_unavailable".to_string())?;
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
    let mut tried_replacement = false;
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
            let Ok(windows) = adapter.windows(assignment) else {
                new_observation_failed |= !initial_assignments.contains(&assignment.assignment_id);
                continue;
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
        let growth_limit_reached = assignments.len() >= maximum as usize;
        let readback_pending = unresolved || new_observation_failed;
        if !candidates.is_empty() && (warm_minimum_met || readback_pending) {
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
        // A failed new observation does not justify another acquisition.
        if readback_pending {
            return Err(pending_failure.unwrap_or(if tried_replacement {
                "remote_view_runtime_assignment_unavailable: Remote View assigned a replacement but its viewing target could not be verified. Restore the viewing target before opening the browser again."
            } else {
                "remote_view_runtime_assignment_unavailable"
            }).into());
        }
        if growth_limit_reached {
            return Err(if capacity_in_use {
                "remote_view_pool_capacity_exhausted"
            } else {
                "remote_view_runtime_assignment_unavailable: No assigned desktop has a usable viewing target and the pool limit leaves no room for a replacement. Restore a viewing target or make capacity available, then open the browser again."
            }
            .into());
        }
        if tried_replacement {
            return Err("remote_view_runtime_assignment_unavailable: The replacement desktop is not available for placement. Inspect its viewing target and windows before opening the browser again.".into());
        }
        // A fresh open can request one replacement for unobservable assignments.
        // Maintenance still respects the warm minimum. All assignments count
        // against the provider limit, including those we could not observe.
        if warm_minimum_met && !capacity_in_use {
            if !browser_open {
                return Err("remote_view_runtime_assignment_unavailable".into());
            }
            tried_replacement = true;
        }
        let key = store
            .pool_acquisition_request_key(
                &adapter.application,
                &pool.name,
                &inventory.assignments,
                browser_open,
            )
            .map_err(|_| "remote_view_pool_acquisition_readback_required".to_string())?;
        let acquired = adapter
            .acquire(pool.name.clone(), key, store)
            .map_err(acquisition_failure)?;
        inventory = adapter
            .inventory()
            .map_err(|_| "remote_view_runtime_inventory_unavailable".to_string())?;
        let refreshed = active(&inventory);
        if !refreshed.contains(&acquired) || refreshed.len() <= assignments.len() {
            return Err("remote_view_pool_acquisition_readback_required".into());
        }
        assignments = refreshed;
    }
}
