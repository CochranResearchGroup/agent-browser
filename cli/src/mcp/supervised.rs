//! The native MCP entry point for a supervisor-admitted browser session.
use std::ffi::OsStr;
use std::io::{self, BufRead, Read, Write};

use serde_json::{json, Map, Value};

const FRAME_LIMIT: u64 = 65_536;
const SELECTOR_PATTERN: &str = "^@e[0-9]{1,20}$";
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
];

pub(crate) fn run_supervised_stdio(socket: &OsStr) -> i32 {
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
            Ok(message) => dispatch(socket, &message),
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

fn dispatch(socket: &OsStr, message: &Value) -> Option<Value> {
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
            result["instructions"] = json!("The supervisor has already selected the browser. Use browser_snapshot to obtain fresh selectors for element actions.");
            result
        }
        Some("ping") => json!({}),
        Some("tools/list") => json!({"tools": tool_catalog()}),
        Some("tools/call") => call(socket, &message["params"]),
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
    TOOLS
        .iter()
        .map(|(name, _, parameter)| {
            let (properties, required) = match parameter {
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
        .collect()
}

fn request(socket: &OsStr, name: &str, params: &Value) -> Option<Value> {
    let params = params.as_object()?;
    if params
        .keys()
        .any(|key| !matches!(key.as_str(), "name" | "arguments"))
    {
        return None;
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
            let selector = arguments.get(*key)?.as_str()?;
            reference(selector)?;
            argv.push(selector);
        }
        _ => return None,
    }
    let reply = crate::sanitizer::supervised_request(socket, &argv)?;
    let result = reply.get("result")?;
    match name {
        "browser_snapshot" => snapshot(result),
        "browser_get_title" => Some(json!({"title": result.as_str()?})),
        "browser_get_url" => Some(json!({"url": result.as_str()?})),
        "browser_get_text" => Some(json!({"text": result.as_str()?})),
        "browser_get_html" => Some(json!({"html": result.as_str()?})),
        "browser_get_value" => Some(json!({"value": result.as_str()?})),
        "browser_is_visible" => Some(json!({"visible": result.as_bool()?})),
        "browser_click" if result["clicked"] == true => Some(json!({"clicked": argv.last()?})),
        // Protected screenshots are an inline pair. No filesystem path is issued.
        "browser_screenshot" if result["jpeg"].is_string() => Some(result.clone()),
        "sanitizer_status" if result.is_object() => Some(result.clone()),
        _ => None,
    }
}

fn call(socket: &OsStr, params: &Value) -> Value {
    let name = params["name"].as_str().unwrap_or_default();
    let data = request(socket, name, params);
    let is_error = data.is_none();
    let mut reply = json!({"tool": name, "success": !is_error, "data": data, "error": null});
    if is_error {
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

fn reference(selector: &str) -> Option<&str> {
    let digits = selector.strip_prefix("@e")?;
    (!digits.is_empty() && digits.len() <= 20 && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(&selector[1..])
}

fn snapshot(result: &Value) -> Option<Value> {
    if let Some(text) = result.as_str() {
        return Some(json!({"snapshot": text, "refs": {}}));
    }
    if result["snapshot"].is_string() && result["refs"].is_object() {
        return Some(result.clone());
    }
    let mut refs = Map::new();
    let mut lines = Vec::new();
    for row in result.as_array()? {
        let role = row["role"].as_str()?;
        let name = row["name"].as_str().unwrap_or_default();
        let role = if role
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            role.to_owned()
        } else {
            json!(role).to_string()
        };
        let mut line = format!("- {role}");
        if !name.is_empty() {
            line.push_str(&format!(" {}", json!(name)));
        }
        if let Some(reference) = row["ref"].as_str() {
            let reference = self::reference(reference)?;
            refs.insert(
                reference.to_owned(),
                json!({"role": row["role"], "name": name}),
            );
            line.push_str(&format!(" [ref={reference}]"));
        }
        lines.push(line);
    }
    Some(json!({"snapshot": lines.join("\n"), "refs": refs}))
}
