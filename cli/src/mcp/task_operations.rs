//! Read original task operations without starting a daemon or browser.
use super::{required_string_argument, JsonRpcError};
use crate::native::browser_session_store::{
    task_store::SharedSessionStore, BrowserSessionSqliteStore,
};
use agent_browser_service_model::BrowserTaskOperation;
use serde_json::{json, Value};

pub(super) fn investigation_summary(operation: &BrowserTaskOperation) -> Option<Value> {
    use crate::native::browser_task_operations::investigation::{exhausted, EVIDENCE_ISSUE};
    let issue = operation.evidence_references.get(EVIDENCE_ISSUE);
    (exhausted(operation) || issue.is_some()).then(|| json!({
        "status":if issue.is_some() {"awaiting_evidence"} else {"exhausted"},
        "label":"Outcome unknown","action":operation.action,"occurredAtMs":operation.created_at_ms,
        "evidenceIssue":issue,"polling":false,
        "nextAction":"Only a fresh instruction can start a new attempt. Reconcile this original to check new evidence."
    }))
}

/// A duplicate delivery of the same ID reads the journal. A requested
/// download retry is a fresh operation even while the first is unsettled.
pub(super) fn can_retry_download(operation: &BrowserTaskOperation) -> bool {
    operation.action == "download" && !operation.state.is_terminal()
}

fn download_warning(original: &BrowserTaskOperation, cause: &str) -> String {
    format!(
        "download_outcome_uncertain: {} Omit requestId or use a fresh one to retry. Original requestId={}; taskId={}; cause={cause}",
        agent_browser_service_model::DOWNLOAD_RETRY_WARNING, original.request_id, original.task_id
    )
}

