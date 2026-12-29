use super::*;

/// What the runtime host does around one request: record it on arrival, run it,
/// record the outcome and attach the record. `run` returning `Err` is a lost
/// reply, so nothing is recorded after it.
pub(super) fn owned(
    run: impl FnOnce(Value) -> Result<crate::connection::Response, String>,
) -> impl FnOnce(Value) -> Result<crate::connection::Response, String> {
    use crate::native::browser_task_operations as operations;
    |mut command| {
        let action = match operations::admit_on_receipt(&mut command) {
            Ok(action) => action,
            Err(reply) => return serde_json::from_value(reply).map_err(|e| e.to_string()),
        };
        let mut response = run(command.clone())?;
        if let Some(action) = action {
            let reply = json!({"success":response.success,"data":response.data});
            operations::record_owner_outcome(&command, &reply);
            response.task_operation = operations::attach_receipt(&action, json!({}))
                .get("taskOperation")
                .cloned();
        }
        Ok(response)
    }
}

fn transport(
    command: Value,
    run: impl FnOnce(Value) -> Result<crate::connection::Response, String>,
) -> Result<crate::connection::Response, String> {
    task_operations::transport(command, owned(run))
}

#[test]
fn native_owner_allowance_uses_private_service_admission_only_for_input() {
    use crate::connection::stable_time::{fixture_stamp, Fixture};
    let stamp = fixture_stamp(123_000);
    let _time = Fixture::set(Ok(stamp.clone()));
    transport(
        json!({"action":"native_input","ownerTimeoutMs":1000,
        "_nativeOwnerAdmittedServiceTime":{"forged":true},"_nativeOwnerAdmittedAtMs":0}),
        |command| {
            assert_eq!(
                command["_nativeOwnerAdmittedServiceTime"],
                serde_json::to_value(stamp).unwrap()
            );
            assert!(command.get("_nativeOwnerAdmittedAtMs").is_none());
            Ok(crate::connection::Response {
                success: true,
                ..Default::default()
            })
        },
    )
    .unwrap();
    let _outage = Fixture::set(Err("stable_time_client_start_failed".into()));
    transport(
        json!({"action":"native_capture","ownerTimeoutMs":1000}),
        |command| {
            assert!(command.get("_nativeOwnerAdmittedServiceTime").is_none());
            Ok(crate::connection::Response {
                success: true,
                ..Default::default()
            })
        },
    )
    .unwrap();
    assert!(transport(
        json!({"action":"native_input","ownerTimeoutMs":1000}),
        |_| { panic!("Unqualified input allowance cannot dispatch") }
    )
    .err()
    .expect("Unqualified input allowance must fail before dispatch")
    .contains("stable_time_client_start_failed"));
}

#[test]
fn public_original_task_operation_readback_does_not_start_transport() {
    use crate::native::browser_session_store::BrowserSessionSqliteStore;
    use agent_browser_service_model::BrowserSessionState;
    let directory =
        std::env::temp_dir().join(format!("task-operation-public-{}", uuid::Uuid::new_v4()));
    let guard = crate::test_utils::EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_HOME",
        "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
        "AGENT_BROWSER_SOCKET_DIR",
    ]);
    guard.set("HOME", directory.to_str().unwrap());
    guard.set("AGENT_BROWSER_HOME", directory.to_str().unwrap());
    guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
    guard.set(
        "AGENT_BROWSER_SOCKET_DIR",
        directory.join("never-started").to_str().unwrap(),
    );
    let store = BrowserSessionSqliteStore::default_sqlite().unwrap();
    let mut value = serde_json::to_value(BrowserSessionState::default()).unwrap();
    value["taskOperations"] = json!({"session:alice":{"lost-fill":{
        "requestId":"lost-fill","taskId":"session:alice","profileId":"profile","browserId":"browser",
        "tabId":"tab","targetId":"target","processPid":42,"controlEpoch":3,"action":"fill",
        "fingerprint":"private-command-mac","state":"pending","createdAtMs":10,
        "completedAtMs":null,"evidenceReferences":{}
    }}});
    value["sessions"] = json!({"session:alice":{"id":"session:alice","name":"alice",
        "profileId":"profile","browserId":"browser","createdAtMs":1,"lastActivityAtMs":1,
        "expiresAtMs":999999,"currentTabId":null}});
    let state: BrowserSessionState = serde_json::from_value(value).unwrap();
    store.save_session_state(&state).unwrap();
    let request = json!({"jsonrpc":"2.0","id":468,"method":"tools/call",
        "params":{"name":"browser_command","arguments":{"taskId":"session:alice",
            "action":"task_operation","params":{"requestId":"lost-fill"}}}});
    let response = handle_jsonrpc_line(&request.to_string(), "unused").unwrap();
    assert!(response.get("error").is_none(), "{response}");
    let payload: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["data"]["operation"]["requestId"], "lost-fill");
    assert_eq!(payload["data"]["operation"]["state"], "pending");
    assert_eq!(payload["data"]["operation"]["retryAllowed"], false);
    assert!(!response.to_string().contains("private-command-mac"));
    assert!(!directory.join("never-started").exists());
    assert_eq!(store.load_session_state().unwrap(), state);
    let key_path = BrowserSessionSqliteStore::default_sqlite_path()
        .unwrap()
        .parent()
        .unwrap()
        .join("task-operation-mac.key");
    assert!(!key_path.exists());
    let same_original = json!({"jsonrpc":"2.0","id":470,"method":"tools/call",
        "params":{"name":"browser_fill","arguments":{"taskId":"session:alice",
        "requestId":"lost-fill","selector":"#draft","value":"never replay"}}});
    let missing_key = handle_jsonrpc_line(&same_original.to_string(), "unused").unwrap();
    assert!(missing_key
        .to_string()
        .contains("browser_task_operation_key_unavailable"));
    assert!(
        !key_path.exists(),
        "Original history must never cause key regeneration"
    );
    assert_eq!(store.load_session_state().unwrap(), state);
    let invalid = json!({"jsonrpc":"2.0","id":469,"method":"tools/call",
        "params":{"name":"browser_fill","arguments":{"taskId":"session:alice",
        "requestId":"invalid identifier", "selector":"#draft", "value":"must not be persisted"}}});
    let invalid_response = handle_jsonrpc_line(&invalid.to_string(), "unused").unwrap();
    assert!(invalid_response.get("error").is_some());
    assert_eq!(store.load_session_state().unwrap(), state);
    assert!(!directory.join("never-started").exists());
    let unscoped = json!({"jsonrpc":"2.0","id":471,"method":"tools/call",
        "params":{"name":"browser_fill","arguments":{"requestId":"existing legacy identifier",
        "value":"not sent because selector is missing"}}});
    let legacy_validation = handle_jsonrpc_line(&unscoped.to_string(), "unused").unwrap();
    assert!(
        legacy_validation.to_string().contains("taskId"),
        "{legacy_validation}"
    );
    assert!(!legacy_validation.to_string().contains("requestId must"));
    let recovered = handle_jsonrpc_line(&request.to_string(), "unused").unwrap();
    assert!(
        recovered.get("error").is_none(),
        "Failed ingress must not poison subsequent readback"
    );
    drop(store);
    crate::test_utils::remove_owned_fixture_dir(&directory).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn native_capture_completion_failure_keeps_pending_original_without_replay() {
    with_task_transport_fixture(check_native_capture_completion_failure);
}

