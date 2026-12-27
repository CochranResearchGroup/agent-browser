use super::*;

#[test]
fn public_refusal_keeps_recovery_and_occurrence_id() {
    // The journal dispatcher binds its sink once per process. Other MCP tests
    // may already have initialized it under a different temporary home.
    const CHILD: &str = "AGENT_BROWSER_TEST_PUBLIC_REFUSAL_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let test = "mcp::refusal_tests::public_refusal_keeps_recovery_and_occurrence_id";
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && stdout.contains("1 passed"),
            "{stdout} {}",
            String::from_utf8_lossy(&child.stderr)
        );
        return;
    }
    let root = std::env::temp_dir().join(format!("public-refusal-{}", uuid::Uuid::new_v4()));
    let guard = crate::test_utils::EnvGuard::new(&["HOME", "AGENT_BROWSER_HOME"]);
    guard.set("HOME", root.to_str().unwrap());
    guard.set("AGENT_BROWSER_HOME", root.to_str().unwrap());
    let task = format!("session:{}", "opaque".repeat(60));
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"browser_fill","arguments":{"taskId":task,
            "requestId":"original","selector":"#field","value":"PRIVATE-MUST-NOT-LOG"}}});
    let response = handle_jsonrpc_line(&request.to_string(), "unused").unwrap();
    let data = &response["error"]["data"];
    assert!(
        data["failure"]["executableNextAction"].is_object(),
        "{response}"
    );
    assert!(data["failure"]["occurrenceId"].is_string(), "{response}");
    assert!(data["failure"]["effectState"].is_string());
    let occurrence = data["failure"]["occurrenceId"].as_str().unwrap();
    let lookup = json!({"jsonrpc":"2.0","id":2,"method":"tools/call",
        "params":{"name":"browser_command","arguments":{"taskId":task,
            "action":"failure_log","params":{"occurrenceId":occurrence}}}});
    let readback = handle_jsonrpc_line(&lookup.to_string(), "unused").unwrap();
    let payload: Value =
        serde_json::from_str(readback["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        payload["data"]["records"][0]["occurrenceId"], occurrence,
        "{readback}"
    );
    assert!(!readback.to_string().contains("PRIVATE-MUST-NOT-LOG"));
    drop(guard);
    let _ = std::fs::remove_dir_all(root);
}