pub(super) fn projection(operation: &BrowserTaskOperation) -> Value {
    let references = operation
        .evidence_references
        .iter()
        .filter(|(key, _)| {
            !matches!(
                key.as_str(),
                "nativeOwnerNoEffectProof"
                    | "nativeOwnerNoEffectSignature"
                    | "callerCommandFingerprint"
            )
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<std::collections::BTreeMap<_, _>>();
    let no_effect = operation.state
        == agent_browser_service_model::BrowserTaskOperationState::OwnerRefusedNoEffect;
    let mut receipt = json!({"requestId":operation.request_id,"taskId":operation.task_id,
        "profileId":operation.profile_id,"browserId":operation.browser_id,
        "tabId":operation.tab_id,"targetId":operation.target_id,
        "processPid":operation.process_pid,"controlEpoch":operation.control_epoch,
        "action":operation.action,"state":operation.state,
        "createdAtMs":operation.created_at_ms,"completedAtMs":operation.completed_at_ms,
        "evidenceReferences":references,"retryAllowed":false,
        "investigation":investigation_summary(operation),
        "effectStatus":if no_effect {"no_effect"} else if operation.state == agent_browser_service_model::BrowserTaskOperationState::OwnerAcknowledged {"acknowledged"} else {"uncertain"},
        "originalResponse":crate::native::browser_task_operations::original_no_effect_failure(operation).map(|error| json!({"success":false,"error":error})),
        "siteOutcome":"unverified"});
    if can_retry_download(operation) {
        receipt["retryAllowed"] = json!(true);
        receipt["warning"] = json!(agent_browser_service_model::DOWNLOAD_RETRY_WARNING);
        receipt["retryWithNewRequestId"] = json!(true);
    }
    receipt
}

pub(super) fn lookup(task_id: &str, request_id: &str) -> Result<Value, String> {
    let path = BrowserSessionSqliteStore::default_sqlite_path()?;
    let store = BrowserSessionSqliteStore::open_read_only(&path)?;
    let (snapshot, operation) = store.task_operation_snapshot(task_id, request_id)?;
    let state = snapshot.view();
    let operation = operation.ok_or("browser_task_operation_not_found")?;
    crate::native::browser_task_operations::validate_no_effect_outcome(&operation)?;
    if investigation_summary(&operation).is_some() {
        return Ok(json!({"schemaVersion":"agent-browser.task-operation.v1",
            "operation":projection(&operation),"currentContext":"not_requested",
            "liveObservation":"not_performed","nextAction":if can_retry_download(&operation) {"recover_or_retry_download"} else {"await_new_evidence_or_fresh_instruction"}}));
    }
    let owner_ended =
        crate::native::browser_task_operations::investigation::owner_ended(&operation)
            .unwrap_or(false);
    let current = state.sessions.get(task_id);
    let unchanged = current.is_some_and(|task| {
        task.browser_id == operation.browser_id
            && task.profile_id == operation.profile_id
            && task.current_tab_id.as_deref() == Some(&operation.tab_id)
    }) && state
        .browsers
        .get(&operation.browser_id)
        .is_some_and(|browser| {
            browser.pid == operation.process_pid
                && operation.process_identity.is_some()
                && store.original_browser_identity(state, browser) == operation.process_identity
        })
        && state
            .tabs
            .get(&operation.tab_id)
            .is_some_and(|tab| tab.target_id == operation.target_id)
        && crate::native::browser_host_control::read(&operation.browser_id)?.epoch
            == operation.control_epoch;
    Ok(
        json!({"schemaVersion":"agent-browser.task-operation.v1","operation":projection(&operation),
        "currentContext":if unchanged {"retained_matches"} else {"changed_or_missing"},
        "liveObservation":"not_performed","nextAction":if can_retry_download(&operation) {"recover_or_retry_download"} else if owner_ended {"reconcile_original_outcome"} else {"inspect_current_task_do_not_replay_original"}}),
    )
}

fn issue_request_id() -> Result<String, String> {
    SharedSessionStore::existing()?.with(|store| store.new_task_request_id())
}

pub(super) fn call(arguments: &Value, session: &str) -> Result<Value, JsonRpcError> {
    let task_id = required_string_argument(arguments, "taskId")?;
    let data = if arguments["params"]["operation"] == "new_request_id" {
        let store = BrowserSessionSqliteStore::open_read_only(
            &BrowserSessionSqliteStore::default_sqlite_path()
                .map_err(|e| JsonRpcError::invalid_params(&e))?,
        )
        .map_err(|e| JsonRpcError::invalid_params(&e))?;
        let request = store
            .new_task_request_id()
            .map_err(|e| JsonRpcError::invalid_params(&e))?;
        let window = store
            .request_retry_window_ms(task_id)
            .map_err(|e| JsonRpcError::invalid_params(&e))?;
        json!({"taskId":task_id,"requestId":request,"retryWindowMs":window})
    } else if arguments["params"]["operation"] == "migrate_request_ids" {
        let proof = required_string_argument(&arguments["params"], "requestId")?;
        BrowserSessionSqliteStore::default_sqlite()
            .and_then(|mut s| s.finish_request_id_migration(task_id, proof))
            .map_err(|e| JsonRpcError::invalid_params(&e))?
    } else if arguments["params"]["operation"] == "reconcile" {
        let request = required_string_argument(&arguments["params"], "requestId")?;
        crate::native::browser_task_operations::investigation::requested(task_id, request)
            .map_err(|error| JsonRpcError::invalid_params(&error))?;
        lookup(task_id, request).map_err(|error| JsonRpcError::invalid_params(&error))?
    } else if arguments["params"]["operation"] == "capacity" {
        let policy = arguments["params"]
            .get("policy")
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()
            .map_err(|_| {
                JsonRpcError::invalid_params("browser_task_operation_capacity_policy_invalid")
            })?;
        let scope = arguments["params"]["scope"].as_str().unwrap_or("task");
        BrowserSessionSqliteStore::default_sqlite()
            .and_then(|mut store| store.task_operation_capacity(task_id, scope, policy))
            .map_err(|error| JsonRpcError::invalid_params(&error))?
    } else {
        let request_id = required_string_argument(&arguments["params"], "requestId")?;
        lookup(task_id, request_id).map_err(|error| JsonRpcError::invalid_params(&error))?
    };
    Ok(super::tool_response_from_payload(
        "browser_command",
        session,
        json!({}),
        data,
        false,
    ))
}

#[derive(Clone)]
struct RequestContext {
    task_id: String,
    request_id: Option<String>,
}
thread_local! {
    static REQUEST_CONTEXT: std::cell::RefCell<Option<RequestContext>> = const { std::cell::RefCell::new(None) };
}
struct RestoreContext(Option<RequestContext>);
impl Drop for RestoreContext {
    fn drop(&mut self) {
        REQUEST_CONTEXT.with(|context| {
            context.replace(self.0.take());
        });
    }
}

/// Scoped synchronous dispatcher context only. Restoration also covers errors
/// and nested calls; no borrow or context guard crosses an async yield.
pub(super) fn with_context(
    params: Option<&Value>,
    run: impl FnOnce() -> Result<Value, JsonRpcError>,
) -> Result<Value, JsonRpcError> {
    let name = params
        .and_then(|value| value["name"].as_str())
        .unwrap_or_default();
    let arguments = params
        .map(|value| &value["arguments"])
        .unwrap_or(&Value::Null);
    let eligible = matches!(
        name,
        "browser_navigate"
            | "browser_click"
            | "browser_fill"
            | "browser_screenshot"
            | "browser_artifact"
    ) || name == "browser_command"
        && crate::native::browser_task_operations::eligible_action(
            arguments["action"].as_str().unwrap_or_default(),
        );
    let native = name == "browser_command"
        && crate::native::browser_task_operations::eligible_native(
            arguments["action"].as_str().unwrap_or_default(),
            &arguments["params"],
        );
    let eligible = eligible || native;
    let addressed = arguments["taskId"]
        .as_str()
        .is_some_and(|id| !id.trim().is_empty());
    if native && !addressed {
        return Err(JsonRpcError::invalid_params(
            "Native challenge observation/attempt requires taskId",
        ));
    }
    let next = if eligible && addressed {
        let request_id = match arguments.get("requestId") {
            None => None,
            Some(value) => Some(
                value
                    .as_str()
                    .filter(|id| crate::native::browser_task_operations::valid_request_id(id))
                    .ok_or_else(|| {
                        JsonRpcError::invalid_params(
                            "requestId must be an opaque 1-128 character identifier",
                        )
                    })?
                    .into(),
            ),
        };
        if native && request_id.is_none() {
            return Err(JsonRpcError::invalid_params(
                "Native challenge observation/attempt requires stable requestId",
            ));
        }
        arguments["taskId"]
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .map(|task_id| RequestContext {
                task_id: task_id.into(),
                request_id,
            })
    } else {
        None
    };
    let _restore = RestoreContext(REQUEST_CONTEXT.with(|context| context.replace(next)));
    run()
}

fn response_data(
    response: &mut crate::connection::Response,
    operation: &BrowserTaskOperation,
    replayed: bool,
) {
    let receipt = projection(operation);
    let mut data = match response.data.take() {
        Some(Value::Object(object)) => object,
        other => serde_json::Map::from_iter([("result".into(), other.unwrap_or(Value::Null))]),
    };
    data.insert("taskOperation".into(), receipt);
    data.insert("replayed".into(), json!(replayed));
    data.insert("dispatchAttempted".into(), json!(!replayed));
    response.data = Some(Value::Object(data));
}

/// Read a settled original before current-state admission. This path has no
/// transport/time/process effects and cannot make an unknown request runnable.
pub(super) fn settled_native_refusal(
    arguments: &Value,
) -> Result<Option<JsonRpcError>, JsonRpcError> {
    if arguments["action"] != "native_input" {
        return Ok(None);
    }
    let Some(request) = super::optional_string_argument(arguments, "requestId")? else {
        return Ok(None);
    };
    let task = required_string_argument(arguments, "taskId")?;
    let Some(original) = crate::native::browser_task_operations::exact_original(task, request)
        .map_err(|error| JsonRpcError::invalid_params(&error))?
    else {
        return Ok(None);
    };
    if original.state
        != agent_browser_service_model::BrowserTaskOperationState::OwnerRefusedNoEffect
    {
        return Ok(None);
    }
    crate::native::browser_task_operations::validate_no_effect_outcome(&original)
        .map_err(|error| JsonRpcError::invalid_params(&error))?;
    let mut command = Value::Object(
        super::optional_object_argument(arguments, "params")?
            .cloned()
            .unwrap_or_default(),
    );
    command["action"] = json!("native_input");
    command["id"] = json!(request);
    super::forward_native_request_context(arguments, &mut command)?;
    let tag = crate::native::browser_task_operations::native_caller_fingerprint(task, &command)
        .map_err(|error| JsonRpcError::invalid_params(&error))?;
    if original.evidence_references.get("callerCommandFingerprint") != Some(&tag) {
        return Err(JsonRpcError::invalid_params(
            "browser_task_operation_request_conflict: inspect the original request; no replay",
        ));
    }
    let response = existing_response(&original);
    Ok(Some(JsonRpcError {
        code: -32603,
        message: "Original browser operation refused",
        data: Some(json!({
            "message":response.error,"requestId":response.id,"operation":response.data,"originalReplay":true,"dispatchAttempted":false
        })),
    }))
}

fn existing_response(original: &BrowserTaskOperation) -> crate::connection::Response {
    let mut response = crate::connection::Response {
        success: original.state
            == agent_browser_service_model::BrowserTaskOperationState::OwnerAcknowledged,
        id: Some(original.request_id.clone()),
        error: (original.state
            != agent_browser_service_model::BrowserTaskOperationState::OwnerAcknowledged)
            .then(|| {
                crate::native::browser_task_operations::original_no_effect_failure(original)
                    .unwrap_or_else(|| {
                        if can_retry_download(original) {
                            download_warning(original, "original_request_readback")
                        } else {
                            "browser_task_operation_uncertain: inspect original; no retry".into()
                        }
                    })
            }),
        ..Default::default()
    };
    if let Some(error) =
        crate::native::browser_task_operations::original_no_effect_failure(original)
    {
        response.failure = Some(
            json!({"code":error.split(':').next().unwrap_or("browser_task_operation_owner_refused"),
            "effectState":"no_effect","originalRequestId":original.request_id,
            "recommendedAction":"fresh_observation_and_new_explicit_intent_without_replaying_original"}),
        );
    }
    response_data(&mut response, original, true);
    response
}

/// Return only reviewed static completion diagnostics. Store errors can contain
/// SQL, paths or private values; their details never enter the public envelope.
pub(super) fn completion_failure_cause(error: &str) -> &'static str {
    match error.split(':').next().unwrap_or_default() {
        "browser_native_original_observation_invalid" => {
            "browser_native_original_observation_invalid"
        }
        "browser_native_original_observation_expired" => {
            "browser_native_original_observation_expired"
        }
        "browser_native_login_producer_contract_unavailable" => {
            "browser_native_login_producer_contract_unavailable"
        }
        "browser_native_login_evidence_invalid" => "browser_native_login_evidence_invalid",
        "browser_native_image_observation_invalid" => "browser_native_image_observation_invalid",
        "browser_native_image_observation_expired" => "browser_native_image_observation_expired",
        "browser_native_image_round_invalid" => "browser_native_image_round_invalid",
        "browser_native_image_round_changed" => "browser_native_image_round_changed",
        "browser_native_image_round_missing" => "browser_native_image_round_missing",
        "browser_task_operation_original_missing" => "browser_task_operation_original_missing",
        "browser_task_operation_completion_conflict" => {
            "browser_task_operation_completion_conflict"
        }
        "browser_task_operation_clock_unavailable" => "browser_task_operation_clock_unavailable",
        "browser_session_publication_idle_retirement_fenced" => {
            "browser_session_publication_idle_retirement_fenced"
        }
        "browser_session_mutation_begin_failed"
        | "browser_session_mutation_commit_failed"
        | "browser_runtime_database_open_failed"
        | "browser_runtime_database_read_only_unavailable"
        | "browser_runtime_database_read_only_open_failed"
        | "browser_runtime_database_busy_timeout_failed"
        | "browser_runtime_database_pragma_failed"
        | "browser_runtime_database_schema_failed"
        | "browser_runtime_database_schema_read_failed"
        | "browser_runtime_document_serialize_failed"
        | "browser_runtime_document_save_failed"
        | "browser_runtime_document_read_failed"
        | "browser_runtime_document_invalid"
        | "browser_runtime_document_schema_unsupported"
        | "terminal_history_previous_read_failed"
        | "terminal_history_previous_invalid"
        | "terminal_history_archive_unavailable"
        | "terminal_history_archive_write_failed"
        | "terminal_history_document_invalid"
        | "terminal_history_document_serialize_failed" => "store_unavailable",
        _ => "unclassified",
    }
}

/// Only the locally declared image clock shape may accompany a static cause.
/// Never forward raw suffixes, arbitrary JSON fields or provider error content.
pub(super) fn completion_failure_clock(error: &str) -> Option<Value> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Clock {
        reason: String,
        observed_at_ms: u64,
        validation_now_ms: u64,
        age_ms: u64,
    }
    let encoded = error.strip_prefix("browser_native_image_observation_expired:")?;
    if encoded.len() > 512 {
        return None;
    }
    let clock: Clock = serde_json::from_str(encoded).ok()?;
    if clock.age_ms != clock.validation_now_ms.saturating_sub(clock.observed_at_ms) {
        return None;
    }
    let reason = match clock.reason.as_str() {
        "future_timestamp" if clock.validation_now_ms < clock.observed_at_ms => "future_timestamp",
        "age_exceeded"
            if clock.validation_now_ms >= clock.observed_at_ms
                && clock.age_ms > crate::native::browser_native_image::MAX_AGE_MS =>
        {
            "age_exceeded"
        }
        _ => return None,
    };
    Some(
        json!({"reason":reason,"observedAtMs":clock.observed_at_ms,"validationNowMs":clock.validation_now_ms,"ageMs":clock.age_ms}),
    )
}

