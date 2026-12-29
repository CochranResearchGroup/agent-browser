use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::env;
use std::io::{self, BufRead};

use crate::color;
use crate::flags::{launch_config_status, Flags};
use crate::native::service_contracts::{
    DESKTOP_CAPTURE_DEFAULT_MAX_BYTES, DESKTOP_CAPTURE_HARD_MAX_BYTES,
};
use crate::native::service_request::{
    apply_service_request_attribution, normalize_service_request, ServiceRequestFallbackPrincipal,
    ServiceRequestNormalization, ServiceRequestPrincipalSource,
};
use crate::validation::{is_valid_session_name, session_name_error};

/// Error type for command parsing with contextual information
#[derive(Debug)]
pub enum ParseError {
    /// Command does not exist
    UnknownCommand { command: String },
    /// Command exists but subcommand is invalid
    UnknownSubcommand {
        subcommand: String,
        valid_options: &'static [&'static str],
    },
    /// Command/subcommand exists but required arguments are missing
    MissingArguments {
        context: String,
        usage: &'static str,
    },
    /// Argument exists but has an invalid value
    InvalidValue {
        message: String,
        usage: &'static str,
    },
    /// Invalid session name (path traversal or invalid characters)
    InvalidSessionName { name: String },
}

impl ParseError {
    pub fn format(&self) -> String {
        match self {
            ParseError::UnknownCommand { command } => {
                format!("Unknown command: {}", command)
            }
            ParseError::UnknownSubcommand {
                subcommand,
                valid_options,
            } => {
                format!(
                    "Unknown subcommand: {}\nValid options: {}",
                    subcommand,
                    valid_options.join(", ")
                )
            }
            ParseError::MissingArguments { context, usage } => {
                format!(
                    "Missing arguments for: {}\nUsage: agent-browser {}",
                    context, usage
                )
            }
            ParseError::InvalidValue { message, usage } => {
                format!("{}\nUsage: agent-browser {}", message, usage)
            }
            ParseError::InvalidSessionName { name } => session_name_error(name),
        }
    }
}

pub fn gen_id() -> String {
    format!(
        "r{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros()
            % 1000000
    )
}

const SERVICE_PROFILE_VERIFY_SEEDING_USAGE: &str = "service profiles <profile-id> verify-seeding <target-service-id> [--state <fresh|stale|seeded_unknown_freshness|blocked_by_attached_devtools>] [--evidence <text>] [--account-id <id>] [--account-ids <id,id>] [--last-verified-at <rfc3339>] [--freshness-expires-at <rfc3339>] [--no-authenticated-service-update]";
const SERVICE_PROFILE_LOOKUP_USAGE: &str = "service profiles lookup [--search <text>] [--hostname <host>] [--profile-id <id>] [--profile-name <name>] [--service-name <name>] [--target-service-id <id>] [--site-id <id>] [--login-id <id>] [--account-id <id>] [--authentication-state <state>] [--freshness-state <state>] [--tag <tag>] [--url <url>] [--readiness-profile-id <id>] [--browser-build <stock_chrome|chromiumQ|cdp_free_headed>]";
const SERVICE_PROFILE_LEASES_USAGE: &str = "service leases [doctor|capability-status --principal-id <id> --profile-id <id>|register --principal-id <id> --profile-id <id> --capability-out <absolute-path> [--display-name <name>] [--registered-by <name>]|rotate-capability --principal-id <id> --profile-id <id> --expected-capability-id <id> --expected-registry-revision <n> --capability-out <absolute-path> [--display-name <name>] [--registered-by <name>]|<lease-id> [inspect|explain|rejoin|renew|release|recover plan|recover apply] [--revision <revision>] [--capability-file <absolute-path>] [--expires-at <rfc3339>] [--idempotency-key <key>] [--plan-file <absolute-path>] [--service-name <name>] [--agent-name <name>] [--task-name <name>]]";
const SERVICE_PROFILE_RECOVERY_USAGE: &str = "service recovery <acquire --profile-id <id> --capability-file <absolute-path> [--expires-at <rfc3339>] [--idempotency-key <key>] [--target-service-id <id>] [--service-name <name>] [--agent-name <name>] [--task-name <name>]|plan --profile-id <id> --capability-file <absolute-path> --expires-at <rfc3339> [--idempotency-key <key>] [--target-service-id <id>] [--service-name <name>] [--agent-name <name>] [--task-name <name>]|apply --plan-file <absolute-path> --capability-file <absolute-path> --session-name <daemon-route>|status <recovery-id> --capability-file <absolute-path>>";
const SERVICE_PROFILE_REPAIR_USAGE: &str = "service profiles <profile-id> repair [--apply --plan <absolute-path> --session-name <daemon-route>] --capability-file <absolute-path> [--expires-at <rfc3339>] [--idempotency-key <key>] [--target-service-id <id>] [--service-name <name>] [--agent-name <name>] [--task-name <name>]";
const SERVICE_PROFILE_RESET_USAGE: &str = "service profiles <profile-id> reset --scope <runtime|authentication|profile-data> [--target-service-id <id>] [--apply --plan <absolute-path>] --capability-file <absolute-path> [--expires-at <rfc3339>] [--idempotency-key <key>]";

const SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE: &str = "service browser-capability preflight --browser-build <stock_chrome|chromiumQ|cdp_free_headed> [--target-service-id <id>] [--site-id <id>] [--login-id <id>] [--account-id <id>] [--url <url>] [--runtime-profile <id>] [--profile <path>] [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--headed|--headless] [--cdp-free]";

const SERVICE_BROWSER_CAPABILITY_GUIDE_USAGE: &str = "service browser-capability guide [--browser-build <stock_chrome|chromiumQ|cdp_free_headed>] [--target-service-id <id>] [--site-id <id>] [--login-id <id>] [--account-id <id>] [--service-name <name>] [--task-name <name>] [--reason <text>]";

const SERVICE_BROWSER_CAPABILITY_PREFER_USAGE: &str = "service browser-capability prefer --browser-build <stock_chrome|chromiumQ|cdp_free_headed> --preferred-executable-id <id> [--id <binding-id>] [--target-service-id <id>] [--site-id <id>] [--login-id <id>] [--account-id <id>] [--service-name <name>] [--task-name <name>] [--preferred-host-id <id>] [--preferred-capability-id <id>] [--priority <n>] [--reason <text>]";

const SERVICE_ACCESS_PLAN_USAGE: &str = "service access-plan [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--session-name <name>] [--target-service-id <id>] [--site-id <id>] [--login-id <id>] [--account-id <id>] [--url <url>] [--site-policy-id <id>] [--challenge-id <id>] [--readiness-profile-id <id>] [--runtime-profile <id>] [--browser-build <stock_chrome|chromiumQ|cdp_free_headed>] [--browser-host <local_headless|local_headed|docker_headed|remote_headed|cloud_provider|attached_existing>] [--view-stream-provider <cdp_screencast|chrome_tab_webrtc|virtual_display_webrtc|novnc|rdp_gateway|external_url>] [--control-input-provider <cdp_input|webrtc_input|vnc_input|manual_attached_desktop>] [--display-isolation <private_virtual_display|shared_display|ambient_display>]";
const SERVICE_STATE_VALIDATE_USAGE: &str = "service state validate --path <absolute-path> [--json]";
const DESKTOP_CAPTURE_USAGE: &str = "desktop capture --browser-id <id> [--max-bytes <bytes>]";
const DESKTOP_LOCATE_USAGE: &str = "desktop locate --browser-id <id> --locator-id <id> [--max-candidates <count>] [--include-visualization]";
const DESKTOP_EVIDENCE_OBSERVE_USAGE: &str = "desktop evidence observe --browser-id <id> [--episode-id <id>] [--evidence-surface stacking_or_occlusion|passkey_chooser] [--service-tab-handle-json <json> --trigger-selector <css>] [--include-frame] [--service-name <name>] [--agent-name <name>] [--task-name <name>]";
const DESKTOP_PROMPT_OBSERVE_USAGE: &str = "desktop prompt observe --browser-id <id> --prompt-profile-id p110-external-prompt-v1 [--include-visualization]";
const DESKTOP_INTERACT_USAGE: &str = "desktop interact --browser-id <id> --controller-lease-id <id> --operation-id <id> --recipe-id <p110-pointer-keyboard-v1|p110-foundation-stress-v1|p131-controlled-x11-v1|cloudflare-turnstile-v1|hcaptcha-checkbox-v1> --service-name <name> --agent-name <name> --task-name <name>";
const DESKTOP_LOCATE_DEFAULT_MAX_CANDIDATES: u64 = 8;
const DESKTOP_LOCATE_HARD_MAX_CANDIDATES: u64 = 32;

fn parse_service_profile_lookup(
    id: String,
    rest: &[&str],
    flags: &Flags,
) -> Result<Value, ParseError> {
    let mut cmd = json!({
        "id": id,
        "action": "service_profile_lookup",
        "serviceState": flags.service_state.clone(),
    });
    let mut i = 2;
    while i < rest.len() {
        let (field, label) = match rest[i] {
            "--service-name" => ("serviceName", "--service-name"),
            "--target-service-id" | "--target-service" => {
                ("targetServiceId", "--target-service-id")
            }
            "--site-id" => ("siteId", "--site-id"),
            "--login-id" => ("loginId", "--login-id"),
            "--account-id" => ("accountId", "--account-id"),
            "--profile-id" => ("profileId", "--profile-id"),
            "--profile-name" => ("profileName", "--profile-name"),
            "--hostname" => ("hostname", "--hostname"),
            "--authentication-state" => ("authenticationState", "--authentication-state"),
            "--freshness-state" => ("freshnessState", "--freshness-state"),
            "--tag" => ("tag", "--tag"),
            "--search" | "--query" => ("query", "--search"),
            "--url" => ("url", "--url"),
            "--readiness-profile-id" => ("readinessProfileId", "--readiness-profile-id"),
            "--browser-build" => ("browserBuild", "--browser-build"),
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!("Unknown flag for service profiles lookup: {}", flag),
                    usage: SERVICE_PROFILE_LOOKUP_USAGE,
                });
            }
        };
        let Some(value) = rest.get(i + 1) else {
            return Err(ParseError::InvalidValue {
                message: format!("Missing value for {}", label),
                usage: SERVICE_PROFILE_LOOKUP_USAGE,
            });
        };
        cmd[field] = if field == "browserBuild" {
            let build = crate::native::service_model::BrowserBuild::parse_label(value).ok_or_else(
                || ParseError::InvalidValue {
                    message: format!("Invalid --browser-build value: {}", value),
                    usage: SERVICE_PROFILE_LOOKUP_USAGE,
                },
            )?;
            json!(build.label())
        } else {
            json!(value)
        };
        i += 2;
    }
    Ok(cmd)
}

fn parse_service_profile_leases(
    id: String,
    rest: &[&str],
    flags: &Flags,
) -> Result<Value, ParseError> {
    if rest.len() == 1 {
        return Ok(json!({
            "id": id,
            "action": "service_profile_leases",
            "serviceState": flags.service_state.clone(),
        }));
    }
    if rest[1] == "doctor" {
        if rest.len() != 2 {
            return Err(ParseError::InvalidValue {
                message: format!("Unknown argument for service leases doctor: {}", rest[2]),
                usage: SERVICE_PROFILE_LEASES_USAGE,
            });
        }
        return Ok(json!({
            "id": id,
            "action": "service_profile_lease_doctor",
            "serviceState": flags.service_state.clone(),
        }));
    }
    if rest[1] == "watch" {
        let mut cmd = json!({
            "id": id,
            "action": "service_profile_leases",
            "serviceState": flags.service_state.clone(),
            "watch": true,
        });
        let mut i = 2;
        while i < rest.len() {
            let (field, label) = match rest[i] {
                "--interval" => ("watchIntervalMs", "--interval"),
                "--count" => ("watchCount", "--count"),
                flag => {
                    return Err(ParseError::InvalidValue {
                        message: format!("Unknown flag for service leases watch: {flag}"),
                        usage: SERVICE_PROFILE_LEASES_USAGE,
                    })
                }
            };
            let Some(raw) = rest.get(i + 1) else {
                return Err(ParseError::InvalidValue {
                    message: format!("Missing value for {label}"),
                    usage: SERVICE_PROFILE_LEASES_USAGE,
                });
            };
            let value = raw.parse::<u64>().map_err(|_| ParseError::InvalidValue {
                message: format!("Invalid {label} value: {raw}"),
                usage: SERVICE_PROFILE_LEASES_USAGE,
            })?;
            cmd[field] = json!(value);
            i += 2;
        }
        return Ok(cmd);
    }
    if rest[1] == "capability-status" {
        let mut cmd = json!({
            "id": id,
            "action": "service_profile_capability_status",
        });
        let mut i = 2;
        while i < rest.len() {
            let (field, label) = match rest[i] {
                "--principal-id" => ("principalId", "--principal-id"),
                "--profile-id" => ("profileId", "--profile-id"),
                flag => {
                    return Err(ParseError::InvalidValue {
                        message: format!(
                            "Unknown flag for service leases capability-status: {flag}"
                        ),
                        usage: SERVICE_PROFILE_LEASES_USAGE,
                    })
                }
            };
            let Some(value) = rest.get(i + 1) else {
                return Err(ParseError::InvalidValue {
                    message: format!("Missing value for {label}"),
                    usage: SERVICE_PROFILE_LEASES_USAGE,
                });
            };
            cmd[field] = json!(value);
            i += 2;
        }
        for field in ["principalId", "profileId"] {
            if cmd.get(field).is_none() {
                return Err(ParseError::InvalidValue {
                    message: format!("Missing required profile capability field: {field}"),
                    usage: SERVICE_PROFILE_LEASES_USAGE,
                });
            }
        }
        return Ok(cmd);
    }
    if rest[1] == "register" || rest[1] == "rotate-capability" {
        let rotate = rest[1] == "rotate-capability";
        let mut cmd = json!({
            "id": id,
            "action": if rotate {
                "service_profile_capability_rotate"
            } else {
                "service_profile_lease_register"
            },
        });
        let mut i = 2;
        while i < rest.len() {
            let (field, label) = match rest[i] {
                "--principal-id" => ("principalId", "--principal-id"),
                "--profile-id" => ("profileId", "--profile-id"),
                "--capability-out" => ("capabilityOut", "--capability-out"),
                "--display-name" => ("displayName", "--display-name"),
                "--registered-by" => ("registeredBy", "--registered-by"),
                "--expected-capability-id" if rotate => {
                    ("expectedCapabilityId", "--expected-capability-id")
                }
                "--expected-registry-revision" if rotate => {
                    ("expectedRegistryRevision", "--expected-registry-revision")
                }
                flag => {
                    return Err(ParseError::InvalidValue {
                        message: format!("Unknown flag for service leases {}: {flag}", rest[1]),
                        usage: SERVICE_PROFILE_LEASES_USAGE,
                    })
                }
            };
            let Some(value) = rest.get(i + 1) else {
                return Err(ParseError::InvalidValue {
                    message: format!("Missing value for {label}"),
                    usage: SERVICE_PROFILE_LEASES_USAGE,
                });
            };
            if field == "expectedRegistryRevision" {
                let revision = value.parse::<u64>().map_err(|_| ParseError::InvalidValue {
                    message: format!("Invalid --expected-registry-revision value: {value}"),
                    usage: SERVICE_PROFILE_LEASES_USAGE,
                })?;
                cmd[field] = json!(revision);
            } else {
                cmd[field] = json!(value);
            }
            i += 2;
        }
        let required = if rotate {
            &[
                "principalId",
                "profileId",
                "expectedCapabilityId",
                "expectedRegistryRevision",
                "capabilityOut",
            ][..]
        } else {
            &["principalId", "profileId", "capabilityOut"][..]
        };
        for field in required {
            if cmd.get(field).is_none() {
                return Err(ParseError::InvalidValue {
                    message: format!("Missing required profile capability field: {field}"),
                    usage: SERVICE_PROFILE_LEASES_USAGE,
                });
            }
        }
        return Ok(cmd);
    }

    let lease_id = rest[1];
    let mut operation = rest.get(2).copied().unwrap_or("inspect");
    let mut argument_start = if rest.get(2).is_some_and(|value| !value.starts_with("--")) {
        3
    } else {
        2
    };
    if matches!(operation, "reconcile" | "recover") {
        let operation_group = operation;
        operation = match rest.get(3).copied() {
            Some("plan") if operation_group == "reconcile" => "reconcile-plan",
            Some("apply") if operation_group == "reconcile" => "reconcile-apply",
            Some("plan") => "recover-plan",
            Some("apply") => "recover-apply",
            value => {
                return Err(ParseError::InvalidValue {
                    message: format!(
                        "Unknown service lease {operation_group} operation: {}",
                        value.unwrap_or("missing")
                    ),
                    usage: SERVICE_PROFILE_LEASES_USAGE,
                })
            }
        };
        argument_start = 4;
    }
    let action = match operation {
        "inspect" => "service_profile_lease_inspect",
        "explain" => "service_profile_lease_explain",
        "rejoin" => "service_profile_lease_rejoin",
        "renew" => "service_profile_lease_renew",
        "release" => "service_profile_lease_release",
        "reconcile-plan" => "service_profile_lease_reconcile_plan",
        "reconcile-apply" => "service_profile_lease_reconcile_apply",
        "recover-plan" => "service_profile_lease_recover_plan",
        "recover-apply" => "service_profile_lease_recover_apply",
        value if value.starts_with("--") => "service_profile_lease_inspect",
        value => {
            return Err(ParseError::InvalidValue {
                message: format!("Unknown service lease operation: {value}"),
                usage: SERVICE_PROFILE_LEASES_USAGE,
            })
        }
    };
    let mut cmd = json!({
        "id": id,
        "action": action,
        "leaseId": lease_id,
        "serviceState": flags.service_state.clone(),
    });
    let mut i = argument_start;
    while i < rest.len() {
        let (field, label) = match rest[i] {
            "--revision" => ("leaseRevision", "--revision"),
            "--capability-file" => ("profileCapabilityFile", "--capability-file"),
            "--expires-at" => ("expiresAt", "--expires-at"),
            "--idempotency-key" => ("idempotencyKey", "--idempotency-key"),
            "--plan-file" => ("planFile", "--plan-file"),
            "--service-name" => ("serviceName", "--service-name"),
            "--agent-name" => ("agentName", "--agent-name"),
            "--task-name" => ("taskName", "--task-name"),
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!("Unknown flag for service leases {operation}: {flag}"),
                    usage: SERVICE_PROFILE_LEASES_USAGE,
                })
            }
        };
        let Some(value) = rest.get(i + 1) else {
            return Err(ParseError::InvalidValue {
                message: format!("Missing value for {label}"),
                usage: SERVICE_PROFILE_LEASES_USAGE,
            });
        };
        cmd[field] = json!(value);
        i += 2;
    }
    if matches!(
        operation,
        "rejoin"
            | "renew"
            | "release"
            | "reconcile-plan"
            | "reconcile-apply"
            | "recover-plan"
            | "recover-apply"
    ) {
        let required_fields: &[&str] = if operation == "recover-apply" {
            &["profileCapabilityFile"]
        } else {
            &["leaseRevision", "profileCapabilityFile"]
        };
        for field in required_fields {
            if cmd.get(field).is_none() {
                return Err(ParseError::InvalidValue {
                    message: format!("Missing required service lease mutation field: {field}"),
                    usage: SERVICE_PROFILE_LEASES_USAGE,
                });
            }
        }
        if matches!(operation, "renew" | "reconcile-plan") && cmd.get("expiresAt").is_none() {
            return Err(ParseError::InvalidValue {
                message: "Missing required service lease renewal field: expiresAt".to_string(),
                usage: SERVICE_PROFILE_LEASES_USAGE,
            });
        }
        if matches!(operation, "reconcile-apply" | "recover-apply") && cmd.get("planFile").is_none()
        {
            return Err(ParseError::InvalidValue {
                message: "Missing required service lease plan apply field: planFile".to_string(),
                usage: SERVICE_PROFILE_LEASES_USAGE,
            });
        }
    } else if cmd.get("leaseRevision").is_some()
        || cmd.get("profileCapabilityFile").is_some()
        || cmd.get("expiresAt").is_some()
    {
        return Err(ParseError::InvalidValue {
            message: "Mutation flags require rejoin, renew, or release".to_string(),
            usage: SERVICE_PROFILE_LEASES_USAGE,
        });
    }
    Ok(cmd)
}

fn parse_service_profile_recovery(
    id: String,
    rest: &[&str],
    flags: &Flags,
) -> Result<Value, ParseError> {
    let operation = rest.get(1).copied().unwrap_or("");
    let action = match operation {
        "acquire" => "service_profile_acquire",
        "plan" => "service_profile_recovery_plan",
        "apply" => "service_profile_recovery_apply",
        "status" => "service_profile_recovery_status",
        value => {
            return Err(ParseError::InvalidValue {
                message: format!("Unknown service recovery operation: {value}"),
                usage: SERVICE_PROFILE_RECOVERY_USAGE,
            })
        }
    };
    let mut command = json!({
        "id": id,
        "action": action,
        "serviceState": flags.service_state.clone(),
    });
    if operation != "acquire" {
        if let Some(session_name) = flags.session_name.as_ref() {
            command["sessionName"] = json!(session_name);
        }
    }
    let mut index = 2;
    if operation == "status" {
        let Some(recovery_id) = rest.get(index).filter(|value| !value.starts_with("--")) else {
            return Err(ParseError::InvalidValue {
                message: "Missing recovery id for service recovery status".to_string(),
                usage: SERVICE_PROFILE_RECOVERY_USAGE,
            });
        };
        command["recoveryId"] = json!(recovery_id);
        index += 1;
    }
    while index < rest.len() {
        let (field, label, append) = match rest[index] {
            "--profile-id" => ("profileId", "--profile-id", false),
            "--capability-file" => ("profileCapabilityFile", "--capability-file", false),
            "--expires-at" => ("expiresAt", "--expires-at", false),
            "--idempotency-key" => ("idempotencyKey", "--idempotency-key", false),
            "--plan-file" => ("planFile", "--plan-file", false),
            "--session-name" => ("sessionName", "--session-name", false),
            "--target-service-id" => ("targetServiceIds", "--target-service-id", true),
            "--service-name" => ("serviceName", "--service-name", false),
            "--agent-name" => ("agentName", "--agent-name", false),
            "--task-name" => ("taskName", "--task-name", false),
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!("Unknown flag for service recovery {operation}: {flag}"),
                    usage: SERVICE_PROFILE_RECOVERY_USAGE,
                })
            }
        };
        let Some(value) = rest.get(index + 1) else {
            return Err(ParseError::InvalidValue {
                message: format!("Missing value for {label}"),
                usage: SERVICE_PROFILE_RECOVERY_USAGE,
            });
        };
        if append {
            if command.get(field).is_none() {
                command[field] = json!([]);
            }
            command[field]
                .as_array_mut()
                .expect("service recovery repeated field must be an array")
                .push(json!(value));
        } else {
            command[field] = json!(value);
        }
        index += 2;
    }
    let required = match operation {
        "acquire" => &["profileId", "profileCapabilityFile"][..],
        "plan" => &["profileId", "profileCapabilityFile", "expiresAt"][..],
        "apply" => &["planFile", "profileCapabilityFile", "sessionName"][..],
        "status" => &["recoveryId", "profileCapabilityFile"][..],
        _ => unreachable!(),
    };
    for field in required {
        if command.get(field).is_none() {
            return Err(ParseError::InvalidValue {
                message: format!("Missing required service recovery field: {field}"),
                usage: SERVICE_PROFILE_RECOVERY_USAGE,
            });
        }
    }
    Ok(command)
}

fn parse_service_profile_repair(
    id: String,
    profile_id: &str,
    rest: &[&str],
    flags: &Flags,
) -> Result<Value, ParseError> {
    let mut apply = false;
    let mut command = json!({
        "id": id,
        "action": "service_profile_repair_plan",
        "profileId": profile_id,
        "serviceState": flags.service_state.clone(),
    });
    if let Some(session_name) = flags.session_name.as_ref() {
        command["sessionName"] = json!(session_name);
    }
    let mut index = 3;
    while index < rest.len() {
        if rest[index] == "--apply" {
            apply = true;
            command["action"] = json!("service_profile_repair_apply");
            index += 1;
            continue;
        }
        let (field, label, append) = match rest[index] {
            "--plan" | "--plan-file" => ("planFile", "--plan", false),
            "--capability-file" => ("profileCapabilityFile", "--capability-file", false),
            "--expires-at" => ("expiresAt", "--expires-at", false),
            "--idempotency-key" => ("idempotencyKey", "--idempotency-key", false),
            "--session-name" => ("sessionName", "--session-name", false),
            "--target-service-id" => ("targetServiceIds", "--target-service-id", true),
            "--service-name" => ("serviceName", "--service-name", false),
            "--agent-name" => ("agentName", "--agent-name", false),
            "--task-name" => ("taskName", "--task-name", false),
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!("Unknown flag for service profile repair: {flag}"),
                    usage: SERVICE_PROFILE_REPAIR_USAGE,
                })
            }
        };
        let Some(value) = rest.get(index + 1) else {
            return Err(ParseError::InvalidValue {
                message: format!("Missing value for {label}"),
                usage: SERVICE_PROFILE_REPAIR_USAGE,
            });
        };
        if append {
            command
                .as_object_mut()
                .expect("profile repair command must be an object")
                .entry(field)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .expect("profile repair repeated field must be an array")
                .push(json!(value));
        } else {
            command[field] = json!(value);
        }
        index += 2;
    }
    for field in if apply {
        &["planFile", "profileCapabilityFile", "sessionName"][..]
    } else {
        &["profileCapabilityFile"][..]
    } {
        if command.get(field).is_none() {
            return Err(ParseError::InvalidValue {
                message: format!("Missing required service profile repair field: {field}"),
                usage: SERVICE_PROFILE_REPAIR_USAGE,
            });
        }
    }
    Ok(command)
}

fn parse_service_profile_reset(
    id: String,
    profile_id: &str,
    rest: &[&str],
    flags: &Flags,
) -> Result<Value, ParseError> {
    let mut apply = false;
    let mut command = json!({
        "id": id,
        "action": "service_profile_reset_plan",
        "profileId": profile_id,
        "serviceState": flags.service_state.clone(),
    });
    let mut index = 3;
    while index < rest.len() {
        if rest[index] == "--apply" {
            apply = true;
            command["action"] = json!("service_profile_reset_apply");
            index += 1;
            continue;
        }
        let (field, label) = match rest[index] {
            "--scope" => ("scope", "--scope"),
            "--target-service-id" => ("targetServiceId", "--target-service-id"),
            "--plan" | "--plan-file" => ("planFile", "--plan"),
            "--capability-file" => ("profileCapabilityFile", "--capability-file"),
            "--expires-at" => ("expiresAt", "--expires-at"),
            "--idempotency-key" => ("idempotencyKey", "--idempotency-key"),
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!("Unknown flag for service profile reset: {flag}"),
                    usage: SERVICE_PROFILE_RESET_USAGE,
                })
            }
        };
        let Some(value) = rest.get(index + 1) else {
            return Err(ParseError::InvalidValue {
                message: format!("Missing value for {label}"),
                usage: SERVICE_PROFILE_RESET_USAGE,
            });
        };
        command[field] = json!(value);
        index += 2;
    }
    for field in if apply {
        &["planFile", "profileCapabilityFile"][..]
    } else {
        &["scope", "profileCapabilityFile"][..]
    } {
        if command.get(field).is_none() {
            return Err(ParseError::InvalidValue {
                message: format!("Missing required service profile reset field: {field}"),
                usage: SERVICE_PROFILE_RESET_USAGE,
            });
        }
    }
    if !apply && command["scope"] == "authentication" && command.get("targetServiceId").is_none() {
        return Err(ParseError::InvalidValue {
            message: "Authentication reset requires --target-service-id".to_string(),
            usage: SERVICE_PROFILE_RESET_USAGE,
        });
    }
    Ok(command)
}

const REMOTE_VIEW_OPEN_USAGE: &str = "remote-view open [url] [--url <url>] [--runtime-profile <id>] [--browser-build <stock_chrome|chromiumQ|cdp_free_headed>] [--view-stream-provider <rdp_gateway>] [--provider <rdp_gateway>] [--profile <path>] [--route-pool-entry-id <id>] [--route-pool-entry-json <json>] [--route-id <id>] [--display <name>] [--display-allocation-id <id>] [--browser-id <id>] [--session-name <name>] [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--origin-kind <kind>] [--job-timeout-ms <ms>] [--manual-login-launch] [--dry-run]";

fn remote_view_route_pool_from_env_value(raw: Option<String>) -> Result<Option<Value>, ParseError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let value = serde_json::from_str::<Value>(&raw).map_err(|err| ParseError::InvalidValue {
        message: format!("Invalid AGENT_BROWSER_RDP_ROUTE_POOL_JSON value: {}", err),
        usage: REMOTE_VIEW_OPEN_USAGE,
    })?;
    if !value.is_array() {
        return Err(ParseError::InvalidValue {
            message: "Invalid AGENT_BROWSER_RDP_ROUTE_POOL_JSON value: expected a JSON array"
                .to_string(),
            usage: REMOTE_VIEW_OPEN_USAGE,
        });
    }
    Ok(Some(value))
}

fn remote_view_route_pool_from_env() -> Result<Option<Value>, ParseError> {
    remote_view_route_pool_from_env_value(env::var("AGENT_BROWSER_RDP_ROUTE_POOL_JSON").ok())
}

fn apply_explicit_global_launch_routing_flags(cmd: &mut Value, flags: &Flags) {
    if flags.cli_profile && cmd.get("profile").is_none() {
        if let Some(profile) = flags.profile.as_deref() {
            cmd["profile"] = json!(profile);
        }
    }
    if flags.cli_runtime_profile && cmd.get("runtimeProfile").is_none() {
        if let Some(runtime_profile) = flags.runtime_profile.as_deref() {
            cmd["runtimeProfile"] = json!(runtime_profile);
        }
    }
    if flags.cli_browser_build && cmd.get("browserBuild").is_none() {
        if let Some(browser_build) = flags.browser_build.as_deref() {
            cmd["browserBuild"] = json!(browser_build);
        }
    }
    if flags.cli_browser_host && cmd.get("browserHost").is_none() {
        if let Some(browser_host) = flags.browser_host.as_deref() {
            cmd["browserHost"] = json!(browser_host);
        }
    }
    if flags.cli_view_stream_provider && cmd.get("viewStreamProvider").is_none() {
        if let Some(view_stream_provider) = flags.view_stream_provider.as_deref() {
            cmd["viewStreamProvider"] = json!(view_stream_provider);
        }
    }
    if flags.cli_control_input_provider && cmd.get("controlInputProvider").is_none() {
        if let Some(control_input_provider) = flags.control_input_provider.as_deref() {
            cmd["controlInputProvider"] = json!(control_input_provider);
        }
    }
    if flags.cli_display_isolation && cmd.get("displayIsolation").is_none() {
        if let Some(display_isolation) = flags.display_isolation.as_deref() {
            cmd["displayIsolation"] = json!(display_isolation);
        }
    }
}

fn parse_service_access_plan(
    id: String,
    rest: &[&str],
    flags: &Flags,
) -> Result<Value, ParseError> {
    let mut cmd = json!({
        "id": id,
        "action": "service_access_plan",
        "serviceState": flags.service_state.clone(),
    });
    if let Some(session_name) = flags.session_name.as_ref() {
        cmd["sessionName"] = json!(session_name);
    }
    let mut i = 1;
    while i < rest.len() {
        match rest[i] {
            "--service-name" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --service-name".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                cmd["serviceName"] = json!(value);
                i += 1;
            }
            "--agent-name" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --agent-name".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                cmd["agentName"] = json!(value);
                i += 1;
            }
            "--task-name" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --task-name".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                cmd["taskName"] = json!(value);
                i += 1;
            }
            "--session-name" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --session-name".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                cmd["sessionName"] = json!(value);
                i += 1;
            }
            "--target-service-id" | "--target-service" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --target-service-id".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                cmd["targetServiceId"] = json!(value);
                i += 1;
            }
            "--site-id" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --site-id".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                cmd["siteId"] = json!(value);
                i += 1;
            }
            "--login-id" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --login-id".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                cmd["loginId"] = json!(value);
                i += 1;
            }
            "--account-id" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --account-id".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                cmd["accountId"] = json!(value);
                i += 1;
            }
            "--url" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --url".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                cmd["url"] = json!(value);
                i += 1;
            }
            "--site-policy-id" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --site-policy-id".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                cmd["sitePolicyId"] = json!(value);
                i += 1;
            }
            "--challenge-id" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --challenge-id".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                cmd["challengeId"] = json!(value);
                i += 1;
            }
            "--readiness-profile-id" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --readiness-profile-id".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                cmd["readinessProfileId"] = json!(value);
                i += 1;
            }
            "--runtime-profile" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --runtime-profile".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                cmd["runtimeProfile"] = json!(value);
                i += 1;
            }
            "--browser-build" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --browser-build".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                match crate::native::service_model::BrowserBuild::parse_label(value) {
                    Some(build) => cmd["browserBuild"] = json!(build.label()),
                    None => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Invalid --browser-build value: {}", value),
                            usage: SERVICE_ACCESS_PLAN_USAGE,
                        });
                    }
                }
                i += 1;
            }
            "--browser-host" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --browser-host".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                match *value {
                    "local_headless" | "local_headed" | "docker_headed" | "remote_headed"
                    | "cloud_provider" | "attached_existing" => cmd["browserHost"] = json!(value),
                    _ => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Invalid --browser-host value: {}", value),
                            usage: SERVICE_ACCESS_PLAN_USAGE,
                        });
                    }
                }
                i += 1;
            }
            "--view-stream-provider" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --view-stream-provider".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                match *value {
                    "cdp_screencast"
                    | "chrome_tab_webrtc"
                    | "virtual_display_webrtc"
                    | "novnc"
                    | "rdp_gateway"
                    | "external_url" => cmd["viewStreamProvider"] = json!(value),
                    _ => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Invalid --view-stream-provider value: {}", value),
                            usage: SERVICE_ACCESS_PLAN_USAGE,
                        });
                    }
                }
                i += 1;
            }
            "--control-input-provider" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --control-input-provider".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                match *value {
                    "cdp_input" | "webrtc_input" | "vnc_input" | "manual_attached_desktop" => {
                        cmd["controlInputProvider"] = json!(value)
                    }
                    _ => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Invalid --control-input-provider value: {}", value),
                            usage: SERVICE_ACCESS_PLAN_USAGE,
                        });
                    }
                }
                i += 1;
            }
            "--display-isolation" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --display-isolation".to_string(),
                        usage: SERVICE_ACCESS_PLAN_USAGE,
                    });
                };
                match *value {
                    "private_virtual_display" | "shared_display" | "ambient_display" => {
                        cmd["displayIsolation"] = json!(value)
                    }
                    _ => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Invalid --display-isolation value: {}", value),
                            usage: SERVICE_ACCESS_PLAN_USAGE,
                        });
                    }
                }
                i += 1;
            }
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!("Unknown flag for service access-plan: {}", flag),
                    usage: SERVICE_ACCESS_PLAN_USAGE,
                });
            }
        }
        i += 1;
    }
    if flags.cli_browser_host && cmd.get("browserHost").is_none() {
        if let Some(browser_host) = flags.browser_host.as_deref() {
            cmd["browserHost"] = json!(browser_host);
        }
    }
    if flags.cli_view_stream_provider && cmd.get("viewStreamProvider").is_none() {
        if let Some(view_stream_provider) = flags.view_stream_provider.as_deref() {
            cmd["viewStreamProvider"] = json!(view_stream_provider);
        }
    }
    if flags.cli_control_input_provider && cmd.get("controlInputProvider").is_none() {
        if let Some(control_input_provider) = flags.control_input_provider.as_deref() {
            cmd["controlInputProvider"] = json!(control_input_provider);
        }
    }
    if flags.cli_display_isolation && cmd.get("displayIsolation").is_none() {
        if let Some(display_isolation) = flags.display_isolation.as_deref() {
            cmd["displayIsolation"] = json!(display_isolation);
        }
    }
    if flags.cli_runtime_profile && cmd.get("runtimeProfile").is_none() {
        if let Some(runtime_profile) = flags.runtime_profile.as_deref() {
            cmd["runtimeProfile"] = json!(runtime_profile);
        }
    }
    Ok(cmd)
}

fn parse_service_browser_capability_preflight(
    id: String,
    rest: &[&str],
    flags: &Flags,
) -> Result<Value, ParseError> {
    if rest.get(1).copied() != Some("preflight") {
        return Err(ParseError::InvalidValue {
            message: "Expected service browser-capability preflight".to_string(),
            usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
        });
    }
    let mut cmd = json!({
        "id": id,
        "action": "service_browser_capability_preflight",
        "serviceState": flags.service_state.clone(),
    });
    let mut i = 2;
    while i < rest.len() {
        match rest[i] {
            "--browser-build" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --browser-build".to_string(),
                        usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
                    });
                };
                match crate::native::service_model::BrowserBuild::parse_label(value) {
                    Some(build) => cmd["browserBuild"] = json!(build.label()),
                    None => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Invalid --browser-build value: {}", value),
                            usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
                        });
                    }
                }
                i += 1;
            }
            "--target-service-id" | "--target-service" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --target-service-id".to_string(),
                        usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
                    });
                };
                cmd["targetServiceId"] = json!(value);
                i += 1;
            }
            "--site-id" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --site-id".to_string(),
                        usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
                    });
                };
                cmd["siteId"] = json!(value);
                i += 1;
            }
            "--login-id" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --login-id".to_string(),
                        usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
                    });
                };
                cmd["loginId"] = json!(value);
                i += 1;
            }
            "--account-id" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --account-id".to_string(),
                        usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
                    });
                };
                cmd["accountId"] = json!(value);
                i += 1;
            }
            "--url" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --url".to_string(),
                        usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
                    });
                };
                cmd["url"] = json!(value);
                i += 1;
            }
            "--runtime-profile" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --runtime-profile".to_string(),
                        usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
                    });
                };
                cmd["runtimeProfile"] = json!(value);
                i += 1;
            }
            "--profile" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --profile".to_string(),
                        usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
                    });
                };
                cmd["profile"] = json!(value);
                i += 1;
            }
            "--service-name" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --service-name".to_string(),
                        usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
                    });
                };
                cmd["serviceName"] = json!(value);
                i += 1;
            }
            "--agent-name" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --agent-name".to_string(),
                        usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
                    });
                };
                cmd["agentName"] = json!(value);
                i += 1;
            }
            "--task-name" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --task-name".to_string(),
                        usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
                    });
                };
                cmd["taskName"] = json!(value);
                i += 1;
            }
            "--headed" => {
                cmd["headless"] = json!(false);
            }
            "--headless" => {
                cmd["headless"] = json!(true);
            }
            "--cdp-free" => {
                cmd["requiresCdpFree"] = json!(true);
                cmd["cdpAttachmentAllowed"] = json!(false);
                cmd["headless"] = json!(false);
            }
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!(
                        "Unknown flag for service browser-capability preflight: {}",
                        flag
                    ),
                    usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
                });
            }
        }
        i += 1;
    }
    // These options are also global launch flags, so the top-level CLI parser
    // removes them from the nested command arguments before this parser runs.
    // Preserve their explicit CLI values for the documented no-launch gate.
    if flags.cli_browser_build && cmd.get("browserBuild").is_none() {
        if let Some(browser_build) = flags.browser_build.as_deref() {
            cmd["browserBuild"] = json!(browser_build);
        }
    }
    if flags.cli_runtime_profile && cmd.get("runtimeProfile").is_none() {
        if let Some(runtime_profile) = flags.runtime_profile.as_deref() {
            cmd["runtimeProfile"] = json!(runtime_profile);
        }
    }
    if flags.cli_profile && cmd.get("profile").is_none() {
        if let Some(profile) = flags.profile.as_deref() {
            cmd["profile"] = json!(profile);
        }
    }
    if flags.cli_headed && cmd.get("headless").is_none() {
        cmd["headless"] = json!(!flags.headed);
    }
    if cmd.get("browserBuild").is_none() {
        return Err(ParseError::MissingArguments {
            context: "service browser-capability preflight".to_string(),
            usage: SERVICE_BROWSER_CAPABILITY_PREFLIGHT_USAGE,
        });
    }
    Ok(cmd)
}

fn parse_service_browser_capability_guide(
    id: String,
    rest: &[&str],
    flags: &Flags,
) -> Result<Value, ParseError> {
    if rest.get(1).copied() != Some("guide") {
        return Err(ParseError::InvalidValue {
            message: "Expected service browser-capability guide".to_string(),
            usage: SERVICE_BROWSER_CAPABILITY_GUIDE_USAGE,
        });
    }
    let mut cmd = json!({
        "id": id,
        "action": "service_browser_capability_preference_guide",
        "serviceState": flags.service_state.clone(),
    });

    let mut i = 2;
    while i < rest.len() {
        match rest[i] {
            "--browser-build" => {
                let value = required_next(
                    rest,
                    i,
                    "--browser-build",
                    SERVICE_BROWSER_CAPABILITY_GUIDE_USAGE,
                )?;
                match crate::native::service_model::BrowserBuild::parse_label(&value) {
                    Some(build) => cmd["browserBuild"] = json!(build.label()),
                    None => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Invalid --browser-build value: {}", value),
                            usage: SERVICE_BROWSER_CAPABILITY_GUIDE_USAGE,
                        });
                    }
                }
                i += 1;
            }
            "--target-service-id" | "--target-service" | "--site-id" | "--login-id" => {
                cmd["targetServiceId"] = json!(required_next(
                    rest,
                    i,
                    rest[i],
                    SERVICE_BROWSER_CAPABILITY_GUIDE_USAGE,
                )?);
                i += 1;
            }
            "--account-id" => {
                cmd["accountId"] = json!(required_next(
                    rest,
                    i,
                    "--account-id",
                    SERVICE_BROWSER_CAPABILITY_GUIDE_USAGE,
                )?);
                i += 1;
            }
            "--service-name" => {
                cmd["serviceName"] = json!(required_next(
                    rest,
                    i,
                    "--service-name",
                    SERVICE_BROWSER_CAPABILITY_GUIDE_USAGE,
                )?);
                i += 1;
            }
            "--task-name" => {
                cmd["taskName"] = json!(required_next(
                    rest,
                    i,
                    "--task-name",
                    SERVICE_BROWSER_CAPABILITY_GUIDE_USAGE,
                )?);
                i += 1;
            }
            "--reason" => {
                cmd["reason"] = json!(required_next(
                    rest,
                    i,
                    "--reason",
                    SERVICE_BROWSER_CAPABILITY_GUIDE_USAGE,
                )?);
                i += 1;
            }
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!(
                        "Unknown flag for service browser-capability guide: {}",
                        flag
                    ),
                    usage: SERVICE_BROWSER_CAPABILITY_GUIDE_USAGE,
                });
            }
        }
        i += 1;
    }

    if flags.cli_browser_build && cmd.get("browserBuild").is_none() {
        if let Some(browser_build) = flags.browser_build.as_deref() {
            cmd["browserBuild"] = json!(browser_build);
        }
    }

    Ok(cmd)
}

fn parse_service_browser_capability_prefer(
    id: String,
    rest: &[&str],
    flags: &Flags,
) -> Result<Value, ParseError> {
    if rest.get(1).copied() != Some("prefer") {
        return Err(ParseError::InvalidValue {
            message: "Expected service browser-capability prefer".to_string(),
            usage: SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
        });
    }
    let mut binding_id: Option<String> = None;
    let mut browser_build: Option<String> = None;
    let mut preferred_executable_id: Option<String> = None;
    let mut preferred_host_id: Option<String> = None;
    let mut preferred_capability_id: Option<String> = None;
    let mut target_service_ids: Vec<String> = Vec::new();
    let mut account_ids: Vec<String> = Vec::new();
    let mut service_names: Vec<String> = Vec::new();
    let mut task_names: Vec<String> = Vec::new();
    let mut priority: i64 = 100;
    let mut reason = "operator_primary_browser_preference".to_string();

    let mut i = 2;
    while i < rest.len() {
        match rest[i] {
            "--id" => {
                binding_id = Some(required_next(
                    rest,
                    i,
                    "--id",
                    SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                )?);
                i += 1;
            }
            "--browser-build" => {
                let value = required_next(
                    rest,
                    i,
                    "--browser-build",
                    SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                )?;
                match crate::native::service_model::BrowserBuild::parse_label(&value) {
                    Some(build) => browser_build = Some(build.label().to_string()),
                    None => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Invalid --browser-build value: {}", value),
                            usage: SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                        });
                    }
                }
                i += 1;
            }
            "--preferred-executable-id" => {
                preferred_executable_id = Some(required_next(
                    rest,
                    i,
                    "--preferred-executable-id",
                    SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                )?);
                i += 1;
            }
            "--preferred-host-id" => {
                preferred_host_id = Some(required_next(
                    rest,
                    i,
                    "--preferred-host-id",
                    SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                )?);
                i += 1;
            }
            "--preferred-capability-id" => {
                preferred_capability_id = Some(required_next(
                    rest,
                    i,
                    "--preferred-capability-id",
                    SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                )?);
                i += 1;
            }
            "--target-service-id" | "--target-service" | "--site-id" | "--login-id" => {
                target_service_ids.push(required_next(
                    rest,
                    i,
                    rest[i],
                    SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                )?);
                i += 1;
            }
            "--account-id" => {
                account_ids.push(required_next(
                    rest,
                    i,
                    "--account-id",
                    SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                )?);
                i += 1;
            }
            "--service-name" => {
                service_names.push(required_next(
                    rest,
                    i,
                    "--service-name",
                    SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                )?);
                i += 1;
            }
            "--task-name" => {
                task_names.push(required_next(
                    rest,
                    i,
                    "--task-name",
                    SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                )?);
                i += 1;
            }
            "--priority" => {
                let value = required_next(
                    rest,
                    i,
                    "--priority",
                    SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                )?;
                priority = value.parse::<i64>().map_err(|_| ParseError::InvalidValue {
                    message: format!("Invalid --priority value: {}", value),
                    usage: SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                })?;
                if priority < 0 {
                    return Err(ParseError::InvalidValue {
                        message: "--priority must be 0 or greater".to_string(),
                        usage: SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                    });
                }
                i += 1;
            }
            "--reason" => {
                reason =
                    required_next(rest, i, "--reason", SERVICE_BROWSER_CAPABILITY_PREFER_USAGE)?;
                i += 1;
            }
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!(
                        "Unknown flag for service browser-capability prefer: {}",
                        flag
                    ),
                    usage: SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
                });
            }
        }
        i += 1;
    }

    let browser_build = browser_build.or_else(|| {
        flags
            .cli_browser_build
            .then(|| flags.browser_build.clone())
            .flatten()
    });
    let Some(browser_build) = browser_build else {
        return Err(ParseError::MissingArguments {
            context: "service browser-capability prefer".to_string(),
            usage: SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
        });
    };
    let Some(preferred_executable_id) = preferred_executable_id else {
        return Err(ParseError::MissingArguments {
            context: "service browser-capability prefer".to_string(),
            usage: SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
        });
    };
    if target_service_ids.is_empty()
        && account_ids.is_empty()
        && service_names.is_empty()
        && task_names.is_empty()
    {
        return Err(ParseError::InvalidValue {
            message: "At least one target, account, service, or task filter is required"
                .to_string(),
            usage: SERVICE_BROWSER_CAPABILITY_PREFER_USAGE,
        });
    }

    let scope = if !account_ids.is_empty() {
        "account"
    } else if !target_service_ids.is_empty() {
        "site"
    } else if !task_names.is_empty() {
        "task"
    } else {
        "service"
    };
    let record_id = binding_id.unwrap_or_else(|| {
        browser_preference_binding_id(
            &browser_build,
            &preferred_executable_id,
            &target_service_ids,
            &account_ids,
            &service_names,
            &task_names,
        )
    });
    let record = json!({
        "id": record_id.clone(),
        "scope": scope,
        "targetServiceIds": target_service_ids,
        "accountIds": account_ids,
        "serviceNames": service_names,
        "taskNames": task_names,
        "preferredHostId": preferred_host_id,
        "preferredExecutableId": preferred_executable_id,
        "preferredCapabilityId": preferred_capability_id,
        "browserBuild": browser_build,
        "priority": priority,
        "reason": reason,
        "source": "cli",
    });

    Ok(json!({
        "id": id,
        "action": "service_browser_capability_registry_upsert",
        "collection": "browserPreferenceBindings",
        "recordId": record_id,
        "record": record,
    }))
}

fn required_next(
    rest: &[&str],
    index: usize,
    flag: &str,
    usage: &'static str,
) -> Result<String, ParseError> {
    rest.get(index + 1)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ParseError::InvalidValue {
            message: format!("Missing value for {}", flag),
            usage,
        })
}

/// Parse a display-bound desktop frame request without accepting provider or
/// display routing details from the caller. The service resolves those values
/// from the retained browser, stream, route, and display-allocation identity.
fn parse_desktop_capture(id: String, rest: &[&str]) -> Result<Value, ParseError> {
    let Some("capture") = rest.first().copied() else {
        return match rest.first().copied() {
            Some(subcommand) => Err(ParseError::UnknownSubcommand {
                subcommand: subcommand.to_string(),
                valid_options: &["capture"],
            }),
            None => Err(ParseError::MissingArguments {
                context: "desktop".to_string(),
                usage: "desktop <capture>",
            }),
        };
    };

    let mut browser_id = None;
    let mut max_bytes = DESKTOP_CAPTURE_DEFAULT_MAX_BYTES;
    let mut i = 1;
    while i < rest.len() {
        match rest[i] {
            "--browser-id" => {
                let value = required_next(rest, i, "--browser-id", DESKTOP_CAPTURE_USAGE)?;
                if value.starts_with("--") {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --browser-id".to_string(),
                        usage: DESKTOP_CAPTURE_USAGE,
                    });
                }
                browser_id = Some(value);
                i += 1;
            }
            "--max-bytes" => {
                let raw = required_next(rest, i, "--max-bytes", DESKTOP_CAPTURE_USAGE)?;
                max_bytes = raw.parse::<u64>().map_err(|_| ParseError::InvalidValue {
                    message: format!("Invalid --max-bytes value: {raw}"),
                    usage: DESKTOP_CAPTURE_USAGE,
                })?;
                if max_bytes == 0 || max_bytes > DESKTOP_CAPTURE_HARD_MAX_BYTES {
                    return Err(ParseError::InvalidValue {
                        message: format!(
                            "--max-bytes must be between 1 and {DESKTOP_CAPTURE_HARD_MAX_BYTES}"
                        ),
                        usage: DESKTOP_CAPTURE_USAGE,
                    });
                }
                i += 1;
            }
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!("Unknown flag for desktop capture: {flag}"),
                    usage: DESKTOP_CAPTURE_USAGE,
                });
            }
        }
        i += 1;
    }

    let Some(browser_id) = browser_id else {
        return Err(ParseError::MissingArguments {
            context: "desktop capture".to_string(),
            usage: DESKTOP_CAPTURE_USAGE,
        });
    };

    Ok(json!({
        "id": id,
        "action": "desktop_capture",
        "browserId": browser_id,
        "format": "png",
        "maxBytes": max_bytes,
    }))
}

/// Parse a deterministic locator request against one service-bound desktop
/// frame. The caller selects a registered locator recipe, not raw pixels,
/// templates, provider routing, or an input effect.
fn parse_desktop_locate(id: String, rest: &[&str]) -> Result<Value, ParseError> {
    let mut browser_id = None;
    let mut locator_id = None;
    let mut max_candidates = DESKTOP_LOCATE_DEFAULT_MAX_CANDIDATES;
    let mut include_visualization = false;
    let mut i = 1;
    while i < rest.len() {
        match rest[i] {
            "--browser-id" => {
                let value = required_next(rest, i, "--browser-id", DESKTOP_LOCATE_USAGE)?;
                if value.starts_with("--") {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --browser-id".to_string(),
                        usage: DESKTOP_LOCATE_USAGE,
                    });
                }
                browser_id = Some(value);
                i += 1;
            }
            "--locator-id" => {
                let value = required_next(rest, i, "--locator-id", DESKTOP_LOCATE_USAGE)?;
                if value.starts_with("--") {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --locator-id".to_string(),
                        usage: DESKTOP_LOCATE_USAGE,
                    });
                }
                locator_id = Some(value);
                i += 1;
            }
            "--max-candidates" => {
                let raw = required_next(rest, i, "--max-candidates", DESKTOP_LOCATE_USAGE)?;
                max_candidates = raw.parse::<u64>().map_err(|_| ParseError::InvalidValue {
                    message: format!("Invalid --max-candidates value: {raw}"),
                    usage: DESKTOP_LOCATE_USAGE,
                })?;
                if max_candidates == 0 || max_candidates > DESKTOP_LOCATE_HARD_MAX_CANDIDATES {
                    return Err(ParseError::InvalidValue {
                        message: format!(
                            "--max-candidates must be between 1 and {DESKTOP_LOCATE_HARD_MAX_CANDIDATES}"
                        ),
                        usage: DESKTOP_LOCATE_USAGE,
                    });
                }
                i += 1;
            }
            "--include-visualization" => include_visualization = true,
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!("Unknown flag for desktop locate: {flag}"),
                    usage: DESKTOP_LOCATE_USAGE,
                });
            }
        }
        i += 1;
    }

    let Some(browser_id) = browser_id else {
        return Err(ParseError::MissingArguments {
            context: "desktop locate".to_string(),
            usage: DESKTOP_LOCATE_USAGE,
        });
    };
    let Some(locator_id) = locator_id else {
        return Err(ParseError::MissingArguments {
            context: "desktop locate".to_string(),
            usage: DESKTOP_LOCATE_USAGE,
        });
    };

    Ok(json!({
        "id": id,
        "action": "desktop_locate",
        "browserId": browser_id,
        "locator": {
            "locatorId": locator_id,
            "maxCandidates": max_candidates,
        },
        "includeVisualization": include_visualization,
    }))
}

/// Parse the repository-owned synthetic browser-external prompt observation.
/// Callers select browser identity, the fixed profile, visualization
/// preference, and service attribution only; pixels, DOM, prompt text,
/// thresholds, provider routing, and input effects stay service owned.
/// `sessionName` follows the global browser-lane convention.
fn parse_desktop_prompt_observe(
    id: String,
    rest: &[&str],
    flags: &Flags,
) -> Result<Value, ParseError> {
    if rest.get(1).copied() != Some("observe") {
        return match rest.get(1).copied() {
            Some(subcommand) => Err(ParseError::UnknownSubcommand {
                subcommand: subcommand.to_string(),
                valid_options: &["observe"],
            }),
            None => Err(ParseError::MissingArguments {
                context: "desktop prompt".to_string(),
                usage: DESKTOP_PROMPT_OBSERVE_USAGE,
            }),
        };
    }

    let mut browser_id = None;
    let mut prompt_profile_id = None;
    let mut include_visualization = false;
    let mut service_name = None;
    let mut agent_name = None;
    let mut task_name = None;
    let mut i = 2;
    while i < rest.len() {
        if rest[i] == "--include-visualization" {
            include_visualization = true;
            i += 1;
            continue;
        }

        let (slot, flag) = match rest[i] {
            "--browser-id" => (&mut browser_id, "--browser-id"),
            "--prompt-profile-id" => (&mut prompt_profile_id, "--prompt-profile-id"),
            "--service-name" => (&mut service_name, "--service-name"),
            "--agent-name" => (&mut agent_name, "--agent-name"),
            "--task-name" => (&mut task_name, "--task-name"),
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!("Unknown flag for desktop prompt observe: {flag}"),
                    usage: DESKTOP_PROMPT_OBSERVE_USAGE,
                });
            }
        };
        let value = required_next(rest, i, flag, DESKTOP_PROMPT_OBSERVE_USAGE)?;
        if value.starts_with("--") {
            return Err(ParseError::InvalidValue {
                message: format!("Missing value for {flag}"),
                usage: DESKTOP_PROMPT_OBSERVE_USAGE,
            });
        }
        *slot = Some(value);
        i += 2;
    }

    let (Some(browser_id), Some(prompt_profile_id)) = (browser_id, prompt_profile_id) else {
        return Err(ParseError::MissingArguments {
            context: "desktop prompt observe".to_string(),
            usage: DESKTOP_PROMPT_OBSERVE_USAGE,
        });
    };
    if prompt_profile_id != "p110-external-prompt-v1" {
        return Err(ParseError::InvalidValue {
            message: format!("Unsupported desktop prompt profile: {prompt_profile_id}"),
            usage: DESKTOP_PROMPT_OBSERVE_USAGE,
        });
    }

    let mut command = json!({
        "id": id,
        "action": "desktop_prompt_observe",
        "browserId": browser_id,
        "promptProfileId": prompt_profile_id,
        "includeVisualization": include_visualization,
    });
    if let Some(session_name) = flags.session_name.as_ref() {
        command["sessionName"] = json!(session_name);
    }
    if let Some(service_name) = service_name {
        command["serviceName"] = json!(service_name);
    }
    if let Some(agent_name) = agent_name {
        command["agentName"] = json!(agent_name);
    }
    if let Some(task_name) = task_name {
        command["taskName"] = json!(task_name);
    }
    Ok(command)
}

/// Parse one task-shaped read-only desktop evidence episode. The caller names
/// the evidence need and browser only; route, display, window, capture,
/// staging, and provider selection remain service owned.
fn parse_desktop_evidence_observe(
    id: String,
    rest: &[&str],
    flags: &Flags,
) -> Result<Value, ParseError> {
    if rest.get(1).copied() != Some("observe") {
        return match rest.get(1).copied() {
            Some(subcommand) => Err(ParseError::UnknownSubcommand {
                subcommand: subcommand.to_string(),
                valid_options: &["observe"],
            }),
            None => Err(ParseError::MissingArguments {
                context: "desktop evidence".to_string(),
                usage: DESKTOP_EVIDENCE_OBSERVE_USAGE,
            }),
        };
    }

    let mut browser_id = None;
    let mut episode_id = None;
    let mut service_name = None;
    let mut agent_name = None;
    let mut task_name = None;
    let mut evidence_surface = None;
    let mut service_tab_handle_json = None;
    let mut trigger_selector = None;
    let mut include_frame = false;
    let mut i = 2;
    while i < rest.len() {
        if rest[i] == "--include-frame" {
            include_frame = true;
            i += 1;
            continue;
        }
        let (slot, flag) = match rest[i] {
            "--browser-id" => (&mut browser_id, "--browser-id"),
            "--episode-id" => (&mut episode_id, "--episode-id"),
            "--service-name" => (&mut service_name, "--service-name"),
            "--agent-name" => (&mut agent_name, "--agent-name"),
            "--task-name" => (&mut task_name, "--task-name"),
            "--evidence-surface" => (&mut evidence_surface, "--evidence-surface"),
            "--service-tab-handle-json" => {
                (&mut service_tab_handle_json, "--service-tab-handle-json")
            }
            "--trigger-selector" => (&mut trigger_selector, "--trigger-selector"),
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!("Unknown flag for desktop evidence observe: {flag}"),
                    usage: DESKTOP_EVIDENCE_OBSERVE_USAGE,
                });
            }
        };
        let value = required_next(rest, i, flag, DESKTOP_EVIDENCE_OBSERVE_USAGE)?;
        if value.starts_with("--") {
            return Err(ParseError::InvalidValue {
                message: format!("Missing value for {flag}"),
                usage: DESKTOP_EVIDENCE_OBSERVE_USAGE,
            });
        }
        *slot = Some(value);
        i += 2;
    }
    let Some(browser_id) = browser_id else {
        return Err(ParseError::MissingArguments {
            context: "desktop evidence observe".to_string(),
            usage: DESKTOP_EVIDENCE_OBSERVE_USAGE,
        });
    };
    let episode_id = episode_id.unwrap_or_else(|| id.clone());
    let evidence_surface = evidence_surface.unwrap_or_else(|| "stacking_or_occlusion".to_string());
    if !matches!(
        evidence_surface.as_str(),
        "stacking_or_occlusion" | "passkey_chooser"
    ) {
        return Err(ParseError::InvalidValue {
            message: format!("Unsupported desktop evidence surface: {evidence_surface}"),
            usage: DESKTOP_EVIDENCE_OBSERVE_USAGE,
        });
    }
    let mut command = json!({
        "id": id,
        "action": "desktop_evidence_observe",
        "browserId": browser_id,
        "episodeId": episode_id,
        "evidenceSurface": evidence_surface,
        "includeFrame": include_frame,
    });
    match evidence_surface.as_str() {
        "stacking_or_occlusion" => {
            if service_tab_handle_json.is_some() || trigger_selector.is_some() {
                return Err(ParseError::InvalidValue {
                    message: "stacking_or_occlusion does not accept a service tab handle or trigger selector".to_string(),
                    usage: DESKTOP_EVIDENCE_OBSERVE_USAGE,
                });
            }
        }
        "passkey_chooser" => {
            let raw_handle =
                service_tab_handle_json.ok_or_else(|| ParseError::MissingArguments {
                    context: "passkey_chooser requires --service-tab-handle-json".to_string(),
                    usage: DESKTOP_EVIDENCE_OBSERVE_USAGE,
                })?;
            let handle = serde_json::from_str::<Value>(&raw_handle).map_err(|error| {
                ParseError::InvalidValue {
                    message: format!("Invalid service tab handle JSON: {error}"),
                    usage: DESKTOP_EVIDENCE_OBSERVE_USAGE,
                }
            })?;
            if !handle.is_object() {
                return Err(ParseError::InvalidValue {
                    message: "Service tab handle JSON must be an object".to_string(),
                    usage: DESKTOP_EVIDENCE_OBSERVE_USAGE,
                });
            }
            let selector = trigger_selector.ok_or_else(|| ParseError::MissingArguments {
                context: "passkey_chooser requires --trigger-selector".to_string(),
                usage: DESKTOP_EVIDENCE_OBSERVE_USAGE,
            })?;
            command["serviceTabHandle"] = handle;
            command["uiAction"] = json!({
                "maxActions": 1,
                "steps": [{ "type": "click", "selector": selector }]
            });
        }
        _ => unreachable!(),
    }
    if let Some(session_name) = flags.session_name.as_ref() {
        command["sessionName"] = json!(session_name);
    }
    if let Some(value) = service_name {
        command["serviceName"] = json!(value);
    }
    if let Some(value) = agent_name {
        command["agentName"] = json!(value);
    }
    if let Some(value) = task_name {
        command["taskName"] = json!(value);
    }
    Ok(command)
}

/// Parse one named guarded desktop interaction recipe with a caller-generated
/// opaque operation identity. Targets, coordinates, event plans, input text,
/// timing, and provider selection remain service owned and cannot be supplied
/// through the CLI.
fn parse_desktop_interact(id: String, rest: &[&str], flags: &Flags) -> Result<Value, ParseError> {
    let mut browser_id = None;
    let mut controller_lease_id = None;
    let mut operation_id = None;
    let mut recipe_id = None;
    let mut service_name = None;
    let mut agent_name = None;
    let mut task_name = None;
    let mut i = 1;
    while i < rest.len() {
        let (slot, flag) = match rest[i] {
            "--browser-id" => (&mut browser_id, "--browser-id"),
            "--controller-lease-id" => (&mut controller_lease_id, "--controller-lease-id"),
            "--operation-id" => (&mut operation_id, "--operation-id"),
            "--recipe-id" => (&mut recipe_id, "--recipe-id"),
            "--service-name" => (&mut service_name, "--service-name"),
            "--agent-name" => (&mut agent_name, "--agent-name"),
            "--task-name" => (&mut task_name, "--task-name"),
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!("Unknown flag for desktop interact: {flag}"),
                    usage: DESKTOP_INTERACT_USAGE,
                });
            }
        };
        let value = required_next(rest, i, flag, DESKTOP_INTERACT_USAGE)?;
        if value.starts_with("--") {
            return Err(ParseError::InvalidValue {
                message: format!("Missing value for {flag}"),
                usage: DESKTOP_INTERACT_USAGE,
            });
        }
        *slot = Some(value);
        i += 2;
    }

    let (
        Some(browser_id),
        Some(controller_lease_id),
        Some(operation_id),
        Some(recipe_id),
        Some(service_name),
        Some(agent_name),
        Some(task_name),
    ) = (
        browser_id,
        controller_lease_id,
        operation_id,
        recipe_id,
        service_name,
        agent_name,
        task_name,
    )
    else {
        return Err(ParseError::MissingArguments {
            context: "desktop interact".to_string(),
            usage: DESKTOP_INTERACT_USAGE,
        });
    };
    if !matches!(
        recipe_id.as_str(),
        "p110-pointer-keyboard-v1"
            | "p110-foundation-stress-v1"
            | "p131-controlled-x11-v1"
            | "cloudflare-turnstile-v1"
            | "hcaptcha-checkbox-v1"
    ) {
        return Err(ParseError::InvalidValue {
            message: format!("Unsupported desktop interaction recipe: {recipe_id}"),
            usage: DESKTOP_INTERACT_USAGE,
        });
    }

    let mut request = json!({
        "id": id,
        "action": "desktop_interact",
        "browserId": browser_id,
        "controllerLeaseId": controller_lease_id,
        "operationId": operation_id,
        "recipe": { "recipeId": recipe_id },
        "serviceName": service_name,
        "agentName": agent_name,
        "taskName": task_name,
    });
    if let Some(session_name) = flags.session_name.as_ref() {
        request["sessionName"] = json!(session_name);
    }
    Ok(request)
}

fn parse_desktop(id: String, rest: &[&str], flags: &Flags) -> Result<Value, ParseError> {
    match rest.first().copied() {
        Some("capture") => parse_desktop_capture(id, rest),
        Some("locate") => parse_desktop_locate(id, rest),
        Some("evidence") => parse_desktop_evidence_observe(id, rest, flags),
        Some("prompt") => parse_desktop_prompt_observe(id, rest, flags),
        Some("interact") => parse_desktop_interact(id, rest, flags),
        Some(subcommand) => Err(ParseError::UnknownSubcommand {
            subcommand: subcommand.to_string(),
            valid_options: &["capture", "locate", "evidence", "prompt", "interact"],
        }),
        None => Err(ParseError::MissingArguments {
            context: "desktop".to_string(),
            usage: "desktop <capture|locate|evidence|prompt|interact>",
        }),
    }
}

/// Parse one route-bound open, including an optional command-level timeout
/// that overrides the service control plane's shorter daemon default.
/// Only caller-selected profiles constrain admission; an implicit startup
/// default must leave the host free to allocate a disposable profile.
fn parse_remote_view_open(id: String, rest: &[&str], flags: &Flags) -> Result<Value, ParseError> {
    let mut cmd = json!({
        "id": id,
        "action": "remote_view_open",
        "browserHost": "remote_headed",
        "viewStreamProvider": "rdp_gateway",
        "controlInput": "manual_attached_desktop",
        "serviceState": flags.service_state.clone(),
    });
    if flags.cli_runtime_profile || flags.cli_profile {
        if let Some(runtime_profile) = flags.runtime_profile.as_ref() {
            cmd["runtimeProfile"] = json!(runtime_profile);
        }
        if let Some(profile) = flags.profile.as_ref() {
            cmd["profile"] = json!(profile);
        }
    }
    if let Some(display_isolation) = flags.display_isolation.as_ref() {
        cmd["displayIsolation"] = json!(display_isolation);
    }
    if let Some(session_name) = flags.session_name.as_ref() {
        cmd["sessionName"] = json!(session_name);
    }
    if let Some(browser_host) = flags.browser_host.as_ref() {
        cmd["browserHost"] = json!(browser_host);
    }
    if let Some(browser_build) = flags.browser_build.as_ref() {
        cmd["browserBuild"] = json!(browser_build);
    }
    if let Some(provider) = flags.view_stream_provider.as_ref() {
        cmd["viewStreamProvider"] = json!(provider);
    }
    if flags.cli_provider {
        if let Some(provider) = flags.provider.as_ref() {
            match provider.as_str() {
                "rdp_gateway" => {
                    if cmd
                        .get("viewStreamProvider")
                        .and_then(Value::as_str)
                        .is_some_and(|value| value != "rdp_gateway")
                    {
                        return Err(ParseError::InvalidValue {
                            message: format!(
                                "Invalid remote-view open provider combination: --provider rdp_gateway conflicts with --view-stream-provider {}",
                                cmd["viewStreamProvider"].as_str().unwrap_or("")
                            ),
                            usage: REMOTE_VIEW_OPEN_USAGE,
                        });
                    }
                    cmd["viewStreamProvider"] = json!(provider);
                    cmd["provider"] = json!(provider);
                }
                _ => {
                    return Err(ParseError::InvalidValue {
                        message: format!(
                            "Invalid --provider value for remote-view open: {}",
                            provider
                        ),
                        usage: REMOTE_VIEW_OPEN_USAGE,
                    });
                }
            }
        }
    }
    if let Some(control_input) = flags.control_input_provider.as_ref() {
        cmd["controlInput"] = json!(control_input);
    }

    let mut positional_url: Option<String> = None;
    let mut i = 1;
    while i < rest.len() {
        match rest[i] {
            "--handoff-ttl-ms" => {
                let value = required_next(rest, i, "--handoff-ttl-ms", REMOTE_VIEW_OPEN_USAGE)?;
                let ttl = value
                    .parse::<u64>()
                    .ok()
                    .filter(|ttl| *ttl > 0)
                    .ok_or_else(|| ParseError::InvalidValue {
                        message: "Expected positive handoff TTL milliseconds".into(),
                        usage: REMOTE_VIEW_OPEN_USAGE,
                    })?;
                cmd["handoffTtlMs"] = json!(ttl);
                i += 1;
            }
            "--url" => {
                let value = required_next(rest, i, "--url", REMOTE_VIEW_OPEN_USAGE)?;
                cmd["url"] = json!(normalize_cli_url(&value));
                i += 1;
            }
            "--runtime-profile" => {
                let value = required_next(rest, i, "--runtime-profile", REMOTE_VIEW_OPEN_USAGE)?;
                cmd["runtimeProfile"] = json!(value);
                i += 1;
            }
            "--browser-build" => {
                let value = required_next(rest, i, "--browser-build", REMOTE_VIEW_OPEN_USAGE)?;
                match crate::native::service_model::BrowserBuild::parse_label(&value) {
                    Some(build) => cmd["browserBuild"] = json!(build.label()),
                    None => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Invalid --browser-build value: {}", value),
                            usage: REMOTE_VIEW_OPEN_USAGE,
                        });
                    }
                }
                i += 1;
            }
            "--provider" => {
                let value = required_next(rest, i, "--provider", REMOTE_VIEW_OPEN_USAGE)?;
                match value.as_str() {
                    "rdp_gateway" => {
                        if cmd
                            .get("viewStreamProvider")
                            .and_then(Value::as_str)
                            .is_some_and(|existing| existing != value)
                        {
                            return Err(ParseError::InvalidValue {
                                message: format!(
                                    "Invalid remote-view open provider combination: --provider {} conflicts with --view-stream-provider {}",
                                    value,
                                    cmd["viewStreamProvider"].as_str().unwrap_or("")
                                ),
                                usage: REMOTE_VIEW_OPEN_USAGE,
                            });
                        }
                        cmd["viewStreamProvider"] = json!(value);
                        cmd["provider"] = json!(value);
                    }
                    _ => {
                        return Err(ParseError::InvalidValue {
                            message: format!(
                                "Invalid --provider value for remote-view open: {}",
                                value
                            ),
                            usage: REMOTE_VIEW_OPEN_USAGE,
                        });
                    }
                }
                i += 1;
            }
            "--profile" => {
                let value = required_next(rest, i, "--profile", REMOTE_VIEW_OPEN_USAGE)?;
                cmd["profile"] = json!(value);
                i += 1;
            }
            "--route-pool-entry-id" | "--pool-entry-id" => {
                let value =
                    required_next(rest, i, "--route-pool-entry-id", REMOTE_VIEW_OPEN_USAGE)?;
                cmd["routePoolEntryId"] = json!(value);
                i += 1;
            }
            "--route-pool-entry-json" => {
                let value =
                    required_next(rest, i, "--route-pool-entry-json", REMOTE_VIEW_OPEN_USAGE)?;
                let entry = serde_json::from_str::<Value>(&value).map_err(|err| {
                    ParseError::InvalidValue {
                        message: format!("Invalid --route-pool-entry-json value: {}", err),
                        usage: REMOTE_VIEW_OPEN_USAGE,
                    }
                })?;
                if let Some(entry_id) = entry.get("id").and_then(Value::as_str) {
                    cmd["routePoolEntryId"] = json!(entry_id);
                }
                cmd["routePoolEntry"] = entry;
                i += 1;
            }
            "--route-id" | "--remote-view-route-id" => {
                let value = required_next(rest, i, "--route-id", REMOTE_VIEW_OPEN_USAGE)?;
                cmd["routeId"] = json!(value);
                i += 1;
            }
            "--display" | "--remote-headed-display" => {
                let value = required_next(rest, i, "--display", REMOTE_VIEW_OPEN_USAGE)?;
                cmd["remoteHeadedDisplay"] = json!(value);
                i += 1;
            }
            "--display-allocation-id" => {
                let value =
                    required_next(rest, i, "--display-allocation-id", REMOTE_VIEW_OPEN_USAGE)?;
                cmd["displayAllocationId"] = json!(value);
                i += 1;
            }
            "--browser-id" => {
                let value = required_next(rest, i, "--browser-id", REMOTE_VIEW_OPEN_USAGE)?;
                cmd["browserId"] = json!(value);
                i += 1;
            }
            "--session-name" => {
                let value = required_next(rest, i, "--session-name", REMOTE_VIEW_OPEN_USAGE)?;
                cmd["sessionName"] = json!(value);
                i += 1;
            }
            "--service-name" => {
                let value = required_next(rest, i, "--service-name", REMOTE_VIEW_OPEN_USAGE)?;
                cmd["serviceName"] = json!(value);
                i += 1;
            }
            "--agent-name" => {
                let value = required_next(rest, i, "--agent-name", REMOTE_VIEW_OPEN_USAGE)?;
                cmd["agentName"] = json!(value);
                i += 1;
            }
            "--origin-kind" => {
                let value = required_next(rest, i, "--origin-kind", REMOTE_VIEW_OPEN_USAGE)?;
                cmd["originKind"] = json!(value);
                i += 1;
            }
            "--task-name" => {
                let value = required_next(rest, i, "--task-name", REMOTE_VIEW_OPEN_USAGE)?;
                cmd["taskName"] = json!(value);
                i += 1;
            }
            "--job-timeout-ms" => {
                let value = required_next(rest, i, "--job-timeout-ms", REMOTE_VIEW_OPEN_USAGE)?;
                let timeout_ms = value.parse::<u64>().map_err(|_| ParseError::InvalidValue {
                    message: format!(
                        "Invalid --job-timeout-ms: expected positive milliseconds, got {}",
                        value
                    ),
                    usage: REMOTE_VIEW_OPEN_USAGE,
                })?;
                if timeout_ms == 0 {
                    return Err(ParseError::InvalidValue {
                        message: "Invalid --job-timeout-ms: expected positive milliseconds, got 0"
                            .to_string(),
                        usage: REMOTE_VIEW_OPEN_USAGE,
                    });
                }
                cmd["jobTimeoutMs"] = json!(timeout_ms);
                i += 1;
            }
            "--manual-login-launch" => {
                cmd["manualLoginLaunch"] = json!(true);
            }
            "--dry-run" => {
                cmd["dryRun"] = json!(true);
            }
            value if value.starts_with('-') => {
                return Err(ParseError::InvalidValue {
                    message: format!("Unknown flag for remote-view open: {}", value),
                    usage: REMOTE_VIEW_OPEN_USAGE,
                });
            }
            value => {
                if positional_url.is_some() {
                    return Err(ParseError::InvalidValue {
                        message: format!(
                            "Unexpected positional argument for remote-view open: {}",
                            value
                        ),
                        usage: REMOTE_VIEW_OPEN_USAGE,
                    });
                }
                positional_url = Some(normalize_cli_url(value));
            }
        }
        i += 1;
    }
    if cmd.get("url").and_then(Value::as_str).is_none() {
        if let Some(url) = positional_url {
            cmd["url"] = json!(url);
        }
    }
    if cmd.get("routePoolEntry").is_none() && cmd.get("routePool").is_none() {
        if let Some(route_pool) = remote_view_route_pool_from_env()? {
            cmd["routePool"] = route_pool;
        }
    }
    crate::native::service_request::require_handoff_creation_context(&cmd).map_err(|message| {
        ParseError::InvalidValue {
            message,
            usage: REMOTE_VIEW_OPEN_USAGE,
        }
    })?;
    Ok(cmd)
}

fn normalize_cli_url(value: &str) -> String {
    let url_lower = value.to_lowercase();
    if url_lower.starts_with("http://")
        || url_lower.starts_with("https://")
        || url_lower.starts_with("about:")
        || url_lower.starts_with("data:")
        || url_lower.starts_with("file:")
        || url_lower.starts_with("chrome-extension://")
        || url_lower.starts_with("chrome://")
    {
        value.to_string()
    } else {
        format!("https://{}", value)
    }
}

fn browser_preference_binding_id(
    browser_build: &str,
    preferred_executable_id: &str,
    target_service_ids: &[String],
    account_ids: &[String],
    service_names: &[String],
    task_names: &[String],
) -> String {
    let mut parts = vec!["primary".to_string(), browser_build.to_string()];
    parts.extend(target_service_ids.iter().cloned());
    parts.extend(account_ids.iter().cloned());
    parts.extend(service_names.iter().cloned());
    parts.extend(task_names.iter().cloned());
    parts.push(preferred_executable_id.to_string());
    slug_id(&parts.join("-"))
}

fn slug_id(value: &str) -> String {
    let mut slug = String::new();
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if matches!(ch, '-' | '_' | '.') {
            slug.push(ch);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        format!("primary-browser-{}", gen_id())
    } else {
        slug.to_string()
    }
}

fn parse_service_profile_verify_seeding(
    id: String,
    rest: &[&str],
    _flags: &Flags,
) -> Result<Value, ParseError> {
    let Some(profile_id) = rest.get(1) else {
        return Err(ParseError::MissingArguments {
            context: "service profiles verify-seeding".to_string(),
            usage: SERVICE_PROFILE_VERIFY_SEEDING_USAGE,
        });
    };
    let Some(target) = rest.get(3) else {
        return Err(ParseError::MissingArguments {
            context: "service profiles verify-seeding".to_string(),
            usage: SERVICE_PROFILE_VERIFY_SEEDING_USAGE,
        });
    };
    let mut freshness = json!({
        "targetServiceId": target,
        "readinessState": "fresh",
        "readinessEvidence": "post_seeding_auth_probe_fresh",
    });
    let mut i = 4;
    while i < rest.len() {
        match rest[i] {
            "--state" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --state".to_string(),
                        usage: SERVICE_PROFILE_VERIFY_SEEDING_USAGE,
                    });
                };
                match *value {
                    "fresh"
                    | "stale"
                    | "seeded_unknown_freshness"
                    | "blocked_by_attached_devtools" => {
                        freshness["readinessState"] = json!(value);
                        if freshness
                            .get("readinessEvidence")
                            .and_then(|value| value.as_str())
                            == Some("post_seeding_auth_probe_fresh")
                            && *value != "fresh"
                        {
                            freshness["readinessEvidence"] =
                                json!(format!("post_seeding_auth_probe_{}", value));
                        }
                    }
                    _ => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Invalid --state value: {}", value),
                            usage: SERVICE_PROFILE_VERIFY_SEEDING_USAGE,
                        });
                    }
                }
                i += 1;
            }
            "--evidence" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --evidence".to_string(),
                        usage: SERVICE_PROFILE_VERIFY_SEEDING_USAGE,
                    });
                };
                freshness["readinessEvidence"] = json!(value);
                i += 1;
            }
            "--last-verified-at" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --last-verified-at".to_string(),
                        usage: SERVICE_PROFILE_VERIFY_SEEDING_USAGE,
                    });
                };
                freshness["lastVerifiedAt"] = json!(value);
                i += 1;
            }
            "--freshness-expires-at" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --freshness-expires-at".to_string(),
                        usage: SERVICE_PROFILE_VERIFY_SEEDING_USAGE,
                    });
                };
                freshness["freshnessExpiresAt"] = json!(value);
                i += 1;
            }
            "--account-id" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --account-id".to_string(),
                        usage: SERVICE_PROFILE_VERIFY_SEEDING_USAGE,
                    });
                };
                let mut accounts = freshness
                    .get("accountIds")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                accounts.push(json!(value));
                freshness["accountIds"] = Value::Array(accounts);
                i += 1;
            }
            "--account-ids" => {
                let Some(value) = rest.get(i + 1) else {
                    return Err(ParseError::InvalidValue {
                        message: "Missing value for --account-ids".to_string(),
                        usage: SERVICE_PROFILE_VERIFY_SEEDING_USAGE,
                    });
                };
                let mut accounts = freshness
                    .get("accountIds")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for account in value
                    .split(',')
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    accounts.push(json!(account));
                }
                freshness["accountIds"] = Value::Array(accounts);
                i += 1;
            }
            "--no-authenticated-service-update" => {
                freshness["updateAuthenticatedServiceIds"] = json!(false);
            }
            flag => {
                return Err(ParseError::InvalidValue {
                    message: format!("Unknown flag for service profiles verify-seeding: {}", flag),
                    usage: SERVICE_PROFILE_VERIFY_SEEDING_USAGE,
                });
            }
        }
        i += 1;
    }

    Ok(json!({
        "id": id,
        "action": "service_profile_freshness_update",
        "profileId": profile_id,
        "freshness": freshness,
    }))
}

pub fn parse_command(args: &[String], flags: &Flags) -> Result<Value, ParseError> {
    if let Some(raw) = flags.command_job_timeout_invalid.as_deref() {
        return Err(ParseError::InvalidValue {
            message: format!("Invalid --job-timeout-ms: expected positive milliseconds, got {raw}"),
            usage: "<command> [args...]",
        });
    }
    if let Some(raw) = flags.command_service_state_lock_timeout_invalid.as_deref() {
        return Err(ParseError::InvalidValue {
            message: format!(
                "Invalid --service-state-lock-timeout-ms: expected 1 to 300000 milliseconds, got {raw}"
            ),
            usage: "<command> [args...]",
        });
    }
    let mut result = parse_command_inner(args, flags)?;

    if result.get("action").and_then(Value::as_str) == Some("desktop_interact") {
        let transport_id = result
            .get("id")
            .and_then(Value::as_str)
            .expect("parsed commands carry a transport id")
            .to_string();
        let mut request = result.clone();
        request
            .as_object_mut()
            .expect("parsed command is an object")
            .remove("id");
        let normalized = normalize_service_request(ServiceRequestNormalization {
            request: &request,
            service_state: None,
            authenticated_principal: None,
            fallback_principal: Some(ServiceRequestFallbackPrincipal {
                source: ServiceRequestPrincipalSource::LocalProcess,
                principal: "local:cli",
            }),
            request_id: &transport_id,
            effective_session: Some(flags.session_name.as_deref().unwrap_or(&flags.session)),
        })
        .map_err(|issue| ParseError::InvalidValue {
            message: issue.message().to_string(),
            usage: DESKTOP_INTERACT_USAGE,
        })?;
        result = normalized.command;
        result["id"] = json!(transport_id);
        apply_service_request_attribution(&mut result, &normalized.attribution);
    }

    // Inject AGENT_BROWSER_DEFAULT_TIMEOUT into any wait-family command that
    // doesn't already carry an explicit timeout. Centralised here so that new
    // wait variants automatically inherit the default without per-variant wiring.
    if let Some(action) = result.get("action").and_then(|a| a.as_str()) {
        if action.starts_with("wait") && result.get("timeout").is_none() {
            if let Some(t) = flags.default_timeout {
                result["timeout"] = json!(t);
            }
        }
    }

    // Carry a caller-scoped deadline into the daemon worker. An
    // action-specific value remains authoritative for compatibility with
    // commands such as remote-view open.
    if result.get("jobTimeoutMs").is_none() {
        if let Some(timeout_ms) = flags.command_job_timeout_ms {
            result["jobTimeoutMs"] = json!(timeout_ms);
        }
    }
    if let Some(timeout_ms) = flags.command_service_state_lock_timeout_ms {
        result["serviceStateLockTimeoutMs"] = json!(timeout_ms);
    }

    Ok(result)
}

fn parse_command_inner(args: &[String], flags: &Flags) -> Result<Value, ParseError> {
    if args.is_empty() {
        return Err(ParseError::MissingArguments {
            context: "".to_string(),
            usage: "<command> [args...]",
        });
    }

    let cmd = args[0].as_str();
    let rest: Vec<&str> = args[1..].iter().map(|s| s.as_str()).collect();
    let id = gen_id();

    if flags.cli_annotate && cmd != "screenshot" {
        eprintln!(
            "{} --annotate only applies to the screenshot command",
            color::warning_indicator()
        );
    }

    match cmd {
        // === Navigation ===
        // Maps to "navigate" action in protocol; reflected in ACTION_CATEGORIES in action-policy.ts
        "open" | "goto" | "navigate" => {
            let url = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: cmd.to_string(),
                usage: "open <url>",
            })?;
            let url_lower = url.to_lowercase();
            let url = if url_lower.starts_with("http://")
                || url_lower.starts_with("https://")
                || url_lower.starts_with("about:")
                || url_lower.starts_with("data:")
                || url_lower.starts_with("file:")
                || url_lower.starts_with("chrome-extension://")
                || url_lower.starts_with("chrome://")
            {
                url.to_string()
            } else {
                format!("https://{}", url)
            };
            let mut nav_cmd = json!({ "id": id, "action": "navigate", "url": url });
            if let Some(service) = manual_login_preferred_service_for_url(&url, flags) {
                nav_cmd["manualLoginPreferredService"] = json!(service);
            }
            if flags.provider.is_some() {
                nav_cmd["waitUntil"] = json!("none");
            }
            if let Some(ref headers_json) = flags.headers {
                let headers =
                    serde_json::from_str::<serde_json::Value>(headers_json).map_err(|_| {
                        ParseError::InvalidValue {
                            message: format!("Invalid JSON for --headers: {}", headers_json),
                            usage: "open <url> --headers '{\"Key\": \"Value\"}'",
                        }
                    })?;
                nav_cmd["headers"] = headers;
            }
            apply_explicit_global_launch_routing_flags(&mut nav_cmd, flags);
            // Include iOS device info if specified (needed for auto-launch with existing daemon)
            if flags.provider.as_deref() == Some("ios") {
                if let Some(ref device) = flags.device {
                    nav_cmd["iosDevice"] = json!(device);
                }
            }
            Ok(nav_cmd)
        }
        "back" => Ok(json!({ "id": id, "action": "back" })),
        "forward" => Ok(json!({ "id": id, "action": "forward" })),
        "reload" => Ok(json!({ "id": id, "action": "reload" })),

        // === Core Actions ===
        "click" => {
            let new_tab = rest.contains(&"--new-tab");
            let capture_clipboard_write = rest.contains(&"--capture-clipboard-write");
            let sel = rest
                .iter()
                .find(|arg| {
                    **arg != "--new-tab" && **arg != "--capture-clipboard-write"
                })
                .ok_or_else(|| ParseError::MissingArguments {
                    context: "click".to_string(),
                    usage: "click <selector> [--new-tab] [--capture-clipboard-write]",
                })?;
            let mut command = json!({ "id": id, "action": "click", "selector": sel });
            if new_tab {
                command["newTab"] = json!(true);
            }
            if capture_clipboard_write {
                command["captureClipboardWrite"] = json!(true);
            }
            Ok(command)
        }
        "dblclick" => {
            let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "dblclick".to_string(),
                usage: "dblclick <selector>",
            })?;
            Ok(json!({ "id": id, "action": "dblclick", "selector": sel }))
        }
        "fill" => {
            let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "fill".to_string(),
                usage: "fill <selector> <text>",
            })?;
            Ok(json!({ "id": id, "action": "fill", "selector": sel, "value": rest[1..].join(" ") }))
        }
        "type" => {
            let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "type".to_string(),
                usage: "type <selector> <text>",
            })?;
            Ok(json!({ "id": id, "action": "type", "selector": sel, "text": rest[1..].join(" ") }))
        }
        "hover" => {
            let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "hover".to_string(),
                usage: "hover <selector>",
            })?;
            Ok(json!({ "id": id, "action": "hover", "selector": sel }))
        }
        "focus" => {
            let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "focus".to_string(),
                usage: "focus <selector>",
            })?;
            Ok(json!({ "id": id, "action": "focus", "selector": sel }))
        }
        "check" => {
            let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "check".to_string(),
                usage: "check <selector>",
            })?;
            Ok(json!({ "id": id, "action": "check", "selector": sel }))
        }
        "uncheck" => {
            let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "uncheck".to_string(),
                usage: "uncheck <selector>",
            })?;
            Ok(json!({ "id": id, "action": "uncheck", "selector": sel }))
        }
        "select" => {
            let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "select".to_string(),
                usage: "select <selector> <value...>",
            })?;
            let _val = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "select".to_string(),
                usage: "select <selector> <value...>",
            })?;
            let values = &rest[1..];
            if values.len() == 1 {
                Ok(json!({ "id": id, "action": "select", "selector": sel, "values": values[0] }))
            } else {
                Ok(json!({ "id": id, "action": "select", "selector": sel, "values": values }))
            }
        }
        "drag" => {
            let src = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "drag".to_string(),
                usage: "drag <source> <target>",
            })?;
            let tgt = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "drag".to_string(),
                usage: "drag <source> <target>",
            })?;
            Ok(json!({ "id": id, "action": "drag", "source": src, "target": tgt }))
        }
        "upload" => {
            let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "upload".to_string(),
                usage: "upload <selector> <files...>",
            })?;
            Ok(json!({ "id": id, "action": "upload", "selector": sel, "files": &rest[1..] }))
        }
        "download" => {
            let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "download".to_string(),
                usage: "download <selector> <path>",
            })?;
            let path = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "download".to_string(),
                usage: "download <selector> <path>",
            })?;
            Ok(json!({ "id": id, "action": "download", "selector": sel, "path": path }))
        }

        // === Keyboard ===
        "press" | "key" => {
            let key = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "press".to_string(),
                usage: "press <key>",
            })?;
            Ok(json!({ "id": id, "action": "press", "key": key }))
        }
        "keydown" => {
            let key = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "keydown".to_string(),
                usage: "keydown <key>",
            })?;
            Ok(json!({ "id": id, "action": "keydown", "key": key }))
        }
        "keyup" => {
            let key = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "keyup".to_string(),
                usage: "keyup <key>",
            })?;
            Ok(json!({ "id": id, "action": "keyup", "key": key }))
        }
        "keyboard" => {
            let sub = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "keyboard".to_string(),
                usage: "keyboard <type|inserttext> <text>",
            })?;
            match *sub {
                "type" => {
                    let text: String = rest[1..].join(" ");
                    if text.is_empty() {
                        return Err(ParseError::MissingArguments {
                            context: "keyboard type".to_string(),
                            usage: "keyboard type <text>",
                        });
                    }
                    Ok(json!({ "id": id, "action": "keyboard", "subaction": "type", "text": text }))
                }
                "inserttext" | "insertText" => {
                    let text: String = rest[1..].join(" ");
                    if text.is_empty() {
                        return Err(ParseError::MissingArguments {
                            context: "keyboard inserttext".to_string(),
                            usage: "keyboard inserttext <text>",
                        });
                    }
                    Ok(
                        json!({ "id": id, "action": "keyboard", "subaction": "insertText", "text": text }),
                    )
                }
                _ => Err(ParseError::UnknownSubcommand {
                    subcommand: sub.to_string(),
                    valid_options: &["type", "inserttext"],
                }),
            }
        }

        // === Scroll ===
        "scroll" => {
            let mut cmd = json!({ "id": id, "action": "scroll" });
            let obj = cmd.as_object_mut().unwrap();
            let mut positional_index = 0;
            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "-s" | "--selector" => {
                        if let Some(s) = rest.get(i + 1) {
                            obj.insert("selector".to_string(), json!(s));
                            i += 1;
                        } else {
                            return Err(ParseError::MissingArguments {
                                context: "scroll --selector".to_string(),
                                usage: "scroll [direction] [amount] [--selector <sel>]",
                            });
                        }
                    }
                    arg if arg.starts_with('-') => {}
                    _ => {
                        match positional_index {
                            0 => {
                                obj.insert("direction".to_string(), json!(rest[i]));
                            }
                            1 => {
                                if let Ok(n) = rest[i].parse::<i32>() {
                                    obj.insert("amount".to_string(), json!(n));
                                }
                            }
                            _ => {}
                        }
                        positional_index += 1;
                    }
                }
                i += 1;
            }
            if !obj.contains_key("direction") {
                obj.insert("direction".to_string(), json!("down"));
            }
            if !obj.contains_key("amount") {
                obj.insert("amount".to_string(), json!(300));
            }
            Ok(cmd)
        }
        "scrollintoview" | "scrollinto" => {
            let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "scrollintoview".to_string(),
                usage: "scrollintoview <selector>",
            })?;
            Ok(json!({ "id": id, "action": "scrollintoview", "selector": sel }))
        }

        // === Wait ===
        "wait" => {
            // Check for --url flag: wait --url "**/dashboard"
            if let Some(idx) = rest.iter().position(|&s| s == "--url" || s == "-u") {
                let url = rest
                    .get(idx + 1)
                    .ok_or_else(|| ParseError::MissingArguments {
                        context: "wait --url".to_string(),
                        usage: "wait --url <pattern>",
                    })?;
                return Ok(json!({ "id": id, "action": "waitforurl", "url": url }));
            }

            // Check for --load flag: wait --load networkidle
            if let Some(idx) = rest.iter().position(|&s| s == "--load" || s == "-l") {
                let state = rest
                    .get(idx + 1)
                    .ok_or_else(|| ParseError::MissingArguments {
                        context: "wait --load".to_string(),
                        usage: "wait --load <state>",
                    })?;
                return Ok(json!({ "id": id, "action": "waitforloadstate", "state": state }));
            }

            // Check for --fn flag: wait --fn "window.ready === true"
            if let Some(idx) = rest.iter().position(|&s| s == "--fn" || s == "-f") {
                let expr = rest
                    .get(idx + 1)
                    .ok_or_else(|| ParseError::MissingArguments {
                        context: "wait --fn".to_string(),
                        usage: "wait --fn <expression>",
                    })?;
                return Ok(json!({ "id": id, "action": "waitforfunction", "expression": expr }));
            }

            // Check for --text flag: wait --text "Welcome" [--timeout ms]
            if let Some(idx) = rest.iter().position(|&s| s == "--text" || s == "-t") {
                let text = rest
                    .get(idx + 1)
                    .ok_or_else(|| ParseError::MissingArguments {
                        context: "wait --text".to_string(),
                        usage: "wait --text <text>",
                    })?;
                let mut cmd = json!({ "id": id, "action": "wait", "text": text });
                if let Some(t_idx) = rest.iter().position(|&s| s == "--timeout") {
                    if let Some(Ok(ms)) = rest.get(t_idx + 1).map(|s| s.parse::<u64>()) {
                        cmd["timeout"] = json!(ms);
                    }
                }
                return Ok(cmd);
            }

            // Check for --download flag: wait --download [path] [--timeout ms]
            if rest.iter().any(|&s| s == "--download" || s == "-d") {
                let mut cmd = json!({ "id": id, "action": "waitfordownload" });
                // Check for optional path (first non-flag argument after --download)
                let download_idx = rest
                    .iter()
                    .position(|&s| s == "--download" || s == "-d")
                    .unwrap();
                if let Some(path) = rest.get(download_idx + 1) {
                    if !path.starts_with("--") {
                        cmd["path"] = json!(path);
                    }
                }
                // Check for optional timeout
                if let Some(idx) = rest.iter().position(|&s| s == "--timeout") {
                    if let Some(timeout_str) = rest.get(idx + 1) {
                        if let Ok(timeout) = timeout_str.parse::<u64>() {
                            cmd["timeout"] = json!(timeout);
                        }
                    }
                }
                return Ok(cmd);
            }

            // Default: selector or timeout
            if let Some(arg) = rest.first() {
                if let Ok(timeout) = arg.parse::<u64>() {
                    Ok(json!({ "id": id, "action": "wait", "timeout": timeout }))
                } else {
                    Ok(json!({ "id": id, "action": "wait", "selector": arg }))
                }
            } else {
                Err(ParseError::MissingArguments {
                    context: "wait".to_string(),
                    usage: "wait <selector|ms|--url|--load|--fn|--text>",
                })
            }
        }

        // === Screenshot/PDF ===
        "screenshot" => {
            // screenshot [selector] [path] [--full/-f]
            // selector: @ref or CSS selector
            // path: file path (contains / or . or ends with known extension)
            let mut full_page = false;
            let positional: Vec<&str> = rest
                .iter()
                .filter(|arg| match **arg {
                    "--full" | "-f" => {
                        full_page = true;
                        false
                    }
                    _ => true,
                })
                .copied()
                .collect();
            let (selector, path) = match (positional.first(), positional.get(1)) {
                (Some(first), Some(second)) => {
                    // Two args: first is selector, second is path
                    (Some(*first), Some(*second))
                }
                (Some(first), None) => {
                    // One arg: determine if it's a selector or a path
                    let is_relative_path = first.starts_with("./") || first.starts_with("../");
                    let is_selector = !is_relative_path
                        && (first.starts_with('.')
                            || first.starts_with('#')
                            || first.starts_with('@'));
                    let has_path_extension = first.ends_with(".png")
                        || first.ends_with(".jpg")
                        || first.ends_with(".jpeg")
                        || first.ends_with(".webp");
                    let is_path = is_relative_path || first.contains('/') || has_path_extension;
                    if is_selector || !is_path {
                        (Some(*first), None)
                    } else {
                        (None, Some(*first))
                    }
                }
                _ => (None, None),
            };
            let mut cmd = json!({
                "id": id, "action": "screenshot",
                "path": path, "selector": selector,
                "fullPage": full_page, "annotate": flags.annotate
            });
            if let Some(ref fmt) = flags.screenshot_format {
                cmd["format"] = json!(fmt);
            }
            if let Some(q) = flags.screenshot_quality {
                cmd["quality"] = json!(q);
                if flags.screenshot_format.as_deref() != Some("jpeg") {
                    eprintln!(
                        "{} --screenshot-quality is ignored for PNG; use --screenshot-format jpeg",
                        color::warning_indicator()
                    );
                }
            }
            if let Some(ref dir) = flags.screenshot_dir {
                cmd["screenshotDir"] = json!(dir);
            }
            Ok(cmd)
        }
        "pdf" => {
            let path = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "pdf".to_string(),
                usage: "pdf <path>",
            })?;
            Ok(json!({ "id": id, "action": "pdf", "path": path }))
        }

        // === Snapshot ===
        "snapshot" => {
            let mut cmd = json!({ "id": id, "action": "snapshot" });
            let obj = cmd.as_object_mut().unwrap();
            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "-i" | "--interactive" => {
                        obj.insert("interactive".to_string(), json!(true));
                    }
                    "-c" | "--compact" => {
                        obj.insert("compact".to_string(), json!(true));
                    }
                    "-C" | "--cursor" => {
                        obj.insert("cursor".to_string(), json!(true));
                    }
                    "-u" | "--urls" => {
                        obj.insert("urls".to_string(), json!(true));
                    }
                    "-d" | "--depth" => {
                        if let Some(d) = rest.get(i + 1) {
                            if let Ok(n) = d.parse::<i32>() {
                                obj.insert("maxDepth".to_string(), json!(n));
                                i += 1;
                            }
                        }
                    }
                    "-s" | "--selector" => {
                        if let Some(s) = rest.get(i + 1) {
                            obj.insert("selector".to_string(), json!(s));
                            i += 1;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            Ok(cmd)
        }

        // === Eval ===
        "eval" => {
            // Check for flags: -b/--base64 or --stdin
            let (is_base64, is_stdin, script_parts): (bool, bool, &[&str]) =
                if rest.first() == Some(&"-b") || rest.first() == Some(&"--base64") {
                    (true, false, &rest[1..])
                } else if rest.first() == Some(&"--stdin") {
                    (false, true, &rest[1..])
                } else {
                    (false, false, rest.as_slice())
                };

            let script = if is_stdin {
                // Read script from stdin
                let stdin = io::stdin();
                let lines: Vec<String> = stdin
                    .lock()
                    .lines()
                    .map(|l| l.unwrap_or_default())
                    .collect();
                lines.join("\n")
            } else {
                let raw_script = script_parts.join(" ");
                if is_base64 {
                    let decoded =
                        STANDARD
                            .decode(&raw_script)
                            .map_err(|_| ParseError::InvalidValue {
                                message: "Invalid base64 encoding".to_string(),
                                usage: "eval -b <base64-encoded-script>",
                            })?;
                    String::from_utf8(decoded).map_err(|_| ParseError::InvalidValue {
                        message: "Base64 decoded to invalid UTF-8".to_string(),
                        usage: "eval -b <base64-encoded-script>",
                    })?
                } else {
                    raw_script
                }
            };
            Ok(json!({ "id": id, "action": "evaluate", "script": script }))
        }

        // === Close ===
        "close" | "quit" | "exit" => Ok(json!({ "id": id, "action": "close" })),
        "handoff" => {
            let subcommand = rest.first().copied().ok_or_else(|| {
                ParseError::MissingArguments {
                    context: "handoff".to_string(),
                    usage: "handoff <prepare|resume|abort|rollback|finalize>",
                }
            })?;
            match subcommand {
                "prepare" if rest.len() == 1 => {
                    Ok(json!({ "id": id, "action": "runtime_handoff_prepare" }))
                }
                "resume" => {
                    let mut source_session = None;
                    let mut logical_browser_id = None;
                    let mut index = 1;
                    while index < rest.len() {
                        match rest[index] {
                            "--source-session" => {
                                if source_session.is_some() {
                                    return Err(ParseError::InvalidValue {
                                        message: "handoff resume --source-session may be supplied once"
                                            .to_string(),
                                        usage: "handoff resume --source-session <session>",
                                    });
                                }
                                let value = rest.get(index + 1).ok_or_else(|| {
                                    ParseError::MissingArguments {
                                        context: "handoff resume".to_string(),
                                        usage: "handoff resume --source-session <session>",
                                    }
                                })?;
                                if !crate::validation::is_valid_session_name(value) {
                                    return Err(ParseError::InvalidValue {
                                        message: crate::validation::session_name_error(value),
                                        usage: "handoff resume --source-session <session>",
                                    });
                                }
                                source_session = Some(*value);
                                index += 2;
                            }
                            "--logical-browser-id" => {
                                if logical_browser_id.is_some() {
                                    return Err(ParseError::InvalidValue {
                                        message: "handoff resume --logical-browser-id may be supplied once"
                                            .to_string(),
                                        usage: "handoff resume --source-session <session> [--logical-browser-id session:<session>]",
                                    });
                                }
                                let value = rest.get(index + 1).ok_or_else(|| {
                                    ParseError::MissingArguments {
                                        context: "handoff resume".to_string(),
                                        usage: "handoff resume --source-session <session> [--logical-browser-id session:<session>]",
                                    }
                                })?;
                                let valid = value
                                    .strip_prefix("session:")
                                    .is_some_and(crate::validation::is_valid_session_name);
                                if !valid {
                                    return Err(ParseError::InvalidValue {
                                        message: "handoff resume --logical-browser-id must be a valid session-scoped browser ID"
                                            .to_string(),
                                        usage: "handoff resume --source-session <session> [--logical-browser-id session:<session>]",
                                    });
                                }
                                logical_browser_id = Some(*value);
                                index += 2;
                            }
                            option => {
                                return Err(ParseError::InvalidValue {
                                    message: format!(
                                        "Unknown handoff resume option: {option}"
                                    ),
                                    usage: "handoff resume --source-session <session>",
                                });
                            }
                        }
                    }
                    let source_session = source_session.ok_or_else(|| {
                        ParseError::MissingArguments {
                            context: "handoff resume".to_string(),
                            usage: "handoff resume --source-session <session>",
                        }
                    })?;
                    Ok(json!({
                        "id": id,
                        "action": "runtime_handoff_resume",
                        "sourceSession": source_session,
                        "logicalBrowserId": logical_browser_id,
                    }))
                }
                "abort" if rest.len() == 1 => {
                    Ok(json!({ "id": id, "action": "runtime_handoff_abort" }))
                }
                "rollback" => {
                    if rest.get(1).copied() != Some("--source-session") {
                        return Err(ParseError::MissingArguments {
                            context: "handoff rollback".to_string(),
                            usage: "handoff rollback --source-session <session>",
                        });
                    }
                    let source_session = rest.get(2).copied().ok_or_else(|| {
                        ParseError::MissingArguments {
                            context: "handoff rollback".to_string(),
                            usage: "handoff rollback --source-session <session>",
                        }
                    })?;
                    if rest.len() != 3 || !crate::validation::is_valid_session_name(source_session)
                    {
                        return Err(ParseError::InvalidValue {
                            message: if rest.len() != 3 {
                                "handoff rollback accepts only --source-session <session>"
                                    .to_string()
                            } else {
                                crate::validation::session_name_error(source_session)
                            },
                            usage: "handoff rollback --source-session <session>",
                        });
                    }
                    Ok(json!({
                        "id": id,
                        "action": "runtime_handoff_rollback",
                        "sourceSession": source_session,
                    }))
                }
                "finalize" if rest.len() == 1 => {
                    Ok(json!({ "id": id, "action": "runtime_handoff_finalize" }))
                }
                _ => Err(ParseError::UnknownSubcommand {
                    subcommand: subcommand.to_string(),
                    valid_options: &["prepare", "resume", "abort", "rollback", "finalize"],
                }),
            }
        }

        // === Inspect ===
        "inspect" => Ok(json!({ "id": id, "action": "inspect" })),

        // === Authentication Vault ===
        "auth" => {
            let sub = rest.first().map(|s| s.as_ref());
            match sub {
                Some("save") => {
                    let name = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                        context: "auth save".to_string(),
                        usage: "agent-browser auth save <name> --url <url> --username <user> --password <pass>",
                    })?;

                    let mut url = None;
                    let mut username = None;
                    let mut password = None;
                    let mut password_stdin = false;
                    let mut username_selector = None;
                    let mut password_selector = None;
                    let mut submit_selector = None;

                    let mut j = 2;
                    while j < rest.len() {
                        match rest[j] {
                            "--url" => {
                                url = rest.get(j + 1).cloned();
                                j += 1;
                            }
                            "--username" => {
                                username = rest.get(j + 1).cloned();
                                j += 1;
                            }
                            "--password" => {
                                password = rest.get(j + 1).cloned();
                                j += 1;
                            }
                            "--password-stdin" => {
                                password_stdin = true;
                            }
                            "--username-selector" => {
                                username_selector = rest.get(j + 1).cloned();
                                j += 1;
                            }
                            "--password-selector" => {
                                password_selector = rest.get(j + 1).cloned();
                                j += 1;
                            }
                            "--submit-selector" => {
                                submit_selector = rest.get(j + 1).cloned();
                                j += 1;
                            }
                            other => {
                                if other.starts_with("--") {
                                    return Err(ParseError::InvalidValue {
                                        message: format!("unknown flag '{}' for auth save", other),
                                        usage: "agent-browser auth save <name> --url <url> --username <user> --password <pass>",
                                    });
                                }
                            }
                        }
                        j += 1;
                    }

                    let url_val = url.ok_or_else(|| ParseError::MissingArguments {
                        context: "auth save".to_string(),
                        usage: "agent-browser auth save <name> --url <url> --username <user> --password <pass> [--password-stdin]",
                    })?;
                    let user_val = username.ok_or_else(|| ParseError::MissingArguments {
                        context: "auth save".to_string(),
                        usage: "agent-browser auth save <name> --url <url> --username <user> --password <pass> [--password-stdin]",
                    })?;

                    if !password_stdin && password.is_none() {
                        return Err(ParseError::MissingArguments {
                            context: "auth save".to_string(),
                            usage: "agent-browser auth save <name> --url <url> --username <user> --password <pass> [--password-stdin]",
                        });
                    }

                    let mut cmd = json!({
                        "id": id,
                        "action": "auth_save",
                        "name": name,
                        "url": url_val,
                        "username": user_val,
                    });
                    if password_stdin {
                        cmd["passwordStdin"] = json!(true);
                    }
                    if let Some(pass_val) = password {
                        cmd["password"] = json!(pass_val);
                    }
                    if let Some(us) = username_selector {
                        cmd["usernameSelector"] = json!(us);
                    }
                    if let Some(ps) = password_selector {
                        cmd["passwordSelector"] = json!(ps);
                    }
                    if let Some(ss) = submit_selector {
                        cmd["submitSelector"] = json!(ss);
                    }
                    Ok(cmd)
                }
                Some("login") => {
                    let name = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                        context: "auth login".to_string(),
                        usage: "agent-browser auth login <name>",
                    })?;
                    Ok(json!({ "id": id, "action": "auth_login", "name": name }))
                }
                Some("list") => Ok(json!({ "id": id, "action": "auth_list" })),
                Some("delete") | Some("remove") => {
                    let name = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                        context: "auth delete".to_string(),
                        usage: "agent-browser auth delete <name>",
                    })?;
                    Ok(json!({ "id": id, "action": "auth_delete", "name": name }))
                }
                Some("show") => {
                    let name = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                        context: "auth show".to_string(),
                        usage: "agent-browser auth show <name>",
                    })?;
                    Ok(json!({ "id": id, "action": "auth_show", "name": name }))
                }
                _ => Err(ParseError::UnknownSubcommand {
                    subcommand: sub.unwrap_or("(none)").to_string(),
                    valid_options: &["save", "login", "list", "delete", "show"],
                }),
            }
        }

        // === Action Confirmation ===
        "confirm" => {
            let cid = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "confirm".to_string(),
                usage: "agent-browser confirm <confirmation-id>",
            })?;
            Ok(json!({ "id": id, "action": "confirm", "confirmationId": cid }))
        }
        "deny" => {
            let cid = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "deny".to_string(),
                usage: "agent-browser deny <confirmation-id>",
            })?;
            Ok(json!({ "id": id, "action": "deny", "confirmationId": cid }))
        }

        // === Connect (CDP) ===
        "connect" => {
            let endpoint = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "connect".to_string(),
                usage: "connect <port|url>",
            })?;
            // Check if it's a URL (ws://, wss://, http://, https://)
            if endpoint.starts_with("ws://")
                || endpoint.starts_with("wss://")
                || endpoint.starts_with("http://")
                || endpoint.starts_with("https://")
            {
                Ok(json!({ "id": id, "action": "launch", "cdpUrl": endpoint }))
            } else {
                // It's a port number - validate and use cdpPort field
                let port: u16 = match endpoint.parse::<u32>() {
                    Ok(0) => {
                        return Err(ParseError::InvalidValue {
                            message: "Invalid port: port must be greater than 0".to_string(),
                            usage: "connect <port|url>",
                        });
                    }
                    Ok(p) if p > 65535 => {
                        return Err(ParseError::InvalidValue {
                            message: format!(
                                "Invalid port: {} is out of range (valid range: 1-65535)",
                                p
                            ),
                            usage: "connect <port|url>",
                        });
                    }
                    Ok(p) => p as u16,
                    Err(_) => {
                        return Err(ParseError::InvalidValue {
                            message: format!(
                                "Invalid value: '{}' is not a valid port number or URL",
                                endpoint
                            ),
                            usage: "connect <port|url>",
                        });
                    }
                };
                Ok(json!({ "id": id, "action": "launch", "cdpPort": port }))
            }
        }

        // === Runtime stream control ===
        "stream" => match rest.first().copied() {
            Some("enable") => {
                let mut cmd = json!({ "id": id, "action": "stream_enable" });
                let mut i = 1;
                while i < rest.len() {
                    match rest[i] {
                        "--port" => {
                            let value =
                                rest.get(i + 1)
                                    .ok_or_else(|| ParseError::MissingArguments {
                                        context: "stream enable --port".to_string(),
                                        usage: "stream enable [--port <port>]",
                                    })?;
                            let port =
                                value.parse::<u32>().map_err(|_| ParseError::InvalidValue {
                                    message: format!(
                                        "Invalid port: '{}' is not a valid integer",
                                        value
                                    ),
                                    usage: "stream enable [--port <port>]",
                                })?;
                            if port > u16::MAX as u32 {
                                return Err(ParseError::InvalidValue {
                                    message: format!(
                                        "Invalid port: {} is out of range (valid range: 0-65535)",
                                        port
                                    ),
                                    usage: "stream enable [--port <port>]",
                                });
                            }
                            cmd["port"] = json!(port);
                            i += 2;
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown flag for stream enable: {}", flag),
                                usage: "stream enable [--port <port>]",
                            });
                        }
                    }
                }
                Ok(cmd)
            }
            Some("disable") => Ok(json!({ "id": id, "action": "stream_disable" })),
            Some("status") => Ok(json!({ "id": id, "action": "stream_status" })),
            Some(sub) => Err(ParseError::UnknownSubcommand {
                subcommand: sub.to_string(),
                valid_options: &["enable", "disable", "status"],
            }),
            None => Err(ParseError::MissingArguments {
                context: "stream".to_string(),
                usage: "stream <enable|disable|status>",
            }),
        },

        "remote-view" | "remote_view" => match rest.first().copied() {
            Some("open") => parse_remote_view_open(id, &rest, flags),
            Some("inspect" | "extend") => {
                let operation = rest[0];
                let valid_id = rest.get(1).is_some_and(|id| !id.is_empty() && id.len() <= 128
                    && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')));
                let usage = "remote-view inspect <handoff-id> | remote-view extend <handoff-id> --ttl-ms <milliseconds>";
                if !valid_id || (operation == "inspect" && rest.len() != 2)
                    || (operation == "extend" && (rest.len() != 4 || rest[2] != "--ttl-ms")) {
                    return Err(ParseError::InvalidValue { message: "Expected retained handoff ID and positive extension TTL".into(), usage });
                }
                let mut command = json!({"id":id,"action":"service_remote_view_handoff_resolve",
                    "handoffId":rest[1],"handoffOperation":operation});
                if operation == "extend" {
                    let ttl = rest[3].parse::<u64>().ok().filter(|ttl| *ttl > 0)
                        .ok_or_else(|| ParseError::InvalidValue { message: "Expected positive TTL milliseconds".into(), usage })?;
                    command["ttlMs"] = json!(ttl);
                }
                Ok(command)
            }
            Some("resolve") => {
                if rest.len() != 2
                    || rest[1].is_empty()
                    || rest[1].len() > 128
                    || !rest[1].bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
                    })
                {
                    return Err(ParseError::InvalidValue {
                        message: "Expected one opaque retained handoff ID".to_string(),
                        usage: "remote-view resolve <handoff-id>",
                    });
                }
                // Resolve only the retained identity; never reopen a closed tab.
                Ok(json!({"id":id,"action":"service_remote_view_handoff_resolve",
                    "handoffId":rest[1],"allowReopenClosed":false}))
            }
            Some(sub) => Err(ParseError::UnknownSubcommand {
                subcommand: sub.to_string(),
                valid_options: &["open", "resolve", "inspect", "extend"],
            }),
            None => Err(ParseError::MissingArguments {
                context: "remote-view".to_string(),
                usage: "remote-view <open|resolve|inspect|extend>",
            }),
        },

        // === Service-owned desktop observation ===
        "desktop" => parse_desktop(id, &rest, flags),

        // === Service status ===
        "service" => match rest.first().copied() {
            Some("runtime-backup") => match (rest.get(1).copied(), rest.len()) {
                (Some("status"), 2) => {
                    Ok(json!({"id": id, "action": "service_runtime_backup_status"}))
                }
                (Some("create"), 2) => {
                    Ok(json!({"id": id, "action": "service_runtime_backup_create"}))
                }
                (Some("restore"), _) => Err(ParseError::InvalidValue {
                    message: "Browser Runtime backup restore is disabled. Retain the recorded action outcomes and repair forward.".to_string(),
                    usage: "service runtime-backup <status|create>",
                }),
                _ => Err(ParseError::InvalidValue {
                    message: "Expected runtime-backup status or create".to_string(),
                    usage: "service runtime-backup <status|create>",
                }),
            },
            Some("connections") => {
                if !matches!(rest.len(), 4 | 5) || rest.get(1) != Some(&"reconcile") || rest.get(2) != Some(&"--plan") || !std::path::Path::new(rest[3]).is_absolute() || (rest.len() == 5 && rest[4] != "--apply") {
                    return Err(ParseError::InvalidValue {
                        message: "Expected one absolute reconciliation plan and optional --apply".to_string(),
                        usage: "service connections reconcile --plan <absolute-path> [--apply]",
                    });
                }
                Ok(json!({"id":id,"action":"service_connections_reconcile","planPath":rest[3],"apply":rest.len()==5}))
            }
            Some("state") => match rest.get(1).copied() {
                Some("validate") => {
                    let mut path = None;
                    let mut i = 2;
                    while i < rest.len() {
                        match rest[i] {
                            "--path" => {
                                let Some(raw) = rest.get(i + 1) else {
                                    return Err(ParseError::MissingArguments {
                                        context: "service state validate --path".to_string(),
                                        usage: SERVICE_STATE_VALIDATE_USAGE,
                                    });
                                };
                                if !std::path::Path::new(raw).is_absolute() {
                                    return Err(ParseError::InvalidValue {
                                        message:
                                            "Service State validation path must be absolute"
                                                .to_string(),
                                        usage: SERVICE_STATE_VALIDATE_USAGE,
                                    });
                                }
                                if path.replace(*raw).is_some() {
                                    return Err(ParseError::InvalidValue {
                                        message: "--path may be supplied only once".to_string(),
                                        usage: SERVICE_STATE_VALIDATE_USAGE,
                                    });
                                }
                                i += 1;
                            }
                            flag => {
                                return Err(ParseError::InvalidValue {
                                    message: format!(
                                        "Unknown flag for service state validate: {flag}"
                                    ),
                                    usage: SERVICE_STATE_VALIDATE_USAGE,
                                });
                            }
                        }
                        i += 1;
                    }
                    let Some(path) = path else {
                        return Err(ParseError::MissingArguments {
                            context: "service state validate".to_string(),
                            usage: SERVICE_STATE_VALIDATE_USAGE,
                        });
                    };
                    Ok(json!({
                        "id": id,
                        "action": "service_state_validate",
                        "path": path,
                    }))
                }
                Some(sub) => Err(ParseError::UnknownSubcommand {
                    subcommand: sub.to_string(),
                    valid_options: &["validate"],
                }),
                None => Err(ParseError::MissingArguments {
                    context: "service state".to_string(),
                    usage: "service state validate --path <absolute-path> [--json]",
                }),
            },
            Some("status") | Some("watch") => {
                let mut cmd = json!({
                    "id": id,
                    "action": "service_status",
                    "serviceState": flags.service_state.clone(),
                    "launchConfig": launch_config_status(flags),
                });
                let mut i = if rest.first().copied() == Some("watch") {
                    cmd["watch"] = json!(true);
                    1
                } else {
                    1
                };
                while i < rest.len() {
                    match rest[i] {
                        "--watch" => {
                            cmd["watch"] = json!(true);
                        }
                        "--full-tab-history" => {
                            cmd["fullTabHistory"] = json!(true);
                        }
                        "--interval" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --interval".to_string(),
                                    usage:
                                        "service status [--watch] [--interval <ms>] [--count <n>] [--full-tab-history]",
                                });
                            };
                            let interval =
                                raw.parse::<u64>().map_err(|_| ParseError::InvalidValue {
                                    message: format!("Invalid --interval value: {}", raw),
                                    usage:
                                        "service status [--watch] [--interval <ms>] [--count <n>] [--full-tab-history]",
                                })?;
                            cmd["watchIntervalMs"] = json!(interval);
                            i += 1;
                        }
                        "--count" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --count".to_string(),
                                    usage:
                                        "service status [--watch] [--interval <ms>] [--count <n>]",
                                });
                            };
                            let count =
                                raw.parse::<u64>().map_err(|_| ParseError::InvalidValue {
                                    message: format!("Invalid --count value: {}", raw),
                                    usage:
                                        "service status [--watch] [--interval <ms>] [--count <n>]",
                                })?;
                            cmd["watchCount"] = json!(count);
                            i += 1;
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown flag for service status: {}", flag),
                                usage: "service status [--watch] [--interval <ms>] [--count <n>] [--full-tab-history]",
                            });
                        }
                    }
                    i += 1;
                }
                Ok(cmd)
            }
            Some("reconcile") => {
                let mut cmd = json!({
                    "id": id,
                    "action": "service_reconcile",
                    "serviceState": flags.service_state.clone(),
                });
                let mut i = 1;
                while i < rest.len() {
                    match rest[i] {
                        "--authoritative-route-pool-json" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message:
                                        "Missing value for --authoritative-route-pool-json"
                                            .to_string(),
                                    usage:
                                        "service reconcile [--authoritative-route-pool-json <json-array>]",
                                });
                            };
                            let route_pool =
                                serde_json::from_str::<Value>(raw).map_err(|err| {
                                    ParseError::InvalidValue {
                                        message: format!(
                                            "Invalid --authoritative-route-pool-json value: {}",
                                            err
                                        ),
                                        usage:
                                            "service reconcile [--authoritative-route-pool-json <json-array>]",
                                    }
                                })?;
                            if !route_pool.is_array() {
                                return Err(ParseError::InvalidValue {
                                    message:
                                        "--authoritative-route-pool-json must be a JSON array"
                                            .to_string(),
                                    usage:
                                        "service reconcile [--authoritative-route-pool-json <json-array>]",
                                });
                            }
                            cmd["authoritativeRoutePool"] = route_pool;
                            i += 1;
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!(
                                    "Unknown flag for service reconcile: {}",
                                    flag
                                ),
                                usage:
                                    "service reconcile [--authoritative-route-pool-json <json-array>]",
                            });
                        }
                    }
                    i += 1;
                }
                Ok(cmd)
            }
            Some("resources") => {
                let mut action = "service_resources";
                let mut i = 1;
                while i < rest.len() {
                    match rest[i] {
                        "--monitor-summary" => action = "service_resources_monitor_summary",
                        "--write-monitor-summary" => {
                            action = "service_resources_write_monitor_summary"
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown flag for service resources: {}", flag),
                                usage: "service resources [--monitor-summary|--write-monitor-summary]",
                            });
                        }
                    }
                    i += 1;
                }
                Ok(json!({
                    "id": id,
                    "action": action,
                }))
            }
            Some("gc") => {
                let mut apply = false;
                let mut dry_run = true;
                let mut review_token: Option<&str> = None;
                let mut force_without_review = false;
                let mut saw_apply = false;
                let mut saw_dry_run = false;
                let mut i = 1;
                while i < rest.len() {
                    match rest[i] {
                        "--apply" => {
                            saw_apply = true;
                            apply = true;
                            dry_run = false;
                        }
                        "--dry-run" => {
                            saw_dry_run = true;
                            dry_run = true;
                            apply = false;
                        }
                        "--review-token" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "--review-token requires a value".to_string(),
                                    usage: "service gc [--dry-run|--apply --review-token <token>|--apply --force-without-review]",
                                });
                            };
                            review_token = Some(raw);
                            i += 1;
                        }
                        "--force-without-review" => {
                            force_without_review = true;
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown flag for service gc: {}", flag),
                                usage: "service gc [--dry-run|--apply --review-token <token>|--apply --force-without-review]",
                            });
                        }
                    }
                    i += 1;
                }
                if saw_apply && saw_dry_run {
                    return Err(ParseError::InvalidValue {
                        message: "--apply and --dry-run cannot be used together".to_string(),
                        usage: "service gc [--dry-run|--apply --review-token <token>|--apply --force-without-review]",
                    });
                }
                if dry_run && (review_token.is_some() || force_without_review) {
                    return Err(ParseError::InvalidValue {
                        message: "--review-token and --force-without-review require --apply".to_string(),
                        usage: "service gc [--dry-run|--apply --review-token <token>|--apply --force-without-review]",
                    });
                }
                if review_token.is_some() && force_without_review {
                    return Err(ParseError::InvalidValue {
                        message: "--review-token and --force-without-review cannot be used together"
                            .to_string(),
                        usage: "service gc [--dry-run|--apply --review-token <token>|--apply --force-without-review]",
                    });
                }
                let mut cmd = json!({
                    "id": id,
                    "action": "service_gc",
                    "apply": apply,
                    "dryRun": dry_run,
                    "forceWithoutReview": force_without_review,
                });
                if let Some(review_token) = review_token {
                    cmd["reviewToken"] = json!(review_token);
                }
                Ok(cmd)
            }
            Some("prune-retained") => {
                let mut apply = false;
                let mut dry_run = true;
                let mut closed_tabs = true;
                let mut not_started_browsers = true;
                let mut process_exited_browsers = false;
                let mut released_sessions = false;
                let mut abandoned_sessions = false;
                let mut orphaned_profiles = false;
                let mut display_allocations = false;
                let mut abandoned_session_min_age_minutes = 1440u64;
                let mut saw_apply = false;
                let mut saw_dry_run = false;
                let mut i = 1;
                while i < rest.len() {
                    match rest[i] {
                        "--apply" => {
                            saw_apply = true;
                            apply = true;
                            dry_run = false;
                        }
                        "--dry-run" => {
                            saw_dry_run = true;
                            dry_run = true;
                        }
                        "--closed-tabs" => closed_tabs = true,
                        "--no-closed-tabs" => closed_tabs = false,
                        "--not-started-browsers" => not_started_browsers = true,
                        "--no-not-started-browsers" => not_started_browsers = false,
                        "--process-exited-browsers" => process_exited_browsers = true,
                        "--released-sessions" => released_sessions = true,
                        "--abandoned-sessions" => abandoned_sessions = true,
                        "--orphaned-profiles" => orphaned_profiles = true,
                        "--display-allocations" => display_allocations = true,
                        "--abandoned-session-min-age-minutes" => {
                            i += 1;
                            let Some(raw) = rest.get(i) else {
                                return Err(ParseError::InvalidValue {
                                    message: "--abandoned-session-min-age-minutes requires a value"
                                        .to_string(),
                                    usage: "service prune-retained [--dry-run|--apply] [--closed-tabs|--no-closed-tabs] [--not-started-browsers|--no-not-started-browsers] [--process-exited-browsers] [--released-sessions] [--abandoned-sessions] [--orphaned-profiles] [--display-allocations] [--abandoned-session-min-age-minutes <n>]",
                                });
                            };
                            abandoned_session_min_age_minutes =
                                raw.parse::<u64>().map_err(|_| ParseError::InvalidValue {
                                    message: format!(
                                        "Invalid --abandoned-session-min-age-minutes value: {}",
                                        raw
                                    ),
                                    usage: "service prune-retained [--dry-run|--apply] [--closed-tabs|--no-closed-tabs] [--not-started-browsers|--no-not-started-browsers] [--process-exited-browsers] [--released-sessions] [--abandoned-sessions] [--orphaned-profiles] [--display-allocations] [--abandoned-session-min-age-minutes <n>]",
                                })?;
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown flag for service prune-retained: {}", flag),
                                usage: "service prune-retained [--dry-run|--apply] [--closed-tabs|--no-closed-tabs] [--not-started-browsers|--no-not-started-browsers] [--process-exited-browsers] [--released-sessions] [--abandoned-sessions] [--orphaned-profiles] [--display-allocations] [--abandoned-session-min-age-minutes <n>]",
                            });
                        }
                    }
                    i += 1;
                }
                if saw_apply && saw_dry_run {
                    return Err(ParseError::InvalidValue {
                        message: "--apply and --dry-run cannot be used together".to_string(),
                        usage: "service prune-retained [--dry-run|--apply] [--closed-tabs|--no-closed-tabs] [--not-started-browsers|--no-not-started-browsers] [--process-exited-browsers] [--released-sessions] [--abandoned-sessions] [--orphaned-profiles] [--display-allocations] [--abandoned-session-min-age-minutes <n>]",
                    });
                }
                Ok(json!({
                    "id": id,
                    "action": "service_prune_retained",
                    "apply": apply,
                    "dryRun": dry_run,
                    "closedTabs": closed_tabs,
                    "notStartedBrowsers": not_started_browsers,
                    "processExitedBrowsers": process_exited_browsers,
                    "releasedSessions": released_sessions,
                    "abandonedSessions": abandoned_sessions,
                    "orphanedProfiles": orphaned_profiles,
                    "displayAllocations": display_allocations,
                    "abandonedSessionMinAgeMinutes": abandoned_session_min_age_minutes,
                    "serviceState": flags.service_state.clone(),
                }))
            }
            Some("repair-retained") => {
                let mut apply = false;
                let mut dry_run = true;
                let mut missing_lease_observed_at = true;
                let mut saw_apply = false;
                let mut saw_dry_run = false;
                let mut i = 1;
                while i < rest.len() {
                    match rest[i] {
                        "--apply" => {
                            saw_apply = true;
                            apply = true;
                            dry_run = false;
                        }
                        "--dry-run" => {
                            saw_dry_run = true;
                            dry_run = true;
                        }
                        "--missing-lease-observed-at" => missing_lease_observed_at = true,
                        "--no-missing-lease-observed-at" => missing_lease_observed_at = false,
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown flag for service repair-retained: {}", flag),
                                usage: "service repair-retained [--dry-run|--apply] [--missing-lease-observed-at|--no-missing-lease-observed-at]",
                            });
                        }
                    }
                    i += 1;
                }
                if saw_apply && saw_dry_run {
                    return Err(ParseError::InvalidValue {
                        message: "--apply and --dry-run cannot be used together".to_string(),
                        usage: "service repair-retained [--dry-run|--apply] [--missing-lease-observed-at|--no-missing-lease-observed-at]",
                    });
                }
                Ok(json!({
                    "id": id,
                    "action": "service_repair_retained",
                    "apply": apply,
                    "dryRun": dry_run,
                    "missingLeaseObservedAt": missing_lease_observed_at,
                    "serviceState": flags.service_state.clone(),
                }))
            }
            Some("access-plan") => parse_service_access_plan(id, &rest, flags),
            Some("browser-capability") => match rest.get(1).copied() {
                Some("preflight") => parse_service_browser_capability_preflight(id, &rest, flags),
                Some("guide") => parse_service_browser_capability_guide(id, &rest, flags),
                Some("prefer") => parse_service_browser_capability_prefer(id, &rest, flags),
                Some(subcommand) => Err(ParseError::UnknownSubcommand {
                    subcommand: subcommand.to_string(),
                    valid_options: &["preflight", "guide", "prefer"],
                }),
                None => Err(ParseError::MissingArguments {
                    context: "service browser-capability".to_string(),
                    usage: "service browser-capability <preflight|guide|prefer>",
                }),
            },
            Some("profiles") => {
                if rest.get(1) == Some(&"lookup") {
                    return parse_service_profile_lookup(id, &rest, flags);
                }
                if rest.len() >= 3 && rest[2] == "repair" {
                    return parse_service_profile_repair(id, rest[1], &rest, flags);
                }
                if rest.len() >= 3 && rest[2] == "reset" {
                    return parse_service_profile_reset(id, rest[1], &rest, flags);
                }
                if rest.len() >= 3 && rest[2] == "seeding-handoff" {
                    if rest.len() > 4 {
                        return Err(ParseError::InvalidValue {
                            message: format!("Unknown argument for service profiles: {}", rest[4]),
                            usage: "service profiles [<profile-id> <diagnose|seeding-handoff|verify-seeding> [target-service-id]]",
                        });
                    }
                    let mut cmd = json!({
                        "id": id,
                        "action": "service_profile_seeding_handoff",
                        "profileId": rest[1],
                        "serviceState": flags.service_state.clone(),
                    });
                    if let Some(target) = rest.get(3) {
                        cmd["targetServiceId"] = json!(target);
                    }
                    return Ok(cmd);
                }
                if rest.len() >= 3 && rest[2] == "verify-seeding" {
                    return parse_service_profile_verify_seeding(id, &rest, flags);
                }
                if rest.len() == 3 && rest[2] == "diagnose" {
                    return Ok(json!({
                        "id": id,
                        "action": "service_profile_diagnose",
                        "profileId": rest[1],
                        "serviceState": flags.service_state.clone(),
                    }));
                }
                if rest.len() > 1 {
                    return Err(ParseError::InvalidValue {
                        message: format!("Unknown argument for service profiles: {}", rest[1]),
                        usage: "service profiles [<profile-id> <diagnose|seeding-handoff|verify-seeding> [target-service-id]]",
                    });
                }
                Ok(json!({
                    "id": id,
                    "action": "service_profiles",
                    "serviceState": flags.service_state.clone(),
                }))
            }
            Some("sessions") => {
                if rest.len() > 1 {
                    return Err(ParseError::InvalidValue {
                        message: format!("Unknown argument for service sessions: {}", rest[1]),
                        usage: "service sessions",
                    });
                }
                Ok(json!({
                    "id": id,
                    "action": "service_sessions",
                    "serviceState": flags.service_state.clone(),
                }))
            }
            Some("leases") => {
                parse_service_profile_leases(id, &rest, flags)
            }
            Some("recovery") => parse_service_profile_recovery(id, &rest, flags),
            Some("browsers") => {
                if rest.len() > 1 {
                    return Err(ParseError::InvalidValue {
                        message: format!("Unknown argument for service browsers: {}", rest[1]),
                        usage: "service browsers",
                    });
                }
                Ok(json!({
                    "id": id,
                    "action": "service_browsers",
                    "serviceState": flags.service_state.clone(),
                }))
            }
            Some("tabs") => {
                if rest.len() > 1 {
                    return Err(ParseError::InvalidValue {
                        message: format!("Unknown argument for service tabs: {}", rest[1]),
                        usage: "service tabs",
                    });
                }
                Ok(json!({
                    "id": id,
                    "action": "service_tabs",
                    "serviceState": flags.service_state.clone(),
                }))
            }
            Some("monitors") => {
                if rest.get(1).copied() == Some("run-due") {
                    if rest.len() > 2 {
                        return Err(ParseError::InvalidValue {
                            message: format!("Unknown argument for service monitors run-due: {}", rest[2]),
                            usage: "service monitors run-due",
                        });
                    }
                    return Ok(json!({
                        "id": id,
                        "action": "service_monitors_run_due",
                    }));
                }
                if matches!(
                    rest.get(1).copied(),
                    Some("pause" | "resume" | "reset" | "triage")
                ) {
                    let action_name = rest[1];
                    let Some(monitor_id) = rest.get(2) else {
                        return Err(ParseError::InvalidValue {
                            message: format!("Missing monitor id for service monitors {action_name}"),
                            usage: "service monitors pause <monitor-id>\n  service monitors resume <monitor-id>\n  service monitors reset <monitor-id>\n  service monitors triage <monitor-id> [--by <text>] [--note <text>]",
                        });
                    };
                    let action = match action_name {
                        "pause" => "service_monitor_pause",
                        "resume" => "service_monitor_resume",
                        "reset" => "service_monitor_reset_failures",
                        "triage" => "service_monitor_triage",
                        _ => unreachable!("validated monitor action"),
                    };
                    let mut cmd = json!({
                        "id": id,
                        "action": action,
                        "monitorId": monitor_id,
                    });
                    let usage = "service monitors pause <monitor-id>\n  service monitors resume <monitor-id>\n  service monitors reset <monitor-id>\n  service monitors triage <monitor-id> [--by <text>] [--note <text>]";
                    let mut i = 3;
                    while i < rest.len() {
                        if action_name != "triage" {
                            return Err(ParseError::InvalidValue {
                                message: format!(
                                    "Unknown argument for service monitors {action_name}: {}",
                                    rest[i]
                                ),
                                usage,
                            });
                        }
                        match rest[i] {
                            "--by" => {
                                let Some(raw) = rest.get(i + 1) else {
                                    return Err(ParseError::InvalidValue {
                                        message: "Missing value for --by".to_string(),
                                        usage,
                                    });
                                };
                                cmd["by"] = json!(raw);
                                i += 1;
                            }
                            "--note" => {
                                let Some(raw) = rest.get(i + 1) else {
                                    return Err(ParseError::InvalidValue {
                                        message: "Missing value for --note".to_string(),
                                        usage,
                                    });
                                };
                                cmd["note"] = json!(raw);
                                i += 1;
                            }
                            other => {
                                return Err(ParseError::InvalidValue {
                                    message: format!(
                                        "Unknown argument for service monitors triage: {other}"
                                    ),
                                    usage,
                                });
                            }
                        }
                        i += 1;
                    }
                    return Ok(cmd);
                }
                let usage = "service monitors [--summary] [--failed] [--state <active|paused|faulted>]";
                let mut cmd = json!({
                    "id": id,
                    "action": "service_monitors",
                    "serviceState": flags.service_state.clone(),
                });
                let mut i = 1;
                while i < rest.len() {
                    match rest[i] {
                        "--summary" => {
                            cmd["summary"] = json!(true);
                        }
                        "--failed" => {
                            cmd["failedOnly"] = json!(true);
                        }
                        "--state" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --state".to_string(),
                                    usage,
                                });
                            };
                            match *raw {
                                "active" | "paused" | "faulted" => {
                                    cmd["monitorState"] = json!(raw);
                                }
                                _ => {
                                    return Err(ParseError::InvalidValue {
                                        message: format!("Invalid --state value: {}", raw),
                                        usage,
                                    });
                                }
                            }
                            i += 1;
                        }
                        other => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown argument for service monitors: {other}"),
                                usage,
                            });
                        }
                    }
                    i += 1;
                }
                Ok(cmd)
            }
            Some("site-policies") => {
                if rest.len() > 1 {
                    return Err(ParseError::InvalidValue {
                        message: format!("Unknown argument for service site-policies: {}", rest[1]),
                        usage: "service site-policies",
                    });
                }
                let site_policy_sources =
                    crate::native::service_model::service_site_policy_sources(
                        &flags.service_state,
                    );
                Ok(json!({
                    "id": id,
                    "action": "service_site_policies",
                    "serviceState": flags.service_state.clone(),
                    "sitePolicySources": site_policy_sources,
                }))
            }
            Some("providers") => {
                if rest.len() > 1 {
                    return Err(ParseError::InvalidValue {
                        message: format!("Unknown argument for service providers: {}", rest[1]),
                        usage: "service providers",
                    });
                }
                Ok(json!({
                    "id": id,
                    "action": "service_providers",
                    "serviceState": flags.service_state.clone(),
                }))
            }
            Some("challenges") => {
                if rest.len() > 1 {
                    return Err(ParseError::InvalidValue {
                        message: format!("Unknown argument for service challenges: {}", rest[1]),
                        usage: "service challenges",
                    });
                }
                Ok(json!({
                    "id": id,
                    "action": "service_challenges",
                    "serviceState": flags.service_state.clone(),
                }))
            }
            Some("cancel") => {
                let job_id = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                    context: "service cancel".to_string(),
                    usage: "service cancel <job-id> [--reason <text>]",
                })?;
                let mut cmd = json!({
                    "id": id,
                    "action": "service_job_cancel",
                    "jobId": job_id,
                });
                let mut i = 2;
                while i < rest.len() {
                    match rest[i] {
                        "--reason" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --reason".to_string(),
                                    usage: "service cancel <job-id> [--reason <text>]",
                                });
                            };
                            cmd["reason"] = json!(raw);
                            i += 1;
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown flag for service cancel: {}", flag),
                                usage: "service cancel <job-id> [--reason <text>]",
                            });
                        }
                    }
                    i += 1;
                }
                Ok(cmd)
            }
            Some("retry") => {
                let browser_id = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                    context: "service retry".to_string(),
                    usage: "service retry <browser-id> [--by <text>] [--note <text>]",
                })?;
                let mut cmd = json!({
                    "id": id,
                    "action": "service_browser_retry",
                    "browserId": browser_id,
                });
                let mut i = 2;
                while i < rest.len() {
                    match rest[i] {
                        "--by" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --by".to_string(),
                                    usage: "service retry <browser-id> [--by <text>] [--note <text>]",
                                });
                            };
                            cmd["by"] = json!(raw);
                            i += 1;
                        }
                        "--note" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --note".to_string(),
                                    usage: "service retry <browser-id> [--by <text>] [--note <text>]",
                                });
                            };
                            cmd["note"] = json!(raw);
                            i += 1;
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown flag for service retry: {}", flag),
                                usage: "service retry <browser-id> [--by <text>] [--note <text>]",
                            });
                        }
                    }
                    i += 1;
                }
                Ok(cmd)
            }
            Some("acknowledge") => {
                let incident_id = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                    context: "service acknowledge".to_string(),
                    usage: "service acknowledge <incident-id> [--by <text>] [--note <text>]",
                })?;
                let mut cmd = json!({
                    "id": id,
                    "action": "service_incident_acknowledge",
                    "incidentId": incident_id,
                });
                let mut i = 2;
                while i < rest.len() {
                    match rest[i] {
                        "--by" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --by".to_string(),
                                    usage: "service acknowledge <incident-id> [--by <text>] [--note <text>]",
                                });
                            };
                            cmd["by"] = json!(raw);
                            i += 1;
                        }
                        "--note" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --note".to_string(),
                                    usage: "service acknowledge <incident-id> [--by <text>] [--note <text>]",
                                });
                            };
                            cmd["note"] = json!(raw);
                            i += 1;
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown flag for service acknowledge: {}", flag),
                                usage: "service acknowledge <incident-id> [--by <text>] [--note <text>]",
                            });
                        }
                    }
                    i += 1;
                }
                Ok(cmd)
            }
            Some("resolve") => {
                let incident_id = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                    context: "service resolve".to_string(),
                    usage: "service resolve <incident-id> [--by <text>] [--note <text>]",
                })?;
                let mut cmd = json!({
                    "id": id,
                    "action": "service_incident_resolve",
                    "incidentId": incident_id,
                });
                let mut i = 2;
                while i < rest.len() {
                    match rest[i] {
                        "--by" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --by".to_string(),
                                    usage: "service resolve <incident-id> [--by <text>] [--note <text>]",
                                });
                            };
                            cmd["by"] = json!(raw);
                            i += 1;
                        }
                        "--note" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --note".to_string(),
                                    usage: "service resolve <incident-id> [--by <text>] [--note <text>]",
                                });
                            };
                            cmd["note"] = json!(raw);
                            i += 1;
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown flag for service resolve: {}", flag),
                                usage: "service resolve <incident-id> [--by <text>] [--note <text>]",
                            });
                        }
                    }
                    i += 1;
                }
                Ok(cmd)
            }
            Some("activity") => {
                let incident_id = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                    context: "service activity".to_string(),
                    usage: "service activity <incident-id>",
                })?;
                if rest.len() > 2 {
                    return Err(ParseError::InvalidValue {
                        message: format!("Unknown argument for service activity: {}", rest[2]),
                        usage: "service activity <incident-id>",
                    });
                }
                Ok(json!({
                    "id": id,
                    "action": "service_incident_activity",
                    "incidentId": incident_id,
                    "serviceState": flags.service_state.clone(),
                }))
            }
            Some("trace") => {
                let usage =
                    "service trace [--limit <n>] [--browser-id <id>] [--profile-id <id>] [--session-id <id>] [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--since <timestamp>]";
                let mut cmd = json!({
                    "id": id,
                    "action": "service_trace",
                    "serviceState": flags.service_state.clone(),
                });
                let mut i = 1;
                while i < rest.len() {
                    match rest[i] {
                        "--limit" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --limit".to_string(),
                                    usage,
                                });
                            };
                            let limit =
                                raw.parse::<usize>().map_err(|_| ParseError::InvalidValue {
                                    message: format!("Invalid --limit value: {}", raw),
                                    usage,
                                })?;
                            cmd["limit"] = json!(limit);
                            i += 1;
                        }
                        "--browser-id" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --browser-id".to_string(),
                                    usage,
                                });
                            };
                            cmd["browserId"] = json!(raw);
                            i += 1;
                        }
                        "--profile-id" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --profile-id".to_string(),
                                    usage,
                                });
                            };
                            cmd["profileId"] = json!(raw);
                            i += 1;
                        }
                        "--session-id" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --session-id".to_string(),
                                    usage,
                                });
                            };
                            cmd["sessionId"] = json!(raw);
                            i += 1;
                        }
                        "--service-name" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --service-name".to_string(),
                                    usage,
                                });
                            };
                            cmd["serviceName"] = json!(raw);
                            i += 1;
                        }
                        "--agent-name" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --agent-name".to_string(),
                                    usage,
                                });
                            };
                            cmd["agentName"] = json!(raw);
                            i += 1;
                        }
                        "--task-name" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --task-name".to_string(),
                                    usage,
                                });
                            };
                            cmd["taskName"] = json!(raw);
                            i += 1;
                        }
                        "--since" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --since".to_string(),
                                    usage,
                                });
                            };
                            cmd["since"] = json!(raw);
                            i += 1;
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown flag for service trace: {}", flag),
                                usage,
                            });
                        }
                    }
                    i += 1;
                }
                Ok(cmd)
            }
            Some("jobs") => {
                let usage =
                    "service jobs [--id <job-id>] [--limit <n>] [--state <state>] [--action <action>] [--profile-id <id>] [--session-id <id>] [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--since <timestamp>]";
                let mut cmd = json!({
                    "id": id,
                    "action": "service_jobs",
                    "serviceState": flags.service_state.clone(),
                });
                let mut i = 1;
                while i < rest.len() {
                    match rest[i] {
                        "--limit" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --limit".to_string(),
                                    usage,
                                });
                            };
                            let limit =
                                raw.parse::<usize>().map_err(|_| ParseError::InvalidValue {
                                    message: format!("Invalid --limit value: {}", raw),
                                    usage,
                                })?;
                            cmd["limit"] = json!(limit);
                            i += 1;
                        }
                        "--id" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --id".to_string(),
                                    usage,
                                });
                            };
                            cmd["jobId"] = json!(raw);
                            i += 1;
                        }
                        "--state" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --state".to_string(),
                                    usage,
                                });
                            };
                            match *raw {
                                "queued" | "running" | "succeeded" | "failed" | "cancelled"
                                | "timed_out" => {
                                    cmd["state"] = json!(raw);
                                }
                                _ => {
                                    return Err(ParseError::InvalidValue {
                                        message: format!("Invalid --state value: {}", raw),
                                        usage,
                                    });
                                }
                            }
                            i += 1;
                        }
                        "--action" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --action".to_string(),
                                    usage,
                                });
                            };
                            cmd["jobAction"] = json!(raw);
                            i += 1;
                        }
                        "--profile-id" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --profile-id".to_string(),
                                    usage,
                                });
                            };
                            cmd["profileId"] = json!(raw);
                            i += 1;
                        }
                        "--session-id" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --session-id".to_string(),
                                    usage,
                                });
                            };
                            cmd["sessionId"] = json!(raw);
                            i += 1;
                        }
                        "--service-name" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --service-name".to_string(),
                                    usage,
                                });
                            };
                            cmd["serviceName"] = json!(raw);
                            i += 1;
                        }
                        "--agent-name" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --agent-name".to_string(),
                                    usage,
                                });
                            };
                            cmd["agentName"] = json!(raw);
                            i += 1;
                        }
                        "--task-name" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --task-name".to_string(),
                                    usage,
                                });
                            };
                            cmd["taskName"] = json!(raw);
                            i += 1;
                        }
                        "--since" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --since".to_string(),
                                    usage,
                                });
                            };
                            cmd["since"] = json!(raw);
                            i += 1;
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown flag for service jobs: {}", flag),
                                usage,
                            });
                        }
                    }
                    i += 1;
                }
                Ok(cmd)
            }
            Some("incidents") | Some("remedies") => {
                let remedies_shortcut = rest[0] == "remedies";
                if remedies_shortcut && rest.get(1).copied() == Some("apply") {
                    let usage =
                        "service remedies apply --escalation <browser_degraded|monitor_attention|os_degraded_possible> [--by <text>] [--note <text>]";
                    let mut cmd = json!({
                        "id": id,
                        "action": "service_remedies_apply",
                        "escalation": "monitor_attention",
                    });
                    let mut i = 2;
                    while i < rest.len() {
                        match rest[i] {
                            "--escalation" => {
                                let Some(raw) = rest.get(i + 1) else {
                                    return Err(ParseError::InvalidValue {
                                        message: "Missing value for --escalation".to_string(),
                                        usage,
                                    });
                                };
                                match *raw {
                                    "browser_degraded"
                                    | "monitor_attention"
                                    | "os_degraded_possible" => {
                                        cmd["escalation"] = json!(raw);
                                    }
                                    _ => {
                                        return Err(ParseError::InvalidValue {
                                            message: format!(
                                                "Invalid --escalation value for service remedies apply: {}",
                                                raw
                                            ),
                                            usage,
                                        });
                                    }
                                }
                                i += 1;
                            }
                            "--by" => {
                                let Some(raw) = rest.get(i + 1) else {
                                    return Err(ParseError::InvalidValue {
                                        message: "Missing value for --by".to_string(),
                                        usage,
                                    });
                                };
                                cmd["by"] = json!(raw);
                                i += 1;
                            }
                            "--note" => {
                                let Some(raw) = rest.get(i + 1) else {
                                    return Err(ParseError::InvalidValue {
                                        message: "Missing value for --note".to_string(),
                                        usage,
                                    });
                                };
                                cmd["note"] = json!(raw);
                                i += 1;
                            }
                            other => {
                                return Err(ParseError::InvalidValue {
                                    message: format!(
                                        "Unknown argument for service remedies apply: {other}"
                                    ),
                                    usage,
                                });
                            }
                        }
                        i += 1;
                    }
                    return Ok(cmd);
                }
                let usage = if remedies_shortcut {
                    "service remedies [--limit <n>] [--handling-state <state>] [--browser-id <id>] [--profile-id <id>] [--session-id <id>] [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--since <timestamp>]"
                } else {
                    "service incidents [--summary] [--remedies] [--id <incident-id>] [--limit <n>] [--state <state>] [--severity <severity>] [--escalation <escalation>] [--handling-state <state>] [--kind <kind>] [--browser-id <id>] [--profile-id <id>] [--session-id <id>] [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--since <timestamp>]"
                };
                let mut cmd = json!({
                    "id": id,
                    "action": "service_incidents",
                    "serviceState": flags.service_state.clone(),
                });
                if remedies_shortcut {
                    cmd["summary"] = json!(true);
                    cmd["remediesOnly"] = json!(true);
                    cmd["state"] = json!("active");
                }
                let mut i = 1;
                while i < rest.len() {
                    match rest[i] {
                        "--summary" => {
                            cmd["summary"] = json!(true);
                        }
                        "--remedies" => {
                            cmd["summary"] = json!(true);
                            cmd["remediesOnly"] = json!(true);
                            cmd["state"] = json!("active");
                        }
                        "--limit" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --limit".to_string(),
                                    usage,
                                });
                            };
                            let limit =
                                raw.parse::<usize>().map_err(|_| ParseError::InvalidValue {
                                    message: format!("Invalid --limit value: {}", raw),
                                    usage,
                                })?;
                            cmd["limit"] = json!(limit);
                            i += 1;
                        }
                        "--id" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --id".to_string(),
                                    usage,
                                });
                            };
                            cmd["incidentId"] = json!(raw);
                            i += 1;
                        }
                        "--state" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --state".to_string(),
                                    usage,
                                });
                            };
                            match *raw {
                                "active" | "recovered" | "service" => {
                                    cmd["state"] = json!(raw);
                                }
                                _ => {
                                    return Err(ParseError::InvalidValue {
                                        message: format!("Invalid --state value: {}", raw),
                                        usage,
                                    });
                                }
                            }
                            i += 1;
                        }
                        "--severity" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --severity".to_string(),
                                    usage,
                                });
                            };
                            match *raw {
                                "info" | "warning" | "error" | "critical" => {
                                    cmd["severity"] = json!(raw);
                                }
                                _ => {
                                    return Err(ParseError::InvalidValue {
                                        message: format!("Invalid --severity value: {}", raw),
                                        usage,
                                    });
                                }
                            }
                            i += 1;
                        }
                        "--escalation" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --escalation".to_string(),
                                    usage,
                                });
                            };
                            match *raw {
                                "none"
                                | "browser_degraded"
                                | "browser_recovery"
                                | "job_attention"
                                | "monitor_attention"
                                | "service_triage"
                                | "os_degraded_possible" => {
                                    cmd["escalation"] = json!(raw);
                                }
                                _ => {
                                    return Err(ParseError::InvalidValue {
                                        message: format!("Invalid --escalation value: {}", raw),
                                        usage,
                                    });
                                }
                            }
                            i += 1;
                        }
                        "--handling-state" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --handling-state".to_string(),
                                    usage,
                                });
                            };
                            match *raw {
                                "unacknowledged" | "acknowledged" | "resolved" => {
                                    cmd["handlingState"] = json!(raw);
                                }
                                _ => {
                                    return Err(ParseError::InvalidValue {
                                        message: format!(
                                            "Invalid --handling-state value: {}",
                                            raw
                                        ),
                                        usage,
                                    });
                                }
                            }
                            i += 1;
                        }
                        "--kind" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --kind".to_string(),
                                    usage,
                                });
                            };
                            match *raw {
                                "browser_health_changed"
                                | "reconciliation_error"
                                | "service_job_timeout"
                                | "service_job_cancelled" => {
                                    cmd["kind"] = json!(raw);
                                }
                                _ => {
                                    return Err(ParseError::InvalidValue {
                                        message: format!("Invalid --kind value: {}", raw),
                                        usage,
                                    });
                                }
                            }
                            i += 1;
                        }
                        "--browser-id" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --browser-id".to_string(),
                                    usage,
                                });
                            };
                            cmd["browserId"] = json!(raw);
                            i += 1;
                        }
                        "--profile-id" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --profile-id".to_string(),
                                    usage,
                                });
                            };
                            cmd["profileId"] = json!(raw);
                            i += 1;
                        }
                        "--session-id" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --session-id".to_string(),
                                    usage,
                                });
                            };
                            cmd["sessionId"] = json!(raw);
                            i += 1;
                        }
                        "--service-name" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --service-name".to_string(),
                                    usage,
                                });
                            };
                            cmd["serviceName"] = json!(raw);
                            i += 1;
                        }
                        "--agent-name" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --agent-name".to_string(),
                                    usage,
                                });
                            };
                            cmd["agentName"] = json!(raw);
                            i += 1;
                        }
                        "--task-name" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --task-name".to_string(),
                                    usage,
                                });
                            };
                            cmd["taskName"] = json!(raw);
                            i += 1;
                        }
                        "--since" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --since".to_string(),
                                    usage,
                                });
                            };
                            cmd["since"] = json!(raw);
                            i += 1;
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!(
                                    "Unknown flag for service {}: {}",
                                    if remedies_shortcut { "remedies" } else { "incidents" },
                                    flag
                                ),
                                usage,
                            });
                        }
                    }
                    i += 1;
                }
                Ok(cmd)
            }
            Some("events") => {
                let usage =
                    "service events [--limit <n>] [--kind <kind>] [--browser-id <id>] [--profile-id <id>] [--session-id <id>] [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--since <timestamp>]";
                let mut cmd = json!({
                    "id": id,
                    "action": "service_events",
                    "serviceState": flags.service_state.clone(),
                });
                let mut i = 1;
                while i < rest.len() {
                    match rest[i] {
                        "--limit" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --limit".to_string(),
                                    usage,
                                });
                            };
                            let limit =
                                raw.parse::<usize>().map_err(|_| ParseError::InvalidValue {
                                    message: format!("Invalid --limit value: {}", raw),
                                    usage,
                                })?;
                            cmd["limit"] = json!(limit);
                            i += 1;
                        }
                        "--kind" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --kind".to_string(),
                                    usage,
                                });
                            };
                            match *raw {
                                "reconciliation"
                                | "browser_launch_recorded"
                                | "browser_health_changed"
                                | "browser_recovery_started"
                                | "browser_recovery_override"
                                | "tab_lifecycle_changed"
                                | "profile_lease_wait_started"
                                | "profile_lease_wait_ended"
                                | "viewer_takeover_requested"
                                | "reconciliation_error"
                                | "incident_acknowledged"
                                | "incident_resolved" => {
                                    cmd["kind"] = json!(raw);
                                }
                                _ => {
                                    return Err(ParseError::InvalidValue {
                                        message: format!("Invalid --kind value: {}", raw),
                                        usage,
                                    });
                                }
                            }
                            i += 1;
                        }
                        "--browser-id" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --browser-id".to_string(),
                                    usage,
                                });
                            };
                            cmd["browserId"] = json!(raw);
                            i += 1;
                        }
                        "--profile-id" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --profile-id".to_string(),
                                    usage,
                                });
                            };
                            cmd["profileId"] = json!(raw);
                            i += 1;
                        }
                        "--session-id" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --session-id".to_string(),
                                    usage,
                                });
                            };
                            cmd["sessionId"] = json!(raw);
                            i += 1;
                        }
                        "--service-name" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --service-name".to_string(),
                                    usage,
                                });
                            };
                            cmd["serviceName"] = json!(raw);
                            i += 1;
                        }
                        "--agent-name" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --agent-name".to_string(),
                                    usage,
                                });
                            };
                            cmd["agentName"] = json!(raw);
                            i += 1;
                        }
                        "--task-name" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --task-name".to_string(),
                                    usage,
                                });
                            };
                            cmd["taskName"] = json!(raw);
                            i += 1;
                        }
                        "--since" => {
                            let Some(raw) = rest.get(i + 1) else {
                                return Err(ParseError::InvalidValue {
                                    message: "Missing value for --since".to_string(),
                                    usage,
                                });
                            };
                            cmd["since"] = json!(raw);
                            i += 1;
                        }
                        flag => {
                            return Err(ParseError::InvalidValue {
                                message: format!("Unknown flag for service events: {}", flag),
                                usage,
                            });
                        }
                    }
                    i += 1;
                }
                Ok(cmd)
            }
            Some(sub) => Err(ParseError::UnknownSubcommand {
                subcommand: sub.to_string(),
                valid_options: &[
                    "state",
                    "status",
                    "watch",
                    "reconcile",
                    "runtime-backup",
                    "resources",
                    "gc",
                    "browser-capability",
                    "profiles",
                    "sessions",
                    "browsers",
                    "tabs",
                    "cancel",
                    "acknowledge",
                    "resolve",
                    "trace",
                    "jobs",
                    "incidents",
                    "events",
                ],
            }),
            None => Err(ParseError::MissingArguments {
                context: "service".to_string(),
                usage: "service <state|status|watch|reconcile|runtime-backup|resources|gc|browser-capability|profiles|sessions|browsers|tabs|cancel|acknowledge|resolve|trace|jobs|incidents|events>",
            }),
        },

        // === Get ===
        "get" => parse_get(&rest, &id),

        // === Is (state checks) ===
        "is" => parse_is(&rest, &id),

        // === Find (locators) ===
        "find" => parse_find(&rest, &id),

        // === Mouse ===
        "mouse" => parse_mouse(&rest, &id),

        // === Set (browser settings) ===
        "set" => parse_set(&rest, &id),

        // === Network ===
        "network" => parse_network(&rest, &id),

        // === Storage ===
        "storage" => parse_storage(&rest, &id),

        // === Cookies ===
        "cookies" => {
            let op = rest.first().unwrap_or(&"get");
            match *op {
                "set" => {
                    let name = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                        context: "cookies set".to_string(),
                        usage: "cookies set <name> <value> [--url <url>] [--domain <domain>] [--path <path>] [--httpOnly] [--secure] [--sameSite <Strict|Lax|None>] [--expires <timestamp>]",
                    })?;
                    let value = rest.get(2).ok_or_else(|| ParseError::MissingArguments {
                        context: "cookies set".to_string(),
                        usage: "cookies set <name> <value> [--url <url>] [--domain <domain>] [--path <path>] [--httpOnly] [--secure] [--sameSite <Strict|Lax|None>] [--expires <timestamp>]",
                    })?;

                    let mut cookie = json!({ "name": name, "value": value });

                    // Parse optional flags
                    let mut i = 3;
                    while i < rest.len() {
                        match rest[i] {
                            "--url" => {
                                if let Some(url) = rest.get(i + 1) {
                                    cookie["url"] = json!(url);
                                    i += 2;
                                } else {
                                    return Err(ParseError::MissingArguments {
                                        context: "cookies set --url".to_string(),
                                        usage: "--url <url>",
                                    });
                                }
                            }
                            "--domain" => {
                                if let Some(domain) = rest.get(i + 1) {
                                    cookie["domain"] = json!(domain);
                                    i += 2;
                                } else {
                                    return Err(ParseError::MissingArguments {
                                        context: "cookies set --domain".to_string(),
                                        usage: "--domain <domain>",
                                    });
                                }
                            }
                            "--path" => {
                                if let Some(path) = rest.get(i + 1) {
                                    cookie["path"] = json!(path);
                                    i += 2;
                                } else {
                                    return Err(ParseError::MissingArguments {
                                        context: "cookies set --path".to_string(),
                                        usage: "--path <path>",
                                    });
                                }
                            }
                            "--httpOnly" => {
                                cookie["httpOnly"] = json!(true);
                                i += 1;
                            }
                            "--secure" => {
                                cookie["secure"] = json!(true);
                                i += 1;
                            }
                            "--sameSite" => {
                                if let Some(same_site) = rest.get(i + 1) {
                                    // Validate sameSite value
                                    if *same_site == "Strict"
                                        || *same_site == "Lax"
                                        || *same_site == "None"
                                    {
                                        cookie["sameSite"] = json!(same_site);
                                        i += 2;
                                    } else {
                                        return Err(ParseError::MissingArguments {
                                            context: "cookies set --sameSite".to_string(),
                                            usage: "--sameSite <Strict|Lax|None>",
                                        });
                                    }
                                } else {
                                    return Err(ParseError::MissingArguments {
                                        context: "cookies set --sameSite".to_string(),
                                        usage: "--sameSite <Strict|Lax|None>",
                                    });
                                }
                            }
                            "--expires" => {
                                if let Some(expires_str) = rest.get(i + 1) {
                                    if let Ok(expires) = expires_str.parse::<i64>() {
                                        cookie["expires"] = json!(expires);
                                        i += 2;
                                    } else {
                                        return Err(ParseError::MissingArguments {
                                            context: "cookies set --expires".to_string(),
                                            usage: "--expires <timestamp>",
                                        });
                                    }
                                } else {
                                    return Err(ParseError::MissingArguments {
                                        context: "cookies set --expires".to_string(),
                                        usage: "--expires <timestamp>",
                                    });
                                }
                            }
                            _ => {
                                // Unknown flag, skip it (or could error)
                                i += 1;
                            }
                        }
                    }

                    Ok(json!({ "id": id, "action": "cookies_set", "cookies": [cookie] }))
                }
                "clear" => Ok(json!({ "id": id, "action": "cookies_clear" })),
                _ => Ok(json!({ "id": id, "action": "cookies_get" })),
            }
        }

        // === Tabs ===
        "tab" => match rest.first().copied() {
            Some("new") => {
                let mut cmd = json!({ "id": id, "action": "tab_new" });
                if let Some(url) = rest.get(1) {
                    cmd["url"] = json!(url);
                }
                Ok(cmd)
            }
            Some("list") => Ok(json!({
                "id": id,
                "action": "tab_list",
                "verbose": rest.contains(&"--verbose")
            })),
            Some("close") => {
                let mut cmd = json!({ "id": id, "action": "tab_close" });
                if let Some(index) = rest.get(1).and_then(|s| s.parse::<i32>().ok()) {
                    cmd["index"] = json!(index);
                }
                Ok(cmd)
            }
            Some(n) if n.parse::<i32>().is_ok() => {
                let index = n.parse::<i32>().expect("already checked parse succeeds");
                Ok(json!({ "id": id, "action": "tab_switch", "index": index }))
            }
            _ => Ok(json!({ "id": id, "action": "tab_list" })),
        },

        // === Window ===
        "window" => {
            const VALID: &[&str] = &["new"];
            match rest.first().copied() {
                Some("new") => {
                    let mut cmd = json!({ "id": id, "action": "window_new" });
                    for value in rest.iter().skip(1) {
                        match *value {
                            "--same-profile" => cmd["sameProfile"] = json!(true),
                            flag if flag.starts_with("--") => {
                                return Err(ParseError::InvalidValue {
                                    message: format!("Unknown flag for window new: {}", flag),
                                    usage: "window new [url] [--same-profile]",
                                });
                            }
                            url if cmd.get("url").is_none() => cmd["url"] = json!(url),
                            extra => {
                                return Err(ParseError::InvalidValue {
                                    message: format!("Unexpected argument for window new: {}", extra),
                                    usage: "window new [url] [--same-profile]",
                                });
                            }
                        }
                    }
                    Ok(cmd)
                }
                Some(sub) => Err(ParseError::UnknownSubcommand {
                    subcommand: sub.to_string(),
                    valid_options: VALID,
                }),
                None => Err(ParseError::MissingArguments {
                    context: "window".to_string(),
                    usage: "window <new>",
                }),
            }
        }

        // === Frame ===
        "frame" => {
            if rest.first().copied() == Some("main") {
                Ok(json!({ "id": id, "action": "mainframe" }))
            } else {
                let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                    context: "frame".to_string(),
                    usage: "frame <selector|main>",
                })?;
                Ok(json!({ "id": id, "action": "frame", "selector": sel }))
            }
        }

        // === Dialog ===
        "dialog" => {
            const VALID: &[&str] = &["accept", "dismiss", "status"];
            match rest.first().copied() {
                Some("accept") => {
                    let mut cmd = json!({ "id": id, "action": "dialog", "response": "accept" });
                    if let Some(prompt_text) = rest.get(1) {
                        cmd["promptText"] = json!(prompt_text);
                    }
                    Ok(cmd)
                }
                Some("dismiss") => {
                    let mut cmd = json!({ "id": id, "action": "dialog", "response": "dismiss" });
                    if let Some(prompt_text) = rest.get(1) {
                        cmd["promptText"] = json!(prompt_text);
                    }
                    Ok(cmd)
                }
                Some("status") => Ok(json!({ "id": id, "action": "dialog", "response": "status" })),
                Some(sub) => Err(ParseError::UnknownSubcommand {
                    subcommand: sub.to_string(),
                    valid_options: VALID,
                }),
                None => Err(ParseError::MissingArguments {
                    context: "dialog".to_string(),
                    usage: "dialog <accept|dismiss|status> [text]",
                }),
            }
        }

        // === Debug ===
        "trace" => {
            const VALID: &[&str] = &["start", "stop"];
            match rest.first().copied() {
                Some("start") => Ok(json!({ "id": id, "action": "trace_start" })),
                Some("stop") => {
                    let mut cmd = json!({ "id": id, "action": "trace_stop" });
                    if let Some(path) = rest.get(1) {
                        cmd["path"] = json!(path);
                    }
                    Ok(cmd)
                }
                Some(sub) => Err(ParseError::UnknownSubcommand {
                    subcommand: sub.to_string(),
                    valid_options: VALID,
                }),
                None => Err(ParseError::MissingArguments {
                    context: "trace".to_string(),
                    usage: "trace <start|stop> [path]",
                }),
            }
        }

        // === Profiler (CDP Tracing / Chromium profiling) ===
        "profiler" => {
            const VALID: &[&str] = &["start", "stop"];
            match rest.first().copied() {
                Some("start") => {
                    let mut cmd = json!({ "id": id, "action": "profiler_start" });
                    if let Some(idx) = rest.iter().position(|s| *s == "--categories") {
                        if let Some(cats) = rest.get(idx + 1) {
                            let categories: Vec<&str> = cats.split(',').collect();
                            cmd["categories"] = json!(categories);
                        } else {
                            return Err(ParseError::MissingArguments {
                                context: "profiler start --categories".to_string(),
                                usage: "--categories <list>",
                            });
                        }
                    }
                    Ok(cmd)
                }
                Some("stop") => {
                    let mut cmd = json!({ "id": id, "action": "profiler_stop" });
                    if let Some(path) = rest.get(1) {
                        cmd["path"] = json!(path);
                    }
                    Ok(cmd)
                }
                Some(sub) => Err(ParseError::UnknownSubcommand {
                    subcommand: sub.to_string(),
                    valid_options: VALID,
                }),
                None => Err(ParseError::MissingArguments {
                    context: "profiler".to_string(),
                    usage: "profiler <start|stop> [options]",
                }),
            }
        }

        // === Recording (browser video recording) ===
        "record" => {
            const VALID: &[&str] = &["start", "stop", "restart"];
            match rest.first().copied() {
                Some("start") => {
                    let path = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                        context: "record start".to_string(),
                        usage: "record start <output.webm> [url]",
                    })?;
                    // Optional URL parameter
                    let url = rest.get(2);
                    let mut cmd = json!({ "id": id, "action": "recording_start", "path": path });
                    if let Some(u) = url {
                        // Add https:// prefix if needed (preserve special schemes)
                        let url_str = if u.starts_with("http") || u.contains("://") {
                            u.to_string()
                        } else {
                            format!("https://{}", u)
                        };
                        cmd["url"] = json!(url_str);
                    }
                    Ok(cmd)
                }
                Some("stop") => Ok(json!({ "id": id, "action": "recording_stop" })),
                Some("restart") => {
                    let path = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                        context: "record restart".to_string(),
                        usage: "record restart <output.webm> [url]",
                    })?;
                    // Optional URL parameter
                    let url = rest.get(2);
                    let mut cmd = json!({ "id": id, "action": "recording_restart", "path": path });
                    if let Some(u) = url {
                        // Add https:// prefix if needed (preserve special schemes)
                        let url_str = if u.starts_with("http") || u.contains("://") {
                            u.to_string()
                        } else {
                            format!("https://{}", u)
                        };
                        cmd["url"] = json!(url_str);
                    }
                    Ok(cmd)
                }
                Some(sub) => Err(ParseError::UnknownSubcommand {
                    subcommand: sub.to_string(),
                    valid_options: VALID,
                }),
                None => Err(ParseError::MissingArguments {
                    context: "record".to_string(),
                    usage: "record <start|stop|restart> [path] [url]",
                }),
            }
        }
        "console" => {
            let clear = rest.contains(&"--clear");
            Ok(json!({ "id": id, "action": "console", "clear": clear }))
        }
        "errors" => {
            let clear = rest.contains(&"--clear");
            Ok(json!({ "id": id, "action": "errors", "clear": clear }))
        }
        "highlight" => {
            let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "highlight".to_string(),
                usage: "highlight <selector>",
            })?;
            Ok(json!({ "id": id, "action": "highlight", "selector": sel }))
        }

        // === Clipboard ===
        "clipboard" => match rest.first().copied() {
            Some("read") | None => {
                Ok(json!({ "id": id, "action": "clipboard", "operation": "read" }))
            }
            Some("write") => {
                rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                    context: "clipboard write".to_string(),
                    usage: "clipboard write <text>",
                })?;
                let text = rest[1..].join(" ");
                Ok(json!({ "id": id, "action": "clipboard", "operation": "write", "text": text }))
            }
            Some("copy") => Ok(json!({ "id": id, "action": "clipboard", "operation": "copy" })),
            Some("paste") => Ok(json!({ "id": id, "action": "clipboard", "operation": "paste" })),
            Some(sub) => Err(ParseError::UnknownSubcommand {
                subcommand: sub.to_string(),
                valid_options: &["read", "write", "copy", "paste"],
            }),
        },

        // === State ===
        "state" => {
            const VALID: &[&str] = &["save", "load", "list", "clear", "show", "clean", "rename"];
            match rest.first().copied() {
                Some("save") => {
                    let path = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                        context: "state save".to_string(),
                        usage: "state save <path>",
                    })?;
                    Ok(json!({ "id": id, "action": "state_save", "path": path }))
                }
                Some("load") => {
                    let path = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                        context: "state load".to_string(),
                        usage: "state load <path>",
                    })?;
                    Ok(json!({ "id": id, "action": "state_load", "path": path }))
                }
                Some("list") => Ok(json!({ "id": id, "action": "state_list" })),
                Some("clear") => {
                    let mut session_name: Option<&str> = None;
                    let mut all = false;

                    let mut i = 1;
                    while i < rest.len() {
                        match rest[i] {
                            "--all" | "-a" => {
                                all = true;
                            }
                            arg if !arg.starts_with('-') => {
                                session_name = Some(arg);
                            }
                            _ => {}
                        }
                        i += 1;
                    }

                    if let Some(name) = session_name {
                        if !is_valid_session_name(name) {
                            return Err(ParseError::InvalidSessionName {
                                name: name.to_string(),
                            });
                        }
                    }

                    let mut cmd = json!({ "id": id, "action": "state_clear" });
                    if all {
                        cmd["all"] = json!(true);
                    }
                    if let Some(name) = session_name {
                        cmd["sessionName"] = json!(name);
                    }
                    Ok(cmd)
                }
                Some("show") => {
                    let filename = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                        context: "state show".to_string(),
                        usage: "state show <filename>",
                    })?;
                    Ok(json!({ "id": id, "action": "state_show", "path": filename }))
                }
                Some("clean") => {
                    let mut days: Option<i64> = None;

                    let mut i = 1;
                    while i < rest.len() {
                        if rest[i] == "--older-than" {
                            if let Some(d) = rest.get(i + 1) {
                                days = d.parse().ok();
                                i += 1;
                            }
                        }
                        i += 1;
                    }

                    let days = days.ok_or_else(|| ParseError::MissingArguments {
                        context: "state clean".to_string(),
                        usage: "state clean --older-than <days>",
                    })?;

                    Ok(json!({ "id": id, "action": "state_clean", "days": days }))
                }
                Some("rename") => {
                    let old_name = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                        context: "state rename".to_string(),
                        usage: "state rename <old-name> <new-name>",
                    })?;
                    let new_name = rest.get(2).ok_or_else(|| ParseError::MissingArguments {
                        context: "state rename".to_string(),
                        usage: "state rename <old-name> <new-name>",
                    })?;
                    let old_name = old_name.trim_end_matches(".json");
                    let new_name = new_name.trim_end_matches(".json");

                    if !is_valid_session_name(old_name) {
                        return Err(ParseError::InvalidSessionName {
                            name: old_name.to_string(),
                        });
                    }
                    if !is_valid_session_name(new_name) {
                        return Err(ParseError::InvalidSessionName {
                            name: new_name.to_string(),
                        });
                    }

                    Ok(
                        json!({ "id": id, "action": "state_rename", "oldName": old_name, "newName": new_name }),
                    )
                }
                Some(sub) => Err(ParseError::UnknownSubcommand {
                    subcommand: sub.to_string(),
                    valid_options: VALID,
                }),
                None => Err(ParseError::MissingArguments {
                    context: "state".to_string(),
                    usage: "state <save|load|list|clear|show|clean|rename> ...",
                }),
            }
        }

        // === iOS-specific commands ===
        "tap" => {
            // Alias for click (semantic clarity for touch interfaces)
            let sel = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "tap".to_string(),
                usage: "tap <selector>",
            })?;
            Ok(json!({ "id": id, "action": "tap", "selector": sel }))
        }
        "swipe" => {
            let direction = rest.first().ok_or_else(|| ParseError::MissingArguments {
                context: "swipe".to_string(),
                usage: "swipe <up|down|left|right> [distance]",
            })?;
            let valid_directions = ["up", "down", "left", "right"];
            if !valid_directions.contains(direction) {
                return Err(ParseError::InvalidValue {
                    message: format!("Invalid swipe direction: {}", direction),
                    usage: "swipe <up|down|left|right> [distance]",
                });
            }
            let mut cmd = json!({ "id": id, "action": "swipe", "direction": direction });
            if let Some(distance) = rest.get(1) {
                if let Ok(d) = distance.parse::<u32>() {
                    cmd.as_object_mut()
                        .unwrap()
                        .insert("distance".to_string(), json!(d));
                }
            }
            Ok(cmd)
        }
        "device" => {
            match rest.first().copied() {
                Some("list") | None => {
                    // List available iOS simulators
                    Ok(json!({ "id": id, "action": "device_list" }))
                }
                Some(sub) => Err(ParseError::UnknownSubcommand {
                    subcommand: sub.to_string(),
                    valid_options: &["list"],
                }),
            }
        }

        "diff" => parse_diff(&rest, &id),

        // === Batch ===
        "batch" => {
            let bail = rest.contains(&"--bail");
            let dependent = rest.contains(&"--dependent");
            let commands: Vec<&str> = rest
                .iter()
                .filter(|a| **a != "--bail" && **a != "--dependent")
                .copied()
                .collect();
            let mut cmd = json!({
                "id": id,
                "action": "batch",
                "bail": bail,
                "dependent": dependent,
            });
            if !commands.is_empty() {
                cmd["commands"] = json!(commands);
            }
            Ok(cmd)
        }

        _ => Err(ParseError::UnknownCommand {
            command: cmd.to_string(),
        }),
    }
}

fn manual_login_preferred_service_for_url(url: &str, flags: &Flags) -> Option<String> {
    if flags.manual_login_preferred_services.is_empty() {
        return None;
    }

    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let path = parsed.path().to_ascii_lowercase();

    flags
        .manual_login_preferred_services
        .iter()
        .find(|service| service_matches_host(service, &host, &path))
        .cloned()
}

fn service_matches_host(service: &str, host: &str, path: &str) -> bool {
    match service {
        "google" => {
            host == "accounts.google.com"
                || host.ends_with(".accounts.google.com")
                || ((host == "google.com" || host.ends_with(".google.com"))
                    && (path.contains("signin") || path.contains("login")))
        }
        "github" => {
            host == "github.com"
                && (path == "/login" || path.starts_with("/login/") || path.contains("sessions"))
        }
        "microsoft" | "office365" | "azure" => {
            matches!(
                host,
                "login.microsoftonline.com" | "login.live.com" | "login.microsoft.com"
            )
        }
        "slack" => host == "slack.com" && path.contains("signin"),
        other => host == other || host.ends_with(&format!(".{}", other)),
    }
}

fn parse_diff(rest: &[&str], id: &str) -> Result<Value, ParseError> {
    const VALID: &[&str] = &["snapshot", "screenshot", "url"];

    match rest.first().copied() {
        Some("snapshot") => {
            let mut cmd = json!({ "id": id, "action": "diff_snapshot" });
            let obj = cmd.as_object_mut().unwrap();
            let mut i = 1;
            while i < rest.len() {
                match rest[i] {
                    "-b" | "--baseline" => {
                        if let Some(path) = rest.get(i + 1) {
                            obj.insert("baseline".to_string(), json!(path));
                            i += 1;
                        } else {
                            return Err(ParseError::MissingArguments {
                                context: "diff snapshot --baseline".to_string(),
                                usage: "diff snapshot --baseline <file>",
                            });
                        }
                    }
                    "-s" | "--selector" => {
                        if let Some(s) = rest.get(i + 1) {
                            obj.insert("selector".to_string(), json!(s));
                            i += 1;
                        } else {
                            return Err(ParseError::MissingArguments {
                                context: "diff snapshot --selector".to_string(),
                                usage: "diff snapshot --selector <sel>",
                            });
                        }
                    }
                    "-c" | "--compact" => {
                        obj.insert("compact".to_string(), json!(true));
                    }
                    "-d" | "--depth" => {
                        if let Some(d) = rest.get(i + 1) {
                            match d.parse::<u32>() {
                                Ok(n) => {
                                    obj.insert("maxDepth".to_string(), json!(n));
                                    i += 1;
                                }
                                Err(_) => {
                                    return Err(ParseError::InvalidValue {
                                        message: format!(
                                            "Depth must be a non-negative integer, got: {}",
                                            d
                                        ),
                                        usage: "diff snapshot --depth <n>",
                                    });
                                }
                            }
                        } else {
                            return Err(ParseError::MissingArguments {
                                context: "diff snapshot --depth".to_string(),
                                usage: "diff snapshot --depth <n>",
                            });
                        }
                    }
                    other if other.starts_with('-') => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Unknown flag: {}", other),
                            usage: "diff snapshot [--baseline <file>] [--selector <sel>] [--compact] [--depth <n>]",
                        });
                    }
                    other => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Unexpected argument: {}", other),
                            usage: "diff snapshot [--baseline <file>] [--selector <sel>] [--compact] [--depth <n>]",
                        });
                    }
                }
                i += 1;
            }
            Ok(cmd)
        }
        Some("screenshot") => {
            let mut cmd = json!({ "id": id, "action": "diff_screenshot" });
            let obj = cmd.as_object_mut().unwrap();
            let mut i = 1;
            while i < rest.len() {
                match rest[i] {
                    "-b" | "--baseline" => {
                        if let Some(path) = rest.get(i + 1) {
                            obj.insert("baseline".to_string(), json!(path));
                            i += 1;
                        } else {
                            return Err(ParseError::MissingArguments {
                                context: "diff screenshot --baseline".to_string(),
                                usage: "diff screenshot --baseline <file>",
                            });
                        }
                    }
                    "-o" | "--output" => {
                        if let Some(path) = rest.get(i + 1) {
                            obj.insert("output".to_string(), json!(path));
                            i += 1;
                        } else {
                            return Err(ParseError::MissingArguments {
                                context: "diff screenshot --output".to_string(),
                                usage: "diff screenshot --output <file>",
                            });
                        }
                    }
                    "-t" | "--threshold" => {
                        if let Some(t) = rest.get(i + 1) {
                            match t.parse::<f64>() {
                                Ok(n) if (0.0..=1.0).contains(&n) => {
                                    obj.insert("threshold".to_string(), json!(n));
                                    i += 1;
                                }
                                Ok(n) => {
                                    return Err(ParseError::InvalidValue {
                                        message: format!(
                                            "Threshold must be between 0 and 1, got {}",
                                            n
                                        ),
                                        usage: "diff screenshot --threshold <0-1>",
                                    });
                                }
                                Err(_) => {
                                    return Err(ParseError::InvalidValue {
                                        message: format!("Invalid threshold value: {}", t),
                                        usage: "diff screenshot --threshold <0-1>",
                                    });
                                }
                            }
                        } else {
                            return Err(ParseError::MissingArguments {
                                context: "diff screenshot --threshold".to_string(),
                                usage: "diff screenshot --threshold <0-1>",
                            });
                        }
                    }
                    "-s" | "--selector" => {
                        if let Some(s) = rest.get(i + 1) {
                            obj.insert("selector".to_string(), json!(s));
                            i += 1;
                        } else {
                            return Err(ParseError::MissingArguments {
                                context: "diff screenshot --selector".to_string(),
                                usage: "diff screenshot --selector <sel>",
                            });
                        }
                    }
                    "--full" | "-f" => {
                        obj.insert("fullPage".to_string(), json!(true));
                    }
                    other if other.starts_with('-') => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Unknown flag: {}", other),
                            usage: "diff screenshot --baseline <file> [--output <file>] [--threshold <0-1>] [--selector <sel>] [--full/-f]",
                        });
                    }
                    other => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Unexpected argument: {}", other),
                            usage: "diff screenshot --baseline <file> [--output <file>] [--threshold <0-1>] [--selector <sel>] [--full/-f]",
                        });
                    }
                }
                i += 1;
            }
            if !obj.contains_key("baseline") {
                return Err(ParseError::MissingArguments {
                    context: "diff screenshot".to_string(),
                    usage: "diff screenshot --baseline <file>",
                });
            }
            Ok(cmd)
        }
        Some("url") => {
            let url1 = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "diff url".to_string(),
                usage: "diff url <url1> <url2>",
            })?;
            let url2 = rest.get(2).ok_or_else(|| ParseError::MissingArguments {
                context: "diff url".to_string(),
                usage: "diff url <url1> <url2>",
            })?;
            let mut cmd = json!({
                "id": id,
                "action": "diff_url",
                "url1": url1,
                "url2": url2,
            });
            let obj = cmd.as_object_mut().unwrap();
            let mut i = 3;
            while i < rest.len() {
                match rest[i] {
                    "--screenshot" => {
                        obj.insert("screenshot".to_string(), json!(true));
                    }
                    "--full" | "-f" => {
                        obj.insert("fullPage".to_string(), json!(true));
                    }
                    "--wait-until" => {
                        if let Some(val) = rest.get(i + 1) {
                            obj.insert("waitUntil".to_string(), json!(val));
                            i += 1;
                        } else {
                            return Err(ParseError::MissingArguments {
                                context: "diff url --wait-until".to_string(),
                                usage: "diff url <url1> <url2> --wait-until <load|domcontentloaded|networkidle>",
                            });
                        }
                    }
                    "-s" | "--selector" => {
                        if let Some(s) = rest.get(i + 1) {
                            obj.insert("selector".to_string(), json!(s));
                            i += 1;
                        } else {
                            return Err(ParseError::MissingArguments {
                                context: "diff url --selector".to_string(),
                                usage: "diff url <url1> <url2> --selector <sel>",
                            });
                        }
                    }
                    "-c" | "--compact" => {
                        obj.insert("compact".to_string(), json!(true));
                    }
                    "-d" | "--depth" => {
                        if let Some(d) = rest.get(i + 1) {
                            match d.parse::<u32>() {
                                Ok(n) => {
                                    obj.insert("maxDepth".to_string(), json!(n));
                                    i += 1;
                                }
                                Err(_) => {
                                    return Err(ParseError::InvalidValue {
                                        message: format!(
                                            "Depth must be a non-negative integer, got: {}",
                                            d
                                        ),
                                        usage: "diff url <url1> <url2> --depth <n>",
                                    });
                                }
                            }
                        } else {
                            return Err(ParseError::MissingArguments {
                                context: "diff url --depth".to_string(),
                                usage: "diff url <url1> <url2> --depth <n>",
                            });
                        }
                    }
                    other if other.starts_with('-') => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Unknown flag: {}", other),
                            usage: "diff url <url1> <url2> [--screenshot] [--full/-f] [--wait-until <strategy>] [--selector <sel>] [--compact] [--depth <n>]",
                        });
                    }
                    other => {
                        return Err(ParseError::InvalidValue {
                            message: format!("Unexpected argument: {}", other),
                            usage: "diff url <url1> <url2> [--screenshot] [--full/-f] [--wait-until <strategy>] [--selector <sel>] [--compact] [--depth <n>]",
                        });
                    }
                }
                i += 1;
            }
            Ok(cmd)
        }
        Some(sub) => Err(ParseError::UnknownSubcommand {
            subcommand: sub.to_string(),
            valid_options: VALID,
        }),
        None => Err(ParseError::MissingArguments {
            context: "diff".to_string(),
            usage: "diff <snapshot|screenshot|url>",
        }),
    }
}

fn parse_get(rest: &[&str], id: &str) -> Result<Value, ParseError> {
    const VALID: &[&str] = &[
        "text",
        "html",
        "value",
        "attr",
        "url",
        "title",
        "count",
        "box",
        "styles",
        "cdp-url",
        "browser-pid",
    ];

    match rest.first().copied() {
        Some("text") => {
            let sel = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "get text".to_string(),
                usage: "get text <selector>",
            })?;
            Ok(json!({ "id": id, "action": "gettext", "selector": sel }))
        }
        Some("html") => {
            let sel = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "get html".to_string(),
                usage: "get html <selector>",
            })?;
            Ok(json!({ "id": id, "action": "innerhtml", "selector": sel }))
        }
        Some("value") => {
            let sel = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "get value".to_string(),
                usage: "get value <selector>",
            })?;
            Ok(json!({ "id": id, "action": "inputvalue", "selector": sel }))
        }
        Some("attr") => {
            let sel = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "get attr".to_string(),
                usage: "get attr <selector> <attribute>",
            })?;
            let attr = rest.get(2).ok_or_else(|| ParseError::MissingArguments {
                context: "get attr".to_string(),
                usage: "get attr <selector> <attribute>",
            })?;
            Ok(json!({ "id": id, "action": "getattribute", "selector": sel, "attribute": attr }))
        }
        Some("url") => Ok(json!({ "id": id, "action": "url" })),
        Some("cdp-url") => Ok(json!({ "id": id, "action": "cdp_url" })),
        Some("browser-pid") => Ok(json!({ "id": id, "action": "browser_pid" })),
        Some("title") => Ok(json!({ "id": id, "action": "title" })),
        Some("count") => {
            let sel = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "get count".to_string(),
                usage: "get count <selector>",
            })?;
            Ok(json!({ "id": id, "action": "count", "selector": sel }))
        }
        Some("box") => {
            let sel = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "get box".to_string(),
                usage: "get box <selector>",
            })?;
            Ok(json!({ "id": id, "action": "boundingbox", "selector": sel }))
        }
        Some("styles") => {
            let sel = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "get styles".to_string(),
                usage: "get styles <selector>",
            })?;
            Ok(json!({ "id": id, "action": "styles", "selector": sel }))
        }
        Some(sub) => Err(ParseError::UnknownSubcommand {
            subcommand: sub.to_string(),
            valid_options: VALID,
        }),
        None => Err(ParseError::MissingArguments {
            context: "get".to_string(),
            usage: "get <text|html|value|attr|url|title|count|box|styles|cdp-url|browser-pid> [args...]",
        }),
    }
}

fn parse_is(rest: &[&str], id: &str) -> Result<Value, ParseError> {
    const VALID: &[&str] = &["visible", "enabled", "checked"];

    match rest.first().copied() {
        Some("visible") => {
            let sel = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "is visible".to_string(),
                usage: "is visible <selector>",
            })?;
            Ok(json!({ "id": id, "action": "isvisible", "selector": sel }))
        }
        Some("enabled") => {
            let sel = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "is enabled".to_string(),
                usage: "is enabled <selector>",
            })?;
            Ok(json!({ "id": id, "action": "isenabled", "selector": sel }))
        }
        Some("checked") => {
            let sel = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "is checked".to_string(),
                usage: "is checked <selector>",
            })?;
            Ok(json!({ "id": id, "action": "ischecked", "selector": sel }))
        }
        Some(sub) => Err(ParseError::UnknownSubcommand {
            subcommand: sub.to_string(),
            valid_options: VALID,
        }),
        None => Err(ParseError::MissingArguments {
            context: "is".to_string(),
            usage: "is <visible|enabled|checked> <selector>",
        }),
    }
}

fn parse_find(rest: &[&str], id: &str) -> Result<Value, ParseError> {
    const VALID: &[&str] = &[
        "role",
        "text",
        "label",
        "placeholder",
        "alt",
        "title",
        "testid",
        "first",
        "last",
        "nth",
    ];

    let locator = rest.first().ok_or_else(|| ParseError::MissingArguments {
        context: "find".to_string(),
        usage: "find <locator> <value> [action] [text]",
    })?;

    match *locator {
        "role" | "text" | "label" | "placeholder" | "alt" | "title" | "testid" | "first"
        | "last" => {
            let value = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: format!("find {}", locator),
                usage: match *locator {
                    "role" => "find role <role> [action] [--name <name>] [--exact]",
                    "text" => "find text <text> [action] [--exact]",
                    "label" => "find label <label> [action] [text] [--exact]",
                    "placeholder" => "find placeholder <text> [action] [text] [--exact]",
                    "alt" => "find alt <text> [action] [--exact]",
                    "title" => "find title <text> [action] [--exact]",
                    "testid" => "find testid <id> [action] [text]",
                    "first" => "find first <selector> [action] [text]",
                    "last" => "find last <selector> [action] [text]",
                    _ => "find <locator> <value> [action] [text]",
                },
            })?;
            let subaction = rest.get(2).unwrap_or(&"click");
            let mut name: Option<&str> = None;
            let mut exact = false;
            let mut fill_parts: Vec<&str> = Vec::new();

            if rest.len() > 3 {
                let mut i = 3;
                while i < rest.len() {
                    match rest[i] {
                        "--exact" => {
                            exact = true;
                            i += 1;
                        }
                        "--name" => {
                            let n =
                                rest.get(i + 1)
                                    .ok_or_else(|| ParseError::MissingArguments {
                                        context: format!("find {}", locator),
                                        usage:
                                            "find role <role> [action] [--name <name>] [--exact]",
                                    })?;
                            name = Some(*n);
                            i += 2;
                        }
                        token => {
                            fill_parts.push(token);
                            i += 1;
                        }
                    }
                }
            }

            let fill_value = if fill_parts.is_empty() {
                None
            } else {
                Some(fill_parts.join(" "))
            };

            match *locator {
                "role" => {
                    let mut cmd = json!({ "id": id, "action": "getbyrole", "role": value, "subaction": subaction, "name": name, "exact": exact });
                    if let Some(v) = fill_value {
                        cmd["value"] = json!(v);
                    }
                    Ok(cmd)
                }
                "text" => Ok(
                    json!({ "id": id, "action": "getbytext", "text": value, "subaction": subaction, "exact": exact }),
                ),
                "label" => {
                    let mut cmd = json!({ "id": id, "action": "getbylabel", "label": value, "subaction": subaction, "exact": exact });
                    if let Some(v) = fill_value {
                        cmd["value"] = json!(v);
                    }
                    Ok(cmd)
                }
                "placeholder" => {
                    let mut cmd = json!({ "id": id, "action": "getbyplaceholder", "placeholder": value, "subaction": subaction, "exact": exact });
                    if let Some(v) = fill_value {
                        cmd["value"] = json!(v);
                    }
                    Ok(cmd)
                }
                "alt" => Ok(
                    json!({ "id": id, "action": "getbyalttext", "text": value, "subaction": subaction, "exact": exact }),
                ),
                "title" => Ok(
                    json!({ "id": id, "action": "getbytitle", "text": value, "subaction": subaction, "exact": exact }),
                ),
                "testid" => {
                    let mut cmd = json!({ "id": id, "action": "getbytestid", "testId": value, "subaction": subaction });
                    if let Some(v) = fill_value {
                        cmd["value"] = json!(v);
                    }
                    Ok(cmd)
                }
                "first" => {
                    let mut cmd = json!({ "id": id, "action": "nth", "selector": value, "index": 0, "subaction": subaction });
                    if let Some(v) = fill_value {
                        cmd["value"] = json!(v);
                    }
                    Ok(cmd)
                }
                "last" => {
                    let mut cmd = json!({ "id": id, "action": "nth", "selector": value, "index": -1, "subaction": subaction });
                    if let Some(v) = fill_value {
                        cmd["value"] = json!(v);
                    }
                    Ok(cmd)
                }
                _ => unreachable!(),
            }
        }
        "nth" => {
            let idx_str = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "find nth".to_string(),
                usage: "find nth <index> <selector> [action] [text]",
            })?;
            let idx = idx_str
                .parse::<i32>()
                .map_err(|_| ParseError::MissingArguments {
                    context: "find nth".to_string(),
                    usage: "find nth <index> <selector> [action] [text]",
                })?;
            let sel = rest.get(2).ok_or_else(|| ParseError::MissingArguments {
                context: "find nth".to_string(),
                usage: "find nth <index> <selector> [action] [text]",
            })?;
            let sub = rest.get(3).unwrap_or(&"click");
            let fv = if rest.len() > 4 {
                Some(rest[4..].join(" "))
            } else {
                None
            };
            let mut cmd = json!({ "id": id, "action": "nth", "selector": sel, "index": idx, "subaction": sub });
            if let Some(v) = fv {
                cmd["value"] = json!(v);
            }
            Ok(cmd)
        }
        _ => Err(ParseError::UnknownSubcommand {
            subcommand: locator.to_string(),
            valid_options: VALID,
        }),
    }
}

fn parse_mouse(rest: &[&str], id: &str) -> Result<Value, ParseError> {
    const VALID: &[&str] = &["move", "down", "up", "wheel"];

    match rest.first().copied() {
        Some("move") => {
            let x_str = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "mouse move".to_string(),
                usage: "mouse move <x> <y>",
            })?;
            let y_str = rest.get(2).ok_or_else(|| ParseError::MissingArguments {
                context: "mouse move".to_string(),
                usage: "mouse move <x> <y>",
            })?;
            let x = x_str
                .parse::<i32>()
                .map_err(|_| ParseError::MissingArguments {
                    context: "mouse move".to_string(),
                    usage: "mouse move <x> <y>",
                })?;
            let y = y_str
                .parse::<i32>()
                .map_err(|_| ParseError::MissingArguments {
                    context: "mouse move".to_string(),
                    usage: "mouse move <x> <y>",
                })?;
            Ok(json!({ "id": id, "action": "mousemove", "x": x, "y": y }))
        }
        Some("down") => {
            Ok(json!({ "id": id, "action": "mousedown", "button": rest.get(1).unwrap_or(&"left") }))
        }
        Some("up") => {
            Ok(json!({ "id": id, "action": "mouseup", "button": rest.get(1).unwrap_or(&"left") }))
        }
        Some("wheel") => {
            let dy = rest
                .get(1)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(100);
            let dx = rest.get(2).and_then(|s| s.parse::<i32>().ok()).unwrap_or(0);
            Ok(json!({ "id": id, "action": "wheel", "deltaX": dx, "deltaY": dy }))
        }
        Some(sub) => Err(ParseError::UnknownSubcommand {
            subcommand: sub.to_string(),
            valid_options: VALID,
        }),
        None => Err(ParseError::MissingArguments {
            context: "mouse".to_string(),
            usage: "mouse <move|down|up|wheel> [args...]",
        }),
    }
}

fn parse_set(rest: &[&str], id: &str) -> Result<Value, ParseError> {
    const VALID: &[&str] = &[
        "viewport",
        "device",
        "geo",
        "geolocation",
        "offline",
        "headers",
        "credentials",
        "auth",
        "media",
    ];

    match rest.first().copied() {
        Some("viewport") => {
            let w_str = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "set viewport".to_string(),
                usage: "set viewport <width> <height> [scale]",
            })?;
            let h_str = rest.get(2).ok_or_else(|| ParseError::MissingArguments {
                context: "set viewport".to_string(),
                usage: "set viewport <width> <height> [scale]",
            })?;
            let w = w_str
                .parse::<i32>()
                .map_err(|_| ParseError::MissingArguments {
                    context: "set viewport".to_string(),
                    usage: "set viewport <width> <height> [scale]",
                })?;
            let h = h_str
                .parse::<i32>()
                .map_err(|_| ParseError::MissingArguments {
                    context: "set viewport".to_string(),
                    usage: "set viewport <width> <height> [scale]",
                })?;
            let mut cmd = json!({ "id": id, "action": "viewport", "width": w, "height": h });
            if let Some(scale_str) = rest.get(3) {
                let scale = scale_str
                    .parse::<f64>()
                    .map_err(|_| ParseError::MissingArguments {
                        context: "set viewport".to_string(),
                        usage: "set viewport <width> <height> [scale]",
                    })?;
                cmd["deviceScaleFactor"] = json!(scale);
            }
            Ok(cmd)
        }
        Some("device") => {
            let dev = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "set device".to_string(),
                usage: "set device <name>",
            })?;
            Ok(json!({ "id": id, "action": "device", "device": dev }))
        }
        Some("geo") | Some("geolocation") => {
            let lat_str = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "set geo".to_string(),
                usage: "set geo <latitude> <longitude>",
            })?;
            let lng_str = rest.get(2).ok_or_else(|| ParseError::MissingArguments {
                context: "set geo".to_string(),
                usage: "set geo <latitude> <longitude>",
            })?;
            let lat = lat_str
                .parse::<f64>()
                .map_err(|_| ParseError::MissingArguments {
                    context: "set geo".to_string(),
                    usage: "set geo <latitude> <longitude>",
                })?;
            let lng = lng_str
                .parse::<f64>()
                .map_err(|_| ParseError::MissingArguments {
                    context: "set geo".to_string(),
                    usage: "set geo <latitude> <longitude>",
                })?;
            Ok(json!({ "id": id, "action": "geolocation", "latitude": lat, "longitude": lng }))
        }
        Some("offline") => {
            let off = rest
                .get(1)
                .map(|s| *s != "off" && *s != "false")
                .unwrap_or(true);
            Ok(json!({ "id": id, "action": "offline", "offline": off }))
        }
        Some("headers") => {
            let headers_json = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "set headers".to_string(),
                usage: "set headers <json>",
            })?;
            // Parse the JSON string into an object
            let headers: serde_json::Value =
                serde_json::from_str(headers_json).map_err(|_| ParseError::MissingArguments {
                    context: "set headers".to_string(),
                    usage: "set headers <json> (must be valid JSON object)",
                })?;
            Ok(json!({ "id": id, "action": "headers", "headers": headers }))
        }
        Some("credentials") | Some("auth") => {
            let user = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "set credentials".to_string(),
                usage: "set credentials <username> <password>",
            })?;
            let pass = rest.get(2).ok_or_else(|| ParseError::MissingArguments {
                context: "set credentials".to_string(),
                usage: "set credentials <username> <password>",
            })?;
            Ok(json!({ "id": id, "action": "credentials", "username": user, "password": pass }))
        }
        Some("media") => {
            let color = if rest.contains(&"dark") {
                "dark"
            } else if rest.contains(&"light") {
                "light"
            } else {
                "no-preference"
            };
            let reduced = if rest.contains(&"reduced-motion") {
                "reduce"
            } else {
                "no-preference"
            };
            Ok(
                json!({ "id": id, "action": "emulatemedia", "colorScheme": color, "reducedMotion": reduced }),
            )
        }
        Some(sub) => Err(ParseError::UnknownSubcommand {
            subcommand: sub.to_string(),
            valid_options: VALID,
        }),
        None => Err(ParseError::MissingArguments {
            context: "set".to_string(),
            usage: "set <viewport|device|geo|offline|headers|credentials|media> [args...]",
        }),
    }
}

/// Parse network interception, request inspection, and HAR recording commands.
fn parse_network(rest: &[&str], id: &str) -> Result<Value, ParseError> {
    const VALID: &[&str] = &["route", "unroute", "requests", "request", "har"];

    match rest.first().copied() {
        Some("route") => {
            let url = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "network route".to_string(),
                usage: "network route <url> [--abort|--body <json>]",
            })?;
            let abort = rest.contains(&"--abort");
            let body_idx = rest.iter().position(|&s| s == "--body");
            let body = body_idx.and_then(|i| rest.get(i + 1).copied());
            Ok(json!({ "id": id, "action": "route", "url": url, "abort": abort, "body": body }))
        }
        Some("unroute") => {
            let mut cmd = json!({ "id": id, "action": "unroute" });
            if let Some(url) = rest.get(1) {
                cmd["url"] = json!(url);
            }
            Ok(cmd)
        }
        Some("requests") => {
            let clear = rest.contains(&"--clear");
            let filter_idx = rest.iter().position(|&s| s == "--filter");
            let filter = filter_idx.and_then(|i| rest.get(i + 1).copied());
            let type_idx = rest.iter().position(|&s| s == "--type");
            let rtype = type_idx.and_then(|i| rest.get(i + 1).copied());
            let method_idx = rest.iter().position(|&s| s == "--method");
            let method = method_idx.and_then(|i| rest.get(i + 1).copied());
            let status_idx = rest.iter().position(|&s| s == "--status");
            let status = status_idx.and_then(|i| rest.get(i + 1).copied());
            let mut cmd = json!({ "id": id, "action": "requests", "clear": clear });
            if let Some(f) = filter {
                cmd["filter"] = json!(f);
            }
            if let Some(t) = rtype {
                cmd["type"] = json!(t);
            }
            if let Some(m) = method {
                cmd["method"] = json!(m);
            }
            if let Some(s) = status {
                cmd["status"] = json!(s);
            }
            Ok(cmd)
        }
        Some("request") => {
            let request_id = rest.get(1).ok_or_else(|| ParseError::MissingArguments {
                context: "network request".to_string(),
                usage: "network request <requestId>",
            })?;
            Ok(json!({ "id": id, "action": "request_detail", "requestId": request_id }))
        }
        Some("har") => {
            const HAR_VALID: &[&str] = &["start", "stop"];
            match rest.get(1).copied() {
                Some("start") => Ok(json!({ "id": id, "action": "har_start" })),
                Some("stop") => {
                    let mut cmd = json!({ "id": id, "action": "har_stop" });
                    if let Some(path) = rest.get(2) {
                        cmd["path"] = json!(path);
                    }
                    Ok(cmd)
                }
                Some(sub) => Err(ParseError::UnknownSubcommand {
                    subcommand: sub.to_string(),
                    valid_options: HAR_VALID,
                }),
                None => Err(ParseError::MissingArguments {
                    context: "network har".to_string(),
                    usage: "network har <start|stop> [path]",
                }),
            }
        }
        Some(sub) => Err(ParseError::UnknownSubcommand {
            subcommand: sub.to_string(),
            valid_options: VALID,
        }),
        None => Err(ParseError::MissingArguments {
            context: "network".to_string(),
            usage: "network <route|unroute|requests|request|har> [args...]",
        }),
    }
}

fn parse_storage(rest: &[&str], id: &str) -> Result<Value, ParseError> {
    const VALID: &[&str] = &["local", "session"];

    match rest.first().copied() {
        Some("local") | Some("session") => {
            let storage_type = rest.first().unwrap();
            let (op, key, value) = match rest.get(1) {
                Some(&"get") => ("get", rest.get(2), rest.get(3)),
                Some(&"set") => ("set", rest.get(2), rest.get(3)),
                Some(&"clear") => ("clear", rest.get(2), rest.get(3)),
                Some(_) => ("get", rest.get(1), rest.get(2)),
                None => ("get", None, None),
            };
            match op {
                "set" => {
                    let k = key.ok_or_else(|| ParseError::MissingArguments {
                        context: format!("storage {} set", storage_type),
                        usage: "storage <local|session> set <key> <value>",
                    })?;
                    let v = value.ok_or_else(|| ParseError::MissingArguments {
                        context: format!("storage {} set", storage_type),
                        usage: "storage <local|session> set <key> <value>",
                    })?;
                    Ok(
                        json!({ "id": id, "action": "storage_set", "type": storage_type, "key": k, "value": v }),
                    )
                }
                "clear" => Ok(json!({ "id": id, "action": "storage_clear", "type": storage_type })),
                _ => {
                    let mut cmd =
                        json!({ "id": id, "action": "storage_get", "type": storage_type });
                    if let Some(k) = key {
                        cmd.as_object_mut()
                            .unwrap()
                            .insert("key".to_string(), json!(k));
                    }
                    Ok(cmd)
                }
            }
        }
        Some(sub) => Err(ParseError::UnknownSubcommand {
            subcommand: sub.to_string(),
            valid_options: VALID,
        }),
        None => Err(ParseError::MissingArguments {
            context: "storage".to_string(),
            usage: "storage <local|session> [get|set|clear] [key] [value]",
        }),
    }
}

/// Split a string into arguments respecting shell quoting (double/single quotes, backslash escapes).
pub fn shell_words_split(s: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_double = false;
    let mut in_single = false;
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '\\' if !in_single => {
                if let Some(&next) = chars.peek() {
                    chars.next();
                    current.push(next);
                }
            }
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            ' ' if !in_double && !in_single => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(c),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_flags() -> Flags {
        Flags {
            session: "test".to_string(),
            cli_session: false,
            default_runtime_profile: None,
            configured_runtime_profiles: std::collections::HashMap::new(),
            configured_runtime_profile_browser_families: std::collections::HashMap::new(),
            manual_login_preferred_services: Vec::new(),
            configured_service_state: crate::native::service_model::ServiceState::default(),
            service_state: crate::native::service_model::ServiceState::default(),
            service_state_error: None,
            service_reconcile_interval_ms: None,
            service_job_timeout_ms: None,
            command_job_timeout_ms: None,
            command_job_timeout_invalid: None,
            command_service_state_lock_timeout_ms: None,
            command_service_state_lock_timeout_invalid: None,
            service_monitor_interval_ms: None,
            service_recovery_retry_budget: 3,
            service_recovery_base_backoff_ms: 1_000,
            service_recovery_max_backoff_ms: 30_000,
            service_recovery_retry_budget_source:
                crate::native::service_health::BrowserRecoveryPolicyValueSource::Default,
            service_recovery_base_backoff_ms_source:
                crate::native::service_health::BrowserRecoveryPolicyValueSource::Default,
            service_recovery_max_backoff_ms_source:
                crate::native::service_health::BrowserRecoveryPolicyValueSource::Default,
            browser_build_manifest_status: std::collections::BTreeMap::new(),
            browser_build: None,
            runtime_profile: None,
            json: false,
            headed: false,
            leave_open: false,
            debug: false,
            headers: None,
            executable_path: None,
            executable_path_source: None,
            extensions: Vec::new(),
            cdp: None,
            profile: None,
            state: None,
            proxy: None,
            proxy_bypass: None,
            args: None,
            user_agent: None,
            provider: None,
            ignore_https_errors: false,
            allow_file_access: false,
            device: None,
            auto_connect: false,
            session_name: None,
            cli_executable_path: false,
            cli_extensions: false,
            cli_profile: false,
            cli_state: false,
            cli_args: false,
            cli_user_agent: false,
            cli_proxy: false,
            cli_proxy_bypass: false,
            cli_allow_file_access: false,
            cli_annotate: false,
            cli_download_path: false,
            cli_headed: false,
            cli_leave_open: false,
            cli_browser_build: false,
            cli_runtime_profile: false,
            cli_provider: false,
            cli_browser_host: false,
            cli_view_stream_provider: false,
            cli_control_input_provider: false,
            cli_display_isolation: false,
            annotate: false,
            color_scheme: None,
            download_path: None,
            content_boundaries: false,
            max_output: None,
            allowed_domains: None,
            action_policy: None,
            confirm_actions: None,
            confirm_interactive: false,
            engine: None,
            browser_host: None,
            view_stream_provider: None,
            control_input_provider: None,
            display_isolation: None,
            screenshot_dir: None,
            screenshot_quality: None,
            screenshot_format: None,
            idle_timeout: None,
            default_timeout: None,
            no_auto_dialog: false,
            model: None,
            default_viewport: None,
            verbose: false,
            quiet: false,
        }
    }

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    // === Cookies Tests ===

    #[test]
    fn test_cookies_get() {
        let cmd = parse_command(&args("cookies"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "cookies_get");
    }

    #[test]
    fn test_cookies_get_explicit() {
        let cmd = parse_command(&args("cookies get"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "cookies_get");
    }

    #[test]
    fn test_cookies_set() {
        let cmd = parse_command(&args("cookies set mycookie myvalue"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "cookies_set");
        assert_eq!(cmd["cookies"][0]["name"], "mycookie");
        assert_eq!(cmd["cookies"][0]["value"], "myvalue");
    }

    #[test]
    fn test_cookies_set_missing_value() {
        let result = parse_command(&args("cookies set mycookie"), &default_flags());
        assert!(result.is_err());
    }

    #[test]
    fn test_cookies_clear() {
        let cmd = parse_command(&args("cookies clear"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "cookies_clear");
    }

    #[test]
    fn test_cookies_set_with_url() {
        let cmd = parse_command(
            &args("cookies set mycookie myvalue --url https://example.com"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "cookies_set");
        assert_eq!(cmd["cookies"][0]["name"], "mycookie");
        assert_eq!(cmd["cookies"][0]["value"], "myvalue");
        assert_eq!(cmd["cookies"][0]["url"], "https://example.com");
    }

    #[test]
    fn test_cookies_set_with_domain() {
        let cmd = parse_command(
            &args("cookies set mycookie myvalue --domain example.com"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "cookies_set");
        assert_eq!(cmd["cookies"][0]["name"], "mycookie");
        assert_eq!(cmd["cookies"][0]["value"], "myvalue");
        assert_eq!(cmd["cookies"][0]["domain"], "example.com");
    }

    #[test]
    fn test_cookies_set_with_path() {
        let cmd = parse_command(
            &args("cookies set mycookie myvalue --path /api"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "cookies_set");
        assert_eq!(cmd["cookies"][0]["name"], "mycookie");
        assert_eq!(cmd["cookies"][0]["value"], "myvalue");
        assert_eq!(cmd["cookies"][0]["path"], "/api");
    }

    #[test]
    fn test_cookies_set_with_httponly() {
        let cmd = parse_command(
            &args("cookies set mycookie myvalue --httpOnly"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "cookies_set");
        assert_eq!(cmd["cookies"][0]["name"], "mycookie");
        assert_eq!(cmd["cookies"][0]["value"], "myvalue");
        assert_eq!(cmd["cookies"][0]["httpOnly"], true);
    }

    #[test]
    fn test_cookies_set_with_secure() {
        let cmd = parse_command(
            &args("cookies set mycookie myvalue --secure"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "cookies_set");
        assert_eq!(cmd["cookies"][0]["name"], "mycookie");
        assert_eq!(cmd["cookies"][0]["value"], "myvalue");
        assert_eq!(cmd["cookies"][0]["secure"], true);
    }

    #[test]
    fn test_cookies_set_with_samesite() {
        let cmd = parse_command(
            &args("cookies set mycookie myvalue --sameSite Strict"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "cookies_set");
        assert_eq!(cmd["cookies"][0]["name"], "mycookie");
        assert_eq!(cmd["cookies"][0]["value"], "myvalue");
        assert_eq!(cmd["cookies"][0]["sameSite"], "Strict");
    }

    #[test]
    fn test_cookies_set_with_expires() {
        let cmd = parse_command(
            &args("cookies set mycookie myvalue --expires 1234567890"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "cookies_set");
        assert_eq!(cmd["cookies"][0]["name"], "mycookie");
        assert_eq!(cmd["cookies"][0]["value"], "myvalue");
        assert_eq!(cmd["cookies"][0]["expires"], 1234567890);
    }

    #[test]
    fn test_cookies_set_with_multiple_flags() {
        let cmd = parse_command(&args("cookies set mycookie myvalue --url https://example.com --httpOnly --secure --sameSite Lax"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "cookies_set");
        assert_eq!(cmd["cookies"][0]["name"], "mycookie");
        assert_eq!(cmd["cookies"][0]["value"], "myvalue");
        assert_eq!(cmd["cookies"][0]["url"], "https://example.com");
        assert_eq!(cmd["cookies"][0]["httpOnly"], true);
        assert_eq!(cmd["cookies"][0]["secure"], true);
        assert_eq!(cmd["cookies"][0]["sameSite"], "Lax");
    }

    #[test]
    fn test_cookies_set_with_all_flags() {
        let cmd = parse_command(&args("cookies set mycookie myvalue --url https://example.com --domain example.com --path /api --httpOnly --secure --sameSite None --expires 9999999999"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "cookies_set");
        assert_eq!(cmd["cookies"][0]["name"], "mycookie");
        assert_eq!(cmd["cookies"][0]["value"], "myvalue");
        assert_eq!(cmd["cookies"][0]["url"], "https://example.com");
        assert_eq!(cmd["cookies"][0]["domain"], "example.com");
        assert_eq!(cmd["cookies"][0]["path"], "/api");
        assert_eq!(cmd["cookies"][0]["httpOnly"], true);
        assert_eq!(cmd["cookies"][0]["secure"], true);
        assert_eq!(cmd["cookies"][0]["sameSite"], "None");
        assert_eq!(cmd["cookies"][0]["expires"], 9999999999i64);
    }

    #[test]
    fn test_cookies_set_invalid_samesite() {
        let result = parse_command(
            &args("cookies set mycookie myvalue --sameSite Invalid"),
            &default_flags(),
        );
        assert!(result.is_err());
    }

    // === Storage Tests ===

    #[test]
    fn test_storage_local_get() {
        let cmd = parse_command(&args("storage local"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "storage_get");
        assert_eq!(cmd["type"], "local");
        assert!(cmd.get("key").is_none());
    }

    #[test]
    fn test_storage_local_get_key() {
        let cmd = parse_command(&args("storage local get mykey"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "storage_get");
        assert_eq!(cmd["type"], "local");
        assert_eq!(cmd["key"], "mykey");
    }

    #[test]
    fn test_storage_local_get_implicit_key() {
        let cmd = parse_command(&args("storage local mykey"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "storage_get");
        assert_eq!(cmd["type"], "local");
        assert_eq!(cmd["key"], "mykey");
    }

    #[test]
    fn test_storage_session_get() {
        let cmd = parse_command(&args("storage session"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "storage_get");
        assert_eq!(cmd["type"], "session");
    }

    #[test]
    fn test_storage_session_get_implicit_key() {
        let cmd = parse_command(&args("storage session mykey"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "storage_get");
        assert_eq!(cmd["type"], "session");
        assert_eq!(cmd["key"], "mykey");
    }

    #[test]
    fn test_storage_local_set() {
        let cmd =
            parse_command(&args("storage local set mykey myvalue"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "storage_set");
        assert_eq!(cmd["type"], "local");
        assert_eq!(cmd["key"], "mykey");
        assert_eq!(cmd["value"], "myvalue");
    }

    #[test]
    fn test_storage_session_set() {
        let cmd =
            parse_command(&args("storage session set skey svalue"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "storage_set");
        assert_eq!(cmd["type"], "session");
        assert_eq!(cmd["key"], "skey");
        assert_eq!(cmd["value"], "svalue");
    }

    #[test]
    fn test_storage_set_missing_value() {
        let result = parse_command(&args("storage local set mykey"), &default_flags());
        assert!(result.is_err());
    }

    #[test]
    fn test_storage_local_clear() {
        let cmd = parse_command(&args("storage local clear"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "storage_clear");
        assert_eq!(cmd["type"], "local");
    }

    #[test]
    fn test_storage_session_clear() {
        let cmd = parse_command(&args("storage session clear"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "storage_clear");
        assert_eq!(cmd["type"], "session");
    }

    #[test]
    fn test_storage_invalid_type() {
        let result = parse_command(&args("storage invalid"), &default_flags());
        assert!(result.is_err());
    }

    // === Navigation Tests ===

    #[test]
    fn test_navigate_with_https() {
        let cmd = parse_command(&args("open https://example.com"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "navigate");
        assert_eq!(cmd["url"], "https://example.com");
    }

    #[test]
    fn test_navigate_without_protocol() {
        let cmd = parse_command(&args("open example.com"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "navigate");
        assert_eq!(cmd["url"], "https://example.com");
    }

    #[test]
    fn test_navigate_preserves_explicit_global_launch_routing_flags() {
        let mut flags = default_flags();
        flags.runtime_profile = Some("last30days-facebook".to_string());
        flags.cli_runtime_profile = true;
        flags.browser_build = Some("chromiumQ".to_string());
        flags.cli_browser_build = true;
        flags.browser_host = Some("remote_headed".to_string());
        flags.cli_browser_host = true;
        flags.view_stream_provider = Some("rdp_gateway".to_string());
        flags.cli_view_stream_provider = true;
        flags.control_input_provider = Some("manual_attached_desktop".to_string());
        flags.cli_control_input_provider = true;
        flags.display_isolation = Some("private_virtual_display".to_string());
        flags.cli_display_isolation = true;

        let cmd = parse_command(&args("open https://x.com/home"), &flags).unwrap();

        assert_eq!(cmd["action"], "navigate");
        assert_eq!(cmd["url"], "https://x.com/home");
        assert_eq!(cmd["runtimeProfile"], "last30days-facebook");
        assert_eq!(cmd["browserBuild"], "chromiumQ");
        assert_eq!(cmd["browserHost"], "remote_headed");
        assert_eq!(cmd["viewStreamProvider"], "rdp_gateway");
        assert_eq!(cmd["controlInputProvider"], "manual_attached_desktop");
        assert_eq!(cmd["displayIsolation"], "private_virtual_display");
    }

    #[test]
    fn test_navigate_adds_manual_login_preferred_service_hint_for_login_host() {
        let mut flags = default_flags();
        flags.manual_login_preferred_services = vec!["google".to_string()];
        let cmd = parse_command(&args("open https://accounts.google.com/"), &flags).unwrap();
        assert_eq!(cmd["action"], "navigate");
        assert_eq!(cmd["manualLoginPreferredService"], "google");
    }

    #[test]
    fn test_navigate_does_not_add_manual_login_preferred_hint_for_normal_service_host() {
        let mut flags = default_flags();
        flags.manual_login_preferred_services = vec!["google".to_string()];
        let cmd = parse_command(&args("open https://gmail.com/"), &flags).unwrap();
        assert_eq!(cmd["action"], "navigate");
        assert!(cmd.get("manualLoginPreferredService").is_none());
    }

    #[test]
    fn test_navigate_with_headers() {
        let mut flags = default_flags();
        flags.headers = Some(r#"{"Authorization": "Bearer token"}"#.to_string());
        let cmd = parse_command(&args("open api.example.com"), &flags).unwrap();
        assert_eq!(cmd["action"], "navigate");
        assert_eq!(cmd["url"], "https://api.example.com");
        assert_eq!(cmd["headers"]["Authorization"], "Bearer token");
    }

    #[test]
    fn test_navigate_with_multiple_headers() {
        let mut flags = default_flags();
        flags.headers =
            Some(r#"{"Authorization": "Bearer token", "X-Custom": "value"}"#.to_string());
        let cmd = parse_command(&args("open api.example.com"), &flags).unwrap();
        assert_eq!(cmd["headers"]["Authorization"], "Bearer token");
        assert_eq!(cmd["headers"]["X-Custom"], "value");
    }

    #[test]
    fn test_navigate_without_headers_flag() {
        let cmd = parse_command(&args("open example.com"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "navigate");
        // headers should not be present when flag is not set
        assert!(cmd.get("headers").is_none());
    }

    #[test]
    fn test_navigate_with_invalid_headers_json() {
        let mut flags = default_flags();
        flags.headers = Some("not valid json".to_string());
        let result = parse_command(&args("open api.example.com"), &flags);
        // Invalid JSON should return a ParseError, not silently drop headers
        assert!(result.is_err());
        let err = result.unwrap_err();
        let msg = err.format();
        assert!(msg.contains("Invalid JSON for --headers"));
    }

    #[test]
    fn test_navigate_chrome_extension_url() {
        let cmd = parse_command(
            &args("open chrome-extension://abcdefghijklmnop/popup.html"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "navigate");
        assert_eq!(cmd["url"], "chrome-extension://abcdefghijklmnop/popup.html");
    }

    #[test]
    fn test_navigate_chrome_url() {
        let cmd = parse_command(&args("open chrome://extensions"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "navigate");
        assert_eq!(cmd["url"], "chrome://extensions");
    }

    // === Set Headers Tests ===

    #[test]
    fn test_set_headers_parses_json() {
        let input: Vec<String> = vec![
            "set".to_string(),
            "headers".to_string(),
            r#"{"Authorization":"Bearer token"}"#.to_string(),
        ];
        let cmd = parse_command(&input, &default_flags()).unwrap();
        assert_eq!(cmd["action"], "headers");
        // Headers should be an object, not a string
        assert!(cmd["headers"].is_object());
        assert_eq!(cmd["headers"]["Authorization"], "Bearer token");
    }

    #[test]
    fn test_set_headers_with_multiple_values() {
        let input: Vec<String> = vec![
            "set".to_string(),
            "headers".to_string(),
            r#"{"Authorization": "Bearer token", "X-Custom": "value"}"#.to_string(),
        ];
        let cmd = parse_command(&input, &default_flags()).unwrap();
        assert_eq!(cmd["headers"]["Authorization"], "Bearer token");
        assert_eq!(cmd["headers"]["X-Custom"], "value");
    }

    #[test]
    fn test_set_headers_invalid_json_error() {
        let input: Vec<String> = vec![
            "set".to_string(),
            "headers".to_string(),
            "not-valid-json".to_string(),
        ];
        let result = parse_command(&input, &default_flags());
        assert!(result.is_err());
    }

    #[test]
    fn test_back() {
        let cmd = parse_command(&args("back"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "back");
    }

    #[test]
    fn test_forward() {
        let cmd = parse_command(&args("forward"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "forward");
    }

    #[test]
    fn test_reload() {
        let cmd = parse_command(&args("reload"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "reload");
    }

    // === Core Actions ===

    #[test]
    fn test_click() {
        let cmd = parse_command(&args("click #button"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "click");
        assert_eq!(cmd["selector"], "#button");
    }

    #[test]
    fn test_click_capture_clipboard_write() {
        let cmd = parse_command(
            &args("click #copy --capture-clipboard-write"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "click");
        assert_eq!(cmd["selector"], "#copy");
        assert_eq!(cmd["captureClipboardWrite"], true);
    }

    #[test]
    fn test_fill() {
        let cmd = parse_command(&args("fill #input hello world"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "fill");
        assert_eq!(cmd["selector"], "#input");
        assert_eq!(cmd["value"], "hello world");
    }

    #[test]
    fn test_type_command() {
        let cmd = parse_command(&args("type #input some text"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "type");
        assert_eq!(cmd["selector"], "#input");
        assert_eq!(cmd["text"], "some text");
    }

    #[test]
    fn test_select() {
        let cmd = parse_command(&args("select #menu option1"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "select");
        assert_eq!(cmd["selector"], "#menu");
        assert_eq!(cmd["values"], "option1");
    }

    #[test]
    fn test_select_multiple_values() {
        let cmd = parse_command(&args("select #menu opt1 opt2 opt3"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "select");
        assert_eq!(cmd["selector"], "#menu");
        assert_eq!(cmd["values"], json!(["opt1", "opt2", "opt3"]));
    }

    #[test]
    fn test_frame_main() {
        let cmd = parse_command(&args("frame main"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "mainframe");
    }

    // === Tabs ===

    #[test]
    fn test_tab_new() {
        let cmd = parse_command(&args("tab new"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "tab_new");
        assert!(
            cmd.get("url").is_none(),
            "url should not be present when not provided"
        );
    }

    #[test]
    fn test_tab_new_with_url() {
        let cmd = parse_command(&args("tab new https://example.com"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "tab_new");
        assert_eq!(cmd["url"], "https://example.com");
    }

    #[test]
    fn test_tab_list() {
        let cmd = parse_command(&args("tab list"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "tab_list");
        assert_eq!(cmd["verbose"], false);
    }

    #[test]
    fn test_tab_list_verbose() {
        let cmd = parse_command(&args("tab list --verbose"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "tab_list");
        assert_eq!(cmd["verbose"], true);
    }

    #[test]
    fn test_tab_switch() {
        let cmd = parse_command(&args("tab 2"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "tab_switch");
        assert_eq!(cmd["index"], 2);
    }

    #[test]
    fn test_tab_close() {
        let cmd = parse_command(&args("tab close"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "tab_close");
    }

    #[test]
    fn test_window_new_same_profile_with_url() {
        let cmd = parse_command(
            &args("window new https://example.com --same-profile"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "window_new");
        assert_eq!(cmd["url"], "https://example.com");
        assert_eq!(cmd["sameProfile"], true);
    }

    // === Network ===

    #[test]
    fn test_network_har_start() {
        let cmd = parse_command(&args("network har start"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "har_start");
    }

    #[test]
    fn test_network_har_stop_with_path() {
        let cmd = parse_command(&args("network har stop ./capture.har"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "har_stop");
        assert_eq!(cmd["path"], "./capture.har");
    }

    #[test]
    fn test_network_har_stop_without_path() {
        let cmd = parse_command(&args("network har stop"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "har_stop");
        assert!(cmd.get("path").is_none());
    }

    #[test]
    fn test_network_har_requires_subcommand() {
        let result = parse_command(&args("network har"), &default_flags());
        assert!(matches!(result, Err(ParseError::MissingArguments { .. })));
    }

    #[test]
    fn test_network_requests_type_filter() {
        let cmd =
            parse_command(&args("network requests --type xhr,fetch"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "requests");
        assert_eq!(cmd["type"], "xhr,fetch");
    }

    #[test]
    fn test_network_requests_method_filter() {
        let cmd = parse_command(&args("network requests --method POST"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "requests");
        assert_eq!(cmd["method"], "POST");
    }

    #[test]
    fn test_network_requests_status_filter() {
        let cmd = parse_command(&args("network requests --status 2xx"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "requests");
        assert_eq!(cmd["status"], "2xx");
    }

    #[test]
    fn test_network_requests_combined_filters() {
        let cmd = parse_command(
            &args("network requests --filter api --type xhr --method GET --status 200"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["filter"], "api");
        assert_eq!(cmd["type"], "xhr");
        assert_eq!(cmd["method"], "GET");
        assert_eq!(cmd["status"], "200");
    }

    #[test]
    fn test_network_request_detail() {
        let cmd = parse_command(&args("network request 1234.5"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "request_detail");
        assert_eq!(cmd["requestId"], "1234.5");
    }

    #[test]
    fn test_network_request_detail_requires_id() {
        let result = parse_command(&args("network request"), &default_flags());
        assert!(matches!(result, Err(ParseError::MissingArguments { .. })));
    }

    // === Screenshot ===

    #[test]
    fn test_screenshot() {
        let cmd = parse_command(&args("screenshot"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "screenshot");
        assert_eq!(cmd["path"], serde_json::Value::Null);
        assert_eq!(cmd["selector"], serde_json::Value::Null);
    }

    #[test]
    fn test_screenshot_path() {
        let cmd = parse_command(&args("screenshot out.png"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "screenshot");
        assert_eq!(cmd["path"], "out.png");
    }

    #[test]
    fn test_screenshot_full_page() {
        let cmd = parse_command(&args("screenshot --full"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "screenshot");
        assert_eq!(cmd["fullPage"], true);
    }

    #[test]
    fn test_screenshot_full_page_shorthand() {
        let cmd = parse_command(&args("screenshot -f"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "screenshot");
        assert_eq!(cmd["fullPage"], true);
    }

    #[test]
    fn test_screenshot_with_ref() {
        let cmd = parse_command(&args("screenshot @e1"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "screenshot");
        assert_eq!(cmd["selector"], "@e1");
        assert_eq!(cmd["path"], serde_json::Value::Null);
    }

    #[test]
    fn test_screenshot_with_css_class() {
        let cmd = parse_command(&args("screenshot .my-button"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "screenshot");
        assert_eq!(cmd["selector"], ".my-button");
        assert_eq!(cmd["path"], serde_json::Value::Null);
    }

    #[test]
    fn test_screenshot_with_css_id() {
        let cmd = parse_command(&args("screenshot #header"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "screenshot");
        assert_eq!(cmd["selector"], "#header");
        assert_eq!(cmd["path"], serde_json::Value::Null);
    }

    #[test]
    fn test_screenshot_with_path() {
        let cmd = parse_command(&args("screenshot ./output.png"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "screenshot");
        assert_eq!(cmd["selector"], serde_json::Value::Null);
        assert_eq!(cmd["path"], "./output.png");
    }

    #[test]
    fn test_screenshot_with_selector_and_path() {
        let cmd = parse_command(&args("screenshot .btn ./button.png"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "screenshot");
        assert_eq!(cmd["selector"], ".btn");
        assert_eq!(cmd["path"], "./button.png");
    }

    // === Snapshot ===

    #[test]
    fn test_snapshot() {
        let cmd = parse_command(&args("snapshot"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "snapshot");
    }

    #[test]
    fn test_snapshot_interactive() {
        let cmd = parse_command(&args("snapshot -i"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "snapshot");
        assert_eq!(cmd["interactive"], true);
    }

    #[test]
    fn test_snapshot_cursor() {
        let cmd = parse_command(&args("snapshot -C"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "snapshot");
        assert_eq!(cmd["cursor"], true);
    }

    #[test]
    fn test_snapshot_interactive_cursor() {
        let cmd = parse_command(&args("snapshot -i -C"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "snapshot");
        assert_eq!(cmd["interactive"], true);
        assert_eq!(cmd["cursor"], true);
    }

    #[test]
    fn test_snapshot_compact() {
        let cmd = parse_command(&args("snapshot --compact"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "snapshot");
        assert_eq!(cmd["compact"], true);
    }

    #[test]
    fn test_snapshot_depth() {
        let cmd = parse_command(&args("snapshot -d 3"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "snapshot");
        assert_eq!(cmd["maxDepth"], 3);
    }

    #[test]
    fn test_snapshot_urls() {
        let cmd = parse_command(&args("snapshot -i --urls"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "snapshot");
        assert_eq!(cmd["interactive"], true);
        assert_eq!(cmd["urls"], true);
    }

    #[test]
    fn test_snapshot_urls_short() {
        let cmd = parse_command(&args("snapshot -i -u"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "snapshot");
        assert_eq!(cmd["urls"], true);
    }

    // === Wait ===

    #[test]
    fn test_wait_selector() {
        let cmd = parse_command(&args("wait #element"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "wait");
        assert_eq!(cmd["selector"], "#element");
    }

    #[test]
    fn test_wait_timeout() {
        let cmd = parse_command(&args("wait 5000"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "wait");
        assert_eq!(cmd["timeout"], 5000);
    }

    #[test]
    fn test_wait_url() {
        let cmd = parse_command(&args("wait --url **/dashboard"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "waitforurl");
        assert_eq!(cmd["url"], "**/dashboard");
    }

    #[test]
    fn test_wait_load() {
        let cmd = parse_command(&args("wait --load networkidle"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "waitforloadstate");
        assert_eq!(cmd["state"], "networkidle");
    }

    #[test]
    fn test_wait_load_missing_state() {
        let result = parse_command(&args("wait --load"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_wait_fn() {
        let cmd = parse_command(&args("wait --fn window.ready"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "waitforfunction");
        assert_eq!(cmd["expression"], "window.ready");
    }

    #[test]
    fn test_wait_text() {
        let cmd = parse_command(&args("wait --text Welcome"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "wait");
        assert_eq!(cmd["text"], "Welcome");
        assert!(cmd.get("timeout").is_none());
    }

    #[test]
    fn test_wait_text_with_timeout() {
        let cmd = parse_command(
            &args("wait --text Welcome --timeout 5000"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "wait");
        assert_eq!(cmd["text"], "Welcome");
        assert_eq!(cmd["timeout"], 5000);
    }

    // === Clipboard Tests ===

    #[test]
    fn test_clipboard_read_default() {
        let cmd = parse_command(&args("clipboard"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "clipboard");
        assert_eq!(cmd["operation"], "read");
    }

    #[test]
    fn test_clipboard_read_explicit() {
        let cmd = parse_command(&args("clipboard read"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "clipboard");
        assert_eq!(cmd["operation"], "read");
    }

    #[test]
    fn test_clipboard_write() {
        let cmd = parse_command(&args("clipboard write hello"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "clipboard");
        assert_eq!(cmd["operation"], "write");
        assert_eq!(cmd["text"], "hello");
    }

    #[test]
    fn test_clipboard_write_multi_word() {
        let cmd = parse_command(&args("clipboard write hello world"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "clipboard");
        assert_eq!(cmd["operation"], "write");
        assert_eq!(cmd["text"], "hello world");
    }

    #[test]
    fn test_clipboard_copy() {
        let cmd = parse_command(&args("clipboard copy"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "clipboard");
        assert_eq!(cmd["operation"], "copy");
    }

    #[test]
    fn test_clipboard_paste() {
        let cmd = parse_command(&args("clipboard paste"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "clipboard");
        assert_eq!(cmd["operation"], "paste");
    }

    #[test]
    fn test_clipboard_write_missing_text() {
        let result = parse_command(&args("clipboard write"), &default_flags());
        assert!(result.is_err());
    }

    #[test]
    fn test_clipboard_unknown_subcommand() {
        let result = parse_command(&args("clipboard clear"), &default_flags());
        assert!(result.is_err());
    }

    // === Unknown command ===

    // === Record Tests ===

    #[test]
    fn test_record_start() {
        let cmd = parse_command(&args("record start output.webm"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "recording_start");
        assert_eq!(cmd["path"], "output.webm");
        assert!(cmd.get("url").is_none());
    }

    #[test]
    fn test_record_start_with_url() {
        let cmd = parse_command(
            &args("record start demo.webm https://example.com"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "recording_start");
        assert_eq!(cmd["path"], "demo.webm");
        assert_eq!(cmd["url"], "https://example.com");
    }

    #[test]
    fn test_record_start_with_url_no_protocol() {
        let cmd = parse_command(
            &args("record start demo.webm example.com"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "recording_start");
        assert_eq!(cmd["path"], "demo.webm");
        assert_eq!(cmd["url"], "https://example.com");
    }

    #[test]
    fn test_record_start_with_chrome_extension_url() {
        let cmd = parse_command(
            &args("record start demo.webm chrome-extension://abcdef/popup.html"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "recording_start");
        assert_eq!(cmd["path"], "demo.webm");
        assert_eq!(cmd["url"], "chrome-extension://abcdef/popup.html");
    }

    #[test]
    fn test_record_start_missing_path() {
        let result = parse_command(&args("record start"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_record_stop() {
        let cmd = parse_command(&args("record stop"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "recording_stop");
    }

    #[test]
    fn test_record_restart() {
        let cmd = parse_command(&args("record restart output.webm"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "recording_restart");
        assert_eq!(cmd["path"], "output.webm");
        assert!(cmd.get("url").is_none());
    }

    #[test]
    fn test_record_restart_with_url() {
        let cmd = parse_command(
            &args("record restart demo.webm https://example.com"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "recording_restart");
        assert_eq!(cmd["path"], "demo.webm");
        assert_eq!(cmd["url"], "https://example.com");
    }

    #[test]
    fn test_record_restart_missing_path() {
        let result = parse_command(&args("record restart"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_record_invalid_subcommand() {
        let result = parse_command(&args("record foo"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::UnknownSubcommand { .. }
        ));
    }

    #[test]
    fn test_record_missing_subcommand() {
        let result = parse_command(&args("record"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    // === Profile (CDP Tracing) Tests ===

    #[test]
    fn test_profiler_start() {
        let cmd = parse_command(&args("profiler start"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "profiler_start");
        assert!(cmd.get("categories").is_none());
    }

    #[test]
    fn test_profiler_start_with_categories() {
        let cmd = parse_command(
            &args("profiler start --categories devtools.timeline,v8.execute"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "profiler_start");
        let categories = cmd["categories"].as_array().unwrap();
        assert_eq!(categories.len(), 2);
        assert_eq!(categories[0], "devtools.timeline");
        assert_eq!(categories[1], "v8.execute");
    }

    #[test]
    fn test_profiler_start_categories_missing_value() {
        let result = parse_command(&args("profiler start --categories"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_profiler_stop_with_path() {
        let cmd = parse_command(&args("profiler stop trace.json"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "profiler_stop");
        assert_eq!(cmd["path"], "trace.json");
    }

    #[test]
    fn test_profiler_stop_no_path() {
        let cmd = parse_command(&args("profiler stop"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "profiler_stop");
        assert!(cmd.get("path").is_none());
    }

    #[test]
    fn test_profiler_invalid_subcommand() {
        let result = parse_command(&args("profiler foo"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::UnknownSubcommand { .. }
        ));
    }

    #[test]
    fn test_profiler_missing_subcommand() {
        let result = parse_command(&args("profiler"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    // === Eval Tests ===

    #[test]
    fn test_eval_basic() {
        let cmd = parse_command(&args("eval document.title"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "evaluate");
        assert_eq!(cmd["script"], "document.title");
    }

    #[test]
    fn test_eval_base64_short_flag() {
        // "document.title" in base64
        let cmd = parse_command(&args("eval -b ZG9jdW1lbnQudGl0bGU="), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "evaluate");
        assert_eq!(cmd["script"], "document.title");
    }

    #[test]
    fn test_eval_base64_long_flag() {
        // "document.title" in base64
        let cmd = parse_command(
            &args("eval --base64 ZG9jdW1lbnQudGl0bGU="),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "evaluate");
        assert_eq!(cmd["script"], "document.title");
    }

    #[test]
    fn test_eval_base64_with_special_chars() {
        // "document.querySelector('[src*=\"_next\"]')" in base64
        let cmd = parse_command(
            &args("eval -b ZG9jdW1lbnQucXVlcnlTZWxlY3RvcignW3NyYyo9Il9uZXh0Il0nKQ=="),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "evaluate");
        assert_eq!(cmd["script"], "document.querySelector('[src*=\"_next\"]')");
    }

    #[test]
    fn test_eval_base64_invalid() {
        let result = parse_command(&args("eval -b !!!invalid!!!"), &default_flags());
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, ParseError::InvalidValue { .. }));
        assert!(err.format().contains("Invalid base64"));
    }

    #[test]
    fn test_unknown_command() {
        let result = parse_command(&args("unknowncommand"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::UnknownCommand { .. }
        ));
    }

    #[test]
    fn test_empty_args() {
        let result = parse_command(&[], &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    // === Error message tests ===

    #[test]
    fn test_get_missing_subcommand() {
        let result = parse_command(&args("get"), &default_flags());
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, ParseError::MissingArguments { .. }));
        assert!(err.format().contains("get"));
    }

    #[test]
    fn test_get_unknown_subcommand() {
        let result = parse_command(&args("get foo"), &default_flags());
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, ParseError::UnknownSubcommand { .. }));
        assert!(err.format().contains("foo"));
        assert!(err.format().contains("text"));
    }

    #[test]
    fn test_get_text_missing_selector() {
        let result = parse_command(&args("get text"), &default_flags());
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, ParseError::MissingArguments { .. }));
        assert!(err.format().contains("get text"));
    }

    #[test]
    fn test_get_browser_pid() {
        let cmd = parse_command(&args("get browser-pid"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "browser_pid");
    }

    // === Protocol alignment tests ===

    #[test]
    fn test_mouse_wheel() {
        let cmd = parse_command(&args("mouse wheel 100 50"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "wheel");
        assert_eq!(cmd["deltaY"], 100);
        assert_eq!(cmd["deltaX"], 50);
    }

    #[test]
    fn test_set_media() {
        let cmd = parse_command(&args("set media dark"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "emulatemedia");
        assert_eq!(cmd["colorScheme"], "dark");
        assert_eq!(cmd["reducedMotion"], "no-preference");
    }

    #[test]
    fn test_set_media_reduced_motion() {
        let cmd = parse_command(&args("set media light reduced-motion"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "emulatemedia");
        assert_eq!(cmd["colorScheme"], "light");
        assert_eq!(cmd["reducedMotion"], "reduce");
    }

    #[test]
    fn test_set_viewport() {
        let cmd = parse_command(&args("set viewport 1920 1080"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "viewport");
        assert_eq!(cmd["width"], 1920);
        assert_eq!(cmd["height"], 1080);
        assert!(cmd.get("deviceScaleFactor").is_none());
    }

    #[test]
    fn test_set_viewport_with_scale() {
        let cmd = parse_command(&args("set viewport 1920 1080 2"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "viewport");
        assert_eq!(cmd["width"], 1920);
        assert_eq!(cmd["height"], 1080);
        assert_eq!(cmd["deviceScaleFactor"], 2.0);
    }

    #[test]
    fn test_set_viewport_with_fractional_scale() {
        let cmd = parse_command(&args("set viewport 375 812 3"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "viewport");
        assert_eq!(cmd["width"], 375);
        assert_eq!(cmd["height"], 812);
        assert_eq!(cmd["deviceScaleFactor"], 3.0);
    }

    #[test]
    fn test_set_viewport_missing_height() {
        let result = parse_command(&args("set viewport 1920"), &default_flags());
        assert!(result.is_err());
    }

    #[test]
    fn test_set_viewport_invalid_scale() {
        let result = parse_command(&args("set viewport 1920 1080 abc"), &default_flags());
        assert!(result.is_err());
    }

    #[test]
    fn test_find_first_no_value() {
        let cmd = parse_command(&args("find first a click"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "nth");
        assert_eq!(cmd["index"], 0);
        assert!(cmd.get("value").is_none());
    }

    #[test]
    fn test_find_first_with_value() {
        let cmd = parse_command(&args("find first input fill hello"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "nth");
        assert_eq!(cmd["index"], 0);
        assert_eq!(cmd["value"], "hello");
    }

    #[test]
    fn test_find_nth_no_value() {
        let cmd = parse_command(&args("find nth 2 a click"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "nth");
        assert_eq!(cmd["index"], 2);
        assert!(cmd.get("value").is_none());
    }

    #[test]
    fn test_find_role_fill_does_not_include_flags_in_value() {
        let cmd = parse_command(
            &args("find role textbox fill hello --name username --exact"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "getbyrole");
        assert_eq!(cmd["role"], "textbox");
        assert_eq!(cmd["subaction"], "fill");
        assert_eq!(cmd["name"], "username");
        assert_eq!(cmd["exact"], true);
        assert_eq!(cmd["value"], "hello");
    }

    // === Download Tests ===

    #[test]
    fn test_download() {
        let cmd = parse_command(&args("download #btn ./file.pdf"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "download");
        assert_eq!(cmd["selector"], "#btn");
        assert_eq!(cmd["path"], "./file.pdf");
    }

    #[test]
    fn test_download_with_ref() {
        let cmd = parse_command(&args("download @e5 ./report.xlsx"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "download");
        assert_eq!(cmd["selector"], "@e5");
        assert_eq!(cmd["path"], "./report.xlsx");
    }

    #[test]
    fn test_download_missing_path() {
        let result = parse_command(&args("download #btn"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_download_missing_selector() {
        let result = parse_command(&args("download"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    // === Wait for Download Tests ===

    #[test]
    fn test_wait_download() {
        let cmd = parse_command(&args("wait --download"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "waitfordownload");
        assert!(cmd.get("path").is_none());
    }

    #[test]
    fn test_wait_download_with_path() {
        let cmd = parse_command(&args("wait --download ./file.pdf"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "waitfordownload");
        assert_eq!(cmd["path"], "./file.pdf");
    }

    #[test]
    fn test_wait_download_with_timeout() {
        let cmd =
            parse_command(&args("wait --download --timeout 30000"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "waitfordownload");
        assert_eq!(cmd["timeout"], 30000);
    }

    #[test]
    fn test_wait_download_with_path_and_timeout() {
        let cmd = parse_command(
            &args("wait --download ./file.pdf --timeout 30000"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "waitfordownload");
        assert_eq!(cmd["path"], "./file.pdf");
        assert_eq!(cmd["timeout"], 30000);
    }

    #[test]
    fn test_wait_download_short_flag() {
        let cmd = parse_command(&args("wait -d ./file.pdf"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "waitfordownload");
        assert_eq!(cmd["path"], "./file.pdf");
    }

    // === Default timeout (AGENT_BROWSER_DEFAULT_TIMEOUT) tests ===

    fn flags_with_default_timeout(ms: u64) -> Flags {
        let mut f = default_flags();
        f.default_timeout = Some(ms);
        f
    }

    #[test]
    fn test_wait_selector_inherits_default_timeout() {
        let flags = flags_with_default_timeout(3000);
        let cmd = parse_command(&args("wait #element"), &flags).unwrap();
        assert_eq!(cmd["action"], "wait");
        assert_eq!(cmd["selector"], "#element");
        assert_eq!(cmd["timeout"], 3000);
    }

    #[test]
    fn test_wait_url_inherits_default_timeout() {
        let flags = flags_with_default_timeout(4000);
        let cmd = parse_command(&args("wait --url **/dashboard"), &flags).unwrap();
        assert_eq!(cmd["action"], "waitforurl");
        assert_eq!(cmd["timeout"], 4000);
    }

    #[test]
    fn test_wait_load_inherits_default_timeout() {
        let flags = flags_with_default_timeout(4000);
        let cmd = parse_command(&args("wait --load networkidle"), &flags).unwrap();
        assert_eq!(cmd["action"], "waitforloadstate");
        assert_eq!(cmd["timeout"], 4000);
    }

    #[test]
    fn test_wait_fn_inherits_default_timeout() {
        let flags = flags_with_default_timeout(4000);
        let cmd = parse_command(&args("wait --fn window.ready"), &flags).unwrap();
        assert_eq!(cmd["action"], "waitforfunction");
        assert_eq!(cmd["timeout"], 4000);
    }

    #[test]
    fn test_wait_text_inherits_default_timeout() {
        let flags = flags_with_default_timeout(2000);
        let cmd = parse_command(&args("wait --text Welcome"), &flags).unwrap();
        assert_eq!(cmd["action"], "wait");
        assert_eq!(cmd["text"], "Welcome");
        assert_eq!(cmd["timeout"], 2000);
    }

    #[test]
    fn test_wait_download_inherits_default_timeout() {
        let flags = flags_with_default_timeout(5000);
        let cmd = parse_command(&args("wait --download"), &flags).unwrap();
        assert_eq!(cmd["action"], "waitfordownload");
        assert_eq!(cmd["timeout"], 5000);
    }

    #[test]
    fn test_wait_explicit_timeout_overrides_default() {
        let flags = flags_with_default_timeout(5000);
        let cmd = parse_command(&args("wait --text Welcome --timeout 1000"), &flags).unwrap();
        assert_eq!(cmd["timeout"], 1000);
    }

    #[test]
    fn test_wait_no_default_timeout_omits_field() {
        let cmd = parse_command(&args("wait #element"), &default_flags()).unwrap();
        assert!(cmd.get("timeout").is_none());
    }

    #[test]
    fn test_global_job_timeout_is_injected_into_ordinary_eval() {
        let mut flags = default_flags();
        flags.command_job_timeout_ms = Some(20_000);

        let cmd = parse_command(&args("eval document.title"), &flags).unwrap();

        assert_eq!(cmd["action"], "evaluate");
        assert_eq!(cmd["jobTimeoutMs"], 20_000);
    }

    #[test]
    fn test_service_state_lock_timeout_is_injected_into_viewport_command() {
        let mut flags = default_flags();
        flags.command_service_state_lock_timeout_ms = Some(30_000);

        let cmd = parse_command(&args("set viewport 1440 1000"), &flags).unwrap();

        assert_eq!(cmd["action"], "viewport");
        assert_eq!(cmd["serviceStateLockTimeoutMs"], 30_000);
    }

    // === Connect (CDP) tests ===

    #[test]
    fn test_connect_with_port() {
        let cmd = parse_command(&args("connect 9222"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "launch");
        assert_eq!(cmd["cdpPort"], 9222);
        assert!(cmd.get("cdpUrl").is_none());
    }

    #[test]
    fn test_connect_with_ws_url() {
        let input: Vec<String> = vec![
            "connect".to_string(),
            "ws://localhost:9222/devtools/browser/abc123".to_string(),
        ];
        let cmd = parse_command(&input, &default_flags()).unwrap();
        assert_eq!(cmd["action"], "launch");
        assert_eq!(cmd["cdpUrl"], "ws://localhost:9222/devtools/browser/abc123");
        assert!(cmd.get("cdpPort").is_none());
    }

    #[test]
    fn test_connect_with_wss_url() {
        let input: Vec<String> = vec![
            "connect".to_string(),
            "wss://remote-browser.example.com/cdp?token=xyz".to_string(),
        ];
        let cmd = parse_command(&input, &default_flags()).unwrap();
        assert_eq!(cmd["action"], "launch");
        assert_eq!(
            cmd["cdpUrl"],
            "wss://remote-browser.example.com/cdp?token=xyz"
        );
        assert!(cmd.get("cdpPort").is_none());
    }

    #[test]
    fn test_connect_with_http_url() {
        let input: Vec<String> = vec!["connect".to_string(), "http://localhost:9222".to_string()];
        let cmd = parse_command(&input, &default_flags()).unwrap();
        assert_eq!(cmd["action"], "launch");
        assert_eq!(cmd["cdpUrl"], "http://localhost:9222");
        assert!(cmd.get("cdpPort").is_none());
    }

    #[test]
    fn test_connect_missing_argument() {
        let result = parse_command(&args("connect"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_connect_invalid_port() {
        let result = parse_command(&args("connect notanumber"), &default_flags());
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, ParseError::InvalidValue { .. }));
        assert!(err.format().contains("not a valid port number or URL"));
    }

    #[test]
    fn test_connect_port_zero() {
        let result = parse_command(&args("connect 0"), &default_flags());
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, ParseError::InvalidValue { .. }));
        assert!(err.format().contains("port must be greater than 0"));
    }

    #[test]
    fn test_connect_port_out_of_range() {
        let result = parse_command(&args("connect 65536"), &default_flags());
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, ParseError::InvalidValue { .. }));
        assert!(err.format().contains("out of range"));
        assert!(err.format().contains("1-65535"));
    }

    #[test]
    fn test_connect_port_max_valid() {
        let cmd = parse_command(&args("connect 65535"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "launch");
        assert_eq!(cmd["cdpPort"], 65535);
    }

    #[test]
    fn test_connect_port_min_valid() {
        let cmd = parse_command(&args("connect 1"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "launch");
        assert_eq!(cmd["cdpPort"], 1);
    }

    // === Runtime stream control tests ===

    #[test]
    fn test_stream_enable_auto_port() {
        let cmd = parse_command(&args("stream enable"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "stream_enable");
        assert!(cmd.get("port").is_none());
    }

    #[test]
    fn test_stream_enable_with_port() {
        let cmd = parse_command(&args("stream enable --port 9223"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "stream_enable");
        assert_eq!(cmd["port"], 9223);
    }

    #[test]
    fn test_stream_status() {
        let cmd = parse_command(&args("stream status"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "stream_status");
    }

    // === Service-owned desktop observation tests ===

    #[test]
    fn test_desktop_capture_builds_canonical_service_action() {
        let cmd = parse_command(
            &args("desktop capture --browser-id browser-123"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "desktop_capture");
        assert_eq!(cmd["browserId"], "browser-123");
        assert_eq!(cmd["format"], "png");
        assert_eq!(cmd["maxBytes"], 4 * 1024 * 1024);
        assert!(cmd.get("displayName").is_none());
        assert!(cmd.get("providerUrl").is_none());
        assert!(cmd.get("path").is_none());
    }

    #[test]
    fn test_desktop_locate_builds_canonical_service_action() {
        let cmd = parse_command(
            &args(
                "desktop locate --browser-id browser-123 --locator-id turnstile-checkbox --max-candidates 4 --include-visualization",
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "desktop_locate");
        assert_eq!(cmd["browserId"], "browser-123");
        assert_eq!(cmd["locator"]["locatorId"], "turnstile-checkbox");
        assert_eq!(cmd["locator"]["maxCandidates"], 4);
        assert_eq!(cmd["includeVisualization"], true);
        assert!(cmd.get("displayName").is_none());
        assert!(cmd.get("providerUrl").is_none());
        assert!(cmd.get("path").is_none());
    }

    #[test]
    fn test_desktop_locate_uses_bounded_candidate_default_without_visualization() {
        let cmd = parse_command(
            &args("desktop locate --browser-id browser-123 --locator-id passkey-popup"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["locator"]["maxCandidates"], 8);
        assert_eq!(cmd["includeVisualization"], false);
    }

    #[test]
    fn test_desktop_locate_requires_browser_and_locator_id() {
        for command in [
            "desktop locate --locator-id turnstile-checkbox",
            "desktop locate --browser-id browser-123",
        ] {
            let err = parse_command(&args(command), &default_flags()).unwrap_err();

            assert!(matches!(err, ParseError::MissingArguments { .. }));
            assert!(err.format().contains("--browser-id"));
            assert!(err.format().contains("--locator-id"));
        }
    }

    #[test]
    fn test_desktop_locate_rejects_missing_values_and_unbounded_candidates() {
        for (command, message) in [
            (
                "desktop locate --browser-id --locator-id locator-1",
                "Missing value for --browser-id",
            ),
            (
                "desktop locate --browser-id browser-123 --locator-id --max-candidates 2",
                "Missing value for --locator-id",
            ),
            (
                "desktop locate --browser-id browser-123 --locator-id locator-1 --max-candidates 0",
                "between 1 and 32",
            ),
            (
                "desktop locate --browser-id browser-123 --locator-id locator-1 --max-candidates 33",
                "between 1 and 32",
            ),
        ] {
            let err = parse_command(&args(command), &default_flags()).unwrap_err();

            assert!(matches!(err, ParseError::InvalidValue { .. }));
            assert!(err.format().contains(message), "{err:?}");
        }
    }

    #[test]
    fn test_desktop_locate_rejects_pixels_templates_and_input_flags() {
        for flag in [
            "--template-path",
            "--image-base64",
            "--display-name",
            "--provider-url",
            "--click",
        ] {
            let command = format!(
                "desktop locate --browser-id browser-123 --locator-id locator-1 {flag} value"
            );
            let err = parse_command(&args(&command), &default_flags()).unwrap_err();

            assert!(matches!(err, ParseError::InvalidValue { .. }));
            assert!(err.format().contains("Unknown flag for desktop locate"));
        }
    }

    #[test]
    fn test_desktop_evidence_observe_builds_task_shaped_action() {
        let cmd = parse_command(
            &args("desktop evidence observe --browser-id browser-123 --episode-id episode-7 --include-frame --service-name DesktopEvidence --agent-name codex --task-name inspect-stacking"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "desktop_evidence_observe");
        assert_eq!(cmd["browserId"], "browser-123");
        assert_eq!(cmd["episodeId"], "episode-7");
        assert_eq!(cmd["evidenceSurface"], "stacking_or_occlusion");
        assert_eq!(cmd["includeFrame"], true);
        assert_eq!(cmd["serviceName"], "DesktopEvidence");
    }

    #[test]
    fn test_desktop_evidence_observe_rejects_provider_plumbing() {
        for flag in [
            "--display-name",
            "--route-id",
            "--provider-url",
            "--window-id",
            "--coordinates",
            "--cdp-url",
            "--client-subject-id",
            "--identity-assurance",
            "--service-principal-id",
            "--service-principal-provenance",
            "--service-profile-capability-id",
            "--service-profile-capability-revision",
            "--connection-instance-id",
        ] {
            let error = parse_command(
                &args(&format!(
                    "desktop evidence observe --browser-id browser-123 {flag} caller-value"
                )),
                &default_flags(),
            )
            .unwrap_err();
            assert!(error
                .format()
                .contains("Unknown flag for desktop evidence observe"));
        }
    }

    #[test]
    fn test_desktop_evidence_observe_builds_bounded_passkey_composition() {
        let cmd = parse_command(
            &args("desktop evidence observe --browser-id browser-123 --episode-id episode-8 --evidence-surface passkey_chooser --service-tab-handle-json {\"browserId\":\"browser-123\",\"tabId\":\"tab-1\",\"targetId\":\"target-1\",\"valid\":true} --trigger-selector #show-passkeys --service-name DesktopEvidence --agent-name codex --task-name inspect-passkey"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["evidenceSurface"], "passkey_chooser");
        assert_eq!(cmd["serviceTabHandle"]["targetId"], "target-1");
        assert_eq!(cmd["uiAction"]["maxActions"], 1);
        assert_eq!(cmd["uiAction"]["steps"][0]["type"], "click");
        assert_eq!(cmd["uiAction"]["steps"][0]["selector"], "#show-passkeys");
    }

    #[test]
    fn test_desktop_prompt_observe_builds_the_named_read_only_action() {
        let mut flags = default_flags();
        flags.session = "fixture-daemon".to_string();
        flags.session_name = Some("fixture-browser".to_string());
        let cmd = parse_command(
            &args(
                "desktop prompt observe --browser-id browser-123 --prompt-profile-id p110-external-prompt-v1 --include-visualization --service-name DesktopPerception --agent-name fixture-agent --task-name observe-fixture",
            ),
            &flags,
        )
        .unwrap();

        assert_eq!(flags.session, "fixture-daemon");
        assert_eq!(cmd["action"], "desktop_prompt_observe");
        assert_eq!(cmd["browserId"], "browser-123");
        assert_eq!(cmd["sessionName"], "fixture-browser");
        assert_eq!(cmd["promptProfileId"], "p110-external-prompt-v1");
        assert_eq!(cmd["includeVisualization"], true);
        assert_eq!(cmd["serviceName"], "DesktopPerception");
        assert_eq!(cmd["agentName"], "fixture-agent");
        assert_eq!(cmd["taskName"], "observe-fixture");
        assert!(cmd.get("params").is_none());
        assert!(cmd.get("session").is_none());
        assert!(cmd.get("imageBase64").is_none());
        assert!(cmd.get("provider").is_none());
    }

    #[test]
    fn test_desktop_prompt_observe_defaults_to_no_visualization() {
        let cmd = parse_command(
            &args(
                "desktop prompt observe --browser-id browser-123 --prompt-profile-id p110-external-prompt-v1",
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["includeVisualization"], false);
        assert!(cmd.get("sessionName").is_none());
    }

    #[test]
    fn test_desktop_prompt_observe_requires_browser_and_named_profile() {
        for command in [
            "desktop prompt observe --prompt-profile-id p110-external-prompt-v1",
            "desktop prompt observe --browser-id browser-123",
        ] {
            let error = parse_command(&args(command), &default_flags()).unwrap_err();
            assert!(matches!(error, ParseError::MissingArguments { .. }));
            assert!(error.format().contains(DESKTOP_PROMPT_OBSERVE_USAGE));
        }

        let error = parse_command(
            &args("desktop prompt observe --browser-id browser-123 --prompt-profile-id arbitrary"),
            &default_flags(),
        )
        .unwrap_err();
        assert!(matches!(error, ParseError::InvalidValue { .. }));
        assert!(error
            .format()
            .contains("Unsupported desktop prompt profile"));
    }

    #[test]
    fn test_desktop_prompt_observe_rejects_caller_evidence_and_effects() {
        for flag in [
            "--image-base64",
            "--dom",
            "--page-image",
            "--prompt-text",
            "--params",
            "--template-path",
            "--threshold",
            "--display-name",
            "--provider",
            "--url",
            "--click",
            "--challenge-id",
        ] {
            let command = format!(
                "desktop prompt observe --browser-id browser-123 --prompt-profile-id p110-external-prompt-v1 {flag} value"
            );
            let error = parse_command(&args(&command), &default_flags()).unwrap_err();
            assert!(matches!(error, ParseError::InvalidValue { .. }));
            assert!(error
                .format()
                .contains("Unknown flag for desktop prompt observe"));
        }
    }

    #[test]
    fn test_desktop_interact_builds_named_guarded_recipe() {
        let mut flags = default_flags();
        flags.session_name = Some("rdp-1".to_string());
        let cmd = parse_command(
            &args(
                "desktop interact --browser-id browser-123 --controller-lease-id viewer-7 --operation-id operation-7 --recipe-id p110-foundation-stress-v1 --service-name DesktopInteractor --agent-name fixture-agent --task-name verify-synthetic-control",
            ),
            &flags,
        )
        .unwrap();

        assert_eq!(cmd["action"], "desktop_interact");
        assert_eq!(cmd["browserId"], "browser-123");
        assert_eq!(cmd["controllerLeaseId"], "viewer-7");
        assert_eq!(cmd["operationId"], "operation-7");
        assert_eq!(cmd["sessionName"], "rdp-1");
        assert_eq!(cmd["recipe"]["recipeId"], "p110-foundation-stress-v1");
        assert_eq!(cmd["serviceName"], "DesktopInteractor");
        assert_eq!(cmd["agentName"], "fixture-agent");
        assert_eq!(cmd["taskName"], "verify-synthetic-control");
        assert!(cmd["operationPrincipalId"]
            .as_str()
            .is_some_and(|value| value.starts_with("operation-principal-v1:")));
        assert_eq!(cmd["requestPrincipalSource"], "attribution_tuple_v1");
        assert_eq!(cmd["requestId"], cmd["id"]);
        assert!(cmd.get("params").is_none());
        assert!(cmd.get("x").is_none());
        assert!(cmd.get("text").is_none());
        assert!(cmd.get("provider").is_none());
    }

    #[test]
    fn test_desktop_interact_builds_turnstile_recipe_without_raw_input() {
        let cmd = parse_command(
            &args(
                "desktop interact --browser-id browser-123 --controller-lease-id viewer-7 --operation-id turnstile-7 --recipe-id cloudflare-turnstile-v1 --service-name DesktopInteractor --agent-name codex --task-name verify-turnstile",
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "desktop_interact");
        assert_eq!(cmd["recipe"]["recipeId"], "cloudflare-turnstile-v1");
        assert_eq!(cmd["agentName"], "codex");
        assert!(cmd.get("x").is_none());
        assert!(cmd.get("y").is_none());
        assert!(cmd.get("path").is_none());
        assert!(cmd.get("text").is_none());
        assert!(cmd.get("provider").is_none());
    }

    #[test]
    fn test_desktop_interact_builds_hcaptcha_recipe_without_raw_input() {
        let cmd = parse_command(
            &args(
                "desktop interact --browser-id browser-123 --controller-lease-id viewer-7 --operation-id hcaptcha-7 --recipe-id hcaptcha-checkbox-v1 --service-name DesktopInteractor --agent-name codex --task-name verify-hcaptcha-checkbox",
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["recipe"]["recipeId"], "hcaptcha-checkbox-v1");
        assert!(cmd.get("x").is_none());
        assert!(cmd.get("y").is_none());
        assert!(cmd.get("text").is_none());
        assert!(cmd.get("provider").is_none());
    }

    #[test]
    fn test_desktop_interact_requires_operation_controller_and_attribution_fields() {
        for command in [
            "desktop interact --controller-lease-id viewer-7 --operation-id operation-7 --recipe-id p110-pointer-keyboard-v1 --service-name DesktopInteractor --agent-name fixture-agent --task-name verify",
            "desktop interact --browser-id browser-123 --operation-id operation-7 --recipe-id p110-pointer-keyboard-v1 --service-name DesktopInteractor --agent-name fixture-agent --task-name verify",
            "desktop interact --browser-id browser-123 --controller-lease-id viewer-7 --recipe-id p110-pointer-keyboard-v1 --service-name DesktopInteractor --agent-name fixture-agent --task-name verify",
            "desktop interact --browser-id browser-123 --controller-lease-id viewer-7 --operation-id operation-7 --service-name DesktopInteractor --agent-name fixture-agent --task-name verify",
            "desktop interact --browser-id browser-123 --controller-lease-id viewer-7 --operation-id operation-7 --recipe-id p110-pointer-keyboard-v1 --agent-name fixture-agent --task-name verify",
        ] {
            let err = parse_command(&args(command), &default_flags()).unwrap_err();
            assert!(matches!(err, ParseError::MissingArguments { .. }));
            assert!(err.format().contains(DESKTOP_INTERACT_USAGE));
        }
    }

    #[test]
    fn test_desktop_interact_rejects_raw_input_and_effect_options() {
        for flag in [
            "--x",
            "--path",
            "--motion-seed",
            "--text",
            "--key",
            "--provider",
            "--takeover",
            "--frame-id",
        ] {
            let command = format!(
                "desktop interact --browser-id browser-123 --controller-lease-id viewer-7 --operation-id operation-7 --recipe-id p110-pointer-keyboard-v1 --service-name DesktopInteractor --agent-name fixture-agent --task-name verify {flag} value"
            );
            let err = parse_command(&args(&command), &default_flags()).unwrap_err();
            assert!(matches!(err, ParseError::InvalidValue { .. }));
            assert!(err.format().contains("Unknown flag for desktop interact"));
        }

        let err = parse_command(
            &args(
                "desktop interact --browser-id browser-123 --controller-lease-id viewer-7 --operation-id operation-7 --recipe-id arbitrary-input --service-name DesktopInteractor --agent-name fixture-agent --task-name verify",
            ),
            &default_flags(),
        )
        .unwrap_err();
        assert!(err
            .format()
            .contains("Unsupported desktop interaction recipe"));
    }

    #[test]
    fn test_desktop_capture_accepts_bounded_max_bytes() {
        let cmd = parse_command(
            &args("desktop capture --browser-id browser-123 --max-bytes 8388608"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["maxBytes"], 8 * 1024 * 1024);
    }

    #[test]
    fn test_desktop_capture_requires_browser_id() {
        let err = parse_command(&args("desktop capture"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::MissingArguments { .. }));
        assert!(err.format().contains("--browser-id"));
    }

    #[test]
    fn test_desktop_capture_rejects_missing_browser_id_value() {
        let err = parse_command(
            &args("desktop capture --browser-id --max-bytes 1024"),
            &default_flags(),
        )
        .unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
        assert!(err.format().contains("Missing value for --browser-id"));
    }

    #[test]
    fn test_desktop_capture_rejects_zero_or_oversized_payload_caps() {
        for raw in ["0", "16777217"] {
            let command = format!("desktop capture --browser-id browser-123 --max-bytes {raw}");
            let err = parse_command(&args(&command), &default_flags()).unwrap_err();

            assert!(matches!(err, ParseError::InvalidValue { .. }));
            assert!(err.format().contains("between 1 and 16777216"));
        }
    }

    #[test]
    fn test_desktop_capture_rejects_provider_and_display_routing_flags() {
        for flag in ["--display-name", "--provider-url", "--output"] {
            let command = format!("desktop capture --browser-id browser-123 {flag} value");
            let err = parse_command(&args(&command), &default_flags()).unwrap_err();

            assert!(matches!(err, ParseError::InvalidValue { .. }));
            assert!(err.format().contains("Unknown flag for desktop capture"));
        }
    }

    #[test]
    fn test_service_status_includes_configured_service_state() {
        let mut flags = default_flags();
        flags.service_state.site_policies.insert(
            "google".to_string(),
            crate::native::service_model::SitePolicy {
                id: "google".to_string(),
                origin_pattern: "https://accounts.google.com".to_string(),
                manual_login_preferred: true,
                ..crate::native::service_model::SitePolicy::default()
            },
        );
        flags.service_state.browser_capability_registry =
            crate::native::service_model::BrowserCapabilityRegistry {
                browser_hosts: vec![json!({"id": "local-linux"})],
                ..crate::native::service_model::BrowserCapabilityRegistry::default()
            };

        let cmd = parse_command(&args("service status"), &flags).unwrap();

        assert_eq!(cmd["action"], "service_status");
        assert_eq!(
            cmd["serviceState"]["sitePolicies"]["google"]["id"],
            "google"
        );
        assert_eq!(
            cmd["serviceState"]["sitePolicies"]["google"]["manualLoginPreferred"],
            true
        );
        assert_eq!(
            cmd["serviceState"]["browserCapabilityRegistry"]["browserHosts"][0]["id"],
            "local-linux"
        );
        assert_eq!(cmd["launchConfig"]["stealthCdpChromiumRequired"], false);
        assert!(cmd["launchConfig"]["warnings"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn test_service_connections_reconcile_requires_explicit_local_plan() {
        let preview = parse_command(
            &args("service connections reconcile --plan /tmp/plan.json"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(preview["action"], "service_connections_reconcile");
        assert_eq!(preview["apply"], false);
        let apply = parse_command(
            &args("service connections reconcile --plan /tmp/plan.json --apply"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(apply["apply"], true);
        for command in [
            "service connections",
            "service connections reconcile --plan relative.json",
            "service connections reconcile --plan /tmp/a --apply --apply",
        ] {
            assert!(parse_command(&args(command), &default_flags()).is_err());
        }
    }

    #[test]
    fn test_service_state_validate_requires_one_absolute_path() {
        let cmd = parse_command(
            &args("service state validate --path /tmp/candidate-state.json"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "service_state_validate");
        assert_eq!(cmd["path"], "/tmp/candidate-state.json");

        assert!(matches!(
            parse_command(
                &args("service state validate --path relative/state.json"),
                &default_flags()
            ),
            Err(ParseError::InvalidValue { .. })
        ));
        assert!(matches!(
            parse_command(&args("service state validate"), &default_flags()),
            Err(ParseError::MissingArguments { .. })
        ));
        assert!(matches!(
            parse_command(
                &args("service state validate --path /tmp/a --path /tmp/b"),
                &default_flags()
            ),
            Err(ParseError::InvalidValue { .. })
        ));
    }

    #[test]
    fn test_service_status_warns_when_stealthcdp_executable_is_missing() {
        let mut flags = default_flags();
        flags.service_state.default_browser_build =
            Some(crate::native::service_model::BrowserBuild::StealthcdpChromium);

        let cmd = parse_command(&args("service status"), &flags).unwrap();

        assert_eq!(cmd["launchConfig"]["defaultBrowserBuild"], "chromiumQ");
        assert_eq!(cmd["launchConfig"]["stealthCdpChromiumRequired"], true);
        assert_eq!(cmd["launchConfig"]["stealthCdpChromiumReady"], false);
        assert_eq!(
            cmd["launchConfig"]["warnings"][0]["code"],
            "stealthcdp_executable_missing"
        );
    }

    #[test]
    fn test_service_status_watch_options() {
        let cmd = parse_command(
            &args("service status --watch --interval 250 --count 2"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_status");
        assert_eq!(cmd["watch"], true);
        assert_eq!(cmd["watchIntervalMs"], 250);
        assert_eq!(cmd["watchCount"], 2);
    }

    #[test]
    fn test_service_status_full_tab_history() {
        let cmd =
            parse_command(&args("service status --full-tab-history"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_status");
        assert_eq!(cmd["fullTabHistory"], true);
    }

    #[test]
    fn test_service_watch_alias() {
        let cmd = parse_command(&args("service watch --interval 1000"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_status");
        assert_eq!(cmd["watch"], true);
        assert_eq!(cmd["watchIntervalMs"], 1000);
    }

    #[test]
    fn test_service_reconcile_includes_configured_service_state() {
        let mut flags = default_flags();
        flags.service_state.site_policies.insert(
            "google".to_string(),
            crate::native::service_model::SitePolicy {
                id: "google".to_string(),
                origin_pattern: "https://accounts.google.com".to_string(),
                manual_login_preferred: true,
                ..crate::native::service_model::SitePolicy::default()
            },
        );

        let cmd = parse_command(&args("service reconcile"), &flags).unwrap();

        assert_eq!(cmd["action"], "service_reconcile");
        assert_eq!(
            cmd["serviceState"]["sitePolicies"]["google"]["id"],
            "google"
        );
        assert_eq!(
            cmd["serviceState"]["sitePolicies"]["google"]["manualLoginPreferred"],
            true
        );
    }

    #[test]
    fn test_service_reconcile_accepts_authoritative_route_pool_json() {
        let cmd = parse_command(
            &args(
                r#"service reconcile --authoritative-route-pool-json [{"id":"guacamole-rdp-a","provider":"rdp_gateway","routeId":"guacamole:1","connectionId":"1","target":{"displayName":":11"},"state":"available"}]"#,
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_reconcile");
        assert_eq!(cmd["authoritativeRoutePool"][0]["id"], "guacamole-rdp-a");
        assert_eq!(cmd["authoritativeRoutePool"][0]["routeId"], "guacamole:1");
        assert_eq!(
            cmd["authoritativeRoutePool"][0]["target"]["displayName"],
            ":11"
        );
    }

    #[test]
    fn test_service_jobs_filters() {
        let cmd = parse_command(
            &args(
                "service jobs --limit 7 --state failed --action navigate --profile-id work --session-id session-1 --service-name JournalDownloader --agent-name codex --task-name probeACSwebsite --since 2026-04-22T00:00:00Z",
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_jobs");
        assert_eq!(cmd["limit"], 7);
        assert_eq!(cmd["state"], "failed");
        assert_eq!(cmd["jobAction"], "navigate");
        assert_eq!(cmd["profileId"], "work");
        assert_eq!(cmd["sessionId"], "session-1");
        assert_eq!(cmd["serviceName"], "JournalDownloader");
        assert_eq!(cmd["agentName"], "codex");
        assert_eq!(cmd["taskName"], "probeACSwebsite");
        assert_eq!(cmd["since"], "2026-04-22T00:00:00Z");
    }

    #[test]
    fn test_service_jobs_id_lookup() {
        let cmd = parse_command(&args("service jobs --id job-123"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_jobs");
        assert_eq!(cmd["jobId"], "job-123");
    }

    #[test]
    fn test_service_cancel_job() {
        let cmd = parse_command(
            &args("service cancel job-123 --reason no-longer-needed"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_job_cancel");
        assert_eq!(cmd["jobId"], "job-123");
        assert_eq!(cmd["reason"], "no-longer-needed");
    }

    #[test]
    fn test_service_retry_browser() {
        let cmd = parse_command(
            &args("service retry browser-123 --by operator --note approved"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_browser_retry");
        assert_eq!(cmd["browserId"], "browser-123");
        assert_eq!(cmd["by"], "operator");
        assert_eq!(cmd["note"], "approved");
    }

    #[test]
    fn test_service_acknowledge_incident() {
        let cmd = parse_command(
            &args("service acknowledge incident-123 --by operator --note triaged"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_incident_acknowledge");
        assert_eq!(cmd["incidentId"], "incident-123");
        assert_eq!(cmd["by"], "operator");
        assert_eq!(cmd["note"], "triaged");
    }

    #[test]
    fn test_service_resolve_incident() {
        let cmd = parse_command(
            &args("service resolve incident-123 --by operator --note fixed"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_incident_resolve");
        assert_eq!(cmd["incidentId"], "incident-123");
        assert_eq!(cmd["by"], "operator");
        assert_eq!(cmd["note"], "fixed");
    }

    #[test]
    fn test_service_jobs_rejects_invalid_state() {
        let err =
            parse_command(&args("service jobs --state broken"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_events_limit() {
        let cmd = parse_command(&args("service events --limit 7"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_events");
        assert_eq!(cmd["limit"], 7);
    }

    #[test]
    fn test_service_browsers() {
        let cmd = parse_command(&args("service browsers"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_browsers");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_resources() {
        let cmd = parse_command(&args("service resources"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_resources");
        assert!(cmd.get("serviceState").is_none());
    }

    #[test]
    fn test_service_resources_monitor_summary() {
        let cmd = parse_command(
            &args("service resources --monitor-summary"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_resources_monitor_summary");
    }

    #[test]
    fn test_service_resources_write_monitor_summary() {
        let cmd = parse_command(
            &args("service resources --write-monitor-summary"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_resources_write_monitor_summary");
    }

    #[test]
    fn test_service_runtime_backup_commands() {
        let status =
            parse_command(&args("service runtime-backup status"), &default_flags()).unwrap();
        assert_eq!(status["action"], "service_runtime_backup_status");

        let create =
            parse_command(&args("service runtime-backup create"), &default_flags()).unwrap();
        assert_eq!(create["action"], "service_runtime_backup_create");

        for invalid in [
            "service runtime-backup",
            "service runtime-backup status extra",
            "service runtime-backup create extra",
            "service runtime-backup restore",
        ] {
            assert!(parse_command(&args(invalid), &default_flags()).is_err());
        }
    }

    #[test]
    fn test_service_gc_defaults_to_dry_run() {
        let cmd = parse_command(&args("service gc"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_gc");
        assert_eq!(cmd["dryRun"], true);
        assert_eq!(cmd["apply"], false);
        assert!(cmd.get("serviceState").is_none());
    }

    #[test]
    fn test_service_gc_rejects_apply_with_dry_run() {
        let err =
            parse_command(&args("service gc --apply --dry-run"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_gc_apply_accepts_review_token() {
        let cmd = parse_command(
            &args("service gc --apply --review-token abgc1:123:abc"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_gc");
        assert_eq!(cmd["apply"], true);
        assert_eq!(cmd["dryRun"], false);
        assert_eq!(cmd["reviewToken"], "abgc1:123:abc");
    }

    #[test]
    fn test_service_gc_apply_accepts_force_without_review() {
        let cmd = parse_command(
            &args("service gc --apply --force-without-review"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_gc");
        assert_eq!(cmd["apply"], true);
        assert_eq!(cmd["forceWithoutReview"], true);
    }

    #[test]
    fn test_service_gc_rejects_review_token_without_apply() {
        let err = parse_command(
            &args("service gc --review-token abgc1:123:abc"),
            &default_flags(),
        )
        .unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_unknown_subcommand_lists_resources_and_gc() {
        let err = parse_command(&args("service missing"), &default_flags()).unwrap_err();

        match err {
            ParseError::UnknownSubcommand { valid_options, .. } => {
                assert!(valid_options.contains(&"resources"));
                assert!(valid_options.contains(&"gc"));
            }
            other => panic!("expected UnknownSubcommand, got {other:?}"),
        }
    }

    #[test]
    fn test_service_prune_retained_defaults_to_dry_run() {
        let cmd = parse_command(&args("service prune-retained"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_prune_retained");
        assert_eq!(cmd["dryRun"], true);
        assert_eq!(cmd["apply"], false);
        assert_eq!(cmd["closedTabs"], true);
        assert_eq!(cmd["notStartedBrowsers"], true);
        assert_eq!(cmd["processExitedBrowsers"], false);
        assert_eq!(cmd["releasedSessions"], false);
        assert_eq!(cmd["abandonedSessions"], false);
        assert_eq!(cmd["orphanedProfiles"], false);
        assert_eq!(cmd["displayAllocations"], false);
        assert_eq!(cmd["abandonedSessionMinAgeMinutes"], 1440);
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_prune_retained_accepts_apply_and_explicit_process_exited() {
        let cmd = parse_command(
            &args("service prune-retained --apply --process-exited-browsers --no-closed-tabs"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_prune_retained");
        assert_eq!(cmd["dryRun"], false);
        assert_eq!(cmd["apply"], true);
        assert_eq!(cmd["closedTabs"], false);
        assert_eq!(cmd["processExitedBrowsers"], true);
    }

    #[test]
    fn test_service_prune_retained_accepts_session_retention_flags() {
        let cmd = parse_command(
            &args("service prune-retained --released-sessions --abandoned-sessions --abandoned-session-min-age-minutes 60"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_prune_retained");
        assert_eq!(cmd["releasedSessions"], true);
        assert_eq!(cmd["abandonedSessions"], true);
        assert_eq!(cmd["abandonedSessionMinAgeMinutes"], 60);
    }

    #[test]
    fn test_service_prune_retained_accepts_orphaned_profiles() {
        let cmd = parse_command(
            &args("service prune-retained --orphaned-profiles"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_prune_retained");
        assert_eq!(cmd["orphanedProfiles"], true);
    }

    #[test]
    fn test_service_prune_retained_accepts_display_allocations() {
        let cmd = parse_command(
            &args("service prune-retained --display-allocations"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_prune_retained");
        assert_eq!(cmd["displayAllocations"], true);
    }

    #[test]
    fn test_service_prune_retained_rejects_invalid_abandoned_session_min_age() {
        let err = parse_command(
            &args("service prune-retained --abandoned-session-min-age-minutes soon"),
            &default_flags(),
        )
        .unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_prune_retained_rejects_apply_with_dry_run() {
        let err = parse_command(
            &args("service prune-retained --dry-run --apply"),
            &default_flags(),
        )
        .unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_repair_retained_defaults_to_dry_run() {
        let cmd = parse_command(&args("service repair-retained"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_repair_retained");
        assert_eq!(cmd["dryRun"], true);
        assert_eq!(cmd["apply"], false);
        assert_eq!(cmd["missingLeaseObservedAt"], true);
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_repair_retained_accepts_apply_and_missing_age_toggle() {
        let cmd = parse_command(
            &args("service repair-retained --apply --no-missing-lease-observed-at"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_repair_retained");
        assert_eq!(cmd["dryRun"], false);
        assert_eq!(cmd["apply"], true);
        assert_eq!(cmd["missingLeaseObservedAt"], false);
    }

    #[test]
    fn test_service_repair_retained_rejects_apply_with_dry_run() {
        let err = parse_command(
            &args("service repair-retained --dry-run --apply"),
            &default_flags(),
        )
        .unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_browser_capability_preflight() {
        let cmd = parse_command(
            &args("service browser-capability preflight --browser-build chromiumQ --target-service-id canva --account-id work --runtime-profile canva-default --headed --service-name CanvaCLI --agent-name codex --task-name openCanvaWorkspace"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_browser_capability_preflight");
        assert_eq!(cmd["browserBuild"], "chromiumQ");
        assert_eq!(cmd["targetServiceId"], "canva");
        assert_eq!(cmd["accountId"], "work");
        assert_eq!(cmd["runtimeProfile"], "canva-default");
        assert_eq!(cmd["headless"], false);
        assert_eq!(cmd["serviceName"], "CanvaCLI");
        assert_eq!(cmd["agentName"], "codex");
        assert_eq!(cmd["taskName"], "openCanvaWorkspace");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_browser_capability_preflight_preserves_cleaned_global_flags() {
        let all_args = args(
            "service browser-capability preflight --browser-build chromiumQ --runtime-profile last30days-facebook --profile /srv/browser-profiles/facebook --headed --target-service-id facebook",
        );
        let mut flags = default_flags();
        flags.browser_build = Some("chromiumQ".to_string());
        flags.cli_browser_build = true;
        flags.runtime_profile = Some("last30days-facebook".to_string());
        flags.cli_runtime_profile = true;
        flags.profile = Some("/srv/browser-profiles/facebook".to_string());
        flags.cli_profile = true;
        flags.headed = true;
        flags.cli_headed = true;

        let cleaned = crate::flags::clean_args(&all_args);
        let cmd = parse_command(&cleaned, &flags).unwrap();

        assert_eq!(cmd["action"], "service_browser_capability_preflight");
        assert_eq!(cmd["browserBuild"], "chromiumQ");
        assert_eq!(cmd["runtimeProfile"], "last30days-facebook");
        assert_eq!(cmd["profile"], "/srv/browser-profiles/facebook");
        assert_eq!(cmd["headless"], false);
        assert_eq!(cmd["targetServiceId"], "facebook");
    }

    #[test]
    fn test_service_browser_capability_prefer_builds_preference_binding() {
        let cmd = parse_command(
            &args("service browser-capability prefer --browser-build stock_chrome --target-service-id only-works-on-chrome --account-id myuser --preferred-executable-id windows-chrome-stable --preferred-host-id windows-desktop-1 --preferred-capability-id windows-chrome-capability --priority 250 --reason site_requires_stock_chrome"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_browser_capability_registry_upsert");
        assert_eq!(cmd["collection"], "browserPreferenceBindings");
        assert_eq!(
            cmd["recordId"],
            "primary-stock_chrome-only-works-on-chrome-myuser-windows-chrome-stable"
        );
        assert_eq!(
            cmd["record"]["id"],
            "primary-stock_chrome-only-works-on-chrome-myuser-windows-chrome-stable"
        );
        assert_eq!(cmd["record"]["scope"], "account");
        assert_eq!(
            cmd["record"]["targetServiceIds"],
            json!(["only-works-on-chrome"])
        );
        assert_eq!(cmd["record"]["accountIds"], json!(["myuser"]));
        assert_eq!(
            cmd["record"]["preferredExecutableId"],
            "windows-chrome-stable"
        );
        assert_eq!(cmd["record"]["preferredHostId"], "windows-desktop-1");
        assert_eq!(
            cmd["record"]["preferredCapabilityId"],
            "windows-chrome-capability"
        );
        assert_eq!(cmd["record"]["browserBuild"], "stock_chrome");
        assert_eq!(cmd["record"]["priority"], 250);
        assert_eq!(cmd["record"]["reason"], "site_requires_stock_chrome");
    }

    #[test]
    fn test_service_browser_capability_prefer_preserves_cleaned_browser_build() {
        let all_args = args(
            "service browser-capability prefer --browser-build stock_chrome --target-service-id ohio-sos --preferred-executable-id stock-chrome-wsl-stable",
        );
        let mut flags = default_flags();
        flags.browser_build = Some("stock_chrome".to_string());
        flags.cli_browser_build = true;

        let cleaned = crate::flags::clean_args(&all_args);
        let cmd = parse_command(&cleaned, &flags).unwrap();

        assert_eq!(cmd["record"]["browserBuild"], "stock_chrome");
        assert_eq!(cmd["record"]["targetServiceIds"], json!(["ohio-sos"]));
    }

    #[test]
    fn test_service_browser_capability_guide_builds_read_command() {
        let cmd = parse_command(
            &args("service browser-capability guide --browser-build stock_chrome --target-service-id only-works-on-chrome --account-id myuser --reason site_requires_stock_chrome"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_browser_capability_preference_guide");
        assert_eq!(cmd["browserBuild"], "stock_chrome");
        assert_eq!(cmd["targetServiceId"], "only-works-on-chrome");
        assert_eq!(cmd["accountId"], "myuser");
        assert_eq!(cmd["reason"], "site_requires_stock_chrome");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_browser_capability_guide_preserves_cleaned_browser_build() {
        let all_args = args(
            "service browser-capability guide --browser-build stock_chrome --target-service-id ohio-sos",
        );
        let mut flags = default_flags();
        flags.browser_build = Some("stock_chrome".to_string());
        flags.cli_browser_build = true;

        let cleaned = crate::flags::clean_args(&all_args);
        let cmd = parse_command(&cleaned, &flags).unwrap();

        assert_eq!(cmd["browserBuild"], "stock_chrome");
        assert_eq!(cmd["targetServiceId"], "ohio-sos");
    }

    #[test]
    fn test_service_browser_capability_prefer_requires_filter() {
        let err = parse_command(
            &args("service browser-capability prefer --browser-build stock_chrome --preferred-executable-id windows-chrome-stable"),
            &default_flags(),
        )
        .unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
        assert!(err
            .format()
            .contains("At least one target, account, service, or task filter"));
    }

    #[test]
    fn test_service_access_plan_accepts_identity_and_browser_build() {
        let cmd = parse_command(
            &args("service access-plan --service-name CanvaCLI --agent-name codex --task-name openCanvaWorkspace --session-name bill-soylei --login-id canva --account-id user@example.test --runtime-profile canva-default --browser-build chromiumQ --browser-host remote_headed --view-stream-provider rdp_gateway --control-input-provider manual_attached_desktop --display-isolation private_virtual_display"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_access_plan");
        assert_eq!(cmd["serviceName"], "CanvaCLI");
        assert_eq!(cmd["agentName"], "codex");
        assert_eq!(cmd["taskName"], "openCanvaWorkspace");
        assert_eq!(cmd["sessionName"], "bill-soylei");
        assert_eq!(cmd["loginId"], "canva");
        assert_eq!(cmd["accountId"], "user@example.test");
        assert_eq!(cmd["runtimeProfile"], "canva-default");
        assert_eq!(cmd["browserBuild"], "chromiumQ");
        assert_eq!(cmd["browserHost"], "remote_headed");
        assert_eq!(cmd["viewStreamProvider"], "rdp_gateway");
        assert_eq!(cmd["controlInputProvider"], "manual_attached_desktop");
        assert_eq!(cmd["displayIsolation"], "private_virtual_display");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_access_plan_preserves_global_session_name_after_flag_cleaning() {
        let mut flags = default_flags();
        flags.session_name = Some("bill-soylei".to_string());
        let cmd = parse_command(&args("service access-plan --login-id bill"), &flags).unwrap();

        assert_eq!(cmd["sessionName"], "bill-soylei");
    }

    #[test]
    fn test_service_access_plan_preserves_global_remote_view_flags_after_cleaning() {
        let raw = args("--runtime-profile canva-default service access-plan --service-name CanvaCLI --login-id canva --browser-host remote_headed --view-stream-provider rdp_gateway --control-input-provider manual_attached_desktop --display-isolation private_virtual_display");
        let flags = crate::flags::parse_flags(&raw);
        let clean = crate::flags::clean_args(&raw);
        let cmd = parse_command(&clean, &flags).unwrap();

        assert_eq!(cmd["action"], "service_access_plan");
        assert_eq!(cmd["serviceName"], "CanvaCLI");
        assert_eq!(cmd["loginId"], "canva");
        assert_eq!(cmd["browserHost"], "remote_headed");
        assert_eq!(cmd["viewStreamProvider"], "rdp_gateway");
        assert_eq!(cmd["controlInputProvider"], "manual_attached_desktop");
        assert_eq!(cmd["displayIsolation"], "private_virtual_display");
        assert_eq!(cmd["runtimeProfile"], "canva-default");
    }

    #[test]
    fn handoff_creation_context_is_required_for_cli_launch() {
        let error = parse_command(
            &args("remote-view open https://example.test/"),
            &default_flags(),
        )
        .expect_err("unlabeled CLI creation must reject");
        assert!(error.format().contains("browser_task_context_required"));
        let complete = args("remote-view open https://example.test/ --service-name codex --agent-name Codex --task-name Review --origin-kind agent");
        let accepted = parse_command(&complete, &default_flags()).unwrap();
        assert_eq!(accepted["originKind"], "agent");
        assert!(accepted.get("humanName").is_none());
        for field in [
            "--service-name",
            "--agent-name",
            "--task-name",
            "--origin-kind",
        ] {
            let mut missing = complete.clone();
            let index = missing.iter().position(|value| value == field).unwrap();
            missing.drain(index..index + 2);
            assert!(parse_command(&missing, &default_flags()).is_err());
            missing.insert(index, field.to_string());
            missing.insert(index + 1, "   ".to_string());
            assert!(parse_command(&missing, &default_flags()).is_err());
        }
    }

    #[test]
    fn test_remote_view_open_implicit_default_does_not_select_a_catalog_profile() {
        let raw = args("remote-view open https://example.com/ --session-name disposable-task --service-name fixture --agent-name fixture-agent --task-name fixture-task --origin-kind agent");
        let mut flags = crate::flags::parse_flags(&raw);
        flags.runtime_profile = Some("default".into());
        flags.profile = Some("/startup/default/user-data".into());
        assert!(!flags.cli_runtime_profile && !flags.cli_profile);
        let cmd = parse_command(&crate::flags::clean_args(&raw), &flags).unwrap();
        assert!(cmd.get("runtimeProfile").is_none());
        assert!(cmd.get("profile").is_none());
        assert_eq!(cmd["sessionName"], "disposable-task");
    }

    #[test]
    fn test_remote_view_open_preserves_explicit_default_and_profile_path() {
        for argument in [
            "--runtime-profile default",
            "--profile /srv/browser-profile",
        ] {
            let raw = args(&format!("remote-view open https://example.com/ {argument} --service-name fixture --agent-name fixture-agent --task-name fixture-task --origin-kind agent"));
            let flags = crate::flags::parse_flags(&raw);
            let cmd = parse_command(&crate::flags::clean_args(&raw), &flags).unwrap();
            assert_eq!(cmd["runtimeProfile"], json!(flags.runtime_profile));
            if flags.cli_profile {
                assert_eq!(cmd["profile"], "/srv/browser-profile");
            }
        }
    }

    #[test]
    fn test_remote_view_open_builds_route_bound_service_action() {
        let raw = args("--runtime-profile stealthcdp-default --display-isolation shared_display remote-view open linkedin.com --browser-build chromiumQ --provider rdp_gateway --route-pool-entry-id pool-a --service-name AuraCall --agent-name codex --task-name authenticateLinkedIn --manual-login-launch --dry-run");
        let flags = crate::flags::parse_flags(&raw);
        let clean = crate::flags::clean_args(&raw);
        let cmd = parse_command(&clean, &flags).unwrap();

        assert_eq!(cmd["action"], "remote_view_open");
        assert_eq!(cmd["url"], "https://linkedin.com");
        assert_eq!(cmd["runtimeProfile"], "stealthcdp-default");
        assert_eq!(cmd["browserBuild"], "chromiumQ");
        assert_eq!(cmd["browserHost"], "remote_headed");
        assert_eq!(cmd["viewStreamProvider"], "rdp_gateway");
        assert_eq!(cmd["provider"], "rdp_gateway");
        assert_eq!(cmd["controlInput"], "manual_attached_desktop");
        assert_eq!(cmd["displayIsolation"], "shared_display");
        assert_eq!(cmd["routePoolEntryId"], "pool-a");
        assert_eq!(cmd["serviceName"], "AuraCall");
        assert_eq!(cmd["agentName"], "codex");
        assert_eq!(cmd["taskName"], "authenticateLinkedIn");
        assert_eq!(cmd["manualLoginLaunch"], true);
        assert_eq!(cmd["dryRun"], true);
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_remote_view_open_accepts_canonical_view_stream_provider() {
        let raw = args("--runtime-profile stealthcdp-default --display-isolation shared_display remote-view open linkedin.com --browser-build chromiumQ --view-stream-provider rdp_gateway --route-pool-entry-id pool-a --service-name AuraCall --agent-name codex --task-name authenticateLinkedIn --dry-run");
        let flags = crate::flags::parse_flags(&raw);
        let clean = crate::flags::clean_args(&raw);
        let cmd = parse_command(&clean, &flags).unwrap();

        assert_eq!(cmd["action"], "remote_view_open");
        assert_eq!(cmd["url"], "https://linkedin.com");
        assert_eq!(cmd["viewStreamProvider"], "rdp_gateway");
        assert!(cmd.get("provider").is_none());
        assert_eq!(cmd["browserBuild"], "chromiumQ");
        assert_eq!(cmd["routePoolEntryId"], "pool-a");
        assert_eq!(cmd["dryRun"], true);
    }

    #[test]
    fn test_remote_view_open_accepts_per_job_timeout() {
        let raw =
            args("remote-view open https://www.linkedin.com/ --job-timeout-ms 120000 --dry-run");
        let flags = crate::flags::parse_flags(&raw);
        let clean = crate::flags::clean_args(&raw);
        let cmd = parse_command(&clean, &flags).unwrap();

        assert_eq!(cmd["action"], "remote_view_open");
        assert_eq!(cmd["jobTimeoutMs"], 120000);
        assert_eq!(cmd["dryRun"], true);
    }

    #[test]
    fn handoff_link_retention_cli_parses_creation_inspection_and_extension() {
        let raw = args("remote-view open https://synthetic.example/ --handoff-ttl-ms 1000 --service-name fixture --agent-name fixture-agent --task-name fixture-task --origin-kind agent");
        let flags = crate::flags::parse_flags(&raw);
        let command = parse_command(&crate::flags::clean_args(&raw), &flags).unwrap();
        assert_eq!(command["handoffTtlMs"], 1000);
        let inspect =
            parse_command(&args("remote-view inspect opaque-id"), &default_flags()).unwrap();
        assert_eq!(inspect["handoffOperation"], "inspect");
        let extend = parse_command(
            &args("remote-view extend opaque-id --ttl-ms 2000"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(extend["handoffOperation"], "extend");
        assert_eq!(extend["ttlMs"], 2000);
        for invalid in [
            "remote-view extend opaque-id --ttl-ms 0",
            "remote-view extend opaque-id --ttl-ms invalid",
            "remote-view inspect ../id",
        ] {
            assert!(parse_command(&args(invalid), &default_flags()).is_err());
        }
    }

    #[test]
    fn test_remote_view_open_rejects_invalid_per_job_timeout() {
        for value in ["0", "invalid"] {
            let raw = args(&format!(
                "remote-view open https://www.linkedin.com/ --job-timeout-ms {value}"
            ));
            let flags = crate::flags::parse_flags(&raw);
            let clean = crate::flags::clean_args(&raw);
            let err = parse_command(&clean, &flags).unwrap_err();
            assert!(err.format().contains("Invalid --job-timeout-ms"));
        }
    }

    #[test]
    fn test_remote_view_open_rejects_provider_view_stream_conflict() {
        let raw = args(
            "remote-view open linkedin.com --view-stream-provider external_url --provider rdp_gateway --dry-run",
        );
        let flags = crate::flags::parse_flags(&raw);
        let clean = crate::flags::clean_args(&raw);
        let err = parse_command(&clean, &flags).unwrap_err();

        let ParseError::InvalidValue { message, .. } = err else {
            panic!("expected invalid provider conflict");
        };
        assert!(message
            .contains("--provider rdp_gateway conflicts with --view-stream-provider external_url"));
    }

    #[test]
    fn test_remote_view_resolve_addresses_retained_handoff_without_reopen() {
        let raw = args("remote-view resolve handoff-123");
        let flags = crate::flags::parse_flags(&raw);
        let clean = crate::flags::clean_args(&raw);
        let cmd = parse_command(&clean, &flags).unwrap();
        assert_eq!(cmd["action"], "service_remote_view_handoff_resolve");
        assert_eq!(cmd["handoffId"], "handoff-123");
        assert_eq!(cmd["allowReopenClosed"], false);
        assert!(cmd.get("url").is_none());
        for invalid in [
            "remote-view resolve",
            "remote-view resolve ../foreign",
            "remote-view resolve https://foreign.example/view/x",
            "remote-view resolve handoff-123 extra",
        ] {
            let raw = args(invalid);
            let flags = crate::flags::parse_flags(&raw);
            let clean = crate::flags::clean_args(&raw);
            assert!(parse_command(&clean, &flags).is_err(), "{invalid}");
        }
    }

    #[test]
    fn test_remote_view_open_preserves_global_flags_after_subcommand() {
        let raw = args("remote-view open https://www.facebook.com/ --runtime-profile last30days-facebook --session-name last30days-facebook-state --session last30days-facebook-daemon --browser-build chromiumQ --provider rdp_gateway --dry-run");
        let flags = crate::flags::parse_flags(&raw);
        let clean = crate::flags::clean_args(&raw);
        let cmd = parse_command(&clean, &flags).unwrap();

        assert_eq!(flags.session, "last30days-facebook-daemon");
        assert_eq!(cmd["action"], "remote_view_open");
        assert_eq!(cmd["url"], "https://www.facebook.com/");
        assert_eq!(cmd["runtimeProfile"], "last30days-facebook");
        assert_eq!(cmd["sessionName"], "last30days-facebook-state");
        assert_eq!(cmd["browserBuild"], "chromiumQ");
        assert_eq!(cmd["viewStreamProvider"], "rdp_gateway");
        assert_eq!(cmd["provider"], "rdp_gateway");
        assert_eq!(cmd["dryRun"], true);
    }

    #[test]
    fn test_remote_view_open_command_session_name_overrides_global_session_name() {
        let raw = args("--session-name global-state remote-view open https://www.facebook.com/ --session-name command-state --dry-run");
        let flags = crate::flags::parse_flags(&raw);
        let cmd = parse_command(
            &args(
                "remote-view open https://www.facebook.com/ --session-name command-state --dry-run",
            ),
            &flags,
        )
        .unwrap();

        assert_eq!(cmd["sessionName"], "command-state");
    }

    #[test]
    fn test_remote_view_open_accepts_inline_route_pool_entry_json() {
        let raw = args(
            r#"remote-view open https://www.linkedin.com/ --display :10 --route-pool-entry-json {"id":"guacamole-rdp-a","routeId":"guacamole:1","frameUrl":"http://127.0.0.1:8092/guacamole/#/client/route-a","target":{"hostname":"host.docker.internal"},"state":"available"} --dry-run"#,
        );
        let cmd = parse_command(&raw, &default_flags()).unwrap();

        assert_eq!(cmd["action"], "remote_view_open");
        assert_eq!(cmd["url"], "https://www.linkedin.com/");
        assert_eq!(cmd["remoteHeadedDisplay"], ":10");
        assert_eq!(cmd["routePoolEntryId"], "guacamole-rdp-a");
        assert_eq!(cmd["routePoolEntry"]["routeId"], "guacamole:1");
        assert_eq!(cmd["dryRun"], true);
    }

    #[test]
    fn test_remote_view_route_pool_env_value_accepts_array() {
        let route_pool = remote_view_route_pool_from_env_value(Some(
            r#"[{"id":"guacamole-rdp-a","routeId":"guacamole:3","target":{"displayName":":11"}}]"#
                .to_string(),
        ))
        .unwrap()
        .unwrap();

        assert_eq!(route_pool[0]["id"], "guacamole-rdp-a");
        assert_eq!(route_pool[0]["routeId"], "guacamole:3");
    }

    #[test]
    fn test_remote_view_route_pool_env_value_rejects_non_array() {
        let err =
            remote_view_route_pool_from_env_value(Some(r#"{"id":"guacamole-rdp-a"}"#.to_string()))
                .unwrap_err();

        let ParseError::InvalidValue { message, .. } = err else {
            panic!("expected invalid route-pool env value");
        };
        assert!(message.contains("AGENT_BROWSER_RDP_ROUTE_POOL_JSON"));
        assert!(message.contains("JSON array"));
    }

    #[test]
    fn test_service_tabs() {
        let cmd = parse_command(&args("service tabs"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_tabs");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_monitors() {
        let cmd = parse_command(&args("service monitors"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_monitors");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_monitors_filters() {
        let cmd = parse_command(
            &args("service monitors --summary --failed --state faulted"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_monitors");
        assert_eq!(cmd["summary"], true);
        assert_eq!(cmd["failedOnly"], true);
        assert_eq!(cmd["monitorState"], "faulted");
    }

    #[test]
    fn test_service_monitors_run_due() {
        let cmd = parse_command(&args("service monitors run-due"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_monitors_run_due");
        assert!(cmd.get("serviceState").is_none());
    }

    #[test]
    fn test_service_monitors_pause_resume_reset_and_triage() {
        let pause = parse_command(
            &args("service monitors pause google-login-freshness"),
            &default_flags(),
        )
        .unwrap();
        let resume = parse_command(
            &args("service monitors resume google-login-freshness"),
            &default_flags(),
        )
        .unwrap();
        let reset = parse_command(
            &args("service monitors reset google-login-freshness"),
            &default_flags(),
        )
        .unwrap();
        let triage = parse_command(
            &args("service monitors triage google-login-freshness --by operator --note reviewed"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(pause["action"], "service_monitor_pause");
        assert_eq!(pause["monitorId"], "google-login-freshness");
        assert_eq!(resume["action"], "service_monitor_resume");
        assert_eq!(resume["monitorId"], "google-login-freshness");
        assert_eq!(reset["action"], "service_monitor_reset_failures");
        assert_eq!(reset["monitorId"], "google-login-freshness");
        assert_eq!(triage["action"], "service_monitor_triage");
        assert_eq!(triage["monitorId"], "google-login-freshness");
        assert_eq!(triage["by"], "operator");
        assert_eq!(triage["note"], "reviewed");
    }

    #[test]
    fn test_service_profiles() {
        let cmd = parse_command(&args("service profiles"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_profiles");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_profile_diagnose() {
        let cmd = parse_command(
            &args("service profiles shared-books diagnose"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_profile_diagnose");
        assert_eq!(cmd["profileId"], "shared-books");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_profile_repair_plan_and_apply() {
        let plan = parse_command(
            &args(
                "service profiles shared-books repair --capability-file /tmp/shared-books.cap --target-service-id bill --idempotency-key repair-1",
            ),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(plan["action"], "service_profile_repair_plan");
        assert_eq!(plan["profileId"], "shared-books");
        assert_eq!(plan["profileCapabilityFile"], "/tmp/shared-books.cap");
        assert_eq!(plan["targetServiceIds"], json!(["bill"]));

        let apply = parse_command(
            &args(
                "service profiles shared-books repair --apply --plan /tmp/repair-plan.json --capability-file /tmp/shared-books.cap --session-name repair-route",
            ),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(apply["action"], "service_profile_repair_apply");
        assert_eq!(apply["profileId"], "shared-books");
        assert_eq!(apply["planFile"], "/tmp/repair-plan.json");
        assert_eq!(apply["sessionName"], "repair-route");
    }

    #[test]
    fn test_service_profile_reset_plan_and_apply() {
        let plan = parse_command(
            &args(
                "service profiles qbo reset --scope authentication --target-service-id qbo --capability-file /tmp/qbo.cap",
            ),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(plan["action"], "service_profile_reset_plan");
        assert_eq!(plan["profileId"], "qbo");
        assert_eq!(plan["scope"], "authentication");
        assert_eq!(plan["targetServiceId"], "qbo");

        let apply = parse_command(
            &args(
                "service profiles qbo reset --apply --plan /tmp/reset-plan.json --capability-file /tmp/qbo.cap",
            ),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(apply["action"], "service_profile_reset_apply");
        assert_eq!(apply["planFile"], "/tmp/reset-plan.json");
    }

    #[test]
    fn test_service_profile_leases() {
        let cmd = parse_command(&args("service leases"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_profile_leases");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_profile_lease_detail_and_doctor() {
        let inspect = parse_command(
            &args("service leases profile-lease-1 inspect"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(inspect["action"], "service_profile_lease_inspect");
        assert_eq!(inspect["leaseId"], "profile-lease-1");

        let explain = parse_command(
            &args("service leases profile-lease-1 explain"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(explain["action"], "service_profile_lease_explain");

        let doctor = parse_command(&args("service leases doctor"), &default_flags()).unwrap();
        assert_eq!(doctor["action"], "service_profile_lease_doctor");
    }

    #[test]
    fn test_service_profile_lease_watch_options() {
        let cmd = parse_command(
            &args("service leases watch --interval 250 --count 2"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "service_profile_leases");
        assert_eq!(cmd["watch"], true);
        assert_eq!(cmd["watchIntervalMs"], 250);
        assert_eq!(cmd["watchCount"], 2);
    }

    #[test]
    fn test_service_profile_lease_register_uses_capability_output_file() {
        let cmd = parse_command(
            &args(
                "service leases register --principal-id principal:odollo --profile-id odollo --capability-out /tmp/odollo.cap --display-name Odollo --registered-by operator",
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_profile_lease_register");
        assert_eq!(cmd["principalId"], "principal:odollo");
        assert_eq!(cmd["profileId"], "odollo");
        assert_eq!(cmd["capabilityOut"], "/tmp/odollo.cap");
        assert!(cmd.get("profileCapability").is_none());
    }

    #[test]
    fn test_service_profile_capability_status_and_rotation_are_exact() {
        let status = parse_command(
            &args(
                "service leases capability-status --principal-id last30days --profile-id last30days-facebook",
            ),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(status["action"], "service_profile_capability_status");
        assert_eq!(status["principalId"], "last30days");
        assert_eq!(status["profileId"], "last30days-facebook");

        let rotate = parse_command(
            &args(
                "service leases rotate-capability --principal-id last30days --profile-id last30days-facebook --expected-capability-id profile-capability-v1:old --expected-registry-revision 7 --capability-out /tmp/last30days.cap --registered-by operator",
            ),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(rotate["action"], "service_profile_capability_rotate");
        assert_eq!(rotate["expectedCapabilityId"], "profile-capability-v1:old");
        assert_eq!(rotate["expectedRegistryRevision"], 7);
        assert_eq!(rotate["capabilityOut"], "/tmp/last30days.cap");
        assert!(rotate.get("profileCapability").is_none());

        assert!(parse_command(
            &args(
                "service leases rotate-capability --principal-id last30days --profile-id last30days-facebook --expected-capability-id profile-capability-v1:old --capability-out /tmp/last30days.cap",
            ),
            &default_flags(),
        )
        .is_err());
    }

    #[test]
    fn test_service_profile_lease_owner_mutations_require_revision_and_capability_file() {
        let renew = parse_command(
            &args(
                "service leases lease-1 renew --revision sha256:one --capability-file /tmp/odollo.cap --expires-at 2026-08-28T12:00:00Z --service-name OdolloFulfillment",
            ),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(renew["action"], "service_profile_lease_renew");
        assert_eq!(renew["leaseRevision"], "sha256:one");
        assert_eq!(renew["profileCapabilityFile"], "/tmp/odollo.cap");
        assert_eq!(renew["expiresAt"], "2026-08-28T12:00:00Z");
        assert!(renew.get("profileCapability").is_none());

        let rejoin = parse_command(
            &args(
                "service leases lease-1 rejoin --revision sha256:one --capability-file /tmp/odollo.cap --expires-at 2026-08-28T12:00:00Z",
            ),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(rejoin["action"], "service_profile_lease_rejoin");
        assert_eq!(rejoin["expiresAt"], "2026-08-28T12:00:00Z");

        assert!(parse_command(
            &args("service leases lease-1 release --revision sha256:one"),
            &default_flags(),
        )
        .is_err());
    }

    #[test]
    fn test_service_profile_lease_reconcile_plan_and_apply() {
        let plan = parse_command(
            &args("service leases lease-1 reconcile plan --revision rev-1 --capability-file /tmp/lease.cap --expires-at 2026-08-27T12:00:00Z --idempotency-key repair-1"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(plan["action"], "service_profile_lease_reconcile_plan");
        assert_eq!(plan["idempotencyKey"], "repair-1");

        let apply = parse_command(
            &args("service leases lease-1 reconcile apply --revision rev-1 --capability-file /tmp/lease.cap --plan-file /tmp/lease-plan.json"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(apply["action"], "service_profile_lease_reconcile_apply");
        assert_eq!(apply["planFile"], "/tmp/lease-plan.json");
    }

    #[test]
    fn test_service_profile_lease_strict_recovery_plan_and_apply() {
        let plan = parse_command(
            &args("service leases lease-1 recover plan --revision rev-1 --capability-file /tmp/lease.cap --idempotency-key recover-1"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(plan["action"], "service_profile_lease_recover_plan");
        assert_eq!(plan["leaseId"], "lease-1");
        assert_eq!(plan["leaseRevision"], "rev-1");
        assert_eq!(plan["idempotencyKey"], "recover-1");

        let apply = parse_command(
            &args("service leases lease-1 recover apply --capability-file /tmp/lease.cap --plan-file /tmp/recovery-plan.json"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(apply["action"], "service_profile_lease_recover_apply");
        assert_eq!(apply["planFile"], "/tmp/recovery-plan.json");
        assert!(apply.get("leaseRevision").is_none());
    }

    #[test]
    fn test_service_profile_recovery_plan_apply_and_status() {
        let acquire = parse_command(
            &args("service recovery acquire --profile-id last30days-facebook-state --capability-file /tmp/profile.cap"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(acquire["action"], "service_profile_acquire");
        assert!(acquire.get("sessionName").is_none());

        let plan = parse_command(
            &args("service recovery plan --profile-id last30days-facebook-state --capability-file /tmp/profile.cap --expires-at 2026-08-28T12:05:00Z --idempotency-key recovery-1 --target-service-id facebook --service-name Last30days"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(plan["action"], "service_profile_recovery_plan");
        assert_eq!(plan["targetServiceIds"], json!(["facebook"]));

        let apply = parse_command(
            &args("service recovery apply --plan-file /tmp/recovery-plan.json --capability-file /tmp/profile.cap --session-name handoff-a79ef2887412addf"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(apply["action"], "service_profile_recovery_apply");
        assert_eq!(apply["sessionName"], "handoff-a79ef2887412addf");

        let status = parse_command(
            &args("service recovery status recovery-1 --capability-file /tmp/profile.cap"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(status["action"], "service_profile_recovery_status");
        assert_eq!(status["recoveryId"], "recovery-1");
    }

    #[test]
    fn test_service_profile_lookup() {
        let cmd = parse_command(
            &args(
                "service profiles lookup --target-service-id x --account-id work --url https://x.com",
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_profile_lookup");
        assert_eq!(cmd["targetServiceId"], "x");
        assert_eq!(cmd["accountId"], "work");
        assert_eq!(cmd["url"], "https://x.com");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_profile_seeding_handoff() {
        let cmd = parse_command(
            &args("service profiles google-work seeding-handoff google"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_profile_seeding_handoff");
        assert_eq!(cmd["profileId"], "google-work");
        assert_eq!(cmd["targetServiceId"], "google");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_profile_verify_seeding_defaults_to_fresh_probe() {
        let cmd = parse_command(
            &args("service profiles google-work verify-seeding google"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_profile_freshness_update");
        assert_eq!(cmd["profileId"], "google-work");
        assert_eq!(cmd["freshness"]["targetServiceId"], "google");
        assert_eq!(cmd["freshness"]["readinessState"], "fresh");
        assert_eq!(
            cmd["freshness"]["readinessEvidence"],
            "post_seeding_auth_probe_fresh"
        );
    }

    #[test]
    fn test_service_profile_verify_seeding_accepts_bounded_probe_result() {
        let cmd = parse_command(
            &args(
                "service profiles google-work verify-seeding google --state stale --evidence auth_probe_cookie_missing --last-verified-at 2026-05-10T12:00:00Z --freshness-expires-at 2026-05-10T13:00:00Z --no-authenticated-service-update",
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_profile_freshness_update");
        assert_eq!(cmd["freshness"]["readinessState"], "stale");
        assert_eq!(
            cmd["freshness"]["readinessEvidence"],
            "auth_probe_cookie_missing"
        );
        assert_eq!(cmd["freshness"]["lastVerifiedAt"], "2026-05-10T12:00:00Z");
        assert_eq!(
            cmd["freshness"]["freshnessExpiresAt"],
            "2026-05-10T13:00:00Z"
        );
        assert_eq!(cmd["freshness"]["updateAuthenticatedServiceIds"], false);
    }

    #[test]
    fn test_service_profile_verify_seeding_accepts_account_ids() {
        let cmd = parse_command(
            &args(
                "service profiles google-work verify-seeding google --account-id eric@example.com --account-ids tenant-a,tenant-b",
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_profile_freshness_update");
        assert_eq!(
            cmd["freshness"]["accountIds"],
            json!(["eric@example.com", "tenant-a", "tenant-b"])
        );
    }

    #[test]
    fn test_service_sessions() {
        let cmd = parse_command(&args("service sessions"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_sessions");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_site_policies() {
        let cmd = parse_command(&args("service site-policies"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_site_policies");
        assert!(cmd["serviceState"].is_object());
        assert!(cmd["sitePolicySources"].is_array());
    }

    #[test]
    fn test_service_providers() {
        let cmd = parse_command(&args("service providers"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_providers");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_challenges() {
        let cmd = parse_command(&args("service challenges"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_challenges");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_browsers_rejects_extra_argument() {
        let err = parse_command(&args("service browsers extra"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_tabs_rejects_extra_argument() {
        let err = parse_command(&args("service tabs extra"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_monitors_rejects_extra_argument() {
        let err = parse_command(&args("service monitors extra"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_monitors_run_due_rejects_extra_argument() {
        let err =
            parse_command(&args("service monitors run-due extra"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_monitors_pause_requires_monitor_id() {
        let err = parse_command(&args("service monitors pause"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_monitors_rejects_invalid_state() {
        let err =
            parse_command(&args("service monitors --state unknown"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_profiles_rejects_extra_argument() {
        let err = parse_command(&args("service profiles extra"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_sessions_rejects_extra_argument() {
        let err = parse_command(&args("service sessions extra"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_site_policies_rejects_extra_argument() {
        let err =
            parse_command(&args("service site-policies extra"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_providers_rejects_extra_argument() {
        let err = parse_command(&args("service providers extra"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_challenges_rejects_extra_argument() {
        let err = parse_command(&args("service challenges extra"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_incidents_filters() {
        let cmd = parse_command(
            &args(
                "service incidents --summary --remedies --limit 7 --state active --severity critical --escalation os_degraded_possible --handling-state unacknowledged --kind service_job_timeout --browser-id browser-1 --profile-id work --session-id session-1 --service-name JournalDownloader --agent-name codex --task-name probeACSwebsite --since 2026-04-22T00:00:00Z",
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_incidents");
        assert_eq!(cmd["summary"], true);
        assert_eq!(cmd["remediesOnly"], true);
        assert_eq!(cmd["limit"], 7);
        assert_eq!(cmd["state"], "active");
        assert_eq!(cmd["severity"], "critical");
        assert_eq!(cmd["escalation"], "os_degraded_possible");
        assert_eq!(cmd["handlingState"], "unacknowledged");
        assert_eq!(cmd["kind"], "service_job_timeout");
        assert_eq!(cmd["browserId"], "browser-1");
        assert_eq!(cmd["profileId"], "work");
        assert_eq!(cmd["sessionId"], "session-1");
        assert_eq!(cmd["serviceName"], "JournalDownloader");
        assert_eq!(cmd["agentName"], "codex");
        assert_eq!(cmd["taskName"], "probeACSwebsite");
        assert_eq!(cmd["since"], "2026-04-22T00:00:00Z");
    }

    #[test]
    fn test_service_remedies_shortcut() {
        let cmd = parse_command(
            &args("service remedies --limit 5 --service-name JournalDownloader"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_incidents");
        assert_eq!(cmd["summary"], true);
        assert_eq!(cmd["remediesOnly"], true);
        assert_eq!(cmd["state"], "active");
        assert_eq!(cmd["limit"], 5);
        assert_eq!(cmd["serviceName"], "JournalDownloader");
    }

    #[test]
    fn test_service_remedies_apply_monitor_attention() {
        let cmd = parse_command(
            &args(
                "service remedies apply --escalation monitor_attention --by operator --note reviewed",
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_remedies_apply");
        assert_eq!(cmd["escalation"], "monitor_attention");
        assert_eq!(cmd["by"], "operator");
        assert_eq!(cmd["note"], "reviewed");
    }

    #[test]
    fn test_service_remedies_apply_os_degraded_possible() {
        let cmd = parse_command(
            &args("service remedies apply --escalation os_degraded_possible --by operator"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_remedies_apply");
        assert_eq!(cmd["escalation"], "os_degraded_possible");
        assert_eq!(cmd["by"], "operator");
    }

    #[test]
    fn test_service_remedies_apply_browser_degraded() {
        let cmd = parse_command(
            &args("service remedies apply --escalation browser_degraded --by operator"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_remedies_apply");
        assert_eq!(cmd["escalation"], "browser_degraded");
        assert_eq!(cmd["by"], "operator");
    }

    #[test]
    fn test_service_incidents_id_lookup() {
        let cmd = parse_command(
            &args("service incidents --id incident-123"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_incidents");
        assert_eq!(cmd["incidentId"], "incident-123");
    }

    #[test]
    fn test_service_activity_id_lookup() {
        let cmd = parse_command(&args("service activity incident-123"), &default_flags()).unwrap();

        assert_eq!(cmd["action"], "service_incident_activity");
        assert_eq!(cmd["incidentId"], "incident-123");
        assert!(cmd["serviceState"].is_object());
    }

    #[test]
    fn test_service_trace_filters() {
        let cmd = parse_command(
            &args(
                "service trace --limit 7 --browser-id browser-1 --profile-id work --session-id session-1 --service-name JournalDownloader --agent-name codex --task-name probeACSwebsite --since 2026-04-22T00:00:00Z",
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_trace");
        assert_eq!(cmd["limit"], 7);
        assert_eq!(cmd["browserId"], "browser-1");
        assert_eq!(cmd["profileId"], "work");
        assert_eq!(cmd["sessionId"], "session-1");
        assert_eq!(cmd["serviceName"], "JournalDownloader");
        assert_eq!(cmd["agentName"], "codex");
        assert_eq!(cmd["taskName"], "probeACSwebsite");
        assert_eq!(cmd["since"], "2026-04-22T00:00:00Z");
    }

    #[test]
    fn test_service_activity_rejects_extra_argument() {
        let err = parse_command(
            &args("service activity incident-123 extra"),
            &default_flags(),
        )
        .unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_incidents_reject_invalid_state() {
        let err =
            parse_command(&args("service incidents --state failed"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_incidents_reject_invalid_severity() {
        let err = parse_command(
            &args("service incidents --severity panic"),
            &default_flags(),
        )
        .unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_incidents_reject_invalid_escalation() {
        let err = parse_command(
            &args("service incidents --escalation panic"),
            &default_flags(),
        )
        .unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_incidents_reject_invalid_kind() {
        let err = parse_command(
            &args("service incidents --kind tab_lifecycle_changed"),
            &default_flags(),
        )
        .unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_incidents_reject_invalid_handling_state() {
        let err = parse_command(
            &args("service incidents --handling-state active"),
            &default_flags(),
        )
        .unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_service_events_filters() {
        let cmd = parse_command(
            &args(
                "service events --kind browser_health_changed --browser-id browser-1 --profile-id work --session-id session-1 --service-name JournalDownloader --agent-name codex --task-name probeACSwebsite --since 2026-04-22T00:00:00Z",
            ),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["action"], "service_events");
        assert_eq!(cmd["kind"], "browser_health_changed");
        assert_eq!(cmd["browserId"], "browser-1");
        assert_eq!(cmd["profileId"], "work");
        assert_eq!(cmd["sessionId"], "session-1");
        assert_eq!(cmd["serviceName"], "JournalDownloader");
        assert_eq!(cmd["agentName"], "codex");
        assert_eq!(cmd["taskName"], "probeACSwebsite");
        assert_eq!(cmd["since"], "2026-04-22T00:00:00Z");
    }

    #[test]
    fn test_service_events_accepts_tab_lifecycle_kind() {
        let cmd = parse_command(
            &args("service events --kind tab_lifecycle_changed"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["kind"], "tab_lifecycle_changed");
    }

    #[test]
    fn test_service_events_accepts_profile_lease_wait_kinds() {
        let started = parse_command(
            &args("service events --kind profile_lease_wait_started"),
            &default_flags(),
        )
        .unwrap();
        let ended = parse_command(
            &args("service events --kind profile_lease_wait_ended"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(started["kind"], "profile_lease_wait_started");
        assert_eq!(ended["kind"], "profile_lease_wait_ended");
    }

    #[test]
    fn test_service_events_accepts_viewer_takeover_kind() {
        let cmd = parse_command(
            &args("service events --kind viewer_takeover_requested"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["kind"], "viewer_takeover_requested");
    }

    #[test]
    fn test_service_events_accepts_browser_launch_kind() {
        let cmd = parse_command(
            &args("service events --kind browser_launch_recorded"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["kind"], "browser_launch_recorded");
    }

    #[test]
    fn test_service_events_accepts_recovery_override_kind() {
        let cmd = parse_command(
            &args("service events --kind browser_recovery_override"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(cmd["kind"], "browser_recovery_override");
    }

    #[test]
    fn test_service_events_accepts_incident_handling_kinds() {
        let acknowledged = parse_command(
            &args("service events --kind incident_acknowledged"),
            &default_flags(),
        )
        .unwrap();
        let resolved = parse_command(
            &args("service events --kind incident_resolved"),
            &default_flags(),
        )
        .unwrap();

        assert_eq!(acknowledged["kind"], "incident_acknowledged");
        assert_eq!(resolved["kind"], "incident_resolved");
    }

    #[test]
    fn test_service_events_rejects_invalid_kind() {
        let err =
            parse_command(&args("service events --kind crash"), &default_flags()).unwrap_err();

        assert!(matches!(err, ParseError::InvalidValue { .. }));
    }

    #[test]
    fn test_stream_disable() {
        let cmd = parse_command(&args("stream disable"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "stream_disable");
    }

    #[test]
    fn test_stream_enable_invalid_port() {
        let result = parse_command(&args("stream enable --port abc"), &default_flags());
        assert!(matches!(result, Err(ParseError::InvalidValue { .. })));
    }

    #[test]
    fn test_stream_missing_subcommand() {
        let result = parse_command(&args("stream"), &default_flags());
        assert!(matches!(result, Err(ParseError::MissingArguments { .. })));
    }

    // === Trace Tests ===

    #[test]
    fn test_trace_start() {
        let cmd = parse_command(&args("trace start"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "trace_start");
    }

    #[test]
    fn test_trace_stop_with_path() {
        let cmd = parse_command(&args("trace stop ./trace.zip"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "trace_stop");
        assert_eq!(cmd["path"], "./trace.zip");
    }

    #[test]
    fn test_trace_stop_without_path() {
        let cmd = parse_command(&args("trace stop"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "trace_stop");
        assert!(cmd.get("path").is_none() || cmd["path"].is_null());
    }

    // === Diff Tests ===

    #[test]
    fn test_diff_snapshot_basic() {
        let cmd = parse_command(&args("diff snapshot"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "diff_snapshot");
    }

    #[test]
    fn test_diff_snapshot_baseline() {
        let cmd = parse_command(
            &args("diff snapshot --baseline before.txt"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "diff_snapshot");
        assert_eq!(cmd["baseline"], "before.txt");
    }

    #[test]
    fn test_diff_snapshot_selector_compact_depth() {
        let cmd = parse_command(
            &args("diff snapshot --selector #main --compact --depth 3"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "diff_snapshot");
        assert_eq!(cmd["selector"], "#main");
        assert_eq!(cmd["compact"], true);
        assert_eq!(cmd["maxDepth"], 3);
    }

    #[test]
    fn test_diff_snapshot_short_flags() {
        let cmd = parse_command(
            &args("diff snapshot -b snap.txt -s .content -c -d 2"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "diff_snapshot");
        assert_eq!(cmd["baseline"], "snap.txt");
        assert_eq!(cmd["selector"], ".content");
        assert_eq!(cmd["compact"], true);
        assert_eq!(cmd["maxDepth"], 2);
    }

    #[test]
    fn test_diff_screenshot_baseline() {
        let cmd = parse_command(
            &args("diff screenshot --baseline before.png"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "diff_screenshot");
        assert_eq!(cmd["baseline"], "before.png");
    }

    #[test]
    fn test_diff_screenshot_all_options() {
        let cmd = parse_command(
            &args("diff screenshot --baseline b.png --output d.png --threshold 0.2 --selector #hero --full"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "diff_screenshot");
        assert_eq!(cmd["baseline"], "b.png");
        assert_eq!(cmd["output"], "d.png");
        assert_eq!(cmd["threshold"], 0.2);
        assert_eq!(cmd["selector"], "#hero");
        assert_eq!(cmd["fullPage"], true);
    }

    #[test]
    fn test_diff_screenshot_missing_baseline() {
        let result = parse_command(&args("diff screenshot"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_diff_screenshot_command_full_flag() {
        let cmd = parse_command(
            &args("diff screenshot --baseline b.png --full"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "diff_screenshot");
        assert_eq!(cmd["fullPage"], true);
    }

    #[test]
    fn test_diff_screenshot_command_full_flag_shorthand() {
        let cmd = parse_command(
            &args("diff screenshot --baseline b.png -f"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "diff_screenshot");
        assert_eq!(cmd["fullPage"], true);
    }

    #[test]
    fn test_diff_url_basic() {
        let cmd = parse_command(
            &args("diff url https://a.com https://b.com"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "diff_url");
        assert_eq!(cmd["url1"], "https://a.com");
        assert_eq!(cmd["url2"], "https://b.com");
    }

    #[test]
    fn test_diff_url_with_screenshot_full() {
        let cmd = parse_command(
            &args("diff url https://a.com https://b.com --screenshot --full"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "diff_url");
        assert_eq!(cmd["screenshot"], true);
        assert_eq!(cmd["fullPage"], true);
    }

    #[test]
    fn test_diff_url_with_wait_until() {
        let cmd = parse_command(
            &args("diff url https://a.com https://b.com --wait-until networkidle"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "diff_url");
        assert_eq!(cmd["waitUntil"], "networkidle");
    }

    #[test]
    fn test_diff_url_command_full_flag() {
        let cmd = parse_command(
            &args("diff url https://a.com https://b.com --full"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["fullPage"], true);
    }

    #[test]
    fn test_diff_missing_subcommand() {
        let result = parse_command(&args("diff"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_diff_unknown_subcommand() {
        let result = parse_command(&args("diff invalid"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::UnknownSubcommand { .. }
        ));
    }

    #[test]
    fn test_diff_snapshot_baseline_missing_value() {
        let result = parse_command(&args("diff snapshot --baseline"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_diff_snapshot_selector_missing_value() {
        let result = parse_command(&args("diff snapshot --selector"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_diff_snapshot_depth_missing_value() {
        let result = parse_command(&args("diff snapshot --depth"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_diff_screenshot_threshold_missing_value() {
        let result = parse_command(
            &args("diff screenshot --baseline b.png --threshold"),
            &default_flags(),
        );
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_diff_screenshot_output_missing_value() {
        let result = parse_command(
            &args("diff screenshot --baseline b.png --output"),
            &default_flags(),
        );
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_diff_url_wait_until_missing_value() {
        let result = parse_command(
            &args("diff url https://a.com https://b.com --wait-until"),
            &default_flags(),
        );
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_diff_snapshot_unexpected_arg() {
        let result = parse_command(&args("diff snapshot foo"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::InvalidValue { .. }
        ));
    }

    #[test]
    fn test_diff_screenshot_unexpected_arg() {
        let result = parse_command(
            &args("diff screenshot --baseline b.png unexpected"),
            &default_flags(),
        );
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::InvalidValue { .. }
        ));
    }

    #[test]
    fn test_diff_url_unexpected_arg() {
        let result = parse_command(
            &args("diff url https://a.com https://b.com extra"),
            &default_flags(),
        );
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::InvalidValue { .. }
        ));
    }

    #[test]
    fn test_diff_snapshot_unknown_flag() {
        let result = parse_command(&args("diff snapshot --invalid"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::InvalidValue { .. }
        ));
    }

    #[test]
    fn test_diff_url_missing_urls() {
        let result = parse_command(&args("diff url"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_diff_url_missing_second_url() {
        let result = parse_command(&args("diff url https://a.com"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    #[test]
    fn test_diff_snapshot_depth_invalid_value() {
        let result = parse_command(&args("diff snapshot --depth abc"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::InvalidValue { .. }
        ));
    }

    #[test]
    fn test_diff_screenshot_threshold_invalid_value() {
        let result = parse_command(
            &args("diff screenshot --baseline b.png --threshold abc"),
            &default_flags(),
        );
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::InvalidValue { .. }
        ));
    }

    #[test]
    fn test_diff_screenshot_threshold_out_of_range() {
        let result = parse_command(
            &args("diff screenshot --baseline b.png --threshold 1.5"),
            &default_flags(),
        );
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::InvalidValue { .. }
        ));
    }

    #[test]
    fn test_diff_screenshot_threshold_negative() {
        let result = parse_command(
            &args("diff screenshot --baseline b.png --threshold -0.5"),
            &default_flags(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_diff_url_with_selector() {
        let cmd = parse_command(
            &args("diff url https://a.com https://b.com --selector #main"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "diff_url");
        assert_eq!(cmd["selector"], "#main");
    }

    #[test]
    fn test_diff_url_with_compact_depth() {
        let cmd = parse_command(
            &args("diff url https://a.com https://b.com --compact --depth 3"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "diff_url");
        assert_eq!(cmd["compact"], true);
        assert_eq!(cmd["maxDepth"], 3);
    }

    #[test]
    fn test_diff_url_with_short_snapshot_flags() {
        let cmd = parse_command(
            &args("diff url https://a.com https://b.com -s .content -c -d 2"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "diff_url");
        assert_eq!(cmd["selector"], ".content");
        assert_eq!(cmd["compact"], true);
        assert_eq!(cmd["maxDepth"], 2);
    }

    #[test]
    fn test_diff_url_depth_invalid_value() {
        let result = parse_command(
            &args("diff url https://a.com https://b.com --depth abc"),
            &default_flags(),
        );
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::InvalidValue { .. }
        ));
    }

    #[test]
    fn test_diff_snapshot_depth_negative_value() {
        let result = parse_command(&args("diff snapshot --depth -1"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::InvalidValue { .. }
        ));
    }

    #[test]
    fn test_diff_url_depth_negative_value() {
        let result = parse_command(
            &args("diff url https://a.com https://b.com --depth -1"),
            &default_flags(),
        );
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::InvalidValue { .. }
        ));
    }

    #[test]
    fn test_diff_url_selector_missing_value() {
        let result = parse_command(
            &args("diff url https://a.com https://b.com --selector"),
            &default_flags(),
        );
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    // === Scroll Tests ===

    #[test]
    fn test_scroll_defaults() {
        let cmd = parse_command(&args("scroll"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "scroll");
        assert_eq!(cmd["direction"], "down");
        assert_eq!(cmd["amount"], 300);
        assert!(cmd.get("selector").is_none());
    }

    #[test]
    fn test_scroll_direction_and_amount() {
        let cmd = parse_command(&args("scroll up 200"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "scroll");
        assert_eq!(cmd["direction"], "up");
        assert_eq!(cmd["amount"], 200);
    }

    #[test]
    fn test_scroll_with_selector() {
        let cmd = parse_command(
            &args("scroll down 500 --selector div.scroll-container"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(cmd["action"], "scroll");
        assert_eq!(cmd["direction"], "down");
        assert_eq!(cmd["amount"], 500);
        assert_eq!(cmd["selector"], "div.scroll-container");
    }

    #[test]
    fn test_scroll_with_selector_short_flag() {
        let cmd = parse_command(&args("scroll left 100 -s .sidebar"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "scroll");
        assert_eq!(cmd["direction"], "left");
        assert_eq!(cmd["amount"], 100);
        assert_eq!(cmd["selector"], ".sidebar");
    }

    #[test]
    fn test_scroll_selector_before_positional() {
        let cmd =
            parse_command(&args("scroll --selector .panel down 400"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "scroll");
        assert_eq!(cmd["direction"], "down");
        assert_eq!(cmd["amount"], 400);
        assert_eq!(cmd["selector"], ".panel");
    }

    #[test]
    fn test_scroll_selector_only() {
        let cmd = parse_command(&args("scroll --selector .content"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "scroll");
        assert_eq!(cmd["direction"], "down");
        assert_eq!(cmd["amount"], 300);
        assert_eq!(cmd["selector"], ".content");
    }

    #[test]
    fn test_scroll_selector_missing_value() {
        let result = parse_command(&args("scroll down 500 --selector"), &default_flags());
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ParseError::MissingArguments { .. }
        ));
    }

    // === Inspect / CDP URL ===

    #[test]
    fn test_inspect() {
        let cmd = parse_command(&args("inspect"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "inspect");
    }

    #[test]
    fn test_get_cdp_url() {
        let cmd = parse_command(&args("get cdp-url"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "cdp_url");
    }

    #[test]
    fn test_runtime_handoff_commands() {
        let prepare = parse_command(&args("handoff prepare"), &default_flags()).unwrap();
        assert_eq!(prepare["action"], "runtime_handoff_prepare");

        let resume = parse_command(
            &args("handoff resume --source-session work"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(resume["action"], "runtime_handoff_resume");
        assert_eq!(resume["sourceSession"], "work");

        let retry_resume = parse_command(
            &args("handoff resume --source-session orphan-prior --logical-browser-id session:work"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(retry_resume["logicalBrowserId"], "session:work");

        let finalize = parse_command(&args("handoff finalize"), &default_flags()).unwrap();
        assert_eq!(finalize["action"], "runtime_handoff_finalize");

        let abort = parse_command(&args("handoff abort"), &default_flags()).unwrap();
        assert_eq!(abort["action"], "runtime_handoff_abort");

        let rollback = parse_command(
            &args("handoff rollback --source-session work"),
            &default_flags(),
        )
        .unwrap();
        assert_eq!(rollback["action"], "runtime_handoff_rollback");
        assert_eq!(rollback["sourceSession"], "work");

        assert!(parse_command(&args("handoff"), &default_flags()).is_err());
        assert!(parse_command(&args("handoff resume"), &default_flags()).is_err());
        assert!(parse_command(
            &args("handoff resume --source-session ../escape"),
            &default_flags()
        )
        .is_err());
        assert!(parse_command(
            &args("handoff resume --source-session work --logical-browser-id ../escape"),
            &default_flags()
        )
        .is_err());
        assert!(parse_command(&args("handoff unknown"), &default_flags()).is_err());
    }

    // === Batch Tests ===

    #[test]
    fn test_batch_default() {
        let cmd = parse_command(&args("batch"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "batch");
        assert_eq!(cmd["bail"], false);
    }

    #[test]
    fn test_batch_with_bail() {
        let cmd = parse_command(&args("batch --bail"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "batch");
        assert_eq!(cmd["bail"], true);
    }

    #[test]
    fn test_batch_with_dependent_daemon_execution() {
        let cmd = parse_command(&args("batch --dependent --bail"), &default_flags()).unwrap();
        assert_eq!(cmd["action"], "batch");
        assert_eq!(cmd["dependent"], true);
        assert_eq!(cmd["bail"], true);
    }

    #[test]
    fn test_batch_with_args() {
        let cmd_args = vec![
            "batch".to_string(),
            "open https://example.com".to_string(),
            "screenshot".to_string(),
        ];
        let cmd = parse_command(&cmd_args, &default_flags()).unwrap();
        assert_eq!(cmd["action"], "batch");
        assert_eq!(cmd["bail"], false);
        let commands = cmd["commands"].as_array().unwrap();
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0], "open https://example.com");
        assert_eq!(commands[1], "screenshot");
    }

    #[test]
    fn test_batch_with_args_and_bail() {
        let cmd_args = vec![
            "batch".to_string(),
            "--bail".to_string(),
            "open https://example.com".to_string(),
            "screenshot".to_string(),
        ];
        let cmd = parse_command(&cmd_args, &default_flags()).unwrap();
        assert_eq!(cmd["action"], "batch");
        assert_eq!(cmd["bail"], true);
        let commands = cmd["commands"].as_array().unwrap();
        assert_eq!(commands.len(), 2);
    }

    #[test]
    fn test_batch_no_args_no_commands_field() {
        let cmd = parse_command(&args("batch"), &default_flags()).unwrap();
        assert!(cmd.get("commands").is_none());
    }
}
