//! Shared ingress remedy for a Service State read that failed before dispatch.
use crate::flags::Flags;
use serde_json::{json, Value};

pub(crate) const MESSAGE: &str = "Service State is unavailable.";
pub(crate) const INSPECT: &str = "agent-browser service recover --json";

pub(crate) const READ_FAILURE_PREFIX: &str = "service_state_unavailable:";

/// Mark errors at the first Service State read, before any request effect.
pub(crate) fn mark_read_failure(error: String) -> String {
    format!("{READ_FAILURE_PREFIX}{error}")
}

pub(crate) fn marked_read_failure(error: &str) -> Option<&str> {
    error.strip_prefix(READ_FAILURE_PREFIX)
}

pub(crate) fn is_offline_command(args: &[String]) -> bool {
    args.first().map(String::as_str) == Some("service")
        && args.get(1).map(String::as_str) == Some("recover")
}

/// Expose a stable obstacle and local command. Storage errors may contain
/// server paths. A pre-dispatch refusal settles only this invocation.
pub(crate) fn unavailable(error: &str) -> Value {
    let obstacle = if error.contains("lock_timeout") || error.contains("database is locked") {
        "service_state_busy"
    } else {
        "service_state_read_failed"
    };
    json!({
        "success": false,
        "error": MESSAGE,
        "recovery": {
            "code": "service_state_unavailable",
            "obstacle": obstacle,
            "knownEffects": "none",
            "priorEffects": "unknown",
            "nextAction": INSPECT,
        }
    })
}

/// Owner-local action. It uses the configured home store identity and accepts
/// neither an arbitrary path nor request material to replay.
pub(crate) fn run(args: &[String], flags: &Flags) -> Result<Value, String> {
    if flags.cli_session || flags.cli_profile || flags.cli_runtime_profile {
        return Err(
            "service_recover_is_global: omit --session, --profile and --runtime-profile".into(),
        );
    }
    let restore = match args {
        [] => false,
        [flag] if flag == "--restore" => true,
        _ => return Err("Usage: agent-browser service recover [--restore] [--json]".into()),
    };
    crate::native::service_store::offline_recovery(restore)
}
