//! A supervised agent process has one private command socket. Never enter
//! native dispatch (including daemon, debugger or archive modes) on failure.
use std::ffi::{OsStr, OsString};

/// Discover the task socket inside a supervisor-provisioned private runtime.
/// An enrolled directory keeps routing fenced even when its listener is down.
pub fn managed_socket() -> Option<Result<OsString, ()>> {
    #[cfg(not(unix))]
    return None;
    #[cfg(unix)]
    {
        use std::io::ErrorKind;
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        use std::path::PathBuf;

        let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
        if !runtime.is_absolute() {
            return None;
        }
        let directory = runtime.join("ab-san");
        let enrollment = match directory.symlink_metadata() {
            Ok(enrollment) => enrollment,
            Err(error) if error.kind() == ErrorKind::NotFound => return None,
            Err(_) => return Some(Err(())),
        };
        let path = directory.join("task.sock");
        Some((|| {
            // SAFETY: geteuid takes no arguments and has no preconditions.
            let uid = unsafe { libc::geteuid() };
            let private =
                |entry: &std::fs::Metadata| entry.uid() == uid && entry.mode() & 0o077 == 0;
            let root = runtime.symlink_metadata().map_err(|_| ())?;
            let socket = path.symlink_metadata().map_err(|_| ())?;
            if root.is_dir()
                && enrollment.is_dir()
                && socket.file_type().is_socket()
                && [&root, &enrollment, &socket].into_iter().all(private)
            {
                Ok(path.into_os_string())
            } else {
                Err(())
            }
        })())
    }
}

/// Dispatch the ordinary clients under the managed task admission. Transport
/// loss or refusal is terminal for this invocation, including lifecycle calls.
pub fn run_managed(socket: Result<&OsStr, &()>) -> i32 {
    let (json_flags, args): (Vec<_>, Vec<_>) =
        std::env::args_os().skip(1).partition(|arg| arg == "--json");
    let help = |arg: &OsString| matches!(arg.to_str(), Some("--help" | "-h"));
    match args.as_slice() {
        [arg] if arg == "--version" || arg == "-V" => {
            crate::output::print_version();
            return 0;
        }
        [] => {
            crate::output::print_help();
            return 0;
        }
        [arg] if help(arg) => {
            crate::output::print_help();
            return 0;
        }
        [command, arg] if command == "mcp" && help(arg) => {
            crate::output::print_command_help("mcp");
            return 0;
        }
        _ => (),
    }
    if args.as_slice() == ["mcp", "serve"] {
        return crate::mcp::run_managed_stdio(socket.ok());
    }
    let json_mode = !json_flags.is_empty();
    let retained_read = matches!(args.as_slice(), [command, action, _]
        if command == "retained" && action == "read");
    let reply = socket.ok().and_then(|socket| {
        let args = args
            .iter()
            .map(|arg| arg.to_str())
            .collect::<Option<Vec<_>>>()?;
        let argv = ["lifecycle", "cli"]
            .into_iter()
            .chain(args.iter().copied())
            .collect::<Vec<_>>();
        let mut reply = supervised_request(socket, &argv)?;
        crate::mcp::managed_cli_data(&args, reply.as_object_mut()?.remove("result")?)
    });
    if let Some(data) = reply {
        println!(
            "{}",
            serde_json::json!({"success": true, "data": data, "error": null})
        );
        return 0;
    }
    let (code, error) = if retained_read {
        (RETAINED_WITHHELD, RETAINED_RECOVERY)
    } else {
        (
            "sanitizer_withheld",
            "Sanitizer withheld this request. Check the supervised session.",
        )
    };
    if json_mode {
        println!(
            "{}",
            serde_json::json!({"success": false, "data": null, "error": error,
            "failure": {"code": code}})
        );
    } else {
        eprintln!("{error}");
    }
    1
}

pub(crate) const RETAINED_WITHHELD: &str = "retained_observation_withheld";
pub(crate) const RETAINED_RECOVERY: &str =
    "Ask the authorized record owner to verify the original profile, capture and access. If the source cannot be verified, request a fresh observation within your task.";

pub(crate) fn retained_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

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

