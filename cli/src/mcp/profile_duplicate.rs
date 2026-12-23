//! Owner profile operations reuse the managed owner transport without acquiring a task.
use super::{optional_object_argument, required_string_argument, JsonRpcError};
use serde_json::{json, Value};

fn owner_command(arguments: &Value) -> Result<Value, JsonRpcError> {
    let mut command = Value::Object(
        optional_object_argument(arguments, "params")?
            .cloned()
            .unwrap_or_default(),
    );
    if command["choice"] != "inspect" {
        required_string_argument(&command, "operationId")?;
    }
    if let Some(task_id) = arguments["taskId"].as_str() {
        let session = super::workflow::address_task_command(&mut command, task_id)
            .map_err(|error| JsonRpcError::invalid_params(&error))?;
        let source = command["profileId"]
            .as_str()
            .ok_or_else(|| JsonRpcError::invalid_params("profile_duplicate_task_profile_missing"))?
            .to_string();
        if command
            .get("sourceProfileId")
            .is_some_and(|value| value.as_str() != Some(source.as_str()))
        {
            return Err(JsonRpcError::invalid_params(
                "profile_duplicate_task_profile_conflict",
            ));
        }
        command["sourceProfileId"] = json!(source);
        command["sessionName"] = json!(session);
    }
    // A completed copy is disposed by its retained operation, without reopening
    // either browser. The owner resolves and validates its immutable lineage.
    if command["choice"] != "dispose_copy" || command.get("sourceProfileId").is_some() {
        required_string_argument(&command, "sourceProfileId")?;
    }
    command["action"] = json!("browser_session_profile_duplicate");
    command["id"] = json!(uuid::Uuid::new_v4().to_string());
    Ok(command)
}

pub(super) fn call(arguments: &Value, transport: &str) -> Result<Value, JsonRpcError> {
    let command = owner_command(arguments)?;
    let data = super::workflow::execute(command, transport)?;
    Ok(super::tool_response_from_payload(
        "browser_command",
        transport,
        json!({}),
        data,
        false,
    ))
}

pub(super) fn failure_message(failure: Option<&Value>) -> &'static str {
    let Some(f) = failure.filter(|f| f["code"] == "profile_duplicate_build_unavailable") else {
        return "Browser operation failed";
    };
    match f["buildCheck"]["image"].as_str() {
        Some("source_loaded") => "Could not verify the running source executable. Inspect the original duplication operation.",
        Some("destination_loaded") => "Could not verify the running copy executable. Inspect the original duplication operation.",
        Some("relaunch") => "Could not verify the relaunch executable. Inspect the original duplication operation.",
        _ => "Could not verify the configured executable. Inspect the original duplication operation.",
    }
}

fn cli_error(error: JsonRpcError) -> String {
    if let Some(f) = error
        .data
        .as_ref()
        .and_then(|data| data.get("failure"))
        .filter(|f| f["code"] == "profile_duplicate_build_unavailable")
    {
        let check = &f["buildCheck"];
        return format!(
            "profile_duplicate_build_unavailable: {} {}",
            error.message,
            json!({
                "operationId":f["operationId"],"effectState":f["effectState"],
                "image":check["image"],"step":check["step"],"reason":check["reason"],
                "osCode":check["osCode"],"configuredDigest":check["configuredDigest"],
                "imageDigest":check["imageDigest"],"nextAction":f["executableNextAction"]["arguments"]
            })
        );
    }
    error.message.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_duplicate_build_failure_preserves_cli_and_rpc_evidence() {
        let f = json!({"code":"profile_duplicate_build_unavailable","operationId":"op-42","buildCheck":{"image":"source_loaded","reason":"permission_denied","step":"open"}});
        let message = failure_message(Some(&f));
        assert!(message.contains("running source"));
        let cli = cli_error(JsonRpcError {
            code: -32603,
            message,
            data: Some(json!({"message":"private","failure":f})),
        });
        assert!(
            cli.contains("op-42") && cli.contains("permission_denied") && !cli.contains("private")
        );
        assert_eq!(failure_message(None), "Browser operation failed");
    }

    #[test]
    fn copy_disposal_adapter_addresses_original_operation_without_open_task() {
        let command = owner_command(&json!({"params":{
            "choice":"dispose_copy","operationId":"completed-copy","ownerConfirmed":true
        }}))
        .unwrap();
        assert_eq!(command["action"], "browser_session_profile_duplicate");
        assert_eq!(command["operationId"], "completed-copy");
        assert_eq!(command["ownerConfirmed"], true);
        for field in ["sourceProfileId", "profileId", "sessionName", "browserId"] {
            assert!(
                command.get(field).is_none(),
                "Unexpected task binding: {field}"
            );
        }
        assert!(owner_command(&json!({"params":{"choice":"dispose_copy"}})).is_err());
        assert!(owner_command(&json!({"params":{
            "choice":"prepare","operationId":"new-copy"
        }}))
        .is_err());
    }

    #[test]
    fn copy_disposal_metadata_keeps_existing_owner_and_reserved_context() {
        let schema = super::super::catalog::browser_argument_schema("profile_duplicate").unwrap();
        assert!(schema["properties"]["choice"]["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("dispose_copy")));
        for field in [
            "destinationProfileId",
            "path",
            "actor",
            "requestPrincipalSource",
        ] {
            assert!(schema["properties"].get(field).is_none());
            let mut request = json!({"action":"profile_duplicate","params":{
                "choice":"dispose_copy","operationId":"completed-copy","ownerConfirmed":true
            }});
            request["params"][field] = json!("untrusted");
            assert!(super::super::validate_browser_command_action(&request).is_err());
        }
    }
}

pub(super) fn cli(args: &[String]) -> Result<Value, String> {
    if args.len() != 3 {
        return Err("Usage: agent-browser --json mcp profile-duplicate '<JSON request>'".into());
    }
    let request: Value =
        serde_json::from_str(&args[2]).map_err(|_| "profile_duplicate_request_invalid")?;
    let response = call(&json!({"params":request}), "default").map_err(cli_error)?;
    serde_json::from_str(
        response["content"][0]["text"]
            .as_str()
            .ok_or("profile_duplicate_response_invalid")?,
    )
    .map_err(|_| "profile_duplicate_response_invalid".into())
}