/// Static transport cause only: raw socket errors can contain private endpoints.
fn transport_failure_cause(error: &str) -> &'static str {
    let error = error.to_ascii_lowercase();
    if error.contains("transport closed") || error.contains("connection closed") {
        "transport_closed"
    } else if error.contains("timed out") || error.contains("timeout") {
        "transport_timeout"
    } else if error.contains("connection refused") {
        "transport_connection_refused"
    } else if error.contains("connection reset") || error.contains("broken pipe") {
        "transport_connection_lost"
    } else if error.contains("workflow_transport_start_failed") {
        "transport_start_failed"
    } else {
        "transport_failure_unclassified"
    }
}

/// The marker is durable before this closure can ensure a transport or send.
pub(super) fn transport(
    command: Value,
    run: impl FnOnce(Value) -> Result<crate::connection::Response, String>,
) -> Result<crate::connection::Response, String> {
    let (mut result, samples) = transport_with_latency(command, run);
    if let Ok(response) = &mut result {
        crate::connection::latency::append_response(&mut response.data, samples);
    }
    result
}

pub(super) fn transport_with_latency(
    mut command: Value,
    run: impl FnOnce(Value) -> Result<crate::connection::Response, String>,
) -> (Result<crate::connection::Response, String>, Vec<Value>) {
    // These are adapter-owned admission evidence, never caller authority.
    if let Some(fields) = command.as_object_mut() {
        fields.remove("_nativeOwnerAdmittedServiceTime");
        fields.remove("_nativeOwnerAdmittedAtMs");
    }
    let mut samples = Vec::new();
    let result = (|| {
        use crate::native::browser_task_operations::{self as operations, Admission};
        let context = REQUEST_CONTEXT.with(|context| context.borrow().clone());
        let Some(context) = context.filter(|_| recorded(&command)) else {
            if command["action"] == "native_input" && command.get("ownerTimeoutMs").is_some() {
                command["_nativeOwnerAdmittedServiceTime"] =
                    serde_json::to_value(crate::connection::stable_time::native_now()?)
                        .map_err(|_| "browser_native_time_evidence_invalid")?;
            }
            return run(command);
        };
        let supplied_request = context.request_id.is_some();
        command["id"] = json!(match context.request_id {
            Some(id) => id,
            None => issue_request_id()?,
        });
        if command["action"] == "native_input"
            && operations::eligible_native("native_input", &command)
        {
            // Historical failed originals are read before any current routing or
            // process probe. Only our normalized actual caller args mint the tag.
            let request = command["id"]
                .as_str()
                .ok_or("browser_task_operation_request_id_invalid")?;
            let original = operations::exact_original(&context.task_id, request)?;
            if original.as_ref().is_none_or(|row| {
                row.evidence_references
                    .contains_key("callerCommandFingerprint")
            }) {
                let tag = operations::native_caller_fingerprint(&context.task_id, &command)?;
                if let Some(row) = original.as_ref().filter(|row| row.state == agent_browser_service_model::BrowserTaskOperationState::OwnerRefusedNoEffect) {
                    operations::validate_no_effect_outcome(row)?;
                    if row.evidence_references.get("callerCommandFingerprint") != Some(&tag) {
                        return Err("browser_task_operation_request_conflict: inspect the original request; no replay".into());
                    }
                    return Ok(existing_response(row));
                }
                command["_taskOperationCallerFingerprint"] = json!(tag);
            }
        }
        let routing = crate::connection::latency::PhaseCapture::start("routing");
        let addressed = super::workflow::address_task_command_with_latency(
            &mut command,
            &context.task_id,
            &mut samples,
        );
        crate::connection::latency::finish(
            routing,
            "task identity to transport lane join",
            &mut samples,
        );
        if let Err(error) = addressed {
            // A closed task still knows its retired requests. Return the
            // original retention diagnosis when the transport lane is gone.
            if supplied_request && error.starts_with("browser_task_not_found:") {
                let retired = command["id"]
                    .as_str()
                    .and_then(|id| operations::exact_original(&context.task_id, id).err());
                if let Some(diagnosis) =
                    retired.filter(|message| message.starts_with("browser_task_operation_expired:"))
                {
                    return Err(diagnosis);
                }
            }
            return Err(error);
        }
        if !operations::eligible_native(command["action"].as_str().unwrap_or_default(), &command) {
            // Only a caller's own request ID can already be known. Its original
            // answers without a host; the host checks again on arrival.
            if supplied_request {
                if let Some(original) = operations::supplied_original(&context.task_id, &command)? {
                    return Ok(existing_response(&original));
                }
            }
            return run_recorded_by_owner(&context.task_id, command, run, &mut samples);
        }
        let admitted = operations::begin_native(&context.task_id, &mut command)?;
        match admitted {
            Admission::Existing(original) => Ok(existing_response(&original)),
            Admission::Dispatch(original) => match run(command) {
                Ok(response) => finish_response(&original, response, &mut samples),
                Err(error) => {
                    let _ = operations::finish(&original, None);
                    Err(lost_reply(&original, &error))
                }
            },
        }
    })();
    (result, samples)
}