/// Pre-task discovery carries no authority or assertion of session protection.
pub(crate) fn discovery() -> serde_json::Value {
    #[cfg(unix)]
    let installation = read_installation().unwrap_or("unreachable");
    #[cfg(not(unix))]
    let installation = "unconfigured";
    let guidance = match installation {
        "compatible" => "Check the bound session before relying on protected delivery.",
        "absent" => "Ask the owner to install a compatible shared Sanitizer release.",
        "incompatible" => "Ask the owner to coordinate an upgrade across consumers.",
        "changed" => "The deployment changed. Check status again.",
        "unreachable" => "Ask the owner to check shared deployment connectivity.",
        _ => "Ask the operator to configure shared Sanitizer diagnostics.",
    };
    serde_json::json!({
        "installation": installation, "effectivePolicy": "unresolved", "guidance": guidance
    })
}

/// Read a bounded installation label only. Never send commands to the operator socket.
#[cfg(unix)]
fn read_installation() -> std::io::Result<&'static str> {
    use socket2::{Domain, SockAddr, Socket, Type};
    use std::io::{self, Read};
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    use std::time::Duration;
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.is_absolute())
    else {
        return Ok("unconfigured");
    };
    let path = dir.join("agent-browser-sanitizer-status.sock");
    let info = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok("unconfigured"),
        other => other?,
    };
    let parent = dir.symlink_metadata()?;
    // SAFETY: geteuid takes no arguments and has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if !parent.is_dir()
        || !info.file_type().is_socket()
        || [parent, info]
            .iter()
            .any(|m| m.uid() != uid || m.mode() & 0o077 != 0)
    {
        return Ok("unreachable");
    }
    let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
    socket.connect_timeout(&SockAddr::unix(path)?, Duration::from_secs(1))?;
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut reply = Vec::new();
    (&socket).take(32).read_to_end(&mut reply)?;
    Ok(match reply.as_slice() {
        b"absent\n" => "absent",
        b"incompatible\n" => "incompatible",
        b"compatible\n" => "compatible",
        b"changed\n" => "changed",
        b"unconfigured\n" => "unconfigured",
        _ => "unreachable",
    })
}

/// Discovery already emits JSON. Consume its optional formatting flag before
/// dispatch without changing any operator grant or browser command arguments.
fn command_args() -> Vec<OsString> {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    if args == ["--json", "sanitizer", "status"] || args == ["sanitizer", "status", "--json"] {
        args.retain(|arg| arg != "--json");
    }
    args
}

/// Route the human CLI before any native browser launch, using the supervisor's
/// inherited connected descriptor as the operator channel.
pub fn run_local() -> Option<i32> {
    let mut args = command_args().into_iter();
    if args.next()?.as_os_str() != "sanitizer" {
        return None;
    }
    let args = args.collect::<Vec<_>>();
    if args == ["status"] {
        println!("{}", serde_json::json!({"result": discovery()}));
        return Some(0);
    }
    #[cfg(unix)]
    if operator_command(&args) {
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
        "Sanitizer commands require a supervised agent session or an operator host connection."
    );
    Some(1)
}

#[cfg(unix)]
fn operator_command(args: &[OsString]) -> bool {
    if args == ["status", "--operator"] {
        return true;
    }
    matches!(args, [command, .., flag]
        if (command == "settings" || command == "overrides") && flag == "--operator")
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
            "Use Sanitizer status or the exact command authorized by the trusted host."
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
        Some("delegation_task_ended") => "The task authorized to apply this change has ended.",
        Some("delegation_override_unavailable") => {
            "The supervisor could not commit the temporary override."
        }
        Some("temporary_override_isolation_required") => {
            "The override conflicts with this browser's mode. Ask the supervisor for an isolated session."
        }
        Some(RETAINED_WITHHELD) => RETAINED_RECOVERY,
        _ => "Check the supervised session.",
    };
    eprintln!("Sanitizer withheld this request. {reason}");
    1
}

#[cfg(unix)]
fn command(
    stream: std::os::unix::net::UnixStream,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let args: Vec<_> = command_args()
        .into_iter()
        .map(|s| s.into_string())
        .collect::<Result<_, _>>()
        .map_err(|_| "invalid argument")?;
    exchange_stream(stream, &args)
}

#[cfg(unix)]
fn exchange(
    socket: impl AsRef<std::path::Path>,
    request: &impl serde::Serialize,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    use std::os::unix::net::UnixStream;
    let reply = exchange_stream(UnixStream::connect(socket)?, request)?;
    match reply.as_object() {
        Some(obj) if obj.len() == 1 && obj.contains_key("result") => Ok(reply),
        _ => Err("withheld".into()),
    }
}

