//! A supervised agent process has one private command socket. Never enter
//! native dispatch (including daemon, debugger or archive modes) on failure.
use std::ffi::OsString;

pub fn run(socket: OsString) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        print_reply(
            UnixStream::connect(socket)
                .map_err(Into::into)
                .and_then(command),
        )
    }
    #[cfg(not(unix))]
    {
        let _ = socket;
        eprintln!("Sanitizer withheld this request. Check the supervised session.");
        1
    }
}

/// Route the human CLI before any native browser launch, using the supervisor's
/// inherited connected descriptor as the operator channel.
pub fn run_local() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next()?.as_os_str() != "sanitizer" {
        return None;
    }
    #[cfg(unix)]
    if args.collect::<Vec<_>>() == ["status", "--operator"] {
        use std::os::fd::AsFd;
        use std::os::unix::net::UnixStream;
        if let Ok(fd) = std::io::stdin().as_fd().try_clone_to_owned() {
            let stream = UnixStream::from(fd);
            if stream.peer_addr().is_ok() {
                return Some(print_reply(command(stream)));
            }
        }
    }
    eprintln!(
        "Sanitizer status requires a supervised agent session or an operator host connection."
    );
    Some(1)
}

#[cfg(unix)]
fn print_reply(reply: Result<serde_json::Value, Box<dyn std::error::Error>>) -> i32 {
    let reply = reply
        .ok()
        .filter(|value| value.as_object().is_some_and(|obj| obj.len() == 1));
    if let Some(result) = reply.as_ref().filter(|value| value.get("result").is_some()) {
        println!("{result}");
        return 0;
    }
    let reason = match reply.as_ref().and_then(|value| value["refused"].as_str()) {
        Some("delegation_request_invalid" | "delegation_invalid") => {
            "Use Sanitizer status or a delegation ID supplied by the trusted host."
        }
        Some("delegation_missing" | "delegation_outside_scope") => {
            "No matching grant for this task and action. Check the trusted host binding."
        }
        Some("delegation_clock_unavailable") => {
            "The supervisor could not qualify the delegation lifetime."
        }
        Some("delegation_host_unavailable") => {
            "The supervisor could not verify this session's isolation."
        }
        Some("delegation_expired") => "This operator grant has expired.",
        Some("delegation_replayed") => "This operator grant has already been used.",
        _ => "Check the supervised session.",
    };
    eprintln!("Sanitizer withheld this request. {reason}");
    1
}

#[cfg(unix)]
fn command(
    stream: std::os::unix::net::UnixStream,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|s| s.into_string())
        .collect::<Result<_, _>>()
        .map_err(|_| "invalid argument")?;
    exchange_stream(stream, &args)
}

#[cfg(unix)]
fn exchange(
    socket: OsString,
    request: &impl serde::Serialize,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    use std::os::unix::net::UnixStream;
    let reply = exchange_stream(UnixStream::connect(socket)?, request)?;
    match reply.as_object() {
        Some(obj) if obj.len() == 1 && obj.contains_key("result") => Ok(reply),
        _ => Err("withheld".into()),
    }
}

#[cfg(unix)]
fn exchange_stream(
    mut stream: std::os::unix::net::UnixStream,
    request: &impl serde::Serialize,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::time::Duration;
    let timeout = Some(Duration::from_secs(30));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    serde_json::to_writer(&stream, request)?;
    stream.write_all(b"\n")?;
    let mut line = String::new();
    BufReader::new(stream.take(2_000_001)).read_line(&mut line)?;
    if !line.ends_with('\n') {
        return Err("incomplete reply".into());
    }
    Ok(serde_json::from_str(&line)?)
}

/// Both HTTP servers supply the verified ingress principal for global setup
/// diagnostics or status bound to the selected workspace IDs.
pub async fn status_response(owner: String, params: Vec<(String, String)>) -> String {
    let result = tokio::task::spawn_blocking(move || operator_status(owner, params)).await;
    let (status, body) = match result {
        Ok(Some(value)) => ("200 OK", value.to_string()),
        _ => ("404 Not Found", "{}".to_string()),
    };
    format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
}