/// Settle the original from the reply it produced.
fn finish_response(
    original: &BrowserTaskOperation,
    mut response: crate::connection::Response,
    samples: &mut Vec<Value>,
) -> Result<crate::connection::Response, String> {
    let persistence = crate::connection::latency::PhaseCapture::start("persistence");
    let completed = crate::native::browser_task_operations::finish(original, Some(&response));
    crate::connection::latency::finish(
        persistence,
        "task operation completion store transaction",
        samples,
    );
    let completed = completed.map_err(|error| {
        let cause = completion_failure_cause(&error);
        if original.action == "download" {
            return download_warning(original, cause);
        }
        let clock = completion_failure_clock(&error)
            .map(|value| format!(";observationClock={value}"))
            .unwrap_or_default();
        format!("browser_task_operation_completion_unavailable:{}:inspect original; no retry;cause={cause}{clock}", original.request_id)
    })?;
    response_data(&mut response, &completed, false);
    Ok(response)
}

fn lost_reply(original: &BrowserTaskOperation, error: &str) -> String {
    if original.action == "download" {
        return download_warning(original, transport_failure_cause(error));
    }
    uncertain(&original.request_id, &original.task_id, error)
}

fn uncertain(request_id: &str, task_id: &str, error: &str) -> String {
    format!(
        "browser_task_operation_uncertain:{request_id}:inspect original; no retry;cause={}; taskId={task_id}; use browser_command task_operation with original requestId, then browser_reconnect status on the same task through an initialized or fresh facade",
        transport_failure_cause(error)
    )
}