/// Read one already-admitted session's response, without native fallback.
pub(crate) fn supervised_request(
    socket: &std::ffi::OsStr,
    argv: &[&str],
) -> Option<serde_json::Value> {
    #[cfg(unix)]
    {
        exchange(socket, &argv).ok()
    }
    #[cfg(not(unix))]
    {
        let _ = (socket, argv);
        None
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

pub const SETTINGS_ROUTE: &str = "/api/operator/sanitizer/settings";

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsMutation {
    setting: String,
    value: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_profile"
    )]
    profile: Option<String>,
    revision: u64,
}

fn present_profile<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    serde::Deserialize::deserialize(deserializer).map(Some)
}

fn settings_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'@' | b'.' | b':' | b'-')
        })
}

fn override_identifier(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

impl SettingsMutation {
    pub fn valid(&self) -> bool {
        match self.setting.as_str() {
            "master" | "global" => {
                self.profile.is_none() && matches!(self.value.as_str(), "on" | "off")
            }
            "revoke-override" => self.profile.is_none() && override_identifier(&self.value),
            "suspend-global" => {
                self.profile.is_none()
                    && self.value.parse::<u64>().ok().is_some_and(|duration| {
                        (1..=86_400).contains(&duration) && self.value == duration.to_string()
                    })
            }
            "profile" | "standing-override" => {
                self.profile.as_deref().is_some_and(settings_identifier)
                    && matches!(self.value.as_str(), "inherit" | "enabled" | "disabled")
            }
            _ => false,
        }
    }
}

/// Only the authenticated ingress owner and a typed setting command reach
/// the trusted supervisor. Agent-provided request fields never name the owner.
pub async fn settings_response(owner: String, mutation: Option<SettingsMutation>) -> String {
    let result = tokio::task::spawn_blocking(move || operator_settings(owner, mutation)).await;
    match result {
        Ok(Some(Ok(value))) => json_reply("200 OK", &value.to_string()),
        Ok(Some(Err(()))) => json_reply("409 Conflict", r#"{"error":"settings_changed"}"#),
        _ => json_reply("404 Not Found", "{}"),
    }
}

fn json_reply(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn operator_settings(
    owner: String,
    mutation: Option<SettingsMutation>,
) -> Option<Result<serde_json::Value, ()>> {
    #[cfg(not(unix))]
    {
        let _ = (owner, mutation);
        None
    }
    #[cfg(unix)]
    {
        use serde_json::{json, to_value};
        use std::os::unix::net::UnixStream;
        let socket = std::env::var_os("AGENT_BROWSER_SANITIZER_OPERATOR_SOCKET")?;
        if !settings_identifier(&owner) {
            return None;
        }
        let mut request = match mutation {
            Some(change) if change.valid() => to_value(change).ok()?,
            Some(_) => return None,
            None => json!({}),
        };
        request["owner"] = json!(owner);
        request["action"] = json!("settings");
        let response = exchange_stream(UnixStream::connect(socket).ok()?, &request).ok()?;
        if response.as_object()?.len() != 1 {
            return None;
        }
        if response["refused"] == "settings_changed" {
            return Some(Err(()));
        }
        settings_fields(response.get("result")?, &owner).map(Ok)
    }
}

#[cfg(unix)]
fn settings_fields(value: &serde_json::Value, owner: &str) -> Option<serde_json::Value> {
    use serde_json::{json, Map, Value};
    let master = value.get("masterEnabled")?.as_bool()?;
    let default = value.get("globalEnabled")?.as_bool()?;
    let revision = value.get("revision")?.as_u64()?;
    if revision > (1_u64 << 53) - 1 {
        return None;
    }
    let suspension = value.get("globalSuspension").filter(|data| !data.is_null());
    let mut profiles = Map::new();
    for (profile, mode) in value.get("profiles")?.as_object()? {
        let configured = mode.get("configured")?.as_str()?;
        let enabled = match configured {
            "inherit" => default,
            "enabled" => true,
            "disabled" => false,
            _ => return None,
        };
        let effective = mode.get("effectiveEnabled")?.as_bool()?;
        if !settings_identifier(profile) || effective != (master && enabled && suspension.is_none())
        {
            return None;
        }
        profiles.insert(
            profile.clone(),
            json!({
                "configured": configured,
                "effectiveEnabled": effective,
            }),
        );
    }
    let mut settings = json!({
        "revision": revision,
        "masterEnabled": master,
        "globalEnabled": default,
        "profiles": Value::Object(profiles),
    });
    if let Some(rows) = value.get("temporaryOverrides") {
        settings["temporaryOverrides"] = Value::Array(
            rows.as_array()?
                .iter()
                .map(|row| override_fields(row, owner))
                .collect::<Option<Vec<_>>>()?,
        );
        settings["temporaryOverridesClockQualified"] =
            json!(value.get("temporaryOverridesClockQualified")?.as_bool()?);
    }
    if value.get("globalSuspension").is_some() {
        settings["globalSuspension"] = match suspension {
            Some(data) => suspension_fields(data, owner)?,
            None => Value::Null,
        };
    }
    if let Some(standing) = value.get("standingOverrides") {
        let mut projected = Map::new();
        for (profile, choice) in standing.as_object()? {
            let choice = choice.as_str()?;
            if !settings["profiles"].as_object()?.contains_key(profile)
                || !matches!(choice, "inherit" | "enabled" | "disabled")
            {
                return None;
            }
            projected.insert(profile.clone(), json!(choice));
        }
        settings["standingOverrides"] = Value::Object(projected);
    }
    if let Some(activity) = value.get("activity") {
        let activity = activity.as_array()?;
        if activity.len() > 100 {
            return None;
        }
        settings["activity"] = Value::Array(
            activity
                .iter()
                .map(|entry| activity_fields(entry, owner, revision))
                .collect::<Option<Vec<_>>>()?,
        );
    }
    Some(settings)
}

#[cfg(unix)]
fn nullable_identifier(value: &serde_json::Value) -> bool {
    value.is_null() || value.as_str().is_some_and(settings_identifier)
}

#[cfg(unix)]
fn suspension_fields(value: &serde_json::Value, owner: &str) -> Option<serde_json::Value> {
    use serde_json::json;
    let id = value.get("id")?.as_str()?;
    let operator = value.get("operator")?.as_str()?;
    let agent = value.get("agent")?;
    let expires = value.get("expiresAt")?.as_u64()?;
    let remaining = value.get("remainingSeconds")?.as_u64()?;
    if !override_identifier(id)
        || operator != owner
        || !nullable_identifier(agent)
        || expires > 253_402_300_799
        || !(1..=86_400).contains(&remaining)
    {
        return None;
    }
    Some(json!({
        "id": id, "operator": operator, "agent": agent,
        "expiresAt": expires, "remainingSeconds": remaining,
    }))
}

#[cfg(unix)]
fn activity_fields(
    value: &serde_json::Value,
    owner: &str,
    current_revision: u64,
) -> Option<serde_json::Value> {
    use serde_json::json;
    let revision = value.get("revision")?.as_u64()?;
    let id = value.get("id")?;
    let operator = value.get("operator")?.as_str()?;
    let agent = value.get("agent")?;
    let scope = value.get("scope")?.as_str()?;
    let target = value.get("target")?;
    let action = value.get("action")?.as_str()?;
    let source = value.get("source")?.as_str()?;
    let outcome = value.get("outcome")?.as_str()?;
    let expires = value.get("expiresAt")?;
    let restored = value.get("restoredRevision")?;
    if operator != owner
        || revision > current_revision
        || !nullable_identifier(agent)
        || !matches!(scope, "global" | "task" | "session" | "profile")
        || (scope == "global" && !target.is_null())
        || (scope != "global" && !target.as_str().is_some_and(settings_identifier))
        || !matches!(source, "dashboard" | "cli" | "codex")
        || !matches!(
            outcome,
            "applied"
                | "active"
                | "completed"
                | "cancelled"
                | "expired"
                | "clock-unavailable"
                | "revoked"
                | "superseded"
                | "re-enabled"
        )
        || !(id.is_null() || id.as_str().is_some_and(override_identifier))
        || !(expires.is_null() || expires.as_u64().is_some_and(|time| time <= 253_402_300_799))
        || !(restored.is_null()
            || restored
                .as_u64()
                .is_some_and(|restored| revision < restored && restored <= current_revision))
        || !matches!(
            action,
            "settings:master:on"
                | "settings:master:off"
                | "settings:global:on"
                | "settings:global:off"
                | "settings:profile:inherit"
                | "settings:profile:enabled"
                | "settings:profile:disabled"
                | "settings:standing-override:inherit"
                | "settings:standing-override:enabled"
                | "settings:standing-override:disabled"
                | "suspend-global"
                | "override-on"
                | "override-off"
        )
    {
        return None;
    }
    Some(json!({
        "revision": revision, "id": id, "operator": operator, "agent": agent,
        "scope": scope, "target": target, "action": action, "source": source,
        "outcome": outcome, "expiresAt": expires, "restoredRevision": restored,
    }))
}

/// Project only the identifiers and policy metadata needed by the operator.
#[cfg(unix)]
fn override_fields(value: &serde_json::Value, owner: &str) -> Option<serde_json::Value> {
    use serde_json::json;
    let id = value.get("id")?.as_str()?;
    let operator = value.get("operator")?.as_str()?;
    let agent = value.get("agent")?.as_str()?;
    let scope = value.get("scope")?.as_str()?;
    let target = value.get("target")?;
    let expires = value.get("expiresAt")?.as_u64()?;
    if !override_identifier(id)
        || operator != owner
        || !settings_identifier(agent)
        || expires > 253_402_300_799
        || !match scope {
            "global" => target.is_null(),
            "task" | "session" | "profile" => target.as_str().is_some_and(settings_identifier),
            _ => false,
        }
    {
        return None;
    }
    Some(json!({
        "id": id,
        "operator": operator,
        "agent": agent,
        "scope": scope,
        "target": target,
        "enabled": value.get("enabled")?.as_bool()?,
        "expiresAt": expires,
    }))
}

/// Both HTTP servers supply the verified ingress principal for global setup
/// diagnostics or status bound to the selected workspace IDs.
pub async fn status_response(owner: String, params: Vec<(String, String)>) -> String {
    let result = tokio::task::spawn_blocking(move || operator_status(owner, params)).await;
    let (status, body) = match result {
        Ok(Some(value)) => ("200 OK", value.to_string()),
        _ => ("404 Not Found", "{}".to_string()),
    };
    json_reply(status, &body)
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
            return setup_status_fields(result);
        }
        let status = status_fields(result)?;
        if let Some(selection) = status.get("selection") {
            if ["browserId", "tabId"]
                .iter()
                .any(|key| selection[*key] != request[*key])
            {
                return None;
            }
        }
        Some(status)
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
    let selection = match value.get("selection") {
        Some(bound) => {
            let mut selected = serde_json::Map::new();
            for key in ["browserId", "tabId", "sessionId", "targetId", "profileId"] {
                let id = bound
                    .get(key)?
                    .as_str()
                    .filter(|id| settings_identifier(id))?;
                selected.insert(key.to_string(), serde_json::json!(id));
            }
            Some(serde_json::Value::Object(selected))
        }
        None => None,
    };
    // The dashboard only uses contextual links. Keep the original socket
    // projection for callers using an older owner adapter.
    let operator_url = |field: &str| {
        let raw = value.get(field)?.as_str()?;
        if raw.len() > 2048 {
            return None;
        }
        let url = url::Url::parse(raw).ok()?;
        (url.as_str() == raw
            && url.scheme() == "https"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none())
        .then_some(url)
    };
    let editor = operator_url("editorUrl").filter(|editor| {
        (connected || !enabled)
            && if selection.is_some() {
                dashboard_editor_context(editor.path()).is_some()
            } else {
                editor.path() == "/editor"
            }
    });
    let preview = operator_url("previewUrl").filter(|preview| {
        let Some(editor) = editor.as_ref() else {
            return false;
        };
        connected
            && editor.origin() == preview.origin()
            && if selection.is_some() {
                preview.path().strip_suffix("/diagnostics")
                    == dashboard_editor_context(editor.path())
            } else {
                preview.path() == "/sanitizer/diagnostics"
            }
    });
    let mut status = serde_json::json!({
        "enabled": enabled,
        "connected": connected,
        "protection": protection,
        "lastDelivery": last,
        "editorUrl": editor.as_ref().map(url::Url::as_str)
    });
    if let Some(selection) = selection {
        status["selection"] = selection;
    }
    if let Some(preview) = preview {
        status["previewUrl"] = serde_json::json!(preview.as_str());
    }
    Some(status)
}

/// Return the context path for the exact workspace editor destination.
#[cfg(any(unix, test))]
fn dashboard_editor_context(path: &str) -> Option<&str> {
    let context = path.strip_suffix("/editor")?;
    let id = context.strip_prefix("/sanitizer/dashboard/")?;
    (id.len() == 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
    .then_some(context)
}

pub(crate) fn supervised_reference(selector: &str) -> Option<&str> {
    let digits = selector.strip_prefix("@e")?;
    (!digits.is_empty() && digits.len() <= 20 && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(&selector[1..])
}

pub(crate) fn supervised_snapshot(result: &serde_json::Value) -> Option<serde_json::Value> {
    use serde_json::{json, Map};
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
            let reference = supervised_reference(reference)?;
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

#[cfg(test)]
mod tests {
    use super::status_fields;
    use serde_json::json;

    #[cfg(unix)]
    #[test]
    fn sanitizer_operator_settings_project_suspension_and_content_free_activity() {
        use super::settings_fields;

        let mut value = json!({
            "revision": 4, "masterEnabled": true, "globalEnabled": true,
            "profiles": {"profile": {"configured": "enabled", "effectiveEnabled": false}},
            "standingOverrides": {"profile": "disabled"},
            "globalSuspension": {
                "id": "0123456789abcdef0123456789abcdef", "operator": "owner",
                "agent": null, "expiresAt": 160, "remainingSeconds": 59,
                "raw": "must stay private",
            },
            "activity": [{
                "revision": 4, "id": "0123456789abcdef0123456789abcdef", "operator": "owner",
                "agent": null, "action": "suspend-global", "scope": "global", "target": null,
                "expiresAt": 160, "source": "cli", "outcome": "active",
                "restoredRevision": null, "raw": "must stay private",
            }],
        });
        let projected = settings_fields(&value, "owner").unwrap();
        assert_eq!(projected["standingOverrides"]["profile"], "disabled");
        assert_eq!(projected["globalSuspension"]["remainingSeconds"], 59);
        assert_eq!(projected["activity"][0]["action"], "suspend-global");
        assert!(!projected.to_string().contains("must stay private"));
        assert!(settings_fields(&value, "agent").is_none());
        value["profiles"]["profile"]["effectiveEnabled"] = json!(true);
        assert!(settings_fields(&value, "owner").is_none());
    }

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

    #[test]
    fn sanitizer_status_projects_only_matching_dashboard_context_links() {
        let editor = format!(
            "https://editor.invalid/sanitizer/dashboard/{}/editor",
            "a".repeat(64)
        );
        let diagnostics = format!(
            "https://editor.invalid/sanitizer/dashboard/{}/diagnostics",
            "a".repeat(64)
        );
        let mut message = json!({
            "enabled": true,
            "connected": true,
            "protection": "On",
            "lastDelivery": 42,
            "selection": {
                "browserId": "browser",
                "tabId": "tab",
                "sessionId": "task",
                "targetId": "target",
                "profileId": "disposable:profile",
                "document": "synthetic-must-stay-private",
            },
            "editorUrl": editor,
            "previewUrl": diagnostics,
        });
        let projected = status_fields(&message).unwrap();
        assert_eq!(projected["editorUrl"], editor);
        assert_eq!(projected["previewUrl"], diagnostics);
        assert_eq!(projected["selection"]["profileId"], "disposable:profile");
        assert!(projected["selection"].get("document").is_none());

        message["previewUrl"] = json!(diagnostics.replace(&"a".repeat(64), &"b".repeat(64)));
        assert!(status_fields(&message).unwrap().get("previewUrl").is_none());
        message["editorUrl"] = json!("https://editor.invalid/editor");
        assert!(status_fields(&message).unwrap()["editorUrl"].is_null());
        message["selection"]["targetId"] = json!("invalid target");
        assert!(status_fields(&message).is_none());
    }

    #[test]
    fn sanitizer_previews_require_explicit_same_origin_capability() {
        let mut message = json!({
            "enabled": true,
            "connected": true,
            "protection": "On",
            "lastDelivery": null,
            "editorUrl": "https://editor.invalid/editor",
        });
        let preview = "https://editor.invalid/sanitizer/diagnostics";
        assert!(status_fields(&message).unwrap().get("previewUrl").is_none());
        message["previewUrl"] = json!(preview);
        assert_eq!(status_fields(&message).unwrap()["previewUrl"], preview);
        for invalid in [
            "https://other.invalid/sanitizer/diagnostics",
            "https://editor.invalid/sanitizer/compare",
            "https://person@editor.invalid/sanitizer/diagnostics",
            "https://editor.invalid/sanitizer/diagnostics?secret",
            "https://editor.invalid/sanitizer/diagnostics#secret",
        ] {
            message["previewUrl"] = json!(invalid);
            assert!(status_fields(&message).unwrap().get("previewUrl").is_none());
        }
        message["previewUrl"] = json!(preview);
        message["connected"] = json!(false);
        message["protection"] = json!("Unavailable · Blocked");
        assert!(status_fields(&message).unwrap().get("previewUrl").is_none());
    }
}
