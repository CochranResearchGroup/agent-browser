use agent_browser_lease_authority::{
    CleanupObligationState, OwnerAuthorityClaim, ProfileOwner, ProfileOwnerState,
    RuntimeLaneLifecycleState, RuntimeLifecycleIntent,
};
use agent_browser_service_model::{RuntimeOwnerPersistenceRestore, ServiceState};
use sha2::{Digest, Sha256};

fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn owner(profile: &str, generation: u64) -> ProfileOwner {
    let instance = format!("{profile}-{generation}");
    ProfileOwner {
        owner_id: format!("owner-{instance}"),
        profile_identity_digest: digest(profile),
        state: ProfileOwnerState::Ready,
        owner_generation: generation,
        browser_id: format!("browser-{profile}"),
        daemon_session_route: format!("route-{instance}"),
        process_instance_digest: digest(&format!("process-{instance}")),
        browser_family: "chrome".into(),
        cdp_endpoint_identity_digest: digest(&format!("endpoint-{instance}")),
        target_set_digest: digest(&format!("targets-{instance}")),
        pending_transfer: None,
        last_transition: None,
    }
}

fn register_and_begin_close(state: &mut ServiceState, owner: &ProfileOwner) {
    state
        .apply_runtime_lifecycle_transition_atomically(
            RuntimeLifecycleIntent::RegisterManagedLane {
                owner: owner.clone(),
                process_group_id: None,
                package_launch_identity_digest: digest(&owner.owner_id),
                boot_epoch: Some("fixture-boot".into()),
            },
        )
        .unwrap();
    state
        .apply_runtime_lifecycle_transition_atomically(RuntimeLifecycleIntent::BeginClose {
            claim: OwnerAuthorityClaim::from_owner(owner),
        })
        .unwrap();
}

fn complete_close(owner: &ProfileOwner) -> RuntimeLifecycleIntent {
    RuntimeLifecycleIntent::CompleteClose {
        logical_browser_id: owner.browser_id.clone(),
        profile_identity_digest: owner.profile_identity_digest.clone(),
        expected_owner_generation: owner.owner_generation,
        terminal_evidence: vec![
            "exact_process_exited".into(),
            "profile_lock_released".into(),
        ],
    }
}

fn reopen_persistence_payloads(state: &ServiceState) -> (ServiceState, usize, usize) {
    let parts = state.runtime_owner_persistence_parts();
    let owner_payload = serde_json::to_vec(&parts.owner_registry).unwrap();
    let lifecycle_payload = serde_json::to_vec(&parts.lifecycle_records).unwrap();
    let mut envelope = state.clone();
    envelope.strip_runtime_lifecycle_for_persistence();
    let mut reopened: ServiceState =
        serde_json::from_slice(&serde_json::to_vec(&envelope).unwrap()).unwrap();
    reopened.restore_runtime_owner_persistence(RuntimeOwnerPersistenceRestore {
        owner_registry: Some(serde_json::from_slice(&owner_payload).unwrap()),
        lifecycle_records: Some(serde_json::from_slice(&lifecycle_payload).unwrap()),
    });
    assert!(reopened == *state);
    (reopened, owner_payload.len(), lifecycle_payload.len())
}

#[test]
fn completed_owner_retention_across_distinct_profiles_and_cold_replacement() {
    let mut state = ServiceState::default();
    let pending = owner("unresolved-peer", 1);
    register_and_begin_close(&mut state, &pending);
    let pending_before =
        state.runtime_owner_persistence_parts().lifecycle_records[&pending.browser_id].clone();
    let completed = (0..64)
        .map(|index| owner(&format!("completed-{index:02}"), 1))
        .collect::<Vec<_>>();

    for (index, completed_owner) in completed.iter().enumerate() {
        register_and_begin_close(&mut state, completed_owner);
        state
            .apply_runtime_lifecycle_transition_atomically(complete_close(completed_owner))
            .unwrap();
        let completed_count = index + 1;
        if [8, 64].contains(&completed_count) {
            let (reopened, owner_bytes, cleanup_bytes) = reopen_persistence_payloads(&state);
            let summary = reopened.runtime_lifecycle_authority_summary();
            assert_eq!(summary.owner_count, completed_count + 1);
            assert_eq!(summary.record_count, completed_count + 1);
            assert_eq!(
                summary.cleanup_obligation_state_counts["satisfied"],
                completed_count
            );
            assert_eq!(summary.cleanup_obligation_state_counts["owned"], 1);
            println!(
                "completed={completed_count} pending=1 owners={} lifecycle_records={} owner_bytes={owner_bytes} lifecycle_bytes={cleanup_bytes}",
                summary.owner_count, summary.record_count,
            );
            state = reopened;
        }
    }

    let first = &completed[0];
    let first_record = state
        .runtime_lane_authority(&first.profile_identity_digest, &first.browser_id)
        .lifecycle
        .unwrap();
    assert_eq!(
        first_record.cleanup_obligation_state,
        CleanupObligationState::Satisfied
    );
    assert_eq!(
        first_record.terminal_evidence,
        ["exact_process_exited", "profile_lock_released"]
    );
    let replacement = owner("completed-00", 2);
    state
        .apply_runtime_lifecycle_transition_atomically(
            RuntimeLifecycleIntent::ActivateTerminalReplacement {
                owner: replacement.clone(),
                process_group_id: None,
                package_launch_identity_digest: digest(&replacement.owner_id),
                boot_epoch: Some("fixture-boot".into()),
            },
        )
        .unwrap();
    state
        .apply_runtime_lifecycle_transition_atomically(RuntimeLifecycleIntent::BeginClose {
            claim: OwnerAuthorityClaim::from_owner(&replacement),
        })
        .unwrap();
    let (mut reopened, _, _) = reopen_persistence_payloads(&state);
    assert_eq!(
        reopened.apply_runtime_lifecycle_transition_atomically(complete_close(first)),
        Err("runtime_lifecycle_close_compare_and_swap_mismatch".into())
    );
    assert!(reopened == state);
    let parts = reopened.runtime_owner_persistence_parts();
    assert_eq!(parts.lifecycle_records[&pending.browser_id], pending_before);
    assert_eq!(
        reopened.runtime_lifecycle_authority_summary().owner_count,
        65
    );
    assert_eq!(parts.lifecycle_records.len(), 65);
    let replacement_record = &parts.lifecycle_records[&replacement.browser_id];
    assert_eq!(replacement_record.owner_generation, 2);
    assert_eq!(
        replacement_record.lifecycle_state,
        RuntimeLaneLifecycleState::Closing
    );
    assert_eq!(
        replacement_record.cleanup_obligation_state,
        CleanupObligationState::Owned
    );
    assert!(replacement_record.terminal_evidence.is_empty());
}