/// Send one page action. The runtime host records it on arrival and settles it
/// before replying, so a delivered reply needs no read or write here.
fn run_recorded_by_owner(
    task_id: &str,
    command: Value,
    run: impl FnOnce(Value) -> Result<crate::connection::Response, String>,
    samples: &mut Vec<Value>,
) -> Result<crate::connection::Response, String> {
    use crate::native::browser_task_operations::{self as operations, Admission, OwnerReceipt};
    let mut sent = command.clone();
    operations::request_owner_admission(&mut sent, task_id);
    let mut response = match run(sent) {
        Ok(response) => response,
        Err(error) => {
            // The request may still arrive. Recording it here as uncertain makes
            // a late arrival a repeat, so the action cannot run after this.
            let mut command = command;
            let request = command["id"].as_str().unwrap_or_default().to_owned();
            return Err(match operations::begin(task_id, &mut command) {
                Ok(Admission::Dispatch(original) | Admission::Existing(original)) => {
                    if original.state
                        == agent_browser_service_model::BrowserTaskOperationState::Pending
                    {
                        let _ = operations::finish(&original, None);
                    }
                    lost_reply(&original, &error)
                }
                Err(_) => uncertain(&request, task_id, &error),
            });
        }
    };
    let receipt = response
        .task_operation
        .take()
        .map(serde_json::from_value::<OwnerReceipt>)
        .transpose()
        .map_err(|_| "browser_task_operation_receipt_invalid: inspect original; no retry")?;
    match receipt {
        Some(OwnerReceipt::Refused) => Err(response
            .error
            .unwrap_or_else(|| "browser_task_operation_admission_failed".into())),
        Some(OwnerReceipt::Existing(original)) => Ok(existing_response(&original)),
        Some(OwnerReceipt::Recorded(original))
            if original.state
                != agent_browser_service_model::BrowserTaskOperationState::Pending =>
        {
            response_data(&mut response, &original, false);
            Ok(response)
        }
        Some(OwnerReceipt::Recorded(original)) => finish_response(&original, response, samples),
        None => {
            let request = command["id"].as_str().unwrap_or_default();
            match operations::exact_original(task_id, request)? {
                Some(original) => finish_response(&original, response, samples),
                // An older host refuses the marker before it records or acts.
                None if !response.success => Ok(response),
                None => Err(
                    "browser_task_operation_original_missing: inspect the current page; no retry"
                        .into(),
                ),
            }
        }
    }
}

