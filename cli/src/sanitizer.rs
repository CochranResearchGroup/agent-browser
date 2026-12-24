//! A supervised agent process has one private command socket. Never enter
//! native dispatch (including daemon, debugger or archive modes) on failure.
use std::ffi::OsString;

pub fn run(socket: OsString) -> i32 {
    #[cfg(unix)]
    if let Ok(result) = command(socket) {
        println!("{result}");
        return 0;
    }
    #[cfg(not(unix))]
    let _ = socket;
    eprintln!("Sanitizer withheld this request. Check the supervised session.");
    1
}

#[cfg(unix)]
fn command(socket: OsString) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|s| s.into_string())
        .collect::<Result<_, _>>()
        .map_err(|_| "invalid argument")?;
    exchange(socket, &args)
}

#[cfg(unix)]
fn exchange(
    socket: OsString,
    request: &impl serde::Serialize,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;
    let mut stream = UnixStream::connect(socket)?;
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
    let reply: serde_json::Value = serde_json::from_str(&line)?;
    match reply.as_object() {
        Some(obj) if obj.len() == 1 && obj.contains_key("result") => Ok(reply),
        _ => Err("withheld".into()),
    }
}

/// Both HTTP servers supply the verified ingress principal and selected workspace IDs.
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

/// Project status and the trusted editor binding for the authenticated operator.
/// The supervisor independently checks the actor, browser and tab binding.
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
        if params.len() != 2 || owner.is_empty() {
            return None;
        }
        let find = |name: &str| {
            params
                .iter()
                .find(|(k, v)| k == name && !v.is_empty())
                .map(|(_, v)| v)
        };
        let request =
            json!({"owner":owner, "browserId":find("browserId")?, "tabId":find("tabId")?});
        let reply = exchange(socket, &request).ok()?;
        status_fields(reply.get("result")?)
    }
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