#[cfg(target_os = "linux")]
fn with_task_transport_fixture(run: impl FnOnce()) {
    use crate::native::browser_session_store::BrowserSessionSqliteStore;
    use agent_browser_service_model::BrowserSessionState;
    struct OwnedProcess(std::process::Child);
    impl Drop for OwnedProcess {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let directory =
        std::env::temp_dir().join(format!("native-completion-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let chrome = directory.join("chrome");
    std::fs::copy("/bin/sleep", &chrome).unwrap();
    let child = OwnedProcess(
        std::process::Command::new(&chrome)
            .arg("60")
            .spawn()
            .unwrap(),
    );
    let crate::process_identity::ProcessObservation::Observed(process) =
        crate::process_identity::observe_process(child.0.id())
    else {
        panic!("Owned fixture process unavailable")
    };
    let guard = crate::test_utils::EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_HOME",
        "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
    ]);
    guard.set("HOME", directory.to_str().unwrap());
    guard.set("AGENT_BROWSER_HOME", directory.to_str().unwrap());
    guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
    let mut value = serde_json::to_value(BrowserSessionState::default()).unwrap();
    value["sessions"] = json!({"task":{"id":"task","name":"capture-lane","profileId":"profile","browserId":"browser","createdAtMs":1,"lastActivityAtMs":1,"expiresAtMs":0,"currentTabId":"tab"}});
    value["browsers"] = json!({"browser":{"id":"browser","profileId":"profile","pid":child.0.id(),"cdpEndpoint":"","desktop":null,"activeSessionIds":["task"]}});
    value["tabs"] = json!({"tab":{"id":"tab","targetId":"target","browserId":"browser","sessionId":"task","createdAtMs":1,"lastActivityAtMs":1}});
    value["sharedBrowserIds"] = json!(["browser"]);
    value["adoptedBrowserProcessIdentities"] = json!({"browser":{"profileId":"profile","cdpEndpoint":"","process":{"pid":process.pid,"startToken":process.start_token,"executablePath":process.executable_path,"browserFamily":process.browser_family}}});
    let state: BrowserSessionState = serde_json::from_value(value).unwrap();
    let store = BrowserSessionSqliteStore::default_sqlite().unwrap();
    store.save_session_state(&state).unwrap();
    run();
    drop(store);
    drop(child);
    crate::test_utils::remove_owned_fixture_dir(&directory).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn download_lost_reply_warns_and_a_fresh_attempt_dispatches_once() {
    with_task_transport_fixture(|| {
        let args = json!({"name":"browser_command","arguments":{"taskId":"task","action":"download","requestId":"first"}});
        let command =
            json!({"action":"download","selector":"#report","path":"/private/report.csv"});
        task_operations::with_context(Some(&args), || {
            let error = transport(command.clone(), |_| Err("transport closed: private".into()))
                .err()
                .unwrap();
            assert!(error.contains("retry the download now"));
            assert!(!error.contains("private"));
            let readback =
                transport(command.clone(), |_| panic!("redelivery is readback")).unwrap();
            assert!(readback.error.unwrap().contains("fresh"));
            assert_eq!(readback.data.unwrap()["dispatchAttempted"], false);
            Ok(Value::Null)
        })
        .unwrap();
        let first = task_operations::lookup("task", "first").unwrap();
        assert_eq!(first["operation"]["retryAllowed"], true);
        assert_eq!(first["operation"]["state"], "uncertain");
        assert_eq!(first["nextAction"], "recover_or_retry_download");
        assert!(!first.to_string().contains("report.csv"));
        let retry = json!({"name":"browser_command","arguments":{"taskId":"task","action":"download","requestId":"second"}});
        task_operations::with_context(Some(&retry), || {
            let response = transport(command, |sent| {
                assert_eq!(sent["id"], "second");
                assert_eq!(sent["action"], "download");
                Ok(crate::connection::Response {
                    success: true,
                    ..Default::default()
                })
            })
            .unwrap();
            assert!(response.success);
            assert_eq!(response.data.unwrap()["dispatchAttempted"], true);
            Ok(Value::Null)
        })
        .unwrap();
        assert_eq!(task_operations::lookup("task", "first").unwrap(), first);
    });
}

#[cfg(target_os = "linux")]
fn check_native_capture_completion_failure() {
    let params = json!({"name":"browser_command","arguments":{"taskId":"task","action":"native_capture","requestId":"original-capture","params":{"classifyChallenges":true,"registeredActionId":"hcaptcha-checkbox-p181-v2"}}});
    let command = json!({"action":"native_capture","classifyChallenges":true,"registeredActionId":"hcaptcha-checkbox-p181-v2"});
    let mut dispatched = 0;
    let mut failure = None;
    task_operations::with_context(Some(&params), || {
        failure = Some(
            transport(command.clone(), |_| {
                dispatched += 1;
                Ok(crate::connection::Response {
                    success: true,
                    data: Some(json!({"nativeObservation":{"private":"canary"}})),
                    ..Default::default()
                })
            })
            .err()
            .expect("Invalid observation must fail completion"),
        );
        Ok(Value::Null)
    })
    .unwrap();
    let failure = failure.unwrap();
    assert!(
        failure.contains("cause=browser_native_original_observation_invalid"),
        "{failure}"
    );
    assert!(failure.contains("original-capture:inspect original; no retry"));
    assert!(!failure.contains("canary"));
    let lost_params = json!({"name":"browser_command","arguments":{"taskId":"task","action":"native_capture","requestId":"lost-transport-capture","params":{"classifyChallenges":true,"registeredActionId":"hcaptcha-checkbox-p181-v2"}}});
    task_operations::with_context(Some(&lost_params), || {
        let failure = transport(command.clone(), |_| {
            Err("Transport closed: https://private.invalid/?token=never-publish".into())
        })
        .err()
        .expect("lost acknowledgement must remain uncertain");
        assert!(failure.contains("cause=transport_closed"));
        assert!(failure.contains("lost-transport-capture"));
        assert!(!failure.contains("never-publish"));
        let original = task_operations::lookup("task", "lost-transport-capture").unwrap();
        assert_eq!(original["operation"]["state"], "uncertain");
        assert_eq!(original["operation"]["retryAllowed"], false);
        let replay = transport(command.clone(), |_| {
            panic!("lost acknowledgement must never redispatch")
        })
        .unwrap();
        assert_eq!(replay.data.unwrap()["dispatchAttempted"], false);
        Ok(Value::Null)
    })
    .unwrap();
    let readback = task_operations::lookup("task", "original-capture").unwrap();
    assert_eq!(readback["operation"]["state"], "pending");
    assert_eq!(readback["operation"]["retryAllowed"], false);
    task_operations::with_context(Some(&params), || {
        let replay = transport(command, |_| {
            dispatched += 1;
            panic!("Original capture replayed")
        })
        .unwrap();
        assert!(!replay.success);
        assert_eq!(replay.data.unwrap()["dispatchAttempted"], false);
        Ok(Value::Null)
    })
    .unwrap();
    assert_eq!(dispatched, 1);
}

#[test]
fn native_completion_failure_causes_never_expose_unreviewed_details() {
    for (raw, expected) in [
        (
            "browser_native_original_observation_invalid:private-canary",
            "browser_native_original_observation_invalid",
        ),
        (
            "browser_native_original_observation_expired:human assistance required",
            "browser_native_original_observation_expired",
        ),
        (
            "browser_task_operation_original_missing",
            "browser_task_operation_original_missing",
        ),
        (
            "browser_task_operation_completion_conflict",
            "browser_task_operation_completion_conflict",
        ),
        (
            "browser_session_mutation_begin_failed:SELECT private-canary FROM /private/path",
            "store_unavailable",
        ),
        (
            "browser_runtime_document_invalid:browser_session_state:private-canary",
            "store_unavailable",
        ),
        (
            "terminal_history_archive_write_failed:private-canary",
            "store_unavailable",
        ),
        (
            "private-canary:browser_native_original_observation_invalid",
            "unclassified",
        ),
        (
            "browser_native_original_observation_invalid_private-canary",
            "unclassified",
        ),
        (
            "browser_runtime_database_unreviewed_private-canary",
            "unclassified",
        ),
    ] {
        let cause = task_operations::completion_failure_cause(raw);
        assert_eq!(cause, expected);
        assert!(!cause.contains("private-canary"));
        assert!(!cause.contains("SELECT"));
        assert!(!cause.contains('/'));
    }
}

#[test]
fn native_image_public_original_reserves_one_taskwide_attempt_and_never_replays() {
    native_image_public_completion_case(false, false, None, false, None);
}

#[test]
fn native_image_public_acknowledged_original_retains_typed_batch_budget() {
    native_image_public_completion_case(true, false, None, false, None);
}

#[test]
fn native_image_public_region_original_retains_scope_and_one_attempt() {
    native_image_public_completion_case(true, true, None, false, None);
    native_image_public_completion_case(false, true, None, false, None);
}
// Exercise the same independent SQLite owner pass the runtime timer invokes.
fn maintenance_during_time_outage() {
    use crate::native::browser_diagnostic_retention::{command, owner_pass};
    let before = command(&[]).unwrap();
    let _outage =
        crate::connection::stable_time::Fixture::set(Err("stable_time_service_unavailable".into()));
    assert_eq!(owner_pass().unwrap_err(), "stable_time_service_unavailable");
    let after = command(&[]).unwrap();
    assert_eq!(after["lastBatch"], before["lastBatch"]);
    assert_eq!(
        after["migrationGraceOriginMs"],
        before["migrationGraceOriginMs"]
    );
    assert_eq!(after["lastError"], "stable_time_service_unavailable");
}

#[test]
#[cfg(target_os = "linux")]
fn native_owner_no_effect_reconciles_failed_original_and_preserves_archive_replay() {
    native_image_public_completion_case(false, true, None, false, Some("no_effect"));
    native_image_public_completion_case(false, true, None, false, Some("no_effect_bootstrap"));
}

#[test]
#[cfg(target_os = "linux")]
fn native_image_public_completion_and_input_survive_wall_clock_correction() {
    native_image_public_completion_case(true, true, Some("wall_correction"), false, None);
    native_image_public_completion_case(true, true, Some("wall_correction"), true, None);
}

#[test]
fn native_image_public_legacy_receipt_requires_qualified_recapture() {
    native_image_public_completion_case(true, true, Some("legacy"), false, None);
}

#[test]
fn native_image_public_expired_capture_remains_acknowledged_but_input_is_refused() {
    for reason in ["future_timestamp", "age_exceeded"] {
        native_image_public_completion_case(false, true, Some(reason), false, None);
    }
}
fn native_image_public_completion_case(
    acknowledged: bool,
    region: bool,
    clock_fault: Option<&str>,
    rounds: bool,
    round_fault: Option<&str>,
) {
    use crate::native::{
        browser_native_image as image, browser_session_store::BrowserSessionSqliteStore,
    };
    use agent_browser_service_model::BrowserSessionState;
    let profile = if rounds {
        "hcaptcha-image-grid-3x3-two-round-v1"
    } else {
        image::PROFILE_ID
    };
    let config = if rounds {
        "agent-browser:remote-view-native-image-static-3x3-two-round:v1"
    } else {
        image::CONFIG_REF
    };
    struct OwnedProcess(std::process::Child);
    impl Drop for OwnedProcess {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let directory = std::env::temp_dir().join(format!("image-original-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let chrome = directory.join("chrome");
    std::fs::copy("/bin/sleep", &chrome).unwrap();
    let child = OwnedProcess(
        std::process::Command::new(chrome)
            .arg("60")
            .spawn()
            .unwrap(),
    );
    let crate::process_identity::ProcessObservation::Observed(process) =
        crate::process_identity::observe_process(child.0.id())
    else {
        panic!("fixture process missing")
    };
    let guard = crate::test_utils::EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_HOME",
        "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
        "AGENT_BROWSER_CONFIG",
    ]);
    guard.set("HOME", directory.to_str().unwrap());
    guard.set("AGENT_BROWSER_HOME", directory.to_str().unwrap());
    guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
    guard.remove("AGENT_BROWSER_CONFIG");
    let mut value = serde_json::to_value(BrowserSessionState::default()).unwrap();
    value["sessions"] = json!({"task":{"id":"task","name":"image-lane","profileId":"profile","browserId":"browser","createdAtMs":1,"lastActivityAtMs":1,"expiresAtMs":0,"currentTabId":"tab"}});
    value["browsers"] = json!({"browser":{"id":"browser","profileId":"profile","pid":child.0.id(),"cdpEndpoint":"","desktop":null,"activeSessionIds":["task"]}});
    value["tabs"] = json!({"tab":{"id":"tab","targetId":"target","browserId":"browser","sessionId":"task","createdAtMs":1,"lastActivityAtMs":1}});
    value["sharedBrowserIds"] = json!(["browser"]);
    value["adoptedBrowserProcessIdentities"] = json!({"browser":{"profileId":"profile","cdpEndpoint":"","process":{"pid":process.pid,"startToken":process.start_token,"executablePath":process.executable_path,"browserFamily":process.browser_family}}});
    let mut store = BrowserSessionSqliteStore::default_sqlite().unwrap();
    store
        .save_session_state(&serde_json::from_value(value).unwrap())
        .unwrap();
    use crate::native::service_store::{JsonServiceStateStore, ServiceStateStore};
    let profile_path = directory.join("profile");
    std::fs::create_dir_all(&profile_path).unwrap();
    let catalog=serde_json::from_value(json!({"schemaVersion":"agent-browser.browser-profile-catalog.v1","profiles":{"profile":{"id":"profile","name":"Image fixture","userDataDir":profile_path,"kind":"named"}}})).unwrap();
    store.save_profile_catalog(&catalog).unwrap();
    let mut service =
        serde_json::to_value(agent_browser_service_model::ServiceState::default()).unwrap();
    service["profiles"] = json!({"profile":{"id":"profile","name":"Image fixture","userDataDir":profile_path,"sitePolicyIds":["image-site"]}});
    service["sitePolicies"] = json!({"image-site":{"id":"image-site","originPattern":"https://owned.example.test","challengePolicy":"provider_allowed","allowedChallengeProviders":["image-provider"]}});
    service["providers"] = json!({"image-provider":{"id":"image-provider","kind":"captcha","enabled":true,"capabilities":["captcha_solve"],"configRef":config}});
    JsonServiceStateStore::new(crate::native::service_store::default_service_state_path().unwrap())
        .save(&serde_json::from_value(service).unwrap())
        .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let _service_time = crate::connection::stable_time::Fixture::observe_with(move || {
        // This second connection must acquire the writer while time acquisition
        // runs. Calling the clock inside the admission transaction deadlocks or
        // fails here; no elapsed-time/sleep assertion or new fixture is needed.
        BrowserSessionSqliteStore::default_sqlite()?.mutate_session_state(|_| Ok(()))?;
        Ok(crate::connection::stable_time::fixture_stamp(now))
    });
    let candidates=(0..9).map(|index|json!({"candidateId":format!("tile:{}:{}",index+1,"a".repeat(16)),"bounds":{"x":100+(index%3)*66,"y":200+(index/3)*66,"width":64,"height":64}})).collect::<Vec<_>>();
    let mut observation = json!({"desktopId":"viewing","generation":9,"windowId":7,"processDigest":"b".repeat(64),"window":{"x":0,"y":0,"width":640,"height":480},"displayWidth":640,"displayHeight":480,"region":{"x":0,"y":0,"width":640,"height":480},"frameSha256":"a".repeat(64),"nativeControlEpoch":4,"observedAtMs":now,"registeredActionId":profile,"puzzleSha256":"","candidates":candidates,"verify":{"x":100,"y":414,"width":80,"height":30}});
    if rounds {
        observation["tileImageSha256s"] = json!(vec!["a".repeat(64); 9]);
    }
    if region {
        observation["captureScope"] = json!("complete_puzzle_region");
        observation["region"] = json!({"x":80,"y":140,"width":440,"height":320});
    }
    observation["puzzleSha256"] = json!(image::digest(&(
        &observation["frameSha256"],
        &observation["candidates"],
        &observation["verify"],
        profile
    ))
    .unwrap());
    let capture_params = json!({"name":"browser_command","arguments":{"taskId":"task","action":"native_capture","requestId":"image-observation","params":{"classifyChallenges":true,"registeredActionId":profile}}});
    observation["serviceTime"] =
        serde_json::to_value(crate::connection::stable_time::fixture_stamp(now)).unwrap();
    if clock_fault == Some("wall_correction") {
        observation["observedAtMs"] = json!(now + 3_000);
    }
    if let Some(reason) = clock_fault.filter(|reason| *reason != "wall_correction") {
        observation["serviceTime"] = if reason == "legacy" {
            Value::Null
        } else {
            serde_json::to_value(crate::connection::stable_time::fixture_stamp(
                if reason == "future_timestamp" {
                    now + 120_000
                } else {
                    now - 120_000
                },
            ))
            .unwrap()
        };
        task_operations::with_context(Some(&capture_params), || {
            let completed = transport(json!({"action":"native_capture","classifyChallenges":true,"registeredActionId":profile}), |_| Ok(crate::connection::Response { success:true, data:Some(json!({"nativeImageObservation":observation})), ..Default::default() })).unwrap();
            assert!(completed.success, "Late age must not discard an acknowledged capture");
            Ok(Value::Null)
        }).unwrap();
        assert_eq!(
            task_operations::lookup("task", "image-observation").unwrap()["operation"]["state"],
            "owner_acknowledged"
        );
        let stale_input = json!({"action":"native_input","imageAttempt":{"observationRequestId":"image-observation","selectedCandidateIds":[format!("tile:1:{}","a".repeat(16))]}});
        let params = json!({"name":"browser_command","arguments":{"taskId":"task","action":"native_input","requestId":"stale-image-input","params":stale_input}});
        task_operations::with_context(Some(&params), || {
            let error = transport(stale_input.clone(), |_| {
                panic!("Unqualified age must never dispatch input")
            })
            .err()
            .expect("Input needs fresh reliable evidence");
            assert!(
                error.contains("browser_native_time_")
                    || error.contains("browser_native_observation_expired"),
                "{error}"
            );
            Ok(Value::Null)
        })
        .unwrap();
        return;
    }
    task_operations::with_context(Some(&capture_params),||{
        let response=transport(json!({"action":"native_capture","classifyChallenges":true,"registeredActionId":profile}),|_|Ok(crate::connection::Response{success:true,data:Some(json!({"nativeImageObservation":observation})),..Default::default()})).expect("public image observation must complete");
        assert!(response.success);Ok(Value::Null)
    }).unwrap();
    let mut input = json!({"action":"native_input","imageAttempt":{"observationRequestId":"image-observation","selectedCandidateIds":[format!("tile:1:{}","a".repeat(16)),format!("tile:3:{}","a".repeat(16))]}});
    if rounds {
        input["imageAttempt"]["originalRequestId"] = json!("image-attempt");
    }
    if matches!(round_fault, Some("no_effect" | "no_effect_bootstrap")) {
        input["ownerDeadlineAtMs"] = json!(now + 60_000);
        input["ownerTimeoutMs"] = json!(60_000);
    }
    let mut wrong_profile_envelope = input.clone();
    if rounds {
        wrong_profile_envelope["imageAttempt"]
            .as_object_mut()
            .unwrap()
            .remove("originalRequestId");
    } else {
        wrong_profile_envelope["imageAttempt"]["originalRequestId"] = json!("image-attempt");
    }
    let wrong_profile_params = json!({"name":"browser_command","arguments":{"taskId":"task","action":"native_input","requestId":"image-attempt","params":wrong_profile_envelope}});
    task_operations::with_context(Some(&wrong_profile_params), || {
        assert!(transport(wrong_profile_envelope.clone(), |_| panic!(
            "profile authority crossed envelope boundary"
        ))
        .is_err());
        Ok(Value::Null)
    })
    .unwrap();
    let params = json!({"name":"browser_command","arguments":{"taskId":"task","action":"native_input","requestId":"image-attempt","params":input}});
    let mut dispatched = 0;
    let mut admission_detail = String::new();
    let mut delayed_proof = None;
    task_operations::with_context(Some(&params), || {
        let response = transport(input.clone(), |command| {
            dispatched += 1;
            if matches!(round_fault, Some("no_effect" | "no_effect_bootstrap")) {
                assert_eq!(command["_nativeOwnerAdmittedServiceTime"],
                    serde_json::to_value(crate::connection::stable_time::fixture_stamp(now)).unwrap());
                assert!(command.get("_nativeOwnerAdmittedAtMs").is_none());
            }
            let binding = crate::native::browser_task_operations::native_site_policy(
                &command,
                "https://owned.example.test",
            ).map_err(|error| {admission_detail=format!("policy:{} clock={:?}",error.split(':').next().unwrap_or("unknown"),task_operations::completion_failure_clock(&error));error})?;
            crate::native::browser_task_operations::retain_native_site_policy(&command, &binding).map_err(|error| {admission_detail=format!("publication:{} clock={:?}",error.split(':').next().unwrap_or("unknown"),task_operations::completion_failure_clock(&error));error})?;
            if matches!(round_fault, Some("no_effect" | "no_effect_bootstrap")) {
                struct RefusingOwner<'a>(&'static str, Option<&'a mut Option<(Value, crate::native::browser_native_control::PreInputRefusal)>>);
                impl crate::native::browser_native_control::NativeOwner for RefusingOwner<'_> {
                    fn image_observation_clock(&mut self) -> Result<crate::native::browser_native_image::NativeImageClockReading, String> {
                        Err(self.0.into())
                    }
                    fn request(&mut self, _: &str, _: &Value) -> Result<Value,String> { panic!("Refused before any physical attempt") }
                    fn record_pre_input_refusal(&mut self, command: &Value, refusal: &crate::native::browser_native_control::PreInputRefusal) -> Result<(),String> {
                        if let Some(delayed) = self.1.as_deref_mut() {
                            *delayed = Some((command.clone(),refusal.clone()));
                            return Ok(());
                        }
                        crate::native::browser_task_operations::record_native_no_effect(command, refusal)
                    }
                }
                let original = agent_browser_service_model::RecordedProcessIdentity { pid:process.pid,
                    start_token:process.start_token.clone().unwrap(), executable_path:process.executable_path.clone(), browser_family:process.browser_family.clone() };
                let target = agent_browser_service_model::RemoteViewApplicationTarget { assignment_id:"fixture".into(),registration_id:"fixture".into(),
                    desktop_id:"lifecycle".into(),lifecycle_generation:1,viewing_desktop_id:"viewing".into(),viewing_generation:9 };
                let cause = if round_fault == Some("no_effect_bootstrap") { "browser_native_owner_unconfigured" } else { "browser_native_time_unavailable:cause=stable_time_client_start_failed" };
                let error = crate::native::browser_native_control::execute(&original, &target, &command, &mut RefusingOwner(cause, (round_fault == Some("no_effect")).then_some(&mut delayed_proof))).unwrap_err();
                return Ok(crate::connection::Response { success:false, error:Some(error), ..Default::default() });
            }
            Ok(crate::connection::Response {
                success: acknowledged,
                data: Some(json!({"source":"remote_view_native","delivery":"dispatched"})),
                error: (!acknowledged).then(|| "external Native reply unavailable".into()),
                ..Default::default()
            })
        })
        .unwrap_or_else(|error|panic!("completed original must remain readable: {error}; owner admission={admission_detail}"));
        assert_eq!(response.success, acknowledged);
        Ok(Value::Null)
    })
    .unwrap();
    let readback = task_operations::lookup("task", "image-attempt").unwrap();
    if matches!(round_fault, Some("no_effect" | "no_effect_bootstrap")) {
        assert_eq!(readback["operation"]["state"], "uncertain");
        let original_failure = if round_fault == Some("no_effect_bootstrap") {
            "browser_native_owner_unconfigured"
        } else {
            "browser_native_time_unavailable:cause=stable_time_client_start_failed"
        };
        if let Some((command, proof)) = &delayed_proof {
            maintenance_during_time_outage();
            assert_eq!(
                task_operations::lookup("task", "image-attempt").unwrap()["operation"]
                    ["investigation"]["status"],
                "exhausted",
                "The queued original has no further evidence; checking it needs no age measurement"
            );
            assert_eq!(store.investigate_task_operations(8).unwrap()["checked"], 0);
            crate::native::browser_task_operations::record_native_no_effect(command, proof)
                .unwrap();
            let reopened = task_operations::lookup("task", "image-attempt").unwrap();
            assert!(
                reopened["operation"]["investigation"].is_null(),
                "{reopened}"
            );
        }
        let signature = store.load_session_state().unwrap().task_operations["task"]
            ["image-attempt"]
            .evidence_references["nativeOwnerNoEffectSignature"]
            .clone();
        store
            .mutate_session_state(|state| {
                state
                    .task_operations
                    .get_mut("task")
                    .unwrap()
                    .get_mut("image-attempt")
                    .unwrap()
                    .evidence_references
                    .insert("nativeOwnerNoEffectSignature".into(), "00".into());
                Ok(())
            })
            .unwrap();
        assert!(
            crate::native::browser_task_operations::reconcile_native_no_effect(
                "task",
                "image-attempt"
            )
            .unwrap_err()
            .contains("proof_invalid")
        );
        assert_eq!(store.investigate_task_operations(8).unwrap()["deferred"], 1);
        assert_eq!(store.investigate_task_operations(8).unwrap()["checked"], 0);
        let unavailable = task_operations::lookup("task", "image-attempt").unwrap();
        assert_eq!(
            unavailable["operation"]["investigation"]["status"],
            "awaiting_evidence"
        );
        store
            .mutate_session_state(|state| {
                state
                    .task_operations
                    .get_mut("task")
                    .unwrap()
                    .get_mut("image-attempt")
                    .unwrap()
                    .evidence_references
                    .insert("nativeOwnerNoEffectSignature".into(), signature.clone());
                if round_fault == Some("no_effect_bootstrap") {
                    let mut retained: agent_browser_service_model::RemoteViewTabHandoff =
                        serde_json::from_value(
                            json!({"id":"schema8-retention","sessionId":"task","tabId":"tab"}),
                        )
                        .unwrap();
                    retained
                        .renew_link_lifetime(
                            Some(
                                agent_browser_service_model::ServiceTimeOrigin::new(
                                    "service-epoch".into(),
                                    100,
                                    100,
                                )
                                .unwrap(),
                            ),
                            20,
                        )
                        .unwrap();
                    state
                        .remote_view_tab_handoffs
                        .insert(retained.id.clone(), retained);
                }
                state.next_session_sequence += 1;
                state.browsers.get_mut("browser").unwrap().pid = u32::MAX;
                Ok(())
            })
            .unwrap();
        if let Some((command, proof)) = &delayed_proof {
            crate::native::browser_task_operations::record_native_no_effect(command, proof)
                .unwrap();
        }
        let advanced = crate::native::browser_host_control::change(
            "browser",
            "takeover",
            0,
            "human",
            "Fixture epoch advance after refusal",
            false,
        )
        .unwrap();
        if round_fault == Some("no_effect") {
            let original = store.load_session_state().unwrap().task_operations["task"]
                ["image-attempt"]
                .clone();
            maintenance_during_time_outage();
            assert_eq!(
                task_operations::lookup("task", "image-attempt").unwrap()["operation"]["state"],
                "owner_refused_no_effect",
                "The original signed pre-input refusal is independently verifiable during the outage"
            );
            let late = crate::native::browser_task_operations::finish(&original, None).unwrap();
            assert_eq!(
                late.state,
                agent_browser_service_model::BrowserTaskOperationState::OwnerRefusedNoEffect
            );
            assert_eq!(store.investigate_task_operations(8).unwrap()["checked"], 0);
            assert_eq!(
                dispatched, 1,
                "Late evidence must not attempt the original input again"
            );
        }
        let public = task_operations::call(&json!({"taskId":"task","params":{"operation":"reconcile","requestId":"image-attempt","claim":"no_effect"}}), "fixture").unwrap();
        let settled: Value =
            serde_json::from_str(public["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(
            settled["data"]["operation"]["state"],
            "owner_refused_no_effect"
        );
        assert_eq!(
            settled["data"]["operation"]["originalResponse"]["success"],
            false
        );
        assert_eq!(settled["data"]["operation"]["effectStatus"], "no_effect");
        assert_eq!(settled["data"]["currentContext"], "changed_or_missing");
        assert!(!settled.to_string().contains("fingerprint"));
        task_operations::with_context(Some(&params), || {
            let replay = transport(input.clone(), |_| {
                panic!("Settled failed original must never replay")
            })
            .unwrap();
            assert!(!replay.success);
            assert_eq!(replay.error.as_deref(), Some(original_failure));
            assert_eq!(replay.data.unwrap()["dispatchAttempted"], false);
            Ok(Value::Null)
        })
        .unwrap();
        let mut changed = input.clone();
        changed["imageAttempt"]["selectedCandidateIds"] = json!(["different-intent"]);
        task_operations::with_context(Some(&params), || {
            assert!(transport(changed, |_| panic!(
                "Changed original arguments cannot dispatch"
            ))
            .err()
            .unwrap()
            .contains("request_conflict"));
            Ok(Value::Null)
        })
        .unwrap();
        store
            .mutate_session_state(|state| {
                state.browsers.get_mut("browser").unwrap().pid = process.pid;
                Ok(())
            })
            .unwrap();
        let returned = crate::native::browser_host_control::change(
            "browser",
            "return",
            advanced,
            "human",
            "Fixture viewer return",
            false,
        )
        .unwrap();
        let fresh_control = crate::native::browser_host_control::admit(
            "browser",
            "native_capture",
            "fresh-after-no-effect",
        )
        .unwrap()
        .unwrap();
        let mut reopened = BrowserSessionSqliteStore::default_sqlite().unwrap();
        reopened
            .task_operation_capacity(
                "task",
                "task",
                Some(
                    serde_json::from_value(
                        json!({"initialCapacity":1,"extensionIncrement":1,"maximumCapacity":1}),
                    )
                    .unwrap(),
                ),
            )
            .unwrap();
        let mut fresh_params = capture_params.clone();
        fresh_params["arguments"]["requestId"] = json!("fresh-after-no-effect");
        task_operations::with_context(Some(&fresh_params), || {
            transport(json!({"action":"native_capture","classifyChallenges":true,"registeredActionId":profile}), |_| Ok(crate::connection::Response { success:true,
                data:Some(json!({"nativeImageObservation":observation})), ..Default::default() })).unwrap(); Ok(Value::Null)
        }).unwrap();
        fresh_control.finish(true).unwrap();
        assert_eq!(
            crate::native::browser_host_control::read("browser")
                .unwrap()
                .epoch,
            returned
        );
        assert_eq!(
            reopened
                .archived_task_operation("task", "image-attempt")
                .unwrap()
                .unwrap()
                .state,
            agent_browser_service_model::BrowserTaskOperationState::OwnerRefusedNoEffect
        );
        let mut next = input.clone();
        next["imageAttempt"]["observationRequestId"] = json!("fresh-after-no-effect");
        let next_params = json!({"name":"browser_command","arguments":{"taskId":"task","action":"native_input","requestId":"new-explicit-intent","params":next}});
        task_operations::with_context(Some(&next_params), || {
            let response = transport(next.clone(), |command| {
                let binding = crate::native::browser_task_operations::native_site_policy(
                    &command,
                    "https://owned.example.test",
                )?;
                crate::native::browser_task_operations::retain_native_site_policy(
                    &command, &binding,
                )?;
                Ok(crate::connection::Response {
                    success: true,
                    data: Some(json!({"source":"remote_view_native","delivery":"dispatched"})),
                    ..Default::default()
                })
            })
            .unwrap();
            assert!(response.success);
            assert_eq!(
                response.data.as_ref().unwrap()["taskOperation"]["state"],
                "owner_acknowledged"
            );
            Ok(Value::Null)
        })
        .unwrap();
        task_operations::with_context(Some(&params), || {
            let replay = transport(input.clone(), |_| {
                panic!("Archived failed original must never replay")
            })
            .unwrap();
            assert!(!replay.success);
            assert_eq!(replay.error.as_deref(), Some(original_failure));
            Ok(Value::Null)
        })
        .unwrap();
        // Exercise the actual public facade after archival, with no current
        // routing authority and both unavailable and certainly expired time.
        reopened
            .mutate_session_state(|state| {
                state.browsers.get_mut("browser").unwrap().pid = u32::MAX;
                Ok(())
            })
            .unwrap();
        for clock in [
            Err("stable_time_client_start_failed".to_owned()),
            Ok(crate::connection::stable_time::fixture_stamp(now + 120_000)),
        ] {
            let _clock = crate::connection::stable_time::Fixture::set(clock);
            let response = handle_jsonrpc_line(
                &json!({
                    "jsonrpc":"2.0","id":762,"method":"tools/call","params":params
                })
                .to_string(),
                "never-started",
            )
            .unwrap();
            assert_eq!(
                response["error"]["data"]["originalReplay"], true,
                "{response}"
            );
            assert_eq!(
                response["error"]["data"]["dispatchAttempted"], false,
                "{response}"
            );
            assert!(
                response.to_string().contains(original_failure),
                "{response}"
            );
            assert!(!response.to_string().contains("callerCommandFingerprint"));
            let mut changed = params.clone();
            changed["arguments"]["params"]["ownerDeadlineAtMs"] = json!(now + 180_000);
            let conflict = handle_jsonrpc_line(
                &json!({"jsonrpc":"2.0","id":763,
                "method":"tools/call","params":changed})
                .to_string(),
                "never-started",
            )
            .unwrap();
            assert!(
                conflict
                    .to_string()
                    .contains("browser_task_operation_request_conflict"),
                "{conflict}"
            );
            let mut unknown = params.clone();
            unknown["arguments"]["requestId"] = json!("unknown-original");
            let refused = handle_jsonrpc_line(
                &json!({"jsonrpc":"2.0","id":764,
                "method":"tools/call","params":unknown})
                .to_string(),
                "never-started",
            )
            .unwrap();
            assert!(refused.get("error").is_some(), "{refused}");
            assert_ne!(
                refused["error"]["data"]["originalReplay"], true,
                "{refused}"
            );
        }
        return;
    }
    if !acknowledged {
        assert!(
            crate::native::browser_task_operations::reconcile_native_no_effect(
                "task",
                "image-attempt"
            )
            .unwrap_err()
            .contains("proof_missing"),
            "Post-dispatch unknown input cannot be settled from a caller claim or error text"
        );
    }
    assert_eq!(
        readback["operation"]["state"],
        if acknowledged {
            "owner_acknowledged"
        } else {
            "uncertain"
        }
    );
    if let Some(elapsed) = observation["serviceTime"]["earliestUtcNs"]
        .as_str()
        .and_then(|value| value.parse::<i64>().ok())
        .map(|ns| ns as u64 / 1_000_000)
    {
        assert_eq!(
            readback["operation"]["evidenceReferences"]["nativeChallengeDeadlineAtMs"],
            (elapsed + 60_000).to_string(),
            "Original deadline is elapsed authority, not its diagnostic wall timestamp"
        );
    }
    if clock_fault == Some("legacy") {
        let captured = task_operations::lookup("task", "image-observation").unwrap();
        let evidence: Value = serde_json::from_str(
            captured["operation"]["evidenceReferences"]["nativeImageObservation"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert!(
            evidence.get("clock").is_none(),
            "Legacy serialized receipt remains unchanged"
        );
    }
    let round: Value = serde_json::from_str(
        readback["operation"]["evidenceReferences"]["nativeImageRound"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(round["snapshot"]["totalPointerEvents"], 9);
    assert_eq!(round["snapshot"]["totalSelections"], 2);
    assert_eq!(
        readback["operation"]["evidenceReferences"]["nativeImageBudgetAccounting"],
        if acknowledged {
            "derived_batch_acknowledged"
        } else {
            "reserved_maximum_on_uncertain"
        }
    );
    assert_eq!(readback["operation"]["retryAllowed"], false);
    task_operations::with_context(Some(&params), || {
        let replay = transport(input.clone(), |_| {
            dispatched += 1;
            panic!("image original replayed")
        })
        .unwrap();
        assert_eq!(replay.data.unwrap()["dispatchAttempted"], false);
        Ok(Value::Null)
    })
    .unwrap();
    assert_eq!(dispatched, 1);
    if rounds && acknowledged {
        let first_round = readback["operation"].clone();
        if matches!(round_fault, Some("revision" | "policy")) {
            let service_store = JsonServiceStateStore::new(
                crate::native::service_store::default_service_state_path().unwrap(),
            );
            let mut updated = service_store.load().unwrap();
            updated.state_revision = updated.state_revision().checked_add(1).unwrap();
            if round_fault == Some("policy") {
                updated
                    .site_policies
                    .get_mut("image-site")
                    .unwrap()
                    .challenge_policy =
                    agent_browser_service_model::ChallengePolicy::ProviderPreferred;
            }
            service_store.save(&updated).unwrap();
        }

        let mut fresh = observation.clone();
        fresh["tileImageSha256s"] = json!(vec!["c".repeat(64); 9]);
        fresh["frameSha256"] = json!("c".repeat(64));
        fresh["observedAtMs"] = json!(now + 1);
        fresh["serviceTime"] =
            serde_json::to_value(crate::connection::stable_time::fixture_stamp(now + 1)).unwrap();
        let _next_time = crate::connection::stable_time::Fixture::set(Ok(
            crate::connection::stable_time::fixture_stamp(now + 2),
        ));
        for (index, candidate) in fresh["candidates"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            candidate["candidateId"] = json!(format!("tile:{}:{}", index + 1, "c".repeat(16)));
        }
        fresh["puzzleSha256"] = json!(image::digest(&(
            &fresh["frameSha256"],
            &fresh["candidates"],
            &fresh["verify"],
            profile
        ))
        .unwrap());
        if round_fault == Some("partial") {
            fresh["tileImageSha256s"][4] = json!("a".repeat(64));
        }
        if round_fault == Some("context") {
            fresh["windowId"] = json!(8);
        }
        let mut second_capture = capture_params.clone();
        second_capture["arguments"]["requestId"] = json!("image-observation-2");
        task_operations::with_context(Some(&second_capture), || {
            let response = transport(json!({"action":"native_capture","classifyChallenges":true,"registeredActionId":profile}), |_| Ok(crate::connection::Response { success:true, data:Some(json!({"nativeImageObservation":fresh})), ..Default::default() })).unwrap();
            assert!(response.success);
            Ok(Value::Null)
        }).unwrap();
        let mut second_input = json!({"action":"native_input","imageAttempt":{"originalRequestId":"image-attempt","observationRequestId":"image-observation-2","selectedCandidateIds":[format!("tile:2:{}", "c".repeat(16))]}});
        if round_fault == Some("stale") {
            second_input["imageAttempt"]["selectedCandidateIds"] =
                input["imageAttempt"]["selectedCandidateIds"].clone();
        }
        if round_fault == Some("original") {
            second_input["imageAttempt"]["originalRequestId"] = json!("different-attempt");
        }
        let second_params = json!({"name":"browser_command","arguments":{"taskId":"task","action":"native_input","requestId":"image-attempt-2","params":second_input}});
        task_operations::with_context(Some(&second_params), || {
            let response = transport(second_input.clone(), |command| {
                let binding = crate::native::browser_task_operations::native_site_policy(
                    &command,
                    "https://owned.example.test",
                )?;
                if matches!(round_fault, Some("revision" | "policy")) {
                    let prior: Value = serde_json::from_str(
                        first_round["evidenceReferences"]["nativeSitePolicy"]
                            .as_str()
                            .unwrap(),
                    )
                    .unwrap();
                    assert_ne!(
                        prior["observedServiceRevision"],
                        binding["observedServiceRevision"]
                    );
                    assert_eq!(
                        prior["digest"] == binding["digest"],
                        round_fault == Some("revision")
                    );
                }
                crate::native::browser_task_operations::retain_native_site_policy(
                    &command, &binding,
                )?;
                dispatched += 1;
                Ok(crate::connection::Response {
                    success: true,
                    data: Some(json!({"source":"remote_view_native","delivery":"dispatched"})),
                    ..Default::default()
                })
            });
            if round_fault.is_some() && round_fault != Some("revision") {
                assert!(response.is_err());
            } else {
                assert!(response.unwrap().success);
            }
            Ok(Value::Null)
        })
        .unwrap();
        if round_fault.is_some() && round_fault != Some("revision") {
            assert_eq!(dispatched, 1);
            assert_eq!(
                task_operations::lookup("task", "image-attempt").unwrap()["operation"],
                first_round
            );
            return;
        }
        assert_eq!(dispatched, 2);
        assert_eq!(
            task_operations::lookup("task", "image-attempt").unwrap()["operation"],
            first_round
        );
        let second = task_operations::lookup("task", "image-attempt-2").unwrap();
        let second_round: Value = serde_json::from_str(
            second["operation"]["evidenceReferences"]["nativeImageRound"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(second_round["snapshot"]["attemptId"], "image-attempt");
        assert_eq!(second_round["snapshot"]["totalPointerEvents"], 15);
        assert_eq!(second_round["snapshot"]["totalSelections"], 3);
        assert_eq!(second_round["deadlineAtMs"], round["deadlineAtMs"]);
        task_operations::with_context(Some(&second_params), || {
            let replay =
                transport(second_input.clone(), |_| panic!("second round replayed")).unwrap();
            assert_eq!(replay.data.unwrap()["dispatchAttempted"], false);
            Ok(Value::Null)
        })
        .unwrap();
    }
    let mut another = params.clone();
    another["arguments"]["requestId"] = json!("new-image-attempt");
    task_operations::with_context(Some(&another), || {
        let failure = transport(input.clone(), |_| panic!("taskwide image budget reset"))
            .err()
            .unwrap();
        assert!(failure.contains("attempt_budget_exhausted"), "{failure}");
        Ok(Value::Null)
    })
    .unwrap();
}

#[test]
fn native_image_rounds_public_original_retains_shared_budget() {
    native_image_public_completion_case(true, true, None, true, None);
}

#[test]
fn native_image_rounds_public_policy_revision_drift_preserves_stable_authority() {
    native_image_public_completion_case(true, true, None, true, Some("revision"));
    native_image_public_completion_case(true, true, None, true, Some("policy"));
}

#[test]
fn native_image_rounds_public_refusals_preserve_first_original() {
    for fault in ["partial", "context", "stale", "original"] {
        native_image_public_completion_case(true, true, None, true, Some(fault));
    }
    native_image_public_completion_case(false, true, None, true, None);
}

#[test]
fn native_image_completion_diagnostics_discard_every_private_suffix() {
    for code in [
        "browser_native_image_observation_invalid",
        "browser_native_image_observation_expired",
        "browser_native_image_round_invalid",
        "browser_native_image_round_changed",
        "browser_native_image_round_missing",
    ] {
        assert_eq!(task_operations::completion_failure_cause(code), code);
        assert_eq!(
            task_operations::completion_failure_cause(&format!(
                "{code}:SELECT password FROM private; /private/path"
            )),
            code
        );
        assert_eq!(
            task_operations::completion_failure_cause(&format!("unknown-{code}:private")),
            "unclassified"
        );
    }
}

#[test]
fn native_image_completion_clock_diagnostics_are_exact_and_content_free() {
    let future =
        json!({"reason":"future_timestamp","observedAtMs":100,"validationNowMs":99,"ageMs":0});
    let old =
        json!({"reason":"age_exceeded","observedAtMs":100,"validationNowMs":60101,"ageMs":60001});
    for valid in [&future, &old] {
        assert_eq!(
            task_operations::completion_failure_clock(&format!(
                "browser_native_image_observation_expired:{valid}"
            )),
            Some(valid.clone())
        );
    }
    let mut bads = vec![
        json!({}),
        json!("/private/path SELECT password"),
        json!({"reason":"future_timestamp","observedAtMs":100,"validationNowMs":101,"ageMs":0}),
        json!({"reason":"age_exceeded","observedAtMs":100,"validationNowMs":60100,"ageMs":60000}),
    ];
    for key in ["reason", "observedAtMs", "validationNowMs", "ageMs"] {
        let mut bad = future.clone();
        bad[key] = json!("/private/path SELECT password");
        bads.push(bad);
    }
    let mut extra = future.clone();
    extra["privatePath"] = json!("/private/path SELECT password");
    bads.push(extra);
    let mut inconsistent = old.clone();
    inconsistent["ageMs"] = json!(60002);
    bads.push(inconsistent);
    for bad in bads {
        assert!(task_operations::completion_failure_clock(&format!(
            "browser_native_image_observation_expired:{bad}"
        ))
        .is_none());
    }
    for bad in [
        format!("browser_native_image_observation_expired:{future}:SELECT password"),
        format!("unknown:{future}"),
        "browser_native_image_observation_expired:/private/path SELECT password".into(),
    ] {
        assert!(task_operations::completion_failure_clock(&bad).is_none());
    }
}

#[test]
fn public_task_capacity_can_change_without_transport_or_losing_pending_history() {
    use crate::native::browser_session_store::BrowserSessionSqliteStore;
    let directory =
        std::env::temp_dir().join(format!("task-capacity-public-{}", uuid::Uuid::new_v4()));
    let guard = crate::test_utils::EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_HOME",
        "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
        "AGENT_BROWSER_SOCKET_DIR",
    ]);
    guard.set("HOME", directory.to_str().unwrap());
    guard.set("AGENT_BROWSER_HOME", directory.to_str().unwrap());
    guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
    guard.set(
        "AGENT_BROWSER_SOCKET_DIR",
        directory.join("never-started").to_str().unwrap(),
    );
    let store = BrowserSessionSqliteStore::default_sqlite().unwrap();
    let mut value =
        serde_json::to_value(agent_browser_service_model::BrowserSessionState::default()).unwrap();
    value["sessions"] = json!({"task":{"id":"task","name":"capacity","profileId":"profile","browserId":"browser","createdAtMs":1,"lastActivityAtMs":1,"expiresAtMs":0,"currentTabId":null}});
    value["taskOperations"] = json!({"task":{"pending":{"requestId":"pending","taskId":"task","profileId":"profile","browserId":"browser","tabId":"tab","targetId":"target","processPid":42,"controlEpoch":3,"action":"fill","fingerprint":"private-mac","state":"pending","createdAtMs":10,"completedAtMs":null,"evidenceReferences":{}}}});
    let state = serde_json::from_value(value).unwrap();
    store.save_session_state(&state).unwrap();
    let invoke = |params: Value| {
        let request = json!({"jsonrpc":"2.0","id":751,"method":"tools/call","params":{"name":"browser_command","arguments":{"taskId":"task","action":"task_operation","params":params}}});
        let response = handle_jsonrpc_line(&request.to_string(), "unused").unwrap();
        assert!(response.get("error").is_none(), "{response}");
        let payload: Value =
            serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        payload["data"].clone()
    };
    let initial = invoke(json!({"operation":"capacity"}));
    assert_eq!(initial["policy"]["initialCapacity"], 256);
    assert_eq!(initial["activeCount"], 1);
    let updated = invoke(
        json!({"operation":"capacity","policy":{"initialCapacity":512,"extensionIncrement":128,"maximumCapacity":1024}}),
    );
    assert_eq!(updated["policySource"], "task_override");
    let small = invoke(
        json!({"operation":"capacity","policy":{"initialCapacity":512,"extensionIncrement":128,"maximumCapacity":1024,"maximumReconnectRequests":1,"maximumRuntimeLanes":99}}),
    );
    assert_eq!(small["reconnectRequestLimit"], 1);
    assert_eq!(
        small["runtimeLaneLimit"], 64,
        "Global lanes do not inherit a task override"
    );
    let mut continuity = agent_browser_service_model::BrowserHostedContinuity::default();
    continuity.record("original", "original-fingerprint", "disconnect", false);
    let retained = continuity.requests.clone();
    assert_eq!(
        continuity
            .admit(
                "next",
                "next-fingerprint",
                continuity.revision,
                store.reconnect_request_limit("task").unwrap()
            )
            .unwrap_err(),
        "browser_reconnect_request_capacity_reached"
    );
    let grown = invoke(
        json!({"operation":"capacity","policy":{"initialCapacity":512,"extensionIncrement":128,"maximumCapacity":1024,"maximumReconnectRequests":2}}),
    );
    assert_eq!(grown["reconnectRequestLimit"], 2);
    assert_eq!(
        continuity.admit(
            "next",
            "next-fingerprint",
            continuity.revision,
            store.reconnect_request_limit("task").unwrap()
        ),
        Ok(true)
    );
    assert_eq!(
        continuity.admit("original", "original-fingerprint", 0, 1),
        Ok(false)
    );
    assert_eq!(
        continuity.requests, retained,
        "Neither policy changes nor original replay evict receipts"
    );

    assert_eq!(updated["capacity"], 512);
    for field in ["maximumReconnectRequests", "maximumRuntimeLanes"] {
        let mut policy =
            json!({"initialCapacity":512,"extensionIncrement":128,"maximumCapacity":1024});
        policy[field] = json!(0);
        let request = json!({"jsonrpc":"2.0","id":751,"method":"tools/call","params":{"name":"browser_command","arguments":{"taskId":"task","action":"task_operation","params":{"operation":"capacity","policy":policy}}}});
        let refused = handle_jsonrpc_line(&request.to_string(), "unused").unwrap();
        assert!(refused
            .to_string()
            .contains("browser_task_operation_capacity_policy_invalid"));
        assert_eq!(store.reconnect_request_limit("task").unwrap(), 2);
    }
    drop(store);
    let reopened = invoke(json!({"operation":"capacity"}));
    assert_eq!(reopened["policy"]["maximumCapacity"], 1024);
    let original = invoke(json!({"requestId":"pending"}));
    assert_eq!(original["operation"]["state"], "pending");
    assert!(!directory.join("never-started").exists());
    let defaults = invoke(
        json!({"operation":"capacity","scope":"defaults","policy":{"initialCapacity":128,"extensionIncrement":64,"maximumCapacity":2048}}),
    );
    assert_eq!(defaults["runtimeLanePolicySource"], "system_default");
    assert_eq!(defaults["runtimeLaneLimit"], 64);
    let policy = BrowserSessionSqliteStore::default_sqlite().unwrap();
    assert_eq!(
        policy.runtime_lane_capacity_policy().unwrap(),
        (64, "system_default")
    );
    assert_eq!(
        defaults["policy"]["initialCapacity"], 512,
        "Existing task override survives a defaults change"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn public_task_history_archives_and_originals_still_replay_after_restart() {
    use crate::native::browser_session_store::BrowserSessionSqliteStore;
    use agent_browser_service_model::BrowserSessionState;
    struct OwnedProcess(std::process::Child);
    impl Drop for OwnedProcess {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let directory =
        std::env::temp_dir().join(format!("task-history-capacity-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let chrome = directory.join("chrome");
    std::fs::copy("/bin/sleep", &chrome).unwrap();
    let child = OwnedProcess(
        std::process::Command::new(&chrome)
            .arg("120")
            .spawn()
            .unwrap(),
    );
    let crate::process_identity::ProcessObservation::Observed(process) =
        crate::process_identity::observe_process(child.0.id())
    else {
        panic!("Owned process unavailable")
    };
    let guard = crate::test_utils::EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_HOME",
        "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
    ]);
    guard.set("HOME", directory.to_str().unwrap());
    guard.set("AGENT_BROWSER_HOME", directory.to_str().unwrap());
    guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
    let mut value = serde_json::to_value(BrowserSessionState::default()).unwrap();
    value["sessions"] = json!({"task":{"id":"task","name":"capacity-lane","profileId":"profile","browserId":"browser","createdAtMs":1,"lastActivityAtMs":1,"expiresAtMs":0,"currentTabId":"tab"}});
    value["browsers"] = json!({"browser":{"id":"browser","profileId":"profile","pid":child.0.id(),"cdpEndpoint":"","desktop":null,"activeSessionIds":["task"]}});
    value["tabs"] = json!({"tab":{"id":"tab","targetId":"target","browserId":"browser","sessionId":"task","createdAtMs":1,"lastActivityAtMs":1}});
    value["sharedBrowserIds"] = json!(["browser"]);
    value["adoptedBrowserProcessIdentities"] = json!({"browser":{"profileId":"profile","cdpEndpoint":"","process":{"pid":process.pid,"startToken":process.start_token,"executablePath":process.executable_path,"browserFamily":process.browser_family}}});
    let store = BrowserSessionSqliteStore::default_sqlite().unwrap();
    store
        .save_session_state(&serde_json::from_value(value).unwrap())
        .unwrap();
    drop(store);
    for index in 0..260 {
        let params = json!({"name":"browser_click","arguments":{"taskId":"task","requestId":format!("step-{index}"),"selector":"#next"}});
        task_operations::with_context(Some(&params), || {
            let reply = transport(json!({"action":"click","selector":"#next"}), |_| {
                Ok(crate::connection::Response {
                    success: true,
                    ..Default::default()
                })
            })
            .unwrap();
            assert!(reply.success);
            Ok(Value::Null)
        })
        .unwrap();
    }
    task_operations::call(&json!({"taskId":"task","params":{"operation":"capacity","policy":{"initialCapacity":2,"extensionIncrement":2,"maximumCapacity":4}}}), "unused").unwrap();
    // A storage refusal must abort archival and admission together. Exercise
    // the same public operation seam while the existing SQLite sink rejects it.
    let archive_sink =
        rusqlite::Connection::open(BrowserSessionSqliteStore::default_sqlite_path().unwrap())
            .unwrap();
    archive_sink.execute_batch("CREATE TRIGGER refuse_archive_fixture BEFORE INSERT ON task_operation_archive BEGIN SELECT RAISE(ABORT, 'synthetic storage refusal'); END;").unwrap();
    let failed_archive = json!({"name":"browser_click","arguments":{"taskId":"task","requestId":"archive-refused","selector":"#next"}});
    task_operations::with_context(Some(&failed_archive), || {
        let failure = transport(json!({"action":"click","selector":"#next"}), |_| {
            panic!("Failed archival must not dispatch an effect")
        })
        .err()
        .unwrap();
        assert!(
            failure.contains("browser_task_operation_archive_write_failed"),
            "{failure}"
        );
        Ok(Value::Null)
    })
    .unwrap();
    assert_eq!(
        task_operations::lookup("task", "step-259").unwrap()["operation"]["state"],
        "owner_acknowledged"
    );
    assert!(task_operations::lookup("task", "archive-refused").is_err());
    archive_sink
        .execute_batch("DROP TRIGGER refuse_archive_fixture;")
        .unwrap();
    drop(archive_sink);
    for index in 0..4 {
        let params = json!({"name":"browser_click","arguments":{"taskId":"task","requestId":format!("unresolved-{index}"),"selector":"#next"}});
        task_operations::with_context(Some(&params), || {
            let outcome = transport(json!({"action":"click","selector":"#next"}), |_| {
                Err("transport lost".into())
            });
            assert!(outcome.err().unwrap().contains("uncertain"));
            Ok(Value::Null)
        })
        .unwrap();
    }
    let full = json!({"name":"browser_click","arguments":{"taskId":"task","requestId":"after-ceiling","selector":"#next"}});
    task_operations::with_context(Some(&full), || {
        let outcome = transport(json!({"action":"click","selector":"#next"}), |_| {
            panic!("Capacity exhaustion dispatched an effect")
        });
        let message = outcome.err().unwrap();
        assert!(message.contains("capacity_reached"));
        assert!(message.contains("maximumCapacity"));
        Ok(Value::Null)
    })
    .unwrap();
    task_operations::call(&json!({"taskId":"task","params":{"operation":"capacity","policy":{"initialCapacity":2,"extensionIncrement":2,"maximumCapacity":6}}}), "unused").unwrap();
    task_operations::with_context(Some(&full), || {
        let outcome = transport(json!({"action":"click","selector":"#next"}), |_| {
            Ok(crate::connection::Response {
                success: true,
                ..Default::default()
            })
        })
        .unwrap();
        assert!(outcome.success);
        Ok(Value::Null)
    })
    .unwrap();
    let first = task_operations::lookup("task", "step-0").unwrap();
    assert_eq!(first["operation"]["state"], "owner_acknowledged");
    let capacity = task_operations::call(
        &json!({"taskId":"task","params":{"operation":"capacity"}}),
        "unused",
    )
    .unwrap();
    let payload: Value =
        serde_json::from_str(capacity["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(payload["data"]["archivedCount"].as_u64().unwrap() > 0);
    let params = json!({"name":"browser_click","arguments":{"taskId":"task","requestId":"step-0","selector":"#next"}});
    task_operations::with_context(Some(&params), || {
        let reply = transport(json!({"action":"click","selector":"#next"}), |_| {
            panic!("Archived original redispatched")
        })
        .unwrap();
        assert!(reply.success);
        assert_eq!(reply.data.unwrap()["dispatchAttempted"], false);
        let conflict = transport(json!({"action":"click","selector":"#changed"}), |_| {
            panic!("Conflicting original redispatched")
        });
        assert!(conflict.err().unwrap().contains("request_conflict"));
        Ok(Value::Null)
    })
    .unwrap();
}

#[test]
fn retry_window_issues_stateless_ids_for_fresh_instructions() {
    let root = std::env::temp_dir().join(format!("retry-window-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let env = crate::test_utils::EnvGuard::new(&["HOME", "AGENT_BROWSER_HOME"]);
    env.set("HOME", root.to_str().unwrap());
    env.set("AGENT_BROWSER_HOME", root.to_str().unwrap());
    let store =
        crate::native::browser_session_store::BrowserSessionSqliteStore::default_sqlite().unwrap();
    drop(store);
    let args = json!({"taskId":"task","params":{"operation":"new_request_id"}});
    let issue = || {
        let result = task_operations::call(&args, "unused").unwrap();
        let payload: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(payload["data"]["retryWindowMs"], 604800000_u64);
        payload["data"]["requestId"].as_str().unwrap().to_string()
    };
    let first = issue();
    assert_ne!(first, issue());
    assert!(first.starts_with("r1~"), "{first}");
    drop(env);
    crate::test_utils::remove_owned_fixture_dir(&root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn retry_window_expired_click_never_dispatches_after_restart_and_fresh_identical_click_does() {
    use crate::native::browser_session_store::BrowserSessionSqliteStore;
    use crate::native::browser_task_operation_retention::{
        cleanup_expired_receipts, RETRY_WINDOW_MS,
    };
    use agent_browser_service_model::{BrowserSessionState, ServiceTimeOrigin};
    use std::cell::Cell;
    use std::process::{Child, Command};

    struct OwnedChild(Child);
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let root = std::env::temp_dir().join(format!("retry-window-click-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let env = crate::test_utils::EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_HOME",
        "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
    ]);
    env.set("HOME", root.to_str().unwrap());
    env.set("AGENT_BROWSER_HOME", root.to_str().unwrap());
    env.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
    let executable = root.join("chrome");
    std::fs::copy("/bin/sleep", &executable).unwrap();
    let child = OwnedChild(Command::new(&executable).arg("240").spawn().unwrap());
    let crate::process_identity::ProcessObservation::Observed(process) =
        crate::process_identity::observe_process(child.0.id())
    else {
        panic!("fixture process missing")
    };
    let mut state = serde_json::to_value(BrowserSessionState::default()).unwrap();
    state["sessions"] = json!({"task":{"id":"task","name":"retention","profileId":"p","browserId":"b","createdAtMs":1,"lastActivityAtMs":1,"expiresAtMs":0,"currentTabId":"tab"}});
    state["browsers"] = json!({"b":{"id":"b","profileId":"p","pid":child.0.id(),"cdpEndpoint":"","desktop":null,"activeSessionIds":["task"]}});
    state["tabs"] = json!({"tab":{"id":"tab","targetId":"target","browserId":"b","sessionId":"task","createdAtMs":1,"lastActivityAtMs":1}});
    state["sharedBrowserIds"] = json!(["b"]);
    state["adoptedBrowserProcessIdentities"] = json!({"b":{"profileId":"p","cdpEndpoint":"","process":{"pid":process.pid,"startToken":process.start_token,"executablePath":process.executable_path,"browserFamily":process.browser_family}}});
    let mut store = BrowserSessionSqliteStore::default_sqlite().unwrap();
    store
        .save_session_state(&serde_json::from_value(state).unwrap())
        .unwrap();
    store
        .task_operation_capacity(
            "task",
            "task",
            Some(
                serde_json::from_value(
                    json!({"initialCapacity":1,"extensionIncrement":1,"maximumCapacity":8}),
                )
                .unwrap(),
            ),
        )
        .unwrap();
    drop(store);

    let calls = Cell::new(0);
    let click = |id: Option<&str>, succeeds: bool| -> Result<Value, String> {
        let mut args =
            json!({"name":"browser_click","arguments":{"taskId":"task","selector":"#submit"}});
        if let Some(id) = id {
            args["arguments"]["requestId"] = json!(id);
        }
        let mut outcome = None;
        task_operations::with_context(Some(&args), || {
            outcome = Some(
                transport(
                    json!({"id":"incoming-command", "action":"click","selector":"#submit"}),
                    |_| {
                        calls.set(calls.get() + 1);
                        if succeeds {
                            Ok(crate::connection::Response {
                                success: true,
                                ..Default::default()
                            })
                        } else {
                            Err("transport closed".into())
                        }
                    },
                )
                .map(|r| r.data.unwrap()),
            );
            Ok(Value::Null)
        })
        .unwrap();
        outcome.unwrap()
    };
    let db = BrowserSessionSqliteStore::default_sqlite_path().unwrap();
    // Every maintenance pass uses a new connection, including after reclamation.
    let sweep = |ms: u64| {
        let mut conn = rusqlite::Connection::open(&db).unwrap();
        cleanup_expired_receipts(
            &mut conn,
            &ServiceTimeOrigin::new("fixture".into(), ms, ms).unwrap(),
        )
        .unwrap();
    };
    let first = click(None, true).unwrap();
    let id = first["taskOperation"]["requestId"].as_str().unwrap();
    assert!(id.starts_with("r1~"));
    let stale_snapshot = BrowserSessionSqliteStore::open_read_only(&db)
        .unwrap()
        .load_session_state()
        .unwrap();
    click(Some("original-legacy"), true).unwrap(); // Archive the versioned click.
    assert!(click(Some(id), true).unwrap()["replayed"] == true);
    assert_eq!(calls.get(), 2);
    let start = 1_700_000_000_000;
    sweep(start);
    sweep(start + 60_000);
    sweep(start + 60_000 + RETRY_WINDOW_MS - 1);
    assert!(task_operations::lookup("task", id).is_ok());
    // A later result stays available when the first completion epoch expires.
    let recent = click(None, true).unwrap();
    let recent_id = recent["taskOperation"]["requestId"].as_str().unwrap();
    sweep(start + 60_000 + RETRY_WINDOW_MS);
    for expired in [id, "original-legacy"] {
        assert!(task_operations::lookup("task", expired)
            .unwrap_err()
            .starts_with("browser_task_operation_expired"));
        assert!(click(Some(expired), true)
            .unwrap_err()
            .starts_with("browser_task_operation_expired"));
    }
    assert_eq!(calls.get(), 3);
    assert!(click(Some(recent_id), true).unwrap()["replayed"] == true);
    let fresh = click(None, true).unwrap();
    assert_ne!(fresh["taskOperation"]["requestId"], id);
    assert_eq!(calls.get(), 4);
    let store = BrowserSessionSqliteStore::open_read_only(&db).unwrap();
    assert!(store.archived_task_operation("task", id).unwrap().is_none());
    assert!(!store.load_session_state().unwrap().task_operations["task"]
        .contains_key("original-legacy"));
    let conn = rusqlite::Connection::open(&db).unwrap();
    let receipt = crate::native::browser_task_operation_retention::stats(&conn).unwrap();
    assert_eq!(receipt["legacyReplayMarkers"], 1);
    assert!(
        !conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM task_receipt_lifetimes WHERE request_id=?1)",
                [id],
                |r| r.get::<_, bool>(0)
            )
            .unwrap(),
        "retired versioned IDs require zero per-request tombstones"
    );
    drop((conn, store));
    let migrate = |proof: &str| {
        task_operations::call(
            &json!({"taskId":"task","params":{"operation":"migrate_request_ids","requestId":proof}}),
            "unused",
        )
    };
    assert!(migrate("r1~1~never-executed").is_err());
    migrate(recent_id).unwrap();
    sweep(start + RETRY_WINDOW_MS + 120_000);
    let conn = rusqlite::Connection::open(&db).unwrap();
    assert_eq!(
        crate::native::browser_task_operation_retention::stats(&conn).unwrap()
            ["legacyReplayMarkers"],
        0
    );
    assert!(click(Some("original-legacy"), true)
        .unwrap_err()
        .starts_with("browser_task_operation_expired"));
    assert!(click(Some("new-unversioned-after-migration"), true)
        .unwrap_err()
        .starts_with("browser_task_operation_expired"));
    assert_eq!(calls.get(), 4);
    assert!(click(None, true).unwrap()["dispatchAttempted"] == true);
    assert_eq!(calls.get(), 5);
    // A delayed aggregate publisher cannot resurrect a physically deleted receipt.
    let mut writer = BrowserSessionSqliteStore::default_sqlite().unwrap();
    let mut current = writer.load_session_state().unwrap();
    current.task_operations.get_mut("task").unwrap().insert(
        id.into(),
        stale_snapshot.task_operations["task"][id].clone(),
    );
    writer.save_session_state(&current).unwrap();
    assert!(!writer.load_session_state().unwrap().task_operations["task"].contains_key(id));
    // The browser is still usable while a different original is unresolved.
    let unknown = writer.new_task_request_id().unwrap();
    assert!(click(Some(&unknown), false)
        .unwrap_err()
        .contains("uncertain"));
    assert_eq!(
        writer.investigate_task_operations(8).unwrap()["exhausted"],
        1
    );
    assert_eq!(calls.get(), 6);
    let replay = click(Some(&unknown), true).unwrap();
    assert_eq!(replay["dispatchAttempted"], false);
    assert_eq!(calls.get(), 6);
    assert_eq!(click(None, true).unwrap()["dispatchAttempted"], true);
    assert_eq!(calls.get(), 7);
    assert_eq!(
        task_operations::lookup("task", &unknown).unwrap()["operation"]["investigation"]["label"],
        "Outcome unknown"
    );
    drop(writer);
    drop((conn, child, env));
    crate::test_utils::remove_owned_fixture_dir(&root).unwrap();
}

#[test]
fn exhausted_task_investigations_stop_and_operator_can_recheck_without_input() {
    use crate::native::{
        browser_session_store::BrowserSessionSqliteStore, browser_task_operation_retention,
    };
    use agent_browser_service_model::{BrowserSessionState, BrowserTaskOperation};
    let directory =
        std::env::temp_dir().join(format!("task-investigation-{}", uuid::Uuid::new_v4()));
    let guard = crate::test_utils::EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_HOME",
        "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
        "AGENT_BROWSER_SOCKET_DIR",
    ]);
    guard.set("HOME", directory.to_str().unwrap());
    guard.set("AGENT_BROWSER_HOME", directory.to_str().unwrap());
    guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
    guard.set(
        "AGENT_BROWSER_SOCKET_DIR",
        directory.join("never-started").to_str().unwrap(),
    );
    let mut store = BrowserSessionSqliteStore::default_sqlite().unwrap();
    store
        .save_session_state(&BrowserSessionState::default())
        .unwrap();
    let template = json!({"requestId":"lost-click","taskId":"task","profileId":"profile","browserId":"browser",
        "tabId":"tab","targetId":"target","processPid":42,"controlEpoch":3,"action":"click",
        "fingerprint":"original","state":"uncertain","createdAtMs":1234,"completedAtMs":1236,
        "evidenceReferences":{}});
    let row: BrowserTaskOperation = serde_json::from_value(template.clone()).unwrap();
    let mut pending = template;
    pending["requestId"] = json!("in-flight");
    pending["state"] = json!("pending");
    pending["completedAtMs"] = Value::Null;
    let pending: BrowserTaskOperation = serde_json::from_value(pending).unwrap();
    store
        .mutate_session_state_with_connection(|state, conn| {
            for op in [row, pending] {
                browser_task_operation_retention::record(conn, &op)?;
                state
                    .task_operations
                    .entry("task".into())
                    .or_default()
                    .insert(op.request_id.clone(), op);
            }
            Ok(())
        })
        .unwrap();
    let pass = store.investigate_task_operations(10).unwrap();
    assert_eq!(
        pass,
        json!({"checked":1,"exhausted":1,"settled":0,"deferred":0})
    );
    let before = crate::native::browser_session_store::session_snapshot_read_count();
    let next = store.investigate_task_operations(10).unwrap();
    assert_eq!(next["checked"], 0);
    assert_eq!(
        crate::native::browser_session_store::session_snapshot_read_count(),
        before,
        "An empty evidence queue must not load the whole session"
    );
    let public = |operation: Option<&str>| {
        let mut args =
            json!({"taskId":"task","action":"task_operation","params":{"requestId":"lost-click"}});
        if let Some(op) = operation {
            args["params"]["operation"] = json!(op);
        }
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"browser_command","arguments":args}});
        let result = handle_jsonrpc_line(&call.to_string(), "never-started").unwrap();
        assert!(result.get("error").is_none(), "{result}");
        serde_json::from_str::<Value>(result["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap()["data"]
            .clone()
    };
    for result in [public(None), public(Some("reconcile"))] {
        let summary = &result["operation"]["investigation"];
        assert_eq!(summary["label"], "Outcome unknown");
        assert_eq!(summary["occurredAtMs"], 1234);
        assert_eq!(summary["action"], "click");
        assert_eq!(summary["polling"], false);
        assert_eq!(result["operation"]["retryAllowed"], false);
        assert_eq!(
            result["nextAction"],
            "await_new_evidence_or_fresh_instruction"
        );
    }
    assert_eq!(store.investigate_task_operations(1).unwrap()["checked"], 0);
    assert!(!directory.join("never-started").exists());
    drop(store);
    crate::test_utils::remove_owned_fixture_dir(&directory).unwrap();
}

/// Dispatch one click and lose the client before it can record the reply.
/// Returns the sealed command that the runtime owner received.
#[cfg(target_os = "linux")]
fn dispatch_click_and_lose_client(request_id: &str) -> Value {
    let params = json!({"name":"browser_click","arguments":{"taskId":"task","selector":"#submit","requestId":request_id}});
    let mut dispatched = None;
    let lost = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        task_operations::with_context(Some(&params), || {
            let _ = transport(json!({"action":"click","selector":"#submit"}), |c| {
                dispatched = Some(c);
                std::panic::resume_unwind(Box::new("client exited"))
            });
            Ok(Value::Null)
        })
    }));
    assert!(lost.is_err(), "The client must exit before completion");
    dispatched.expect("The click must reach the owner")
}

#[cfg(target_os = "linux")]
fn assert_click_never_replays(request_id: &str) {
    let params = json!({"name":"browser_click","arguments":{"taskId":"task","selector":"#submit","requestId":request_id}});
    task_operations::with_context(Some(&params), || {
        let replay = transport(json!({"action":"click","selector":"#submit"}), |_| {
            panic!("The original click must never be sent again")
        })
        .unwrap();
        assert_eq!(replay.data.unwrap()["dispatchAttempted"], false);
        Ok(Value::Null)
    })
    .unwrap();
}

#[cfg(target_os = "linux")]
fn reconcile_click(request_id: &str) -> Value {
    let public = task_operations::call(
        &json!({"taskId":"task","params":{"operation":"reconcile","requestId":request_id}}),
        "fixture",
    )
    .unwrap();
    serde_json::from_str::<Value>(public["content"][0]["text"].as_str().unwrap()).unwrap()["data"]
        .clone()
}

#[cfg(target_os = "linux")]
#[test]
fn owner_completion_settles_a_click_whose_client_exited() {
    use crate::native::browser_task_operations::finish_from_owner;
    with_task_transport_fixture(|| {
        let command = dispatch_click_and_lose_client("lost-client");
        let read = || task_operations::lookup("task", "lost-client").unwrap();
        assert_eq!(read()["operation"]["state"], "pending");
        assert_eq!(
            read()["nextAction"],
            "inspect_current_task_do_not_replay_original"
        );

        let mut forged = command.clone();
        forged["taskOperationExpected"]["dispatchSeal"] = json!("00");
        assert_eq!(
            finish_from_owner(&forged, &json!({"success":true})).unwrap_err(),
            "browser_task_operation_seal_invalid"
        );
        assert_eq!(read()["operation"]["state"], "pending");

        finish_from_owner(
            &command,
            &json!({"success":true,"data":{"private":"canary"}}),
        )
        .unwrap();
        let settled = read();
        assert_eq!(settled["operation"]["state"], "owner_acknowledged");
        assert_eq!(settled["operation"]["targetId"], "target");
        assert!(settled["operation"]["completedAtMs"].is_u64());
        assert!(!settled.to_string().contains("canary"));
        // A repeated or contradictory owner report cannot change the outcome.
        finish_from_owner(&command, &json!({"success":false})).unwrap();
        assert_eq!(read(), settled);
        assert_click_never_replays("lost-client");
    });
}

#[cfg(target_os = "linux")]
#[test]
fn owner_completion_after_a_lost_reply_replaces_the_unknown_outcome() {
    use crate::native::browser_task_operations::finish_from_owner;
    with_task_transport_fixture(|| {
        let params = json!({"name":"browser_click","arguments":{"taskId":"task","selector":"#submit","requestId":"late-reply"}});
        let mut dispatched = None;
        task_operations::with_context(Some(&params), || {
            assert!(
                transport(json!({"action":"click","selector":"#submit"}), |command| {
                    dispatched = Some(command);
                    Err("Failed to read: timed out".into())
                })
                .is_err()
            );
            Ok(Value::Null)
        })
        .unwrap();
        let command = dispatched.unwrap();
        assert_eq!(
            reconcile_click("late-reply")["operation"]["investigation"]["status"],
            "exhausted"
        );
        finish_from_owner(&command, &json!({"success":false})).unwrap();
        assert_eq!(
            task_operations::lookup("task", "late-reply").unwrap()["operation"]["state"],
            "uncertain"
        );
        use crate::native::browser_session_store::{
            task_store::{stored_json, RowEdit},
            BrowserSessionSqliteStore,
        };
        let mut store = BrowserSessionSqliteStore::default_sqlite().unwrap();
        let state = store.load_session_state().unwrap();
        let mut session = state.sessions["task"].clone();
        let expected = Some(stored_json(&session).unwrap());
        session.last_activity_at_ms += 1;
        let activity = [RowEdit {
            collection: "sessions",
            key: "task".into(),
            expected,
            next: stored_json(&session).unwrap(),
        }];
        assert!(crate::native::browser_task_operations::settle(
            &mut store,
            &command,
            &json!({"success":true}),
            &activity,
            None
        )
        .unwrap());
        assert_eq!(
            store.load_session_state().unwrap().sessions["task"],
            session
        );
        let settled = task_operations::lookup("task", "late-reply").unwrap();
        assert_eq!(settled["operation"]["state"], "owner_acknowledged");
        assert!(settled["operation"]["investigation"].is_null());
        assert_click_never_replays("late-reply");
    });
}

#[cfg(target_os = "linux")]
#[test]
fn activity_write_failure_keeps_the_click_uncertain_and_replay_fenced() {
    use crate::native::{
        browser_session_store::{
            task_store::{stored_json, RowEdit},
            BrowserSessionSqliteStore,
        },
        browser_task_operations::{record_owner_outcome, settle},
    };

    with_task_transport_fixture(|| {
        let command = dispatch_click_and_lose_client("activity-write-failure");
        let original = || task_operations::lookup("task", "activity-write-failure").unwrap();
        assert_eq!(original()["operation"]["state"], "pending");
        assert_click_never_replays("activity-write-failure");

        let mut store = BrowserSessionSqliteStore::default_sqlite().unwrap();
        let before = store.load_session_state().unwrap();
        let mut session = before.sessions["task"].clone();
        let mut tab = before.tabs["tab"].clone();
        session.last_activity_at_ms += 1;
        tab.last_activity_at_ms += 1;
        let activity = [
            RowEdit {
                collection: "sessions",
                key: "task".into(),
                expected: Some(stored_json(&before.sessions["task"]).unwrap()),
                next: stored_json(&session).unwrap(),
            },
            RowEdit {
                collection: "tabs",
                key: "tab".into(),
                expected: Some(stored_json(&before.tabs["tab"]).unwrap()),
                next: stored_json(&tab).unwrap(),
            },
        ];
        store
            .write_rows(|db| {
                db.execute_batch(
                    "CREATE TRIGGER fail_tab_activity BEFORE UPDATE ON session_records
                     WHEN NEW.collection = 'tabs' AND NEW.key = 'tab'
                     BEGIN SELECT RAISE(ABORT, 'fixture tab activity write failed'); END;",
                )
                .map_err(|error| error.to_string())?;
                Ok(true)
            })
            .unwrap();

        // A successful browser reply reached the owner, but the second activity
        // write fails after the outcome and first activity write were staged.
        let failed = settle(
            &mut store,
            &command,
            &json!({"success":true}),
            &activity,
            None,
        )
        .unwrap_err();
        assert!(
            failed.contains("fixture tab activity write failed"),
            "{failed}"
        );
        drop(store);

        let reopened = BrowserSessionSqliteStore::default_sqlite().unwrap();
        let after = reopened.load_session_state().unwrap();
        assert_eq!(after.sessions["task"], before.sessions["task"]);
        assert_eq!(after.tabs["tab"], before.tabs["tab"]);
        assert_eq!(original()["operation"]["state"], "pending");

        // The owner reports an unknown result when its joint commit fails.
        record_owner_outcome(&command, &json!({"success":false}));
        assert_eq!(original()["operation"]["state"], "uncertain");
        assert_click_never_replays("activity-write-failure");
    });
}

#[cfg(target_os = "linux")]
#[test]
fn lost_owner_and_client_become_an_unknown_outcome_only_after_the_reply_allowance() {
    use crate::native::browser_session_store::BrowserSessionSqliteStore;
    with_task_transport_fixture(|| {
        dispatch_click_and_lose_client("lost-both");
        assert_eq!(
            reconcile_click("lost-both")["operation"]["state"],
            "pending"
        );
        BrowserSessionSqliteStore::default_sqlite()
            .unwrap()
            .mutate_session_state(|state| {
                let row = state
                    .task_operations
                    .get_mut("task")
                    .unwrap()
                    .get_mut("lost-both")
                    .unwrap();
                row.created_at_ms -= 301_000;
                Ok(())
            })
            .unwrap();
        let waiting = task_operations::lookup("task", "lost-both").unwrap();
        assert_eq!(waiting["operation"]["state"], "pending");
        assert_eq!(waiting["nextAction"], "reconcile_original_outcome");
        let unknown = reconcile_click("lost-both");
        assert_eq!(unknown["operation"]["state"], "uncertain");
        assert_eq!(unknown["operation"]["retryAllowed"], false);
        assert_eq!(
            unknown["operation"]["investigation"]["label"],
            "Outcome unknown"
        );
        assert_click_never_replays("lost-both");
    });
}

#[cfg(target_os = "linux")]
#[test]
fn control_plane_records_the_outcome_when_the_caller_disconnects() {
    use crate::native::{
        action_runtime::DaemonState,
        control_plane::ControlPlaneWorker,
        service_store::{LockedServiceStateRepository, ServiceStateRepository},
    };
    with_task_transport_fixture(|| {
        let mut command = dispatch_click_and_lose_client("worker-click");
        // The fixture has no reachable browser, so this click must fail safely.
        command["executablePath"] = json!("/nonexistent/owned-fixture-browser");
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let worker = ControlPlaneWorker::start(DaemonState::new());
            let caller = {
                let worker = worker.clone();
                tokio::spawn(async move { worker.submit(command).await })
            };
            // Cancelling earlier could mean the owner never received the click.
            let accepted = || {
                LockedServiceStateRepository::default_json()
                    .unwrap()
                    .load_snapshot()
                    // The worker can hold the state lock past this read's limit.
                    .is_ok_and(|state| state.jobs.contains_key("worker-click"))
            };
            // Generous limits: this checks the recorded result, not host speed.
            for _ in 0..2400 {
                if accepted() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            assert!(accepted(), "The owner must accept the click first");
            caller.abort();
            for _ in 0..2400 {
                if task_operations::lookup("task", "worker-click").unwrap()["operation"]["state"]
                    != "pending"
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            worker.shutdown().await;
            let services = LockedServiceStateRepository::default_json()
                .unwrap()
                .load_snapshot()
                .unwrap();
            assert!(
                services.jobs["worker-click"].terminal_outcome.is_some(),
                "The owner must finish the click"
            );
            // Shutdown drains the worker, so this read cannot race its write.
            assert_eq!(
                task_operations::lookup("task", "worker-click").unwrap()["operation"]["state"],
                "uncertain"
            );
        });
        assert_click_never_replays("worker-click");
    });
}

#[cfg(target_os = "linux")]
#[test]
fn managed_owner_records_the_outcome_when_the_caller_disconnects() {
    use crate::native::browser_session_host::execute_shared_managed_command;
    with_task_transport_fixture(|| {
        // This route answers retained tasks without a control-plane job.
        let command = dispatch_click_and_lose_client("managed-click");
        let handled =
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(execute_shared_managed_command(
                    Default::default(),
                    "capture-lane".into(),
                    command,
                ));
        // The fixture browser has no page connection, so the owner must refuse.
        assert!(
            !matches!(handled, Ok(None)),
            "The managed owner must answer"
        );
        assert_eq!(
            task_operations::lookup("task", "managed-click").unwrap()["operation"]["state"],
            "uncertain"
        );
        assert_click_never_replays("managed-click");
    });
}

#[cfg(target_os = "linux")]
#[test]
fn a_request_that_arrives_after_its_lost_reply_never_runs() {
    use crate::native::browser_task_operations::admit_on_receipt;
    with_task_transport_fixture(|| {
        let params =
            json!({"name":"browser_click","arguments":{"taskId":"task","selector":"#submit"}});
        let mut late = None;
        let error = task_operations::with_context(Some(&params), || {
            // The request leaves the client but the connection fails first.
            let error = task_operations::transport(
                json!({"action":"click","selector":"#submit"}),
                |command| {
                    late = Some(command);
                    Err("connection closed".into())
                },
            )
            .err()
            .unwrap();
            Ok(json!(error))
        })
        .unwrap();
        let mut late = late.unwrap();
        let request = late["id"].as_str().unwrap().to_owned();
        assert!(error.as_str().unwrap().contains(&request), "{error}");
        let read = || task_operations::lookup("task", &request).unwrap();
        assert_eq!(read()["operation"]["state"], "uncertain");
        let reply = admit_on_receipt(&mut late)
            .err()
            .expect("a late copy is a repeat");
        assert_eq!(reply["success"], false);
        assert_eq!(reply["taskOperation"]["existing"]["state"], "uncertain");
        assert_eq!(read()["operation"]["state"], "uncertain");
    });
}

#[cfg(target_os = "linux")]
#[test]
fn the_owner_records_a_click_on_arrival_and_runs_it_once() {
    use crate::native::browser_task_operations::admit_on_receipt;
    with_task_transport_fixture(|| {
        let params =
            json!({"name":"browser_click","arguments":{"taskId":"task","selector":"#submit"}});
        task_operations::with_context(Some(&params), || {
            transport_and_repeat_receipt();
            Ok(Value::Null)
        })
        .unwrap();
        fn transport_and_repeat_receipt() {
            let _ = task_operations::transport(
                json!({"action":"click","selector":"#submit"}),
                |command| {
                    let request = command["id"].as_str().unwrap().to_owned();
                    let absent = task_operations::lookup("task", &request);
                    assert!(absent.is_err(), "the client must not record it: {absent:?}");
                    let mut first = command.clone();
                    assert!(admit_on_receipt(&mut first).unwrap().is_some());
                    // Nothing has run yet, and it is already on record.
                    let pending = task_operations::lookup("task", &request).unwrap();
                    assert_eq!(pending["operation"]["state"], "pending");
                    let repeat = admit_on_receipt(&mut command.clone()).err().unwrap();
                    assert_eq!(repeat["taskOperation"]["existing"]["state"], "pending");
                    let mut changed = command.clone();
                    changed["selector"] = json!("#other");
                    let refused = admit_on_receipt(&mut changed).err().unwrap();
                    assert_eq!(refused["taskOperation"], "refused");
                    let mut wrong = command;
                    wrong["sessionId"] = json!("another");
                    let refused = admit_on_receipt(&mut wrong).err().unwrap();
                    assert_eq!(refused["taskOperation"], "refused");
                    Err("stop".into())
                },
            );
        }
    });
}

#[cfg(target_os = "linux")]
#[test]
fn takeover_or_policy_after_the_first_check_still_stops_the_click() {
    use crate::native::{
        browser_host_control, browser_host_policy,
        browser_session_store::BrowserSessionSqliteStore,
        browser_task_operations::admit_on_receipt,
    };
    with_task_transport_fixture(|| {
        let params =
            json!({"name":"browser_click","arguments":{"taskId":"task","selector":"#submit"}});
        let admitted = || {
            let mut command = None;
            task_operations::with_context(Some(&params), || {
                let _ = task_operations::transport(
                    json!({"action":"click","selector":"#submit"}),
                    |mut sent| {
                        admit_on_receipt(&mut sent).unwrap().expect("recorded");
                        command = Some(sent);
                        Err("stop".into())
                    },
                );
                Ok(Value::Null)
            })
            .unwrap();
            command.unwrap()
        };
        // These are the two checks the browser worker makes before input.
        let worker = |command: &Value| {
            let mut command = command.clone();
            browser_host_policy::prepare_dispatch(None, None, &mut command)?;
            browser_host_control::admit_command_at(None, None, &command, true, true).map(|_| ())
        };
        let click = admitted();
        assert_eq!(worker(&click), Ok(()));
        let mut store = BrowserSessionSqliteStore::default_sqlite().unwrap();
        store
            .mutate_session_state(|state| {
                state.host_bindings.insert(
                    "task".into(),
                    serde_json::from_value(json!({
                        "request":{"version":1,"hostId":"app","participantId":"task","sessionId":"app-task",
                            "placement":agent_browser_service_model::BrowserPlacement::Required {
                                desktop: agent_browser_service_model::BrowserDesktopBinding {
                                    desktop_id: "desktop".into(), generation: 1 } }},
                        "desktop":agent_browser_service_model::RemoteViewFixedDesktop {
                            desktop_id: "desktop".into(), generation: 1,
                            friendly_route_label: "Fixture".into() }
                    }))
                    .unwrap(),
                );
                state.host_policies.revision += 1;
                state.host_policies.task_overrides.insert(
                    "task".into(),
                    agent_browser_service_model::BrowserTaskPolicy {
                        denied_actions: ["click".to_string()].into(),
                        ..Default::default()
                    },
                );
                Ok(())
            })
            .unwrap();
        assert!(worker(&click).unwrap_err().contains("policy"));
        store
            .mutate_session_state(|state| {
                state.host_policies.task_overrides.clear();
                Ok(())
            })
            .unwrap();
        assert_eq!(worker(&click), Ok(()));
        browser_host_control::takeover_fixture("browser");
        assert!(worker(&click).unwrap_err().contains("control"));
    });
}

#[cfg(target_os = "linux")]
#[test]
fn page_outcome_releases_only_its_own_flight_and_activity_receipt() {
    use crate::native::{
        browser_host_control,
        browser_session_store::{
            task_store::{stored_json, RowEdit},
            BrowserSessionSqliteStore,
        },
        browser_task_operations::settle,
    };
    use agent_browser_service_model::BrowserIdleRetirementCustodyStore;
    with_task_transport_fixture(|| {
        let command = dispatch_click_and_lose_client("atomic-page");
        let mut store = BrowserSessionSqliteStore::default_sqlite().unwrap();
        let before = store.load_session_state().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        store
            .admit_browser_activity(&id, &before.browsers["browser"], &before)
            .unwrap();
        let reply =
            browser_host_control::guarded("browser", &command, || Ok(json!({"success":true})))
                .unwrap();
        store.acknowledge_browser_activity(&id).unwrap();
        let marked = || {
            json!(browser_host_control::read("browser").unwrap())["flights"]["atomic-page"]
                == "dispatched"
        };
        assert!(
            marked(),
            "worker must leave the in-flight mark until settlement"
        );
        let mut session = before.sessions["task"].clone();
        session.last_activity_at_ms += 1;
        let edits = [RowEdit {
            collection: "sessions",
            key: "task".into(),
            expected: Some(stored_json(&before.sessions["task"]).unwrap()),
            next: stored_json(&session).unwrap(),
        }];
        store.write_rows(|db| {
            db.execute_batch("CREATE TRIGGER fail_joint BEFORE UPDATE ON session_records WHEN NEW.collection='sessions' BEGIN SELECT RAISE(ABORT,'joint failure'); END;").map_err(|e|e.to_string())?;
            Ok(true)
        }).unwrap();
        assert!(settle(
            &mut store,
            &command,
            &reply,
            &edits,
            Some((&before, std::slice::from_ref(&id)))
        )
        .is_err());
        assert!(marked());
        assert!(store
            .browser_activity_records()
            .unwrap()
            .iter()
            .any(|record| record.id == id));
        store
            .write_rows(|db| {
                db.execute_batch("DROP TRIGGER fail_joint")
                    .map_err(|e| e.to_string())?;
                Ok(true)
            })
            .unwrap();
        assert!(settle(
            &mut store,
            &command,
            &reply,
            &edits,
            Some((&before, std::slice::from_ref(&id)))
        )
        .unwrap());
        assert!(!marked());
        assert!(!store
            .browser_activity_records()
            .unwrap()
            .iter()
            .any(|record| record.id == id));
        assert_eq!(
            store.load_session_state().unwrap().sessions["task"],
            session
        );
        assert_click_never_replays("atomic-page");
    });
}
