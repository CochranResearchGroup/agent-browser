//! The native MCP entry point for a supervisor-admitted browser session.
use std::ffi::OsStr;
use std::io::{self, BufRead, Read, Write};

use crate::sanitizer::{supervised_reference as reference, supervised_snapshot as snapshot};
use serde_json::{json, Value};

const FRAME_LIMIT: u64 = 65_536;
const EVALUATION_LIMIT: usize = 4096;
const SELECTOR_PATTERN: &str = "^@e[0-9]{1,20}$";
const RETAINED_PATTERN: &str = "^[0-9a-f]{32}$";
const DELEGATION_PATTERN: &str = "^[0-9a-f]{32}$";
type ToolSpec = (&'static str, &'static [&'static str], Option<&'static str>);
const TOOLS: &[ToolSpec] = &[
    ("browser_snapshot", &["snapshot"], None),
    ("browser_screenshot", &["screenshot"], None),
    ("browser_get_title", &["get", "title"], None),
    ("browser_get_url", &["get", "url"], None),
    ("browser_get_text", &["get", "text"], Some("selector")),
    ("browser_get_html", &["get", "html"], Some("selector")),
    ("browser_get_value", &["get", "value"], Some("selector")),
    ("browser_is_visible", &["is", "visible"], Some("selector")),
    ("browser_click", &["click"], Some("selector")),
    ("sanitizer_status", &["sanitizer", "status"], None),
    (
        "browser_read_retained",
        &["retained", "read"],
        Some("recordId"),
    ),
];

#[derive(Clone, Copy)]
enum Connection<'a> {
    Admitted(&'a OsStr),
    Managed(Option<&'a OsStr>),
}

pub(crate) fn run_supervised_stdio(socket: &OsStr) -> i32 {
    run_stdio(Connection::Admitted(socket))
}

pub(crate) fn run_managed_stdio(socket: Option<&OsStr>) -> i32 {
    run_stdio(Connection::Managed(socket))
}

fn run_stdio(connection: Connection<'_>) -> i32 {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut frame = Vec::new();
    loop {
        frame.clear();
        match (&mut input).take(FRAME_LIMIT).read_until(b'\n', &mut frame) {
            Ok(0) => return 0,
            Ok(_) if frame.ends_with(b"\n") => (),
            _ => break,
        }
        let reply = match serde_json::from_slice::<Value>(&frame) {
            Ok(message) => dispatch(connection, &message),
            Err(_) => Some(super::jsonrpc_error(
                Value::Null,
                -32700,
                "Parse error",
                None,
            )),
        };
        if let Some(reply) = reply {
            if writeln!(output, "{reply}")
                .and_then(|_| output.flush())
                .is_err()
            {
                break;
            }
        }
    }
    eprintln!("Supervised MCP transport unavailable.");
    1
}

fn dispatch(connection: Connection<'_>, message: &Value) -> Option<Value> {
    let id = message.get("id")?;
    if message["jsonrpc"] != "2.0" || !(id.is_string() || id.is_i64() || id.is_u64()) {
        return Some(super::jsonrpc_error(
            Value::Null,
            -32600,
            "Invalid Request",
            None,
        ));
    }
    let result = match message["method"].as_str() {
        Some("initialize") => {
            let mut result = super::initialize_result(message.get("params"));
            result["instructions"] = json!(match connection {
                Connection::Admitted(_) => "The supervisor has already selected the browser. Use browser_snapshot to obtain fresh selectors for element actions.",
                Connection::Managed(_) => "Use browser_open for the enrolled disposable task. Address browser_continue, observations, actions and browser_close with its returned taskId. Use browser_snapshot to obtain fresh selectors for element actions.",
            });
            result
        }
        Some("ping") => json!({}),
        Some("tools/list") => json!({"tools": match connection {
            Connection::Admitted(_) => tool_catalog(),
            Connection::Managed(_) => managed_catalog(),
        }}),
        Some("tools/call") => call(connection, &message["params"]),
        Some("resources/list") => json!({"resources": []}),
        Some("resources/templates/list") => json!({"resourceTemplates": []}),
        Some("prompts/list") => json!({"prompts": []}),
        _ => {
            return Some(super::jsonrpc_error(
                id.clone(),
                -32601,
                "Method not found",
                None,
            ))
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn tool_catalog() -> Vec<Value> {
    let mut tools: Vec<_> = TOOLS
        .iter()
        .map(|(name, _, parameter)| {
            let (properties, required) = match parameter {
                Some("recordId") => (
                    json!({"recordId": {"type": "string", "pattern": RETAINED_PATTERN}}),
                    vec!["recordId"],
                ),
                Some(key) => (
                    json!({(*key): {"type": "string", "pattern": SELECTOR_PATTERN}}),
                    vec![*key],
                ),
                None if *name == "sanitizer_status" => (
                    json!({"delegationId": {
                        "type": "string",
                        "pattern": DELEGATION_PATTERN,
                        "description": "Single-use grant from the trusted operator host. Omit for self-status.",
                    }}),
                    vec![],
                ),
                None => (json!({}), vec![]),
            };
            json!({"name": name, "inputSchema": {
                "type": "object", "properties": properties, "required": required,
                "additionalProperties": false,
            }})
        })
        .collect();
    tools.push(json!({
        "name": "browser_command",
        "description": "Evaluate JavaScript when Sanitizer integration is disabled for this task.",
        "inputSchema": {"type": "object", "additionalProperties": false,
            "properties": {
                "action": {"const": "evaluate"},
                "params": {"type": "object", "additionalProperties": false,
                    "properties": {"script": {
                        "type": "string", "minLength": 1, "maxLength": EVALUATION_LIMIT,
                    }},
                    "required": ["script"],
                },
            },
            "required": ["action", "params"],
        },
    }));
    tools
}

fn managed_catalog() -> Vec<Value> {
    let mut tools = super::workflow::tools()
        .into_iter()
        .filter(|tool| {
            matches!(
                tool["name"].as_str(),
                Some("browser_open" | "browser_continue" | "browser_close")
            )
        })
        .collect::<Vec<_>>();
    for tool in &mut tools {
        if tool["name"] == "browser_open" {
            tool["description"] = json!("Open the enrolled disposable automation task. Reuse its exact Open arguments for readback. Use the returned taskId in subsequent calls.");
            tool["inputSchema"] = json!({"type": "object", "additionalProperties": false,
                "properties": {
                    "profileMode":{"const":"disposable"},
                    "mode":{"const":"automation"},
                    "taskKey":{"type":"string"},
                    "requestId":{"type":"string"},
                    "url":{"type":"string"},
                    "serviceName":{"type":"string"},
                    "agentName":{"type":"string"},
                    "taskName":{"type":"string"}
                },
                "required":["profileMode","taskKey","url","serviceName","agentName","taskName"]
            });
        } else if tool["name"] == "browser_close" {
            tool["inputSchema"]["properties"] = json!({
                "taskId":{"type":"string","minLength":1},
                "scope":{"const":"task"},
            });
        }
    }
    let mut page_tools = tool_catalog();
    for tool in &mut page_tools {
        tool["inputSchema"]["properties"]["taskId"] = json!({"type": "string", "minLength": 1});
        if let Some(required) = tool["inputSchema"]["required"].as_array_mut() {
            required.push(json!("taskId"));
        }
        if tool["name"] == "sanitizer_status" {
            tool["inputSchema"]["properties"] =
                json!({"taskId": {"type": "string", "minLength": 1}});
        }
    }
    tools.extend(page_tools);
    tools
}

fn managed_request(socket: &OsStr, name: &str, params: &Value) -> Option<Value> {
    let params = params.as_object()?;
    if params.len() != 2 {
        return None;
    }
    let arguments = params.get("arguments")?.as_object()?;
    if name == "browser_command" {
        if arguments.len() != 3 {
            return None;
        }
        arguments.get("taskId")?.as_str()?;
        evaluation_script(arguments)?;
    }
    let request = serde_json::to_string(arguments).ok()?;
    let reply =
        crate::sanitizer::supervised_request(socket, &["lifecycle", "mcp", name, &request])?;
    let result = reply.get("result")?;
    if matches!(name, "browser_open" | "browser_continue" | "browser_close") {
        return result.as_object().map(|_| result.clone());
    }
    project_result(
        name,
        result,
        arguments.get("selector").and_then(Value::as_str),
    )
}

fn request(socket: &OsStr, name: &str, params: &Value) -> Option<Value> {
    let params = params.as_object()?;
    if params
        .keys()
        .any(|key| !matches!(key.as_str(), "name" | "arguments"))
    {
        return None;
    }
    if name == "browser_command" {
        let arguments = params.get("arguments")?.as_object()?;
        if arguments.len() != 2 {
            return None;
        }
        let script = evaluation_script(arguments)?;
        // The gateway rechecks effective policy at execution and delivery.
        let reply = crate::sanitizer::supervised_request(socket, &["eval", script])?;
        return project_result(name, reply.get("result")?, None);
    }
    let (_, prefix, parameter) = TOOLS.iter().find(|(tool, _, _)| *tool == name)?;
    let arguments = params.get("arguments").map(Value::as_object);
    let mut argv = prefix.to_vec();
    match (parameter, arguments) {
        (None, None) => (),
        (None, Some(Some(arguments))) if arguments.is_empty() => (),
        (None, Some(Some(arguments))) if name == "sanitizer_status" && arguments.len() == 1 => {
            let grant = arguments.get("delegationId")?.as_str()?;
            if grant.len() != 32
                || !grant
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            {
                return None;
            }
            argv.extend(["--delegation-id", grant]);
        }
        (Some(key), Some(Some(arguments))) if arguments.len() == 1 => {
            let value = arguments.get(*key)?.as_str()?;
            if *key == "recordId" {
                if !crate::sanitizer::retained_id(value) {
                    return None;
                }
            } else {
                reference(value)?;
            }
            argv.push(value);
        }
        _ => return None,
    }
    let reply = crate::sanitizer::supervised_request(socket, &argv)?;
    project_result(
        name,
        reply.get("result")?,
        parameter.and_then(|_| argv.last().copied()),
    )
}

fn evaluation_script(arguments: &serde_json::Map<String, Value>) -> Option<&str> {
    if arguments.get("action")?.as_str()? != "evaluate" {
        return None;
    }
    let params = arguments.get("params")?.as_object()?;
    if params.len() != 1 {
        return None;
    }
    let script = params.get("script")?.as_str()?;
    (!script.is_empty() && script.len() <= EVALUATION_LIMIT).then_some(script)
}

/// Project the existing managed page reply into the normal CLI data object.
pub(crate) fn managed_cli_data(argv: &[&str], result: Value) -> Option<Value> {
    let (tool, selector) = match argv {
        ["snapshot"] => ("browser_snapshot", None),
        ["screenshot"] => ("browser_screenshot", None),
        ["get", "title"] => ("browser_get_title", None),
        ["get", "url"] => ("browser_get_url", None),
        ["get", "text", selector] => ("browser_get_text", Some(*selector)),
        ["get", "html", selector] => ("browser_get_html", Some(*selector)),
        ["get", "value", selector] => ("browser_get_value", Some(*selector)),
        ["is", "visible", selector] => ("browser_is_visible", Some(*selector)),
        ["click", selector] => ("browser_click", Some(*selector)),
        ["eval", _] => return Some(json!({"result": result})),
        _ => return Some(result),
    };
    project_result(tool, &result, selector)
}

fn project_result(name: &str, result: &Value, selector: Option<&str>) -> Option<Value> {
    match name {
        "browser_snapshot" => snapshot(result),
        "browser_command" => Some(json!({"result": result})),
        "browser_get_title" => Some(json!({"title": result.as_str()?})),
        "browser_get_url" => Some(json!({"url": result.as_str()?})),
        "browser_get_text" => Some(json!({"text": result.as_str()?})),
        "browser_get_html" => Some(json!({"html": result.as_str()?})),
        "browser_get_value" => Some(json!({"value": result.as_str()?})),
        "browser_is_visible" => Some(json!({"visible": result.as_bool()?})),
        "browser_click" if result["clicked"] == true => Some(json!({"clicked": selector?})),
        // Protected screenshots are an inline pair. No filesystem path is issued.
        "browser_screenshot" if result["jpeg"].is_string() => Some(result.clone()),
        "sanitizer_status" | "browser_read_retained" if result.is_object() => Some(result.clone()),
        _ => None,
    }
}

fn call(connection: Connection<'_>, params: &Value) -> Value {
    let name = params["name"].as_str().unwrap_or_default();
    let data = match connection {
        Connection::Admitted(socket) => request(socket, name, params),
        Connection::Managed(Some(socket)) => managed_request(socket, name, params),
        Connection::Managed(None) => None,
    };
    let is_error = data.is_none();
    let mut reply = json!({"tool": name, "success": !is_error, "data": data, "error": null});
    if matches!(connection, Connection::Managed(_)) {
        reply["session"] = json!("supervised");
        reply["trace"] = json!({});
    }
    if is_error && name == "browser_read_retained" {
        reply["error"] = json!(crate::sanitizer::RETAINED_RECOVERY);
        reply["code"] = json!(crate::sanitizer::RETAINED_WITHHELD);
        reply["failure"] = json!({"code": crate::sanitizer::RETAINED_WITHHELD});
    } else if is_error {
        reply["error"] = json!("Sanitizer withheld this request. Check the supervised session.");
        reply["code"] = json!("sanitizer_withheld");
        reply["failure"] = json!({"code": "sanitizer_withheld"});
    }
    json!({
        "content": [{"type": "text", "text": reply.to_string()}],
        "isError": is_error,
        "structuredContent": reply,
    })
}