/// Project setup or selected session status for the authenticated operator.
/// The supervisor independently checks the owner and any selected IDs.
fn operator_status(owner: String, params: Vec<(String, String)>) -> Option<serde_json::Value> {
    #[cfg(not(unix))]
    {
        let _ = (owner, params);
        None
    }
    #[cfg(unix)]
    {
        use serde_json::json;
        let socket = std::env::var_os("AGENT_BROWSER_SANITIZER_OPERATOR_SOCKET")?;
        if owner.is_empty() {
            return None;
        }
        let setup =
            matches!(params.as_slice(), [(key, value)] if key == "action" && value == "setup");
        let request = if setup {
            json!({"owner": owner, "action": "setup"})
        } else {
            if params.len() != 2 {
                return None;
            }
            let find = |name: &str| {
                params
                    .iter()
                    .find(|(k, v)| k == name && !v.is_empty())
                    .map(|(_, v)| v)
            };
            json!({"owner": owner, "browserId": find("browserId")?, "tabId": find("tabId")?})
        };
        let reply = exchange(socket, &request).ok()?;
        if reply.as_object()?.len() != 1 {
            return None;
        }
        let result = reply.get("result")?;
        if setup {
            setup_status_fields(result)
        } else {
            status_fields(result)
        }
    }
}

#[cfg(unix)]
fn setup_status_fields(value: &serde_json::Value) -> Option<serde_json::Value> {
    let enabled = value.get("integrationEnabled")?.as_bool()?;
    let installation = value.get("installation")?.as_str()?;
    let guidance = match installation {
        "unconfigured" => "Ask the Sanitizer owner to bind the shared ASBA deployment and its private diagnostics interface to the Agent Browser supervisor.",
        "absent" => "Ask the Sanitizer owner to install a reviewed release that supports every consumer, then bind the Agent Browser supervisor to the shared deployment.",
        "compatible" => "Reuse the shared deployment. Verify the Agent Browser binding and check for a successful protected delivery.",
        "incompatible" => "Ask the Sanitizer owner to coordinate a reviewed release that supports Agent Browser and all existing consumers.",
        "unreachable" => "Check the Sanitizer owner connection and the private diagnostics binding, then run setup diagnostics again.",
        "changed" => "The shared deployment changed while checking it. Run setup diagnostics again.",
        _ => return None,
    };
    let registration = value.get("registration")?.as_str()?;
    let connectivity = value.get("connectivity")?.as_str()?;
    let last = value.get("lastProtectedDelivery")?;
    if !matches!(registration, "registered" | "unregistered" | "unknown")
        || !matches!(connectivity, "connected" | "disconnected" | "unknown")
        || !(last.is_null()
            || last
                .as_f64()
                .is_some_and(|t| (0.0..=8_640_000_000_000.0).contains(&t)))
        || (installation != "compatible" && registration != "unknown")
        || (registration != "registered" && (connectivity != "unknown" || !last.is_null()))
    {
        return None;
    }
    Some(serde_json::json!({
        "integrationEnabled": enabled,
        "installation": installation,
        "registration": registration,
        "connectivity": connectivity,
        "lastProtectedDelivery": last,
        "guidance": guidance,
    }))
}

#[cfg(any(unix, test))]
fn status_fields(value: &serde_json::Value) -> Option<serde_json::Value> {
    let enabled = value.get("enabled")?.as_bool()?;
    let connected = value.get("connected")?.as_bool()?;
    let last = value.get("lastDelivery")?;
    if !(last.is_null() || last.is_number()) {
        return None;
    }
    let protection = value.get("protection")?;
    let blocked = "Unavailable · Blocked";
    if !enabled {
        if connected || !protection.is_null() {
            return None;
        }
    } else if !["On", "Off", blocked, "Unavailable · Passing through"]
        .contains(&protection.as_str()?)
        || (!connected && protection != blocked)
    {
        return None;
    }
    let editor = value
        .get("editorUrl")
        .and_then(serde_json::Value::as_str)
        .filter(|raw| {
            // Accept only the explicit canonical HTTPS editor destination.
            raw.len() <= 2048
                && url::Url::parse(raw).is_ok_and(|url| {
                    url.as_str() == *raw
                        && url.scheme() == "https"
                        && url.host().is_some()
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.path() == "/editor"
                        && url.query().is_none()
                        && url.fragment().is_none()
                })
        });
    Some(serde_json::json!({
        "enabled": enabled,
        "connected": connected,
        "protection": protection,
        "lastDelivery": last,
        "editorUrl": editor
    }))
}

#[cfg(test)]
mod tests {
    use super::status_fields;
    use serde_json::json;

    #[test]
    fn sanitizer_status_excludes_private_and_inconsistent_fields() {
        let mut message = json!({"enabled":true,"connected":true,"protection":"On","lastDelivery":null,"raw":"synthetic"});
        assert!(status_fields(&message).unwrap().get("raw").is_none());
        message["connected"] = json!(false);
        assert!(status_fields(&message).is_none());
        message["protection"] = json!("Unavailable · Blocked");
        assert!(status_fields(&message).is_some());
        message["lastDelivery"] = json!("synthetic");
        assert!(status_fields(&message).is_none());
    }
}