pub(super) fn send(mut command: Value, route: &str) -> Result<crate::connection::Response, String> {
    let task_id = REQUEST_CONTEXT
        .with(|context| {
            context
                .borrow()
                .as_ref()
                .map(|context| context.task_id.clone())
        })
        .or_else(|| route.starts_with("session:").then(|| route.to_owned()));
    let addressed = task_id.is_some();
    if let Some(task_id) = task_id.filter(|_| !recorded(&command)) {
        super::workflow::address_task_command(&mut command, &task_id)?;
    }
    transport(command, |command| {
        // A recorded action is addressed once, where it gets its identity.
        let lane = if addressed {
            command["sessionName"]
                .as_str()
                .ok_or("browser_task_transport_lane_missing")?
                .to_owned()
        } else {
            route.into()
        };
        crate::connection::send_addressed_page_command(command, &lane, || {
            super::workflow::ensure_transport(&lane, &mut Vec::new())
        })
    })
}

/// Whether `transport` will record this command under the current task.
fn recorded(command: &Value) -> bool {
    use crate::native::browser_task_operations as operations;
    let action = command["action"].as_str().unwrap_or_default();
    REQUEST_CONTEXT.with(|context| context.borrow().is_some())
        && (operations::eligible_action(action) || operations::eligible_native(action, command))
}
