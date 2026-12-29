use std::sync::OnceLock;

use crate::color;
use crate::connection::Response;

static BOUNDARY_NONCE: OnceLock<String> = OnceLock::new();

/// Per-process nonce for content boundary markers. Uses a CSPRNG (getrandom) so
/// that untrusted page content cannot predict or spoof the boundary delimiter.
/// Process ID or timestamps would be insufficient since pages can read those.
fn get_boundary_nonce() -> &'static str {
    BOUNDARY_NONCE.get_or_init(|| {
        let mut buf = [0u8; 16];
        getrandom::getrandom(&mut buf).expect("failed to generate random nonce");
        buf.iter().map(|b| format!("{:02x}", b)).collect()
    })
}

#[derive(Default)]
pub struct OutputOptions {
    pub json: bool,
    pub content_boundaries: bool,
    pub max_output: Option<usize>,
}

impl OutputOptions {
    pub fn from_flags(flags: &crate::flags::Flags) -> Self {
        Self {
            json: flags.json,
            content_boundaries: flags.content_boundaries,
            max_output: flags.max_output,
        }
    }
}

fn truncate_if_needed(content: &str, max: Option<usize>) -> String {
    let Some(limit) = max else {
        return content.to_string();
    };
    // Fast path: byte length is a lower bound on char count, so if the
    // byte length is within the limit the char count must be too.
    if content.len() <= limit {
        return content.to_string();
    }
    // Find the byte offset of the limit-th character.
    match content.char_indices().nth(limit).map(|(i, _)| i) {
        Some(byte_offset) => {
            let total_chars = content.chars().count();
            format!(
                "{}\n[truncated: showing {} of {} chars. Use --max-output to adjust]",
                &content[..byte_offset],
                limit,
                total_chars
            )
        }
        // Content has fewer than `limit` chars despite more bytes
        None => content.to_string(),
    }
}

fn print_with_boundaries(content: &str, origin: Option<&str>, opts: &OutputOptions) {
    let content = truncate_if_needed(content, opts.max_output);
    if opts.content_boundaries {
        let origin_str = origin.unwrap_or("unknown");
        let nonce = get_boundary_nonce();
        println!(
            "--- AGENT_BROWSER_PAGE_CONTENT nonce={} origin={} ---",
            nonce, origin_str
        );
        println!("{}", content);
        println!("--- END_AGENT_BROWSER_PAGE_CONTENT nonce={} ---", nonce);
    } else {
        println!("{}", content);
    }
}

/// Render browserless preparation explicitly, including replies from old daemons
/// that predate structured recovery metadata. Never invent a handoff candidate.
fn format_runtime_handoff_prepare_text(
    action: Option<&str>,
    data: &serde_json::Value,
) -> Option<String> {
    if action != Some("runtime_handoff_prepare")
        || data.get("prepared").and_then(|value| value.as_bool()) != Some(false)
        || data.get("browserPresent").and_then(|value| value.as_bool()) != Some(false)
    {
        return None;
    }
    let next_step = crate::connection::runtime_handoff_recovery_command()
        .map(|command| format!("Inspect the preserve-mode recovery plan before retrying:\n{command}"))
        .unwrap_or_else(|| "Automatic runtime replacement is unavailable on this platform; retain the runtime for operator-directed replacement.".to_string());
    Some(format!(
        "No browser is attached to this daemon; no handoff candidate was prepared.\n{next_step}\nRetained profiles and unresolved effect custody are preserved."
    ))
}

fn format_storage_value(value: &serde_json::Value) -> String {
    value
        .as_str()
        .map(ToString::to_string)
        .unwrap_or_else(|| serde_json::to_string(value).unwrap_or_default())
}

fn format_storage_text(data: &serde_json::Value) -> Option<String> {
    if let Some(entries) = data.get("data").and_then(|v| v.as_object()) {
        if entries.is_empty() {
            return Some("No storage entries".to_string());
        }

        let lines = entries
            .iter()
            .map(|(key, value)| format!("{}: {}", key, format_storage_value(value)))
            .collect::<Vec<_>>();
        return Some(lines.join("\n"));
    }

    let key = data.get("key").and_then(|v| v.as_str())?;
    let value = data.get("value")?;
    Some(format!("{}: {}", key, format_storage_value(value)))
}

fn format_stream_status_text(action: Option<&str>, data: &serde_json::Value) -> Option<String> {
    match action {
        Some("stream_disable") => data
            .get("disabled")
            .and_then(|v| v.as_bool())
            .filter(|disabled| *disabled)
            .map(|_| "Streaming disabled".to_string()),
        Some("stream_enable") | Some("stream_status") => {
            let enabled = data.get("enabled").and_then(|v| v.as_bool())?;
            if !enabled {
                return Some("Streaming disabled".to_string());
            }

            let port = data.get("port").and_then(|v| v.as_u64())?;
            let connected = data
                .get("connected")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let screencasting = data
                .get("screencasting")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            Some(format!(
                "Streaming enabled on ws://127.0.0.1:{port}\nConnected: {connected}\nScreencasting: {screencasting}"
            ))
        }
        _ => None,
    }
}

fn format_desktop_capture_text(data: &serde_json::Value) -> Option<String> {
    let context = data.get("context")?.as_object()?;
    let receipt = data.get("frameReceipt")?.as_object()?;
    let browser_id = context.get("browserId")?.as_str()?;
    let context_id = context.get("contextId")?.as_str()?;
    let frame_id = receipt.get("frameId")?.as_str()?;
    let width = receipt.get("width")?.as_u64()?;
    let height = receipt.get("height")?.as_u64()?;
    let byte_length = receipt.get("byteLength")?.as_u64()?;
    let sha256 = receipt.get("sha256").and_then(|value| value.as_str());
    let freshness = receipt
        .get("freshness")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let retention = receipt
        .get("retention")
        .and_then(|value| value.as_str())
        .unwrap_or("ephemeral");
    let persisted = receipt
        .get("persisted")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);

    let mut lines = vec![
        "Desktop frame captured".to_string(),
        format!("Browser: {browser_id}"),
        format!("Context: {context_id}"),
        format!("Frame: {frame_id}"),
        format!("Dimensions: {width}x{height} desktop physical pixels"),
        format!("Bytes: {byte_length}"),
    ];
    if let Some(sha256) = sha256 {
        lines.push(format!("SHA-256: {sha256}"));
    }
    lines.push(format!("Freshness: {freshness}"));
    lines.push(format!("Retention: {retention} (persisted: {persisted})"));
    lines.push("Use --json to receive the response-only imageBase64 payload.".to_string());
    Some(lines.join("\n"))
}

fn format_desktop_locate_text(data: &serde_json::Value) -> Option<String> {
    let context = data.get("context")?.as_object()?;
    let receipt = data.get("frameReceipt")?.as_object()?;
    let observation = data.get("observation")?.as_object()?;
    let context_id = context.get("contextId")?.as_str()?;
    let geometry_epoch = context.get("geometryEpoch")?.as_str()?;
    let frame_id = receipt.get("frameId")?.as_str()?;
    let locator_id = observation.get("locatorId")?.as_str()?;
    let profile_version = observation.get("profileVersion")?.as_str()?;
    let status = observation.get("status")?.as_str()?;
    let candidate_count = observation.get("candidates")?.as_array()?.len();
    let selected_candidate_id = observation
        .get("selectedCandidateId")
        .and_then(|value| value.as_str())
        .unwrap_or("none");
    let status_label = match status {
        "matched" => "matched",
        "not_found" => "found no match",
        "ambiguous" => "was ambiguous",
        _ => status,
    };

    Some(
        [
            format!("Desktop locator {status_label}"),
            format!("Context: {context_id}"),
            format!("Frame: {frame_id}"),
            format!("Geometry epoch: {geometry_epoch}"),
            format!("Locator: {locator_id} (profile version: {profile_version})"),
            format!("Status: {status}"),
            format!("Selected candidate: {selected_candidate_id}"),
            format!("Candidates: {candidate_count}"),
            "Use --json to receive structured candidates and any requested visualizationBase64 payload."
                .to_string(),
        ]
        .join("\n"),
    )
}

fn format_desktop_evidence_observe_text(data: &serde_json::Value) -> Option<String> {
    let surface = data.get("evidenceSurface")?.as_str()?;
    let episode = data.get("episode")?.as_object()?;
    let outcome = episode.get("outcome")?.as_str()?;
    let mut lines = vec![
        format!("Desktop evidence episode {outcome}"),
        format!("Evidence surface: {surface}"),
    ];
    if let Some(receipt) = episode.get("receipt").and_then(|value| value.as_object()) {
        if let Some(episode_id) = receipt.get("episodeId").and_then(|value| value.as_str()) {
            lines.push(format!("Episode: {episode_id}"));
        }
        if let Some(capture_receipt_id) = receipt
            .get("captureReceiptId")
            .and_then(|value| value.as_str())
        {
            lines.push(format!("Capture receipt: {capture_receipt_id}"));
        }
        if let Some(release_receipt_id) = receipt
            .get("slotReleaseReceiptId")
            .and_then(|value| value.as_str())
        {
            lines.push(format!("Slot release: {release_receipt_id}"));
        }
        if let Some(cleanup_receipt_id) = receipt
            .get("cleanupReceiptId")
            .and_then(|value| value.as_str())
        {
            lines.push(format!("Cleanup: {cleanup_receipt_id}"));
        }
    }
    lines.push(
        "Use --json for typed episode receipts and any explicitly requested response-only frame."
            .to_string(),
    );
    Some(lines.join("\n"))
}

fn format_desktop_prompt_observe_text(data: &serde_json::Value) -> Option<String> {
    let observation = data.get("promptObservation")?.as_object()?;
    let status = observation.get("detectionStatus")?.as_str()?;
    let page_visibility = match observation.get("pageVisibility")?.as_str()? {
        value @ ("absent" | "present") => value,
        _ => return None,
    };
    let classification = observation.get("classification")?.as_str()?;
    let handling_outcome = observation.get("handlingOutcome")?.as_str()?;
    let selected_candidate_id = observation
        .get("selectedCandidateId")
        .and_then(|value| value.as_str())
        .unwrap_or("none");
    let blindness_receipt = observation.get("blindnessReceipt")?.as_object()?;
    let proof_class = blindness_receipt.get("proofClass")?.as_str()?;
    let claim = blindness_receipt.get("claim")?.as_str()?;
    let correspondence_state = blindness_receipt.get("correspondenceState")?.as_str()?;
    let desktop_matches = blindness_receipt.get("desktopPromptMatchCount")?.as_u64()?;
    let page_matches = blindness_receipt
        .get("pageScreenshotPromptMatchCount")?
        .as_u64()?;
    let dom_matches = blindness_receipt.get("domPromptMatchCount")?.as_u64()?;

    let mut lines = vec![
        format!("Desktop prompt observation {status}"),
        format!("Detection status: {status}"),
        format!("Page visibility: {page_visibility}"),
        format!("Classification: {classification}"),
        format!("Handling outcome: {handling_outcome}"),
        format!("Selected candidate: {selected_candidate_id}"),
        format!("Proof class: {proof_class}"),
        format!("Claim: {claim}"),
        format!("Correspondence: {correspondence_state}"),
        format!(
            "Evidence matches: desktop={desktop_matches}, page={page_matches}, DOM={dom_matches}"
        ),
    ];

    if let Some(intervention) = observation
        .get("operatorIntervention")
        .and_then(|value| value.as_object())
    {
        if let Some(state) = intervention.get("state").and_then(|value| value.as_str()) {
            lines.push(format!("Operator intervention: {state}"));
        }
        if let Some(reason_code) = intervention
            .get("reasonCode")
            .and_then(|value| value.as_str())
        {
            lines.push(format!("Reason: {reason_code}"));
        }
    }

    lines.push(
        "Use --json for structured synthetic fixture receipts and any requested response-only visualization."
            .to_string(),
    );
    Some(lines.join("\n"))
}

fn format_desktop_interact_text(data: &serde_json::Value) -> Option<String> {
    let receipt = data.get("interactionReceipt")?.as_object()?;
    let transaction_id = receipt.get("transactionId")?.as_str()?;
    let recipe_id = receipt.get("recipeId")?.as_str()?;
    let is_foundation_stress = recipe_id == "p110-foundation-stress-v1";
    let effect_state = safe_receipt_axis(
        receipt,
        "effectState",
        &[
            "verified_success",
            "no_effect",
            "effect_uncertain",
            "cancelled_after_effect",
        ],
    )?;
    let verification_state = receipt
        .get("verificationState")
        .and_then(|value| value.as_str())
        .map(|value| safe_axis_value(value, &["passed", "unchanged", "not_verified"]))
        .unwrap_or("not_run");
    let replay_state = receipt
        .get("replayState")
        .and_then(|value| value.as_str())
        .map(|value| safe_axis_value(value, &["first_execution", "replayed_terminal"]));
    let cleanup_state = receipt
        .get("cleanupState")
        .and_then(|value| value.as_str())
        .map(|value| safe_axis_value(value, &["not_needed", "released", "release_failed"]));
    let entry_gate = receipt
        .get("entryGate")
        .and_then(|value| value.as_str())
        .map(|value| {
            let allowed: &[&str] = if is_foundation_stress {
                &["closed_live_evidence_required"]
            } else {
                &["closed_source_failure", "closed_live_evidence_required"]
            };
            safe_axis_value(value, allowed)
        });
    let stop_reason = receipt
        .get("stopReason")
        .and_then(|value| value.as_str())
        .unwrap_or("none");
    let event_count = receipt
        .get("acknowledgementIds")
        .and_then(|value| value.as_array())
        .map(|value| value.len() as u64)
        .unwrap_or(0);
    let controller_epoch = receipt
        .get("controllerEpoch")
        .and_then(|value| value.as_u64())
        .map(|value| value.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let operation_identity = receipt
        .get("operationId")
        .or_else(|| receipt.get("operationIdDigest"))
        .and_then(|value| value.as_str())
        .map(|_| "recorded");
    let effect_key_count = receipt
        .get("effectKeyCount")
        .and_then(|value| value.as_u64());
    let prompt_disposition = receipt
        .get("promptDisposition")
        .and_then(|value| value.as_object());
    let handoff = receipt
        .get("humanHandoff")
        .and_then(|value| value.as_object())
        .and_then(|handoff| {
            let state = safe_axis_value(handoff.get("state")?.as_str()?, &["ready"]);
            let id = handoff.get("handoffId").and_then(|value| value.as_str());
            Some(match id {
                Some(id) => format!("Handoff: {state} ({id})"),
                None => format!("Handoff: {state}"),
            })
        });

    let mut lines = vec![
        "Desktop interaction receipt".to_string(),
        format!("Transaction: {transaction_id}"),
        format!("Recipe: {recipe_id}"),
        format!("Controller epoch: {controller_epoch}"),
        format!("Acknowledged events: {event_count}"),
        format!("Effect state: {effect_state}"),
        format!("Verification: {verification_state}"),
    ];
    if !is_foundation_stress {
        lines.push(format!("Stop reason: {stop_reason}"));
    }
    if let Some(operation_identity) = operation_identity {
        lines.push(format!("Operation identity: {operation_identity}"));
    }
    if let Some(effect_key_count) = effect_key_count {
        lines.push(format!("Effect keys: {effect_key_count}"));
    }
    if let Some(replay_state) = replay_state {
        lines.push(format!("Replay: {replay_state}"));
    }
    if let Some(cleanup_state) = cleanup_state {
        lines.push(format!("Cleanup: {cleanup_state}"));
    }
    if let Some(entry_gate) = entry_gate {
        lines.push(format!("Live entry gate: {entry_gate}"));
    }
    if let Some(prompt_disposition) = prompt_disposition {
        if let Some(state) = prompt_disposition
            .get("state")
            .and_then(|value| value.as_str())
        {
            let state = safe_axis_value(
                state,
                &["actionable_observation", "operator_intervention_required"],
            );
            lines.push(format!("Prompt disposition: {state}"));
        }
        if let Some(reason) = prompt_disposition
            .get("reasonCode")
            .and_then(|value| value.as_str())
        {
            let reason = safe_axis_value(
                reason,
                &[
                    "synthetic_prompt_actionable",
                    "synthetic_prompt_requires_operator_review",
                ],
            );
            lines.push(format!("Prompt reason: {reason}"));
        }
    }
    if let Some(handoff) = handoff {
        lines.push(handoff);
    }
    if is_foundation_stress {
        lines.push("This per-operation receipt cannot open planning. Only the separate aggregate source-acceptance record can open planning-only status.".to_string());
    }
    lines.push("Use --json for the structured redacted receipt. Frame pixels, plaintext input, full motion paths, operation identifiers or digests, hashes, provider URLs, and route URLs are never printed in text mode.".to_string());
    Some(lines.join("\n"))
}

fn safe_axis_value<'a>(value: &'a str, allowed: &[&str]) -> &'a str {
    if allowed.contains(&value) {
        value
    } else {
        "unrecognized"
    }
}

fn safe_receipt_axis<'a>(
    receipt: &'a serde_json::Map<String, serde_json::Value>,
    field: &str,
    allowed: &[&str],
) -> Option<&'a str> {
    receipt
        .get(field)
        .and_then(|value| value.as_str())
        .map(|value| safe_axis_value(value, allowed))
}

fn format_service_events_text(data: &serde_json::Value) -> Option<String> {
    let events = data.get("events").and_then(|value| value.as_array())?;
    if events.is_empty() {
        return Some("No service events".to_string());
    }

    let lines = events
        .iter()
        .map(|event| {
            let timestamp = event
                .get("timestamp")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown-time");
            let kind = event
                .get("kind")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown");
            let message = event
                .get("message")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let browser = event
                .get("browserId")
                .and_then(|value| value.as_str())
                .map(|id| format!(" browser={id}"))
                .unwrap_or_default();
            let profile = event
                .get("profileId")
                .and_then(|value| value.as_str())
                .map(|id| format!(" profile={id}"))
                .unwrap_or_default();
            let session = event
                .get("sessionId")
                .and_then(|value| value.as_str())
                .map(|id| format!(" session={id}"))
                .unwrap_or_default();
            let service = event
                .get("serviceName")
                .and_then(|value| value.as_str())
                .map(|name| format!(" service={name}"))
                .unwrap_or_default();
            let agent = event
                .get("agentName")
                .and_then(|value| value.as_str())
                .map(|name| format!(" agent={name}"))
                .unwrap_or_default();
            let task = event
                .get("taskName")
                .and_then(|value| value.as_str())
                .map(|name| format!(" task={name}"))
                .unwrap_or_default();
            format!("{timestamp} {kind}{browser}{profile}{session}{service}{agent}{task} {message}")
        })
        .collect::<Vec<_>>();
    Some(lines.join("\n"))
}

fn format_service_incidents_text(data: &serde_json::Value) -> Option<String> {
    if let Some(summary) = data.get("summary") {
        return format_service_incident_summary_text(summary);
    }
    if let Some(incident) = data.get("incident") {
        let timestamp = incident
            .get("latestTimestamp")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown-time");
        let state = incident
            .get("state")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        let kind = incident
            .get("latestKind")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        let severity = incident
            .get("severity")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        let escalation = incident
            .get("escalation")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        let id = incident
            .get("id")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown-id");
        let browser = incident
            .get("browserId")
            .and_then(|value| value.as_str())
            .map(|value| format!("browser={value}\n"))
            .unwrap_or_default();
        let monitor = incident
            .get("monitorId")
            .and_then(|value| value.as_str())
            .map(|value| format!("monitor={value}\n"))
            .unwrap_or_default();
        let monitor_result = incident
            .get("monitorResult")
            .and_then(|value| value.as_str())
            .map(|value| format!("monitor_result={value}\n"))
            .unwrap_or_default();
        let message = incident
            .get("latestMessage")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let recommended_action = incident
            .get("recommendedAction")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let events = data
            .get("events")
            .and_then(|value| value.as_array())
            .map(|value| value.len())
            .unwrap_or(0);
        let jobs = data
            .get("jobs")
            .and_then(|value| value.as_array())
            .map(|value| value.len())
            .unwrap_or(0);
        let acknowledged_by = incident
            .get("acknowledgedBy")
            .and_then(|value| value.as_str())
            .unwrap_or("none");
        let acknowledged_at = incident
            .get("acknowledgedAt")
            .and_then(|value| value.as_str())
            .unwrap_or("never");
        let resolved_by = incident
            .get("resolvedBy")
            .and_then(|value| value.as_str())
            .unwrap_or("none");
        let resolved_at = incident
            .get("resolvedAt")
            .and_then(|value| value.as_str())
            .unwrap_or("never");
        return Some(format!(
            "{timestamp} {state} severity={severity} escalation={escalation} kind={kind} id={id}\n{browser}{monitor}{monitor_result}message={message}\nrecommended_action={recommended_action}\nacknowledged_by={acknowledged_by} acknowledged_at={acknowledged_at}\nresolved_by={resolved_by} resolved_at={resolved_at}\nrelated_events={events} related_jobs={jobs}"
        ));
    }
    let incidents = data.get("incidents").and_then(|value| value.as_array())?;
    if incidents.is_empty() {
        return Some("No service incidents".to_string());
    }

    let lines = incidents
        .iter()
        .map(|incident| {
            let timestamp = incident
                .get("latestTimestamp")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown-time");
            let state = incident
                .get("state")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown");
            let kind = incident
                .get("latestKind")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown");
            let severity = incident
                .get("severity")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown");
            let escalation = incident
                .get("escalation")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown");
            let id = incident
                .get("id")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown-id");
            let browser = incident
                .get("browserId")
                .and_then(|value| value.as_str())
                .map(|value| format!(" browser={value}"))
                .unwrap_or_default();
            let monitor = incident
                .get("monitorId")
                .and_then(|value| value.as_str())
                .map(|value| format!(" monitor={value}"))
                .unwrap_or_default();
            let message = incident
                .get("latestMessage")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            format!(
                "{timestamp} {state} severity={severity} escalation={escalation} kind={kind} id={id}{browser}{monitor} {message}"
            )
        })
        .collect::<Vec<_>>();
    Some(lines.join("\n"))
}

fn format_service_incident_summary_text(summary: &serde_json::Value) -> Option<String> {
    let groups = summary.get("groups").and_then(|value| value.as_array())?;
    if groups.is_empty() {
        return Some("No service incidents".to_string());
    }

    let mut lines = vec![format!("Incident groups: {}", groups.len())];
    lines.extend(groups.iter().map(|group| {
        let escalation = group
            .get("escalation")
            .and_then(|value| value.as_str())
            .unwrap_or("none");
        let severity = group
            .get("severity")
            .and_then(|value| value.as_str())
            .unwrap_or("info");
        let state = group
            .get("state")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        let count = group
            .get("count")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        let latest = group
            .get("latestTimestamp")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown-time");
        let action = group
            .get("recommendedAction")
            .and_then(|value| value.as_str())
            .unwrap_or("Inspect incident details.");
        let ids = group
            .get("incidentIds")
            .and_then(|value| value.as_array())
            .map(|values| {
                values
                    .iter()
                    .filter_map(|value| value.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "none".to_string());
        let monitors = group
            .get("monitorIds")
            .and_then(|value| value.as_array())
            .map(|values| {
                values
                    .iter()
                    .filter_map(|value| value.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "none".to_string());
        let browsers = group
            .get("browserIds")
            .and_then(|value| value.as_array())
            .map(|values| {
                values
                    .iter()
                    .filter_map(|value| value.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "none".to_string());
        let reset_commands = group
            .get("monitorResetCommands")
            .and_then(|value| value.as_array())
            .map(|values| {
                values
                    .iter()
                    .filter_map(|value| value.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .filter(|value| !value.is_empty())
            .map(|value| format!(" reset={value}"))
            .unwrap_or_default();
        let apply_command = group
            .get("remedyApplyCommand")
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())
            .map(|value| format!("\n  apply={value}"))
            .unwrap_or_default();
        format!(
            "{severity} escalation={escalation} state={state} count={count} latest={latest} incidents={ids} browsers={browsers} monitors={monitors}{reset_commands}\n  next={action}{apply_command}"
        )
    }));
    Some(lines.join("\n"))
}

fn format_service_incident_activity_text(data: &serde_json::Value) -> Option<String> {
    let activity = data.get("activity").and_then(|value| value.as_array())?;
    if activity.is_empty() {
        return Some("No service incident activity".to_string());
    }

    let lines = activity
        .iter()
        .map(|item| {
            let timestamp = item
                .get("timestamp")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown-time");
            let kind = item
                .get("kind")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown");
            let source = item
                .get("source")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown");
            let id = item
                .get("id")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown-id");
            let message = item
                .get("message")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let browser = item
                .get("browserId")
                .and_then(|value| value.as_str())
                .map(|value| format!(" browser={value}"))
                .unwrap_or_default();
            let profile = item
                .get("profileId")
                .and_then(|value| value.as_str())
                .map(|value| format!(" profile={value}"))
                .unwrap_or_default();
            let session = item
                .get("sessionId")
                .and_then(|value| value.as_str())
                .map(|value| format!(" session={value}"))
                .unwrap_or_default();
            let service = item
                .get("serviceName")
                .and_then(|value| value.as_str())
                .map(|value| format!(" service={value}"))
                .unwrap_or_default();
            let agent = item
                .get("agentName")
                .and_then(|value| value.as_str())
                .map(|value| format!(" agent={value}"))
                .unwrap_or_default();
            let task = item
                .get("taskName")
                .and_then(|value| value.as_str())
                .map(|value| format!(" task={value}"))
                .unwrap_or_default();
            format!(
                "{timestamp} {kind} source={source} id={id}{browser}{profile}{session}{service}{agent}{task} {message}"
            )
        })
        .collect::<Vec<_>>();
    Some(lines.join("\n"))
}

fn format_service_trace_text(data: &serde_json::Value) -> Option<String> {
    let counts = data.get("counts")?;
    let events = counts
        .get("events")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let jobs = counts
        .get("jobs")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let incidents = counts
        .get("incidents")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let activity = counts
        .get("activity")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let mut lines = vec![format!(
        "Trace: events={events} jobs={jobs} incidents={incidents} activity={activity}"
    )];
    if let Some(summary) = data.get("summary") {
        if let Some(context_count) = summary.get("contextCount").and_then(|value| value.as_u64()) {
            let naming_warnings = summary
                .get("namingWarningCount")
                .and_then(|value| value.as_u64())
                .unwrap_or(0);
            lines.push(format!(
                "Summary: contexts={context_count} namingWarnings={naming_warnings}"
            ));
        }
        if let Some(contexts) = summary.get("contexts").and_then(|value| value.as_array()) {
            for context in contexts.iter().take(3) {
                let service = context
                    .get("serviceName")
                    .and_then(|value| value.as_str())
                    .map(|value| format!(" service={value}"))
                    .unwrap_or_default();
                let agent = context
                    .get("agentName")
                    .and_then(|value| value.as_str())
                    .map(|value| format!(" agent={value}"))
                    .unwrap_or_default();
                let task = context
                    .get("taskName")
                    .and_then(|value| value.as_str())
                    .map(|value| format!(" task={value}"))
                    .unwrap_or_default();
                let browser = context
                    .get("browserId")
                    .and_then(|value| value.as_str())
                    .map(|value| format!(" browser={value}"))
                    .unwrap_or_default();
                let profile = context
                    .get("profileId")
                    .and_then(|value| value.as_str())
                    .map(|value| format!(" profile={value}"))
                    .unwrap_or_default();
                let session = context
                    .get("sessionId")
                    .and_then(|value| value.as_str())
                    .map(|value| format!(" session={value}"))
                    .unwrap_or_default();
                let targets = value_string_list(context, "targetServiceIds");
                let target_text = if targets == "none" {
                    String::new()
                } else {
                    format!(" targets={targets}")
                };
                let control_modes = value_string_list(context, "controlPlaneModes");
                let control_text = if control_modes == "none" {
                    String::new()
                } else {
                    format!(" control={control_modes}")
                };
                let display_allocations = value_string_list(context, "displayAllocations");
                let unrecorded_display_jobs = context
                    .get("unrecordedDisplayAllocationJobCount")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0);
                let display_text = if display_allocations == "none" && unrecorded_display_jobs == 0
                {
                    String::new()
                } else if unrecorded_display_jobs == 0 {
                    format!(" display={display_allocations}")
                } else {
                    format!(" display={display_allocations} displayUnrecordedJobs={unrecorded_display_jobs}")
                };
                let lifecycle_only_jobs = context
                    .get("lifecycleOnlyJobCount")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0);
                let lifecycle_text = if lifecycle_only_jobs == 0 {
                    String::new()
                } else {
                    format!(" lifecycleOnlyJobs={lifecycle_only_jobs}")
                };
                let events = context
                    .get("eventCount")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0);
                let jobs = context
                    .get("jobCount")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0);
                let incidents = context
                    .get("incidentCount")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0);
                let activity = context
                    .get("activityCount")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0);
                let warning = context
                    .get("namingWarnings")
                    .and_then(|value| value.as_array())
                    .filter(|warnings| !warnings.is_empty())
                    .map(|warnings| {
                        let joined = warnings
                            .iter()
                            .filter_map(|warning| warning.as_str())
                            .collect::<Vec<_>>()
                            .join(",");
                        format!(" namingWarnings={joined}")
                    })
                    .unwrap_or_default();
                let attention = context
                    .get("attention")
                    .filter(|attention| {
                        attention
                            .get("required")
                            .and_then(|value| value.as_bool())
                            .unwrap_or(false)
                    })
                    .and_then(|attention| {
                        attention
                            .get("reason")
                            .and_then(|value| value.as_str())
                            .map(|reason| format!(" attention={reason}"))
                    })
                    .unwrap_or_default();
                lines.push(format!(
                    "  context{service}{agent}{task}{browser}{profile}{session}{target_text}{control_text}{display_text}{lifecycle_text}{warning}{attention} events={events} jobs={jobs} incidents={incidents} activity={activity}"
                ));
            }
        }
    }
    if let Some(binding_text) = format_service_trace_browser_capability_launch_text(data) {
        lines.push(binding_text);
    }
    if let Some(display_text) = format_service_trace_display_allocation_text(data) {
        lines.push(display_text);
    }
    if let Some(wait_text) = format_service_trace_profile_lease_wait_text(data) {
        lines.push(wait_text);
    }
    if let Some(activity_text) = format_service_incident_activity_text(data) {
        if activity > 0 {
            lines.push(activity_text);
        }
    }
    Some(lines.join("\n"))
}

fn format_service_trace_display_allocation_text(data: &serde_json::Value) -> Option<String> {
    let display_allocations = data
        .get("summary")
        .and_then(|summary| summary.get("displayAllocations"))?;
    let allocations = display_allocations
        .get("allocations")
        .and_then(|value| value.as_array())
        .filter(|allocations| !allocations.is_empty())?;
    let recorded_count = display_allocations
        .get("recordedCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(allocations.len() as u64);
    let unrecorded_count = display_allocations
        .get("unrecordedCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let mut lines = vec![format!(
        "Display allocations: recorded={recorded_count} unrecorded={unrecorded_count}"
    )];
    lines.extend(allocations.iter().map(|allocation| {
        let display = allocation
            .get("displayIsolation")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        let count = allocation
            .get("count")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        let jobs = value_string_list(allocation, "jobIds");
        format!("  display={display} count={count} jobs={jobs}")
    }));
    Some(lines.join("\n"))
}

fn format_service_trace_browser_capability_launch_text(data: &serde_json::Value) -> Option<String> {
    let launches = data
        .get("summary")
        .and_then(|summary| summary.get("browserCapabilityLaunches"))
        .and_then(|summary| summary.get("launches"))
        .and_then(|value| value.as_array())
        .filter(|launches| !launches.is_empty())?;
    let mut lines = vec![format!("Browser capability launches: {}", launches.len())];
    lines.extend(
        launches
            .iter()
            .map(format_service_trace_browser_capability_launch_line),
    );
    Some(lines.join("\n"))
}

fn format_service_trace_browser_capability_launch_line(launch: &serde_json::Value) -> String {
    let source = launch
        .get("source")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let applied = launch
        .get("applied")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let reason = launch
        .get("reason")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let browser_build = launch
        .get("browserBuild")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown-build");
    let session = launch
        .get("sessionId")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown-session");
    let browser = launch
        .get("browserId")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown-browser");
    let profile = launch
        .get("profileId")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown-profile");
    let binding = launch
        .get("bindingId")
        .and_then(|value| value.as_str())
        .map(|value| format!(" binding={value}"))
        .unwrap_or_default();
    let executable = launch
        .get("executableId")
        .and_then(|value| value.as_str())
        .map(|value| format!(" executable={value}"))
        .unwrap_or_default();
    let host = launch
        .get("hostId")
        .and_then(|value| value.as_str())
        .map(|value| format!(" host={value}"))
        .unwrap_or_default();
    format!(
        "  source={source} session={session} browser={browser} profile={profile} build={browser_build} applied={applied} reason={reason}{binding}{host}{executable}"
    )
}

fn format_service_trace_profile_lease_wait_text(data: &serde_json::Value) -> Option<String> {
    if let Some(profile_lease_waits) = data
        .get("summary")
        .and_then(|summary| summary.get("profileLeaseWaits"))
    {
        if let Some(waits) = profile_lease_waits
            .get("waits")
            .and_then(|value| value.as_array())
            .filter(|waits| !waits.is_empty())
        {
            let mut lines = vec![format!("Profile lease waits: {}", waits.len())];
            lines.extend(
                waits
                    .iter()
                    .map(format_service_trace_profile_lease_wait_summary_line),
            );
            return Some(lines.join("\n"));
        }
    }

    let events = data.get("events").and_then(|value| value.as_array())?;
    let mut waits = events
        .iter()
        .filter(|event| {
            event
                .get("kind")
                .and_then(|value| value.as_str())
                .is_some_and(|kind| {
                    kind == "profile_lease_wait_ended" || kind == "profile_lease_wait_started"
                })
        })
        .collect::<Vec<_>>();
    if waits.is_empty() {
        return None;
    }
    waits.sort_by(|left, right| {
        let left_time = left
            .get("timestamp")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let right_time = right
            .get("timestamp")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        left_time.cmp(right_time)
    });

    let mut lines = vec![format!("Profile lease waits: {}", waits.len())];
    lines.extend(
        waits
            .into_iter()
            .map(format_service_trace_profile_lease_wait_line),
    );
    Some(lines.join("\n"))
}

fn format_service_trace_profile_lease_wait_summary_line(wait: &serde_json::Value) -> String {
    let timestamp = wait
        .get("endedAt")
        .and_then(|value| value.as_str())
        .or_else(|| wait.get("startedAt").and_then(|value| value.as_str()))
        .unwrap_or("unknown-time");
    let job = wait
        .get("jobId")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown-job");
    let profile = wait
        .get("profileId")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown-profile");
    let outcome = wait
        .get("outcome")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let waited = wait
        .get("waitedMs")
        .and_then(|value| value.as_u64())
        .map(|value| format!(" waited_ms={value}"))
        .unwrap_or_default();
    let retry = wait
        .get("retryAfterMs")
        .and_then(|value| value.as_u64())
        .map(|value| format!(" retry_after_ms={value}"))
        .unwrap_or_default();
    let conflicts = wait
        .get("conflictSessionIds")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string());
    let service = wait
        .get("serviceName")
        .and_then(|value| value.as_str())
        .map(|value| format!(" service={value}"))
        .unwrap_or_default();
    let agent = wait
        .get("agentName")
        .and_then(|value| value.as_str())
        .map(|value| format!(" agent={value}"))
        .unwrap_or_default();
    let task = wait
        .get("taskName")
        .and_then(|value| value.as_str())
        .map(|value| format!(" task={value}"))
        .unwrap_or_default();
    format!(
        "  {timestamp} profile_lease_wait job={job} profile={profile} outcome={outcome}{waited}{retry} conflicts={conflicts}{service}{agent}{task}"
    )
}

fn format_service_trace_profile_lease_wait_line(event: &serde_json::Value) -> String {
    let timestamp = event
        .get("timestamp")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown-time");
    let kind = event
        .get("kind")
        .and_then(|value| value.as_str())
        .unwrap_or("profile_lease_wait");
    let details = event.get("details").unwrap_or(&serde_json::Value::Null);
    let job = details
        .get("jobId")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown-job");
    let profile = event
        .get("profileId")
        .and_then(|value| value.as_str())
        .or_else(|| details.get("profileId").and_then(|value| value.as_str()))
        .unwrap_or("unknown-profile");
    let outcome = details
        .get("outcome")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let waited = details
        .get("waitedMs")
        .and_then(|value| value.as_u64())
        .map(|value| format!(" waited_ms={value}"))
        .unwrap_or_default();
    let retry = details
        .get("retryAfterMs")
        .and_then(|value| value.as_u64())
        .map(|value| format!(" retry_after_ms={value}"))
        .unwrap_or_default();
    let conflicts = details
        .get("conflictSessionIds")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string());
    let service = event
        .get("serviceName")
        .and_then(|value| value.as_str())
        .map(|value| format!(" service={value}"))
        .unwrap_or_default();
    let agent = event
        .get("agentName")
        .and_then(|value| value.as_str())
        .map(|value| format!(" agent={value}"))
        .unwrap_or_default();
    let task = event
        .get("taskName")
        .and_then(|value| value.as_str())
        .map(|value| format!(" task={value}"))
        .unwrap_or_default();
    format!(
        "  {timestamp} {kind} job={job} profile={profile} outcome={outcome}{waited}{retry} conflicts={conflicts}{service}{agent}{task}"
    )
}

fn format_service_jobs_text(data: &serde_json::Value) -> Option<String> {
    if let Some(job) = data.get("job") {
        return Some(format_service_job_line(job));
    }
    let jobs = data.get("jobs").and_then(|value| value.as_array())?;
    if jobs.is_empty() {
        return Some("No service jobs".to_string());
    }

    let lines = jobs.iter().map(format_service_job_line).collect::<Vec<_>>();
    Some(lines.join("\n"))
}

fn json_string_array(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|joined| !joined.is_empty())
        .unwrap_or_else(|| "none".to_string())
}

fn format_service_access_plan_text(data: &serde_json::Value) -> Option<String> {
    let decision = data.get("decision")?;
    let summary = data
        .get("browserBuildSelectionSummary")
        .or_else(|| data.pointer("/decision/launchPosture/browserBuildSelection"))?;
    let selected_profile_id = data
        .pointer("/selectedProfile/id")
        .and_then(|value| value.as_str())
        .or_else(|| decision.get("profileId").and_then(|value| value.as_str()))
        .unwrap_or("none");
    let mut lines = vec![format!(
        "Access plan: action={} profile={} manual_action={} manual_seeding={}",
        value_str(decision, "recommendedAction", "unknown"),
        selected_profile_id,
        value_bool_label(decision, "manualActionRequired"),
        value_bool_label(decision, "manualSeedingRequired")
    )];
    if let Some(profile_selection) = data.get("profileSelection") {
        lines.push(format!(
            "  profile_selection status={} reason={} effect={} rejected_profile={} compatibility_ids={}",
            value_str(profile_selection, "status", "unknown"),
            value_str(profile_selection, "reason", "none"),
            value_str(profile_selection, "effect", "unknown"),
            value_str(profile_selection, "rejectedProfileId", "none"),
            json_string_array(profile_selection, "compatibilityIds")
        ));
    }
    lines.push(format!(
        "  browser_build={} source={} evidence={} override={} profile_compatibility={} validation={} preference_binding={}",
        value_str(summary, "browserBuild", "unknown"),
        value_str(summary, "source", "unknown"),
        value_str(summary, "evidenceSource", "unknown"),
        value_bool_label(summary, "operatorOverride"),
        value_str(summary, "profileCompatibilityStatus", "unknown"),
        value_str(summary, "validationEvidenceStatus", "unknown"),
        value_str(summary, "selectedPreferenceBindingId", "none")
    ));
    let compact = summary
        .get("compact")
        .and_then(|value| value.as_str())
        .unwrap_or("none");
    lines.push(format!("  browser_build_summary={compact}"));
    if let Some(profile_reuse) = decision.get("profileReuse") {
        lines.push(format!(
            "  profile_reuse action={} browser={} compatible={} leases={} duplicate_pressure={}",
            value_str(profile_reuse, "recommendedAction", "unknown"),
            value_str(profile_reuse, "reusableBrowserId", "none"),
            profile_reuse
                .get("compatibleLiveBrowserCount")
                .and_then(|value| value.as_u64())
                .map(|value| value.to_string())
                .unwrap_or_else(|| "0".to_string()),
            json_string_array(profile_reuse, "activeLeaseSessionIds"),
            value_bool_label(profile_reuse, "duplicatePressure")
        ));
    }
    if let Some(attention) = decision.get("attention") {
        lines.push(format!(
            "  attention required={} owner={} severity={} reason={}",
            value_bool_label(attention, "required"),
            value_str(attention, "owner", "unknown"),
            value_str(attention, "severity", "unknown"),
            value_str(attention, "reason", "unknown")
        ));
    }
    if let Some(monitor_run_due) = decision.get("monitorRunDue") {
        lines.push(format!(
            "  monitor_run_due available={} recommended={} monitors={} targets={}",
            value_bool_label(monitor_run_due, "available"),
            value_bool_label(monitor_run_due, "recommendedBeforeUse"),
            json_string_array(monitor_run_due, "monitorIds"),
            json_string_array(monitor_run_due, "targetServiceIds")
        ));
    }
    if let Some(service_request) = decision.get("serviceRequest") {
        let request = service_request.get("request").unwrap_or(service_request);
        lines.push(format!(
            "  service_request available={} action={} cdp_free={} blocked_manual={}",
            value_bool_label(service_request, "available"),
            value_str(request, "action", "unknown"),
            value_bool_label(service_request, "requiresCdpFree"),
            value_bool_label(service_request, "blockedByManualAction")
        ));
    }
    Some(lines.join("\n"))
}

fn format_service_browser_capability_preflight_text(data: &serde_json::Value) -> Option<String> {
    let launch = data.get("browserCapabilityLaunch")?;
    let request = data.get("request").unwrap_or(data);
    let apply = value_bool_label(data, "wouldApplyExecutable");
    let reason = value_str(launch, "reason", "unknown");
    let build = value_str(launch, "browserBuild", "default");
    let profile = value_str(launch, "profileId", "none");
    let headless = value_bool_label(request, "headless");
    let cdp_free = value_bool_label(request, "cdpFree");
    let mut lines = vec![format!(
        "Browser capability preflight: apply={apply} reason={reason} build={build} profile={profile} headless={headless} cdp_free={cdp_free}"
    )];
    if launch
        .get("applied")
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
    {
        lines.push(format!(
            "  binding={} host={} executable={} capability={} path={}",
            value_str(launch, "bindingId", "unknown"),
            value_str(launch, "hostId", "unknown"),
            value_str(launch, "executableId", "unknown"),
            value_str(launch, "capabilityId", "none"),
            value_str(launch, "executablePath", "none")
        ));
        lines.push(format!(
            "  profile_compatibility={} validation_evidence={}",
            json_string_array(launch, "profileCompatibilityIds"),
            json_string_array(launch, "validationEvidenceIds")
        ));
    }
    Some(lines.join("\n"))
}

fn format_service_browser_capability_preference_guide_text(
    data: &serde_json::Value,
) -> Option<String> {
    let suggestions = data.get("suggestions").and_then(|value| value.as_array())?;
    let counts = data.get("counts").unwrap_or(data);
    let requested = data.get("requested").unwrap_or(data);
    let mut lines = vec![format!(
        "Browser capability preference guide: matches={} executables={} bindings={} copyable={}",
        value_u64(counts, "matchingExecutables", suggestions.len() as u64),
        value_u64(counts, "browserExecutables", 0),
        value_u64(counts, "browserPreferenceBindings", 0),
        value_bool_label(data, "copyable")
    )];
    lines.push(format!(
        "  requested build={} targets={} accounts={} service={} task={}",
        value_str(requested, "browserBuild", "any"),
        json_string_array(requested, "targetServiceIds"),
        json_string_array(requested, "accountIds"),
        value_str(requested, "serviceName", "none"),
        value_str(requested, "taskName", "none")
    ));
    for suggestion in suggestions {
        lines.push(format!(
            "  executable={} build={} host={} capability={} fresh={} source={}",
            value_str(suggestion, "executableId", "unknown"),
            value_str(suggestion, "browserBuild", "unknown"),
            value_str(suggestion, "hostId", "none"),
            value_str(suggestion, "capabilityId", "none"),
            value_display(suggestion, "fresh", "unknown"),
            value_str(suggestion, "source", "unknown")
        ));
        lines.push(format!(
            "    existing_bindings={}",
            json_string_array(suggestion, "existingBindingIds")
        ));
        if let Some(command) = suggestion.get("command").and_then(|value| value.as_str()) {
            if suggestion
                .get("copyable")
                .and_then(|value| value.as_bool())
                .unwrap_or(false)
            {
                lines.push(format!("    command={command}"));
            } else {
                lines.push(format!("    template={command}"));
            }
        }
    }
    if let Some(next) = data
        .get("recommendedNextStep")
        .and_then(|value| value.as_str())
    {
        lines.push(format!("  recommended_next_step={next}"));
    }
    Some(lines.join("\n"))
}

fn format_service_job_line(job: &serde_json::Value) -> String {
    let timestamp = job
        .get("submittedAt")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown-time");
    let state = job
        .get("state")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let action = job
        .get("action")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown-action");
    let id = job
        .get("id")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown-id");
    let error = job
        .get("error")
        .and_then(|value| value.as_str())
        .map(|error| format!(" error={error}"))
        .unwrap_or_default();
    let naming_warnings = job
        .get("namingWarnings")
        .and_then(|value| value.as_array())
        .map(|warnings| {
            warnings
                .iter()
                .filter_map(|warning| warning.as_str())
                .collect::<Vec<_>>()
        })
        .filter(|warnings| !warnings.is_empty())
        .map(|warnings| format!(" namingWarnings={}", warnings.join(",")))
        .unwrap_or_default();
    let control_plane_mode = job
        .get("controlPlaneMode")
        .and_then(|value| value.as_str())
        .map(|mode| format!(" control={mode}"))
        .unwrap_or_default();
    let lifecycle_only = job
        .get("lifecycleOnly")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let lifecycle = if lifecycle_only {
        " lifecycleOnly=yes"
    } else {
        ""
    };
    format!(
        "{timestamp} {state} action={action} id={id}{control_plane_mode}{lifecycle}{naming_warnings}{error}"
    )
}

fn value_str<'a>(value: &'a serde_json::Value, key: &str, fallback: &'a str) -> &'a str {
    value
        .get(key)
        .and_then(|value| value.as_str())
        .unwrap_or(fallback)
}

fn value_display(value: &serde_json::Value, key: &str, fallback: &str) -> String {
    match value.get(key) {
        Some(serde_json::Value::String(value)) => value.clone(),
        Some(serde_json::Value::Bool(value)) => {
            if *value {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        Some(serde_json::Value::Number(value)) => value.to_string(),
        _ => fallback.to_string(),
    }
}

fn value_u64(value: &serde_json::Value, key: &str, fallback: u64) -> u64 {
    value
        .get(key)
        .and_then(|value| value.as_u64())
        .unwrap_or(fallback)
}

fn value_bool_label(value: &serde_json::Value, key: &str) -> &'static str {
    if value
        .get(key)
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
    {
        "yes"
    } else {
        "no"
    }
}

fn value_string_list(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string())
}

fn format_profile_readiness(value: &serde_json::Value) -> String {
    value
        .get("targetReadiness")
        .and_then(|value| value.as_array())
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let target = row.get("targetServiceId")?.as_str()?;
                    let state = value_str(row, "state", "unknown");
                    let action = value_str(row, "recommendedAction", "unknown");
                    let seeding = value_str(row, "seedingMode", "not_required");
                    let cdp = value_bool_label(row, "cdpAttachmentAllowedDuringSeeding");
                    let keyring = value_str(row, "preferredKeyring", "none");
                    Some(format!(
                        "{target}:{state}:{action}:seeding={seeding}:cdp={cdp}:keyring={keyring}"
                    ))
                })
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string())
}

fn sorted_object_values(value: &serde_json::Value, key: &str) -> Vec<serde_json::Value> {
    let mut values = value
        .get(key)
        .and_then(|value| value.as_object())
        .map(|items| items.values().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    values.sort_by(|left, right| value_str(left, "id", "").cmp(value_str(right, "id", "")));
    values
}

fn format_service_profile_allocation_line(allocation: &serde_json::Value) -> String {
    let profile = value_str(allocation, "profileId", "unknown-profile");
    let state = value_str(allocation, "leaseState", "unknown");
    let action = value_str(allocation, "recommendedAction", "unknown");
    let holders = value_string_list(allocation, "holderSessionIds");
    let waiting = value_string_list(allocation, "waitingJobIds");
    let conflicts = value_string_list(allocation, "conflictSessionIds");
    let services = value_string_list(allocation, "serviceNames");
    let agents = value_string_list(allocation, "agentNames");
    let tasks = value_string_list(allocation, "taskNames");
    let browsers = value_string_list(allocation, "browserIds");
    let browser_health = format_profile_allocation_browser_health(allocation);
    let tabs = value_string_list(allocation, "tabIds");
    let readiness = format_profile_readiness(allocation);

    format!(
        "{profile} state={state} action={action} readiness={readiness} holders={holders} waiting={waiting} conflicts={conflicts} services={services} agents={agents} tasks={tasks} browsers={browsers} browser_health={browser_health} tabs={tabs}"
    )
}

fn format_profile_allocation_browser_health(allocation: &serde_json::Value) -> String {
    allocation
        .get("browserSummaries")
        .and_then(|value| value.as_array())
        .map(|browsers| {
            browsers
                .iter()
                .filter_map(|browser| {
                    let id = browser.get("browserId")?.as_str()?;
                    let health = value_str(browser, "health", "unknown");
                    let host = value_str(browser, "host", "unknown");
                    let cdp = value_bool_label(browser, "hasCdpEndpoint");
                    Some(format!("{id}:{health}:host={host}:cdp={cdp}"))
                })
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string())
}

fn format_service_profile_line(profile: &serde_json::Value) -> String {
    let id = value_str(profile, "id", "unknown-profile");
    let name = value_str(profile, "name", id);
    let allocation = value_str(profile, "allocation", "unknown");
    let keyring = value_str(profile, "keyring", "unknown");
    let persistent = value_bool_label(profile, "persistent");
    let manual_login = value_bool_label(profile, "manualLoginPreferred");
    let services = profile
        .get("sharedServiceIds")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string());
    let targets = profile
        .get("targetServiceIds")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string());
    let authenticated = profile
        .get("authenticatedServiceIds")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string());
    let user_data = profile
        .get("userDataDir")
        .and_then(|value| value.as_str())
        .unwrap_or("none");
    let readiness = format_profile_readiness(profile);

    format!(
        "{id} name={name} allocation={allocation} keyring={keyring} persistent={persistent} manual_login={manual_login} services={services} targets={targets} authenticated={authenticated} readiness={readiness} user_data={user_data}"
    )
}

fn format_service_profiles_text(data: &serde_json::Value) -> Option<String> {
    let profiles = data.get("profiles")?.as_array()?;
    let profile_allocations = data
        .get("profileAllocations")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let mut lines = vec![format!("Profiles: {}", profiles.len())];
    if profiles.is_empty() {
        lines.push("  none".to_string());
    } else {
        lines.extend(
            profiles
                .iter()
                .map(|profile| format!("  {}", format_service_profile_line(profile))),
        );
    }
    if !profile_allocations.is_empty() {
        lines.push(format!(
            "Profile allocations: {}",
            profile_allocations.len()
        ));
        lines.extend(
            profile_allocations.iter().map(|allocation| {
                format!("  {}", format_service_profile_allocation_line(allocation))
            }),
        );
    }
    Some(lines.join("\n"))
}

fn format_service_profile_diagnosis_text(data: &serde_json::Value) -> Option<String> {
    let profile_id = data.pointer("/profile/id")?.as_str()?;
    let state = data.get("state")?.as_str()?;
    let blocker = data
        .pointer("/decision/dominantBlocker")
        .and_then(|value| value.as_str())
        .unwrap_or("none");
    let recourse = data
        .pointer("/decision/recourse")
        .and_then(|value| value.as_str())
        .unwrap_or("none");
    let findings = data
        .get("findings")
        .and_then(|value| value.as_array())
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.get("code").and_then(|value| value.as_str()))
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string());
    Some(format!(
        "Profile diagnosis: profile={profile_id} state={state} blocker={blocker} recourse={recourse} findings={findings}"
    ))
}

fn format_service_profile_lifecycle_text(action: &str, data: &serde_json::Value) -> Option<String> {
    let plan = data
        .pointer("/outcome/recovery")
        .or_else(|| data.get("plan"));
    let receipt = data.get("receipt");
    let profile_id = receipt
        .and_then(|value| value.get("profileId"))
        .or_else(|| plan.and_then(|value| value.get("profileId")))
        .or_else(|| plan.and_then(|value| value.pointer("/identities/profileId")))
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let state = data
        .get("state")
        .and_then(|value| value.as_str())
        .or_else(|| receipt.and_then(|value| value.get("terminalResult")?.as_str()))
        .unwrap_or(if plan.is_some() { "planned" } else { "unknown" });
    let scope = receipt
        .and_then(|value| value.get("scope"))
        .or_else(|| plan.and_then(|value| value.get("scope")))
        .and_then(|value| value.as_str())
        .unwrap_or("preserving_repair");
    let preserved = plan
        .and_then(|value| value.get("preservedData"))
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            "profile_directory,cookies,credentials,extensions,authenticated_site_state".to_string()
        });
    let effects = plan
        .and_then(|value| value.get("proposedEffects"))
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "sealed_plan_actions".to_string());
    let blocker = data
        .pointer("/outcome/dominantBlocker/code")
        .or_else(|| data.pointer("/outcome/dominantBlocker"))
        .and_then(|value| value.as_str())
        .unwrap_or("none");
    let manual_action = receipt
        .and_then(|value| value.pointer("/seedingHandoff/operatorCommand"))
        .and_then(|value| value.as_str())
        .unwrap_or("none");
    let request_id = data
        .get("requestId")
        .or_else(|| data.get("id"))
        .or_else(|| data.pointer("/trace/requestId"))
        .and_then(|value| value.as_str())
        .unwrap_or("none");
    let job_id = data
        .get("jobId")
        .or_else(|| data.pointer("/trace/jobId"))
        .and_then(|value| value.as_str())
        .unwrap_or("none");
    Some(format!(
        "Profile lifecycle: action={action} profile={profile_id} state={state} scope={scope}\npreserved={preserved}\neffects={effects}\nblocker={blocker} manual_action={manual_action}\nrequest_id={request_id} job_id={job_id}"
    ))
}

fn format_service_profile_lookup_text(data: &serde_json::Value) -> Option<String> {
    let status = value_str(data, "status", "unknown");
    let candidates = data.get("rankedProfiles")?.as_array()?;
    let mut lines = vec![format!(
        "Profile lookup: status={status} candidates={}",
        candidates.len()
    )];
    for candidate in candidates {
        lines.push(format!(
            "  rank={} profile={} reason={} matched_field={} matched_identity={}",
            candidate
                .get("rank")
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
            value_str(candidate, "profileId", "unknown"),
            value_str(candidate, "reason", "unknown"),
            value_str(candidate, "matchedField", "none"),
            value_str(candidate, "matchedIdentity", "none"),
        ));
    }
    if candidates.is_empty() {
        lines.push(format!(
            "  {}",
            data.get("notFound")
                .and_then(|value| value.get("message"))
                .and_then(|value| value.as_str())
                .unwrap_or("No managed browser profile matched.")
        ));
    }
    Some(lines.join("\n"))
}

fn format_service_profile_seeding_handoff_text(data: &serde_json::Value) -> Option<String> {
    let profile = value_str(data, "profileId", "unknown-profile");
    let target = value_str(data, "targetServiceId", "unknown-target");
    let command = value_str(data, "command", "");
    let seeding = value_str(data, "seedingMode", "unknown");
    let keyring = value_str(data, "preferredKeyring", "none");
    let cdp = value_bool_label(data, "cdpAttachmentAllowedDuringSeeding");
    let mut lines = vec![
        format!("Profile seeding handoff: profile={profile} target={target} seeding={seeding} cdp_allowed={cdp} keyring={keyring}"),
        format!("Command: {command}"),
    ];

    if let Some(projection) = data.get("closedTabProjection") {
        lines.push(format!(
            "Closed tab projection: mode={} retained={} omitted={} total={} cap={} ordering={}",
            value_str(projection, "mode", "unknown"),
            projection
                .get("retainedClosedCount")
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
            projection
                .get("omittedClosedCount")
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
            projection
                .get("totalClosedCount")
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
            projection
                .get("cap")
                .and_then(|value| value.as_u64())
                .map(|value| value.to_string())
                .unwrap_or_else(|| "none".to_string()),
            value_str(projection, "ordering", "unknown"),
        ));
    }
    if let Some(intervention) = data
        .get("operatorIntervention")
        .and_then(|value| value.as_object())
    {
        let state = intervention
            .get("state")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        let severity = intervention
            .get("severity")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        let popup = intervention
            .get("desktopPopupPolicy")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        let blocks_lease = intervention
            .get("blocksProfileLease")
            .and_then(|value| value.as_bool())
            .map(|value| if value { "yes" } else { "no" })
            .unwrap_or("unknown");
        lines.push(format!(
            "Intervention: state={state} severity={severity} desktop_popup={popup} blocks_profile_lease={blocks_lease}"
        ));
    }
    if let Some(steps) = data.get("operatorSteps").and_then(|value| value.as_array()) {
        lines.push("Operator steps:".to_string());
        lines.extend(
            steps
                .iter()
                .filter_map(|step| step.as_str())
                .map(|step| format!("  - {step}")),
        );
    }
    if let Some(warnings) = data.get("warnings").and_then(|value| value.as_array()) {
        let warning_lines = warnings
            .iter()
            .filter_map(|warning| warning.as_str())
            .collect::<Vec<_>>();
        if !warning_lines.is_empty() {
            lines.push("Warnings:".to_string());
            lines.extend(
                warning_lines
                    .into_iter()
                    .map(|warning| format!("  - {warning}")),
            );
        }
    }
    Some(lines.join("\n"))
}

fn format_service_session_line(session: &serde_json::Value) -> String {
    let id = value_str(session, "id", "unknown-session");
    let service = value_str(session, "serviceName", "none");
    let agent = value_str(session, "agentName", "none");
    let task = value_str(session, "taskName", "none");
    let profile = value_str(session, "profileId", "none");
    let profile_reason = value_str(session, "profileSelectionReason", "unknown");
    let lease_disposition = value_str(session, "profileLeaseDisposition", "unknown");
    let lease_conflicts = session
        .get("profileLeaseConflictSessionIds")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string());
    let lease = value_str(session, "lease", "unknown");
    let lease_observed = value_str(session, "lastLeaseObservedAt", "unknown");
    let cleanup = value_str(session, "cleanup", "unknown");
    let browsers = session
        .get("browserIds")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string());

    format!(
        "{id} service={service} agent={agent} task={task} profile={profile} profile_reason={profile_reason} lease_disposition={lease_disposition} lease_conflicts={lease_conflicts} lease={lease} lease_observed={lease_observed} cleanup={cleanup} browsers={browsers}"
    )
}

fn format_service_sessions_text(data: &serde_json::Value) -> Option<String> {
    let sessions = data.get("sessions")?.as_array()?;
    let mut lines = vec![format!("Sessions: {}", sessions.len())];
    if sessions.is_empty() {
        lines.push("  none".to_string());
    } else {
        lines.extend(
            sessions
                .iter()
                .map(|session| format!("  {}", format_service_session_line(session))),
        );
    }
    Some(lines.join("\n"))
}

fn format_service_browser_line(browser: &serde_json::Value) -> String {
    let id = value_str(browser, "id", "unknown-browser");
    let health = value_str(browser, "health", "unknown");
    let host = value_str(browser, "host", "unknown");
    let profile = value_str(browser, "profileId", "none");
    let pid = browser
        .get("pid")
        .and_then(|value| value.as_u64())
        .map(|value| value.to_string())
        .unwrap_or_else(|| "none".to_string());
    let observation = browser.get("lastHealthObservation");
    let failure_class = observation
        .map(|value| value_str(value, "failureClass", "none"))
        .unwrap_or("none");
    let process_exit_cause = observation
        .map(|value| value_str(value, "processExitCause", "none"))
        .unwrap_or("none");
    let observed_at = observation
        .map(|value| value_str(value, "observedAt", "never"))
        .unwrap_or("never");
    let last_error = browser
        .get("lastError")
        .and_then(|value| value.as_str())
        .unwrap_or("none");

    format!(
        "{id} health={health} host={host} profile={profile} pid={pid} observed={observed_at} failure={failure_class} exit_cause={process_exit_cause} error={last_error}"
    )
}

fn format_service_browsers_text(data: &serde_json::Value) -> Option<String> {
    let browsers = data.get("browsers")?.as_array()?;
    let mut lines = vec![format!("Browsers: {}", browsers.len())];
    if browsers.is_empty() {
        lines.push("  none".to_string());
    } else {
        lines.extend(
            browsers
                .iter()
                .map(|browser| format!("  {}", format_service_browser_line(browser))),
        );
    }
    Some(lines.join("\n"))
}

fn format_service_tab_line(tab: &serde_json::Value) -> String {
    let id = value_str(tab, "id", "unknown-tab");
    let browser = value_str(tab, "browserId", "none");
    let session = value_str(tab, "sessionId", "none");
    let owner = value_str(tab, "ownerSessionId", "none");
    let lifecycle = value_str(tab, "lifecycle", "unknown");
    let target = value_str(tab, "targetId", "none");
    let title = value_str(tab, "title", "none");
    let url = value_str(tab, "url", "none");

    format!(
        "{id} browser={browser} session={session} owner={owner} lifecycle={lifecycle} target={target} title={title} url={url}"
    )
}

fn format_service_tabs_text(data: &serde_json::Value) -> Option<String> {
    let tabs = data.get("tabs")?.as_array()?;
    let mut lines = vec![format!("Tabs: {}", tabs.len())];
    if tabs.is_empty() {
        lines.push("  none".to_string());
    } else {
        lines.extend(
            tabs.iter()
                .map(|tab| format!("  {}", format_service_tab_line(tab))),
        );
    }
    Some(lines.join("\n"))
}

fn format_service_resources_text(data: &serde_json::Value) -> Option<String> {
    let summary = data.get("summary")?;
    let total = summary
        .get("totalProcesses")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let correlated = summary
        .get("correlatedProcesses")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let candidates = summary
        .get("candidateCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let protected = summary
        .get("protectedCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let total_rss = summary
        .get("totalRssBytes")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let candidate_rss = summary
        .get("candidateRssBytes")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let protected_rss = summary
        .get("protectedRssBytes")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let observed_rss = summary
        .get("observedRssBytes")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let mut lines = vec![format!(
        "Service resources: processes={total} correlated={correlated} protected={protected} candidates={candidates} rss={} protected_rss={} reclaimable_rss={} unowned_rss={}",
        format_bytes(total_rss),
        format_bytes(protected_rss),
        format_bytes(candidate_rss),
        format_bytes(observed_rss)
    )];
    if let Some(resources) = data.get("resources").and_then(|value| value.as_array()) {
        for resource in resources
            .iter()
            .filter(|resource| {
                resource.get("disposition").and_then(|value| value.as_str()) == Some("candidate")
            })
            .take(10)
        {
            lines.push(format_resource_candidate_line(resource));
        }
    }
    Some(lines.join("\n"))
}

fn format_service_gc_text(data: &serde_json::Value) -> Option<String> {
    let apply = data
        .get("apply")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let candidate_count = data
        .get("candidateCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    if apply {
        let counts = data.get("counts").unwrap_or(&serde_json::Value::Null);
        let terminated = counts
            .get("terminated")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        let skipped = counts
            .get("skipped")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        let failed = counts
            .get("failed")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        if let Some(error) = data.get("error").and_then(|value| value.as_str()) {
            return Some(format!(
                "Service GC apply blocked: {error} candidates={candidate_count}"
            ));
        }
        return Some(format!(
            "Service GC apply: candidates={candidate_count} terminated={terminated} skipped={skipped} failed={failed}"
        ));
    }
    let projected_rss = data
        .get("projectedReclaimed")
        .and_then(|value| value.get("rssBytes"))
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let review_token = data
        .get("reviewToken")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let mut lines = vec![format!(
        "Service GC dry-run: candidates={candidate_count} projected_rss={} review_token={review_token}",
        format_bytes(projected_rss),
    )];
    if let Some(candidates) = data
        .get("actions")
        .and_then(|value| value.get("terminateProcess"))
        .and_then(|value| value.as_array())
    {
        for candidate in candidates.iter().take(10) {
            lines.push(format_resource_candidate_line(candidate));
        }
    }
    if let Some(next) = data
        .get("recommendedNextStep")
        .and_then(|value| value.as_str())
    {
        lines.push(format!("Next: {next}"));
    }
    Some(lines.join("\n"))
}

fn format_resource_candidate_line(resource: &serde_json::Value) -> String {
    let pid = resource
        .get("pid")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let kind = resource
        .get("kind")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let reason = resource
        .get("reasons")
        .and_then(|value| value.as_array())
        .and_then(|values| values.first())
        .and_then(|value| value.as_str())
        .unwrap_or("candidate");
    let rss = resource
        .get("rssBytes")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    format!(
        "  pid={pid} kind={kind} rss={} reason={reason}",
        format_bytes(rss)
    )
}

fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    const GIB: u64 = 1024 * MIB;
    if bytes >= GIB {
        format!("{:.1}GiB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.1}MiB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1}KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes}B")
    }
}

fn format_service_prune_retained_text(data: &serde_json::Value) -> Option<String> {
    let dry_run = data
        .get("dryRun")
        .and_then(|value| value.as_bool())
        .unwrap_or(true);
    let counts = data.get("candidateCounts")?;
    let skipped_counts = data
        .get("skippedCounts")
        .unwrap_or(&serde_json::Value::Null);
    let removed = data.get("removed").unwrap_or(&serde_json::Value::Null);
    let before = data.get("before").unwrap_or(&serde_json::Value::Null);
    let after = data.get("after").unwrap_or(&serde_json::Value::Null);
    let mode = if dry_run { "dry-run" } else { "applied" };
    let closed_tabs = counts
        .get("closedTabs")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let browsers = counts
        .get("browsers")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let sessions = counts
        .get("sessions")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let orphaned_profiles = counts
        .get("orphanedProfiles")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let display_allocations = counts
        .get("displayAllocations")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let total = counts
        .get("total")
        .and_then(|value| value.as_u64())
        .unwrap_or(closed_tabs + browsers + sessions + orphaned_profiles + display_allocations);
    let skipped_abandoned_missing_age = skipped_counts
        .get("abandonedSessionsMissingAgeTimestamp")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let skipped_abandoned_too_fresh = skipped_counts
        .get("abandonedSessionsTooFresh")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let removed_tabs = removed
        .get("closedTabs")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let removed_browsers = removed
        .get("browsers")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let removed_sessions = removed
        .get("sessions")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let removed_orphaned_profiles = removed
        .get("orphanedProfiles")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let removed_display_allocations = removed
        .get("displayAllocations")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let before_profiles = before
        .get("profileCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let before_browsers = before
        .get("browserCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let before_tabs = before
        .get("tabCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let before_display_allocations = before
        .get("displayAllocationCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let after_browsers = after
        .get("browserCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(before_browsers);
    let after_profiles = after
        .get("profileCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(before_profiles);
    let after_tabs = after
        .get("tabCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(before_tabs);
    let after_display_allocations = after
        .get("displayAllocationCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(before_display_allocations);
    let next = data
        .get("recommendedNextStep")
        .and_then(|value| value.as_str())
        .unwrap_or("Review service status.");

    let mut lines = vec![
        format!(
            "Retained service prune {mode}: candidates={total} closed_tabs={closed_tabs} browsers={browsers} sessions={sessions} orphaned_profiles={orphaned_profiles} display_allocations={display_allocations}"
        ),
        format!("Before: profiles={before_profiles} browsers={before_browsers} tabs={before_tabs} display_allocations={before_display_allocations}"),
    ];
    if skipped_abandoned_missing_age > 0 || skipped_abandoned_too_fresh > 0 {
        lines.push(format!(
            "Skipped: abandoned_missing_age={skipped_abandoned_missing_age} abandoned_too_fresh={skipped_abandoned_too_fresh}"
        ));
        let summary = data
            .get("skippedSummary")
            .unwrap_or(&serde_json::Value::Null);
        let missing_age_summary = skipped_summary_groups_text(
            summary,
            "abandonedSessionsMissingAgeTimestamp",
            "abandoned_missing_age_groups",
        );
        let too_fresh_summary = skipped_summary_groups_text(
            summary,
            "abandonedSessionsTooFresh",
            "abandoned_too_fresh_groups",
        );
        if let Some(summary) = missing_age_summary {
            lines.push(summary);
        }
        if let Some(summary) = too_fresh_summary {
            lines.push(summary);
        }
    }
    lines.extend([
        format!(
            "Removed: profiles={removed_orphaned_profiles} browsers={removed_browsers} closed_tabs={removed_tabs} sessions={removed_sessions} display_allocations={removed_display_allocations}"
        ),
        format!("After: profiles={after_profiles} browsers={after_browsers} tabs={after_tabs} display_allocations={after_display_allocations}"),
        format!("Next: {next}"),
    ]);
    Some(lines.join("\n"))
}

fn format_service_repair_retained_text(data: &serde_json::Value) -> Option<String> {
    let dry_run = data
        .get("dryRun")
        .and_then(|value| value.as_bool())
        .unwrap_or(true);
    let counts = data.get("candidateCounts")?;
    let repaired = data
        .get("repairedCounts")
        .unwrap_or(&serde_json::Value::Null);
    let before = data.get("before").unwrap_or(&serde_json::Value::Null);
    let after = data.get("after").unwrap_or(&serde_json::Value::Null);
    let mode = if dry_run { "dry-run" } else { "applied" };
    let missing_lease_observed = counts
        .get("missingLeaseObservedAt")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let total = counts
        .get("total")
        .and_then(|value| value.as_u64())
        .unwrap_or(missing_lease_observed);
    let repaired_missing_lease_observed = repaired
        .get("missingLeaseObservedAt")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let before_sessions = before
        .get("sessionCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let after_sessions = after
        .get("sessionCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(before_sessions);
    let observed_at = data
        .get("observedAt")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let next = data
        .get("recommendedNextStep")
        .and_then(|value| value.as_str())
        .unwrap_or("Review service status.");

    Some(format!(
        "Retained service repair {mode}: candidates={total} missing_lease_observed_at={missing_lease_observed}\nObserved at: {observed_at}\nBefore: sessions={before_sessions}\nRepaired: missing_lease_observed_at={repaired_missing_lease_observed}\nAfter: sessions={after_sessions}\nNext: {next}"
    ))
}

fn skipped_summary_groups_text(
    summary: &serde_json::Value,
    key: &str,
    label: &str,
) -> Option<String> {
    let summary = summary.get(key)?;
    let groups = summary
        .get("groups")
        .and_then(|value| value.as_array())
        .or_else(|| summary.as_array())?;
    if groups.is_empty() {
        return None;
    }
    let values = groups
        .iter()
        .take(5)
        .map(|group| {
            let name = value_str(group, "group", "unknown");
            let count = group
                .get("count")
                .and_then(|value| value.as_u64())
                .unwrap_or(0);
            format!("{name}:{count}")
        })
        .collect::<Vec<_>>()
        .join(",");
    Some(format!("{label}: {values}"))
}

fn format_service_site_policy_line(
    policy: &serde_json::Value,
    source: Option<&serde_json::Value>,
) -> String {
    let id = value_str(policy, "id", "unknown-policy");
    let origin = value_str(policy, "originPattern", "none");
    let host = value_str(policy, "browserHost", "default");
    let build = value_str(policy, "browserBuild", "default");
    let interaction = value_str(policy, "interactionMode", "unknown");
    let challenge = value_str(policy, "challengePolicy", "unknown");
    let cdp_free = value_bool_label(policy, "requiresCdpFree");
    let manual_login = value_bool_label(policy, "manualLoginPreferred");
    let profile_required = value_bool_label(policy, "profileRequired");
    let source_record = source;
    let source = source_record
        .and_then(|source| source.get("source"))
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let overrideable = source_record
        .and_then(|source| source.get("overrideable"))
        .and_then(|value| value.as_bool())
        .map(|value| if value { "yes" } else { "no" })
        .unwrap_or("unknown");

    format!(
        "{id} origin={origin} source={source} overrideable={overrideable} host={host} build={build} cdp_free={cdp_free} interaction={interaction} challenge={challenge} manual_login={manual_login} profile_required={profile_required}"
    )
}

fn format_service_site_policies_text(data: &serde_json::Value) -> Option<String> {
    let site_policies = data.get("sitePolicies")?.as_array()?;
    let site_policy_sources = data
        .get("sitePolicySources")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let mut lines = vec![format!("Site policies: {}", site_policies.len())];
    if site_policies.is_empty() {
        lines.push("  none".to_string());
    } else {
        lines.extend(site_policies.iter().map(|policy| {
            let id = policy.get("id").and_then(|value| value.as_str());
            let source = id.and_then(|id| {
                site_policy_sources
                    .iter()
                    .find(|source| source.get("id").and_then(|value| value.as_str()) == Some(id))
            });
            format!("  {}", format_service_site_policy_line(policy, source))
        }));
    }
    Some(lines.join("\n"))
}

fn format_service_provider_line(provider: &serde_json::Value) -> String {
    let id = value_str(provider, "id", "unknown-provider");
    let kind = value_str(provider, "kind", "unknown");
    let name = value_str(provider, "displayName", id);
    let enabled = value_bool_label(provider, "enabled");
    let config = provider
        .get("configRef")
        .and_then(|value| value.as_str())
        .unwrap_or("none");
    let capabilities = provider
        .get("capabilities")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string());

    format!("{id} name={name} kind={kind} enabled={enabled} config={config} capabilities={capabilities}")
}

fn format_service_providers_text(data: &serde_json::Value) -> Option<String> {
    let providers = data.get("providers")?.as_array()?;
    let mut lines = vec![format!("Providers: {}", providers.len())];
    if providers.is_empty() {
        lines.push("  none".to_string());
    } else {
        lines.extend(
            providers
                .iter()
                .map(|provider| format!("  {}", format_service_provider_line(provider))),
        );
    }
    Some(lines.join("\n"))
}

fn format_service_challenge_line(challenge: &serde_json::Value) -> String {
    let id = value_str(challenge, "id", "unknown-challenge");
    let kind = value_str(challenge, "kind", "unknown");
    let state = value_str(challenge, "state", "unknown");
    let tab = value_str(challenge, "tabId", "none");
    let provider = value_str(challenge, "providerId", "none");
    let decision = value_str(challenge, "policyDecision", "none");
    let human_approved = value_bool_label(challenge, "humanApproved");
    let result = value_str(challenge, "result", "none");

    format!(
        "{id} kind={kind} state={state} tab={tab} provider={provider} decision={decision} human_approved={human_approved} result={result}"
    )
}

fn format_service_challenges_text(data: &serde_json::Value) -> Option<String> {
    let challenges = data.get("challenges")?.as_array()?;
    let mut lines = vec![format!("Challenges: {}", challenges.len())];
    if challenges.is_empty() {
        lines.push("  none".to_string());
    } else {
        lines.extend(
            challenges
                .iter()
                .map(|challenge| format!("  {}", format_service_challenge_line(challenge))),
        );
    }
    Some(lines.join("\n"))
}

fn format_service_monitor_target(target: &serde_json::Value) -> String {
    for key in ["url", "tab", "site_policy", "profile_readiness"] {
        if let Some(value) = target.get(key).and_then(|value| value.as_str()) {
            return format!("{key}:{value}");
        }
    }
    "unknown".to_string()
}

fn format_service_monitor_line(monitor: &serde_json::Value) -> String {
    let id = value_str(monitor, "id", "unknown-monitor");
    let name = value_str(monitor, "name", id);
    let state = value_str(monitor, "state", "unknown");
    let interval = monitor
        .get("intervalMs")
        .and_then(|value| value.as_u64())
        .map(|value| value.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let target = monitor
        .get("target")
        .map(format_service_monitor_target)
        .unwrap_or_else(|| "unknown".to_string());
    let last_checked = value_str(monitor, "lastCheckedAt", "never");
    let last_succeeded = value_str(monitor, "lastSucceededAt", "never");
    let last_failed = value_str(monitor, "lastFailedAt", "never");
    let last_result = value_str(monitor, "lastResult", "none");
    let consecutive_failures = monitor
        .get("consecutiveFailures")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);

    format!("{id} name={name} state={state} target={target} interval_ms={interval} last_checked={last_checked} last_succeeded={last_succeeded} last_failed={last_failed} last_result={last_result} consecutive_failures={consecutive_failures}")
}

fn format_service_monitors_text(data: &serde_json::Value) -> Option<String> {
    let monitors = data.get("monitors")?.as_array()?;
    let total = data
        .get("total")
        .and_then(|value| value.as_u64())
        .unwrap_or(monitors.len() as u64);
    let mut lines = vec![format!("Monitors: {} of {}", monitors.len(), total)];
    if let Some(summary) = data.get("summary") {
        lines.push(format!(
            "Summary: active={} paused={} faulted={} failing={} repeated_failures={} never_checked={} last_failed={}",
            summary.get("active").and_then(|value| value.as_u64()).unwrap_or(0),
            summary.get("paused").and_then(|value| value.as_u64()).unwrap_or(0),
            summary.get("faulted").and_then(|value| value.as_u64()).unwrap_or(0),
            summary.get("failing").and_then(|value| value.as_u64()).unwrap_or(0),
            summary
                .get("repeatedFailures")
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
            summary
                .get("neverChecked")
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
            value_str(summary, "lastFailedAt", "never"),
        ));
    }
    if monitors.is_empty() {
        lines.push("  none".to_string());
    } else {
        lines.extend(
            monitors
                .iter()
                .map(|monitor| format!("  {}", format_service_monitor_line(monitor))),
        );
    }
    Some(lines.join("\n"))
}

fn format_service_monitors_run_due_text(data: &serde_json::Value) -> Option<String> {
    let checked = data.get("checked")?.as_u64()?;
    let succeeded = data
        .get("succeeded")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let failed = data
        .get("failed")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let monitor_ids = data
        .get("monitorIds")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let ids = if monitor_ids.is_empty() {
        "none".to_string()
    } else {
        monitor_ids.join(",")
    };
    let result_lines = data
        .get("results")
        .and_then(|value| value.as_array())
        .map(|results| {
            results
                .iter()
                .filter_map(|result| {
                    let monitor_id = result.get("monitorId").and_then(|value| value.as_str())?;
                    let outcome = if result.get("success").and_then(|value| value.as_bool())
                        == Some(true)
                    {
                        "ok"
                    } else {
                        "failed"
                    };
                    let result_text = result
                        .get("result")
                        .and_then(|value| value.as_str())
                        .unwrap_or("unknown");
                    let stale_profiles = result
                        .get("staleProfileIds")
                        .and_then(|value| value.as_array())
                        .map(|values| {
                            values
                                .iter()
                                .filter_map(|value| value.as_str())
                                .collect::<Vec<_>>()
                                .join(",")
                        })
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| "none".to_string());
                    Some(format!(
                        "  {monitor_id} {outcome} result={result_text} stale_profiles={stale_profiles}"
                    ))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let mut lines = vec![
        format!("Monitor run: checked={checked} succeeded={succeeded} failed={failed}"),
        format!("Monitor IDs: {ids}"),
    ];
    lines.extend(result_lines);
    Some(lines.join("\n"))
}

fn format_service_monitor_state_text(data: &serde_json::Value) -> Option<String> {
    let id = value_str(data, "id", "unknown-monitor");
    let state = value_str(data, "state", "unknown");
    let monitor = data.get("monitor")?;
    let line = format_service_monitor_line(monitor);

    Some(format!("Monitor {id}: state={state}\n  {line}"))
}

fn format_service_remedies_apply_text(data: &serde_json::Value) -> Option<String> {
    let escalation = value_str(data, "escalation", "unknown");
    let count = data
        .get("count")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let monitor_ids = data
        .get("monitorIds")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let ids = if monitor_ids.is_empty() {
        "none".to_string()
    } else {
        monitor_ids.join(",")
    };
    let browser_ids = data
        .get("browserIds")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let browser_ids = if browser_ids.is_empty() {
        "none".to_string()
    } else {
        browser_ids.join(",")
    };

    Some(format!(
        "Applied service remedies: escalation={escalation} count={count}\nMonitor IDs: {ids}\nBrowser IDs: {browser_ids}"
    ))
}

fn format_service_status_text(data: &serde_json::Value) -> Option<String> {
    let service_state = data.get("service_state")?;
    let control_plane = service_state.get("controlPlane");
    let reconciliation = service_state.get("reconciliation");
    let profiles = sorted_object_values(service_state, "profiles");
    let profile_allocations = data
        .get("profileAllocations")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let browsers = sorted_object_values(service_state, "browsers");
    let sessions = sorted_object_values(service_state, "sessions");
    let browser_count = service_state
        .get("browsers")
        .and_then(|value| value.as_object())
        .map(|items| items.len())
        .unwrap_or(0);
    let tab_count = service_state
        .get("tabs")
        .and_then(|value| value.as_object())
        .map(|items| items.len())
        .unwrap_or(0);
    let queue_depth = control_plane
        .and_then(|value| value.get("queueDepth"))
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let queue_capacity = control_plane
        .and_then(|value| value.get("queueCapacity"))
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let waiting_profile_leases = control_plane
        .and_then(|value| value.get("waitingProfileLeaseJobCount"))
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let worker_state = control_plane
        .map(|value| value_str(value, "workerState", "unknown"))
        .unwrap_or("unknown");
    let browser_health = control_plane
        .map(|value| value_str(value, "browserHealth", "unknown"))
        .unwrap_or("unknown");

    let mut lines = vec![
        format!(
            "Service: worker={worker_state} browser={browser_health} queue={queue_depth}/{queue_capacity} waiting_profile_leases={waiting_profile_leases} browsers={browser_count} tabs={tab_count}"
        ),
        format!(
            "Reconciliation: last={} browsers={} changed={} error={}",
            reconciliation
                .map(|value| value_str(value, "lastReconciledAt", "never"))
                .unwrap_or("never"),
            reconciliation
                .and_then(|value| value.get("browserCount"))
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
            reconciliation
                .and_then(|value| value.get("changedBrowsers"))
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
            reconciliation
                .and_then(|value| value.get("lastError"))
                .and_then(|value| value.as_str())
                .unwrap_or("none")
        ),
    ];

    if let Some(launch_config) = data.get("launchConfig") {
        let default_build = launch_config
            .get("defaultBrowserBuild")
            .and_then(|value| value.as_str())
            .unwrap_or("stock_chrome");
        let executable_path = launch_config
            .get("executablePath")
            .and_then(|value| value.as_str())
            .unwrap_or("auto");
        let executable_source = launch_config
            .get("executablePathSource")
            .and_then(|value| value.as_str())
            .unwrap_or("auto");
        let executable_exists = match launch_config
            .get("executablePathExists")
            .and_then(|value| value.as_bool())
        {
            Some(true) => "yes",
            Some(false) => "no",
            None => "unknown",
        };
        let stealth_ready = match launch_config
            .get("stealthCdpChromiumReady")
            .and_then(|value| value.as_bool())
        {
            Some(true) => "yes",
            Some(false) => "no",
            None => "unknown",
        };
        lines.push(format!(
            "Launch config: browser_build={default_build} executable={executable_path} executable_source={executable_source} executable_exists={executable_exists} stealthcdp_ready={stealth_ready}"
        ));
        if let Some(profile_smoke) = launch_config.get("profileSmoke") {
            let available = match profile_smoke
                .get("available")
                .and_then(|value| value.as_bool())
            {
                Some(true) => "yes",
                Some(false) => "no",
                None => "unknown",
            };
            let reason = value_str(profile_smoke, "reason", "unknown");
            let command = value_str(profile_smoke, "command", "none");
            lines.push(format!(
                "  profile_smoke available={available} reason={reason} command={command}"
            ));
        }
        if let Some(manifests) = launch_config
            .get("browserBuildManifests")
            .and_then(|value| value.as_object())
        {
            for (build, manifest) in manifests {
                let ready = match manifest.get("ready").and_then(|value| value.as_bool()) {
                    Some(true) => "yes",
                    Some(false) => "no",
                    None => "unknown",
                };
                let manifest_path = value_str(manifest, "manifestPath", "none");
                let artifact = value_str(manifest, "artifactName", "unknown");
                let version = value_str(manifest, "chromeVersion", "unknown");
                lines.push(format!(
                    "  manifest {build}: ready={ready} artifact={artifact} version={version} path={manifest_path}"
                ));
            }
        }
        if let Some(warnings) = launch_config
            .get("warnings")
            .and_then(|value| value.as_array())
        {
            for warning in warnings {
                let code = value_str(warning, "code", "unknown");
                let message = value_str(warning, "message", "");
                lines.push(format!("  warning {code}: {message}"));
            }
        }
    }

    if let Some(registry) = service_state.get("browserCapabilityRegistry") {
        let count = |field: &str| {
            registry
                .get(field)
                .and_then(|value| value.as_array())
                .map(|items| items.len())
                .unwrap_or(0)
        };
        lines.push(format!(
            "Browser capability registry: hosts={} executables={} capabilities={} profile_compatibility={} preference_bindings={} validation_evidence={}",
            count("browserHosts"),
            count("browserExecutables"),
            count("browserCapabilities"),
            count("profileCompatibility"),
            count("browserPreferenceBindings"),
            count("validationEvidence")
        ));
    }

    if let Some(capacity) = data.get("presentationCapacity") {
        let total = capacity
            .get("totalSlots")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        let warm = capacity
            .pointer("/slotCounts/warm_idle")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        let queued = capacity
            .get("queuedByPriority")
            .and_then(|value| value.as_object())
            .map(|counts| counts.values().filter_map(serde_json::Value::as_u64).sum())
            .unwrap_or(0u64);
        let warnings = capacity
            .get("bindingWarnings")
            .and_then(|value| value.as_array())
            .map(Vec::len)
            .unwrap_or(0);
        lines.push(format!(
            "Presentation capacity: warm={warm}/{total} admitted={} hard_max={} human_reserved={} recovery_reserved={} queued={queued} binding_warnings={warnings}",
            capacity
                .get("pressureAdmittedMaximum")
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
            capacity
                .get("configuredHardMaximum")
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
            capacity
                .get("humanProtectedCapacity")
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
            capacity
                .get("recoveryReservedCapacity")
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
        ));
    }

    if let Some(policy) = data.get("desktopEvidencePolicy") {
        lines.push(format!(
            "Desktop evidence: page_transport={} capture_ready_proof={} paired_page_absence={} generic_cdp_failure_fallback={} configured_input={}",
            policy
                .get("pageEvidenceTransport")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown"),
            policy
                .get("captureReadyProofRequired")
                .and_then(|value| value.as_bool())
                .unwrap_or(false),
            policy
                .get("pairedPageAbsenceRequired")
                .and_then(|value| value.as_bool())
                .unwrap_or(false),
            policy
                .get("genericCdpFailureAuthorizesDesktop")
                .and_then(|value| value.as_bool())
                .unwrap_or(false),
            policy
                .get("configuredProductionInput")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown"),
        ));
    }

    if let Some(retained_displays) = data.get("retainedDisplayAllocations") {
        let count = retained_displays
            .get("count")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        let apply_safe_count = retained_displays
            .get("applySafeCount")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        let retained_count = retained_displays
            .get("retainedCount")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        let class_counts = retained_displays
            .get("classCounts")
            .and_then(|value| value.as_object())
            .map(|counts| {
                let mut parts = counts
                    .iter()
                    .filter_map(|(class_name, count)| {
                        count.as_u64().map(|count| format!("{class_name}={count}"))
                    })
                    .collect::<Vec<_>>();
                parts.sort();
                if parts.is_empty() {
                    "none".to_string()
                } else {
                    parts.join(",")
                }
            })
            .unwrap_or_else(|| "none".to_string());
        lines.push(format!(
            "Retained display allocations: total={count} apply_safe={apply_safe_count} retained={retained_count} classes={class_counts}"
        ));
    }

    lines.push(format!("Profiles: {}", profiles.len()));

    if profiles.is_empty() {
        lines.push("  none".to_string());
    } else {
        lines.extend(
            profiles
                .iter()
                .map(|profile| format!("  {}", format_service_profile_line(profile))),
        );
    }

    if !profile_allocations.is_empty() {
        lines.push(format!(
            "Profile allocations: {}",
            profile_allocations.len()
        ));
        lines.extend(
            profile_allocations.iter().map(|allocation| {
                format!("  {}", format_service_profile_allocation_line(allocation))
            }),
        );
    }

    lines.push(format!("Browsers: {}", browsers.len()));
    if browsers.is_empty() {
        lines.push("  none".to_string());
    } else {
        lines.extend(
            browsers
                .iter()
                .map(|browser| format!("  {}", format_service_browser_line(browser))),
        );
    }

    lines.push(format!("Sessions: {}", sessions.len()));
    if sessions.is_empty() {
        lines.push("  none".to_string());
    } else {
        lines.extend(
            sessions
                .iter()
                .map(|session| format!("  {}", format_service_session_line(session))),
        );
    }

    Some(lines.join("\n"))
}

pub fn print_response_with_opts(resp: &Response, action: Option<&str>, opts: &OutputOptions) {
    if opts.json {
        if opts.content_boundaries {
            let mut json_val = serde_json::to_value(resp).unwrap_or_default();
            if let Some(obj) = json_val.as_object_mut() {
                let nonce = get_boundary_nonce();
                let origin = obj
                    .get("data")
                    .and_then(|d| d.get("origin"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                obj.insert(
                    "_boundary".to_string(),
                    serde_json::json!({
                        "nonce": nonce,
                        "origin": origin,
                    }),
                );
            }
            println!("{}", serde_json::to_string(&json_val).unwrap_or_default());
        } else {
            println!("{}", serde_json::to_string(resp).unwrap_or_default());
        }
        // JSON mode includes the warning field in the JSON payload already
        return;
    }

    if !resp.success {
        eprintln!(
            "{} {}",
            color::error_indicator(),
            resp.error.as_deref().unwrap_or("Unknown error")
        );
        // Still print dialog warning after errors, since a pending dialog
        // is the most common cause of commands timing out
        if let Some(ref warning) = resp.warning {
            eprintln!("{} {}", color::warning_indicator(), warning);
        }
        return;
    }

    if let Some(data) = &resp.data {
        // Dialog status response
        if action == Some("dialog") {
            if let Some(has_dialog) = data.get("hasDialog").and_then(|v| v.as_bool()) {
                if has_dialog {
                    let dtype = data
                        .get("type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown");
                    let message = data.get("message").and_then(|v| v.as_str()).unwrap_or("");
                    println!(
                        "{} JavaScript {} dialog is open: \"{}\"",
                        color::warning_indicator(),
                        dtype,
                        message
                    );
                    if let Some(default_prompt) = data.get("defaultPrompt").and_then(|v| v.as_str())
                    {
                        println!("  Default prompt text: \"{}\"", default_prompt);
                    }
                    println!("  Use `dialog accept [text]` or `dialog dismiss` to resolve it");
                } else {
                    println!("{} No dialog is currently open", color::success_indicator());
                }
                print_warning(resp);
                return;
            }
        }
        if let Some(output) = format_runtime_handoff_prepare_text(action, data) {
            println!("{}", output);
            return;
        }
        if let Some(output) = format_stream_status_text(action, data) {
            println!("{}", output);
            return;
        }
        if action == Some("desktop_capture") {
            if let Some(output) = format_desktop_capture_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("desktop_locate") {
            if let Some(output) = format_desktop_locate_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("desktop_prompt_observe") {
            let output = format_desktop_prompt_observe_text(data).unwrap_or_else(|| {
                "Desktop prompt observation returned no renderable typed receipt; use --json to inspect the structured response."
                    .to_string()
            });
            println!("{}", output);
            return;
        }
        if action == Some("desktop_evidence_observe") {
            let output = format_desktop_evidence_observe_text(data).unwrap_or_else(|| {
                "Desktop evidence response did not match the public receipt contract".to_string()
            });
            println!("{}", output);
            return;
        }
        if action == Some("desktop_interact") {
            if let Some(output) = format_desktop_interact_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_events") {
            if let Some(output) = format_service_events_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_status") {
            if let Some(output) = format_service_status_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_access_plan") {
            if let Some(output) = format_service_access_plan_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_browser_capability_preflight") {
            if let Some(output) = format_service_browser_capability_preflight_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_browser_capability_preference_guide") {
            if let Some(output) = format_service_browser_capability_preference_guide_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_profiles") {
            if let Some(output) = format_service_profiles_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_profile_diagnose") {
            if let Some(output) = format_service_profile_diagnosis_text(data) {
                println!("{}", output);
                return;
            }
        }
        if matches!(
            action,
            Some(
                "service_profile_repair_plan"
                    | "service_profile_repair_apply"
                    | "service_profile_reset_plan"
                    | "service_profile_reset_apply"
            )
        ) {
            if let Some(output) = format_service_profile_lifecycle_text(action.unwrap(), data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_profile_lookup") {
            if let Some(output) = format_service_profile_lookup_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_profile_seeding_handoff") {
            if let Some(output) = format_service_profile_seeding_handoff_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_sessions") {
            if let Some(output) = format_service_sessions_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_browsers") {
            if let Some(output) = format_service_browsers_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_tabs") {
            if let Some(output) = format_service_tabs_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_resources") {
            if let Some(output) = format_service_resources_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_gc") {
            if let Some(output) = format_service_gc_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_prune_retained") {
            if let Some(output) = format_service_prune_retained_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_repair_retained") {
            if let Some(output) = format_service_repair_retained_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_monitors") {
            if let Some(output) = format_service_monitors_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_monitors_run_due") {
            if let Some(output) = format_service_monitors_run_due_text(data) {
                println!("{}", output);
                return;
            }
        }
        if matches!(
            action,
            Some(
                "service_monitor_pause"
                    | "service_monitor_resume"
                    | "service_monitor_reset_failures"
                    | "service_monitor_triage"
            )
        ) {
            if let Some(output) = format_service_monitor_state_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_remedies_apply") {
            if let Some(output) = format_service_remedies_apply_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_site_policies") {
            if let Some(output) = format_service_site_policies_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_providers") {
            if let Some(output) = format_service_providers_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_challenges") {
            if let Some(output) = format_service_challenges_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_incidents") {
            if let Some(output) = format_service_incidents_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_incident_activity") {
            if let Some(output) = format_service_incident_activity_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_trace") {
            if let Some(output) = format_service_trace_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_jobs") {
            if let Some(output) = format_service_jobs_text(data) {
                println!("{}", output);
                return;
            }
        }
        if action == Some("service_job_cancel") {
            if let Some(job) = data.get("job") {
                println!("Cancelled {}", format_service_job_line(job));
                return;
            }
            if data
                .get("cancellationRequested")
                .and_then(|value| value.as_bool())
                == Some(true)
            {
                let job_id = data
                    .get("jobId")
                    .and_then(|value| value.as_str())
                    .unwrap_or("unknown-id");
                println!("Cancellation requested for service job {job_id}");
                return;
            }
        }
        if action == Some("storage_get") {
            if let Some(output) = format_storage_text(data) {
                println!("{}", output);
                return;
            }
        }
        // Inspect response (check before generic URL handler since it also has a "url" field)
        if action == Some("inspect") {
            let opened = data
                .get("opened")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if opened {
                if let Some(url) = data.get("url").and_then(|v| v.as_str()) {
                    println!("{} Opened DevTools: {}", color::success_indicator(), url);
                } else {
                    println!("{} Opened DevTools", color::success_indicator());
                }
            } else if let Some(err) = data.get("error").and_then(|v| v.as_str()) {
                eprintln!("Could not open DevTools: {}", err);
            }
            return;
        }
        // Navigation response
        if let Some(url) = data.get("url").and_then(|v| v.as_str()) {
            if let Some(title) = data.get("title").and_then(|v| v.as_str()) {
                println!("{} {}", color::success_indicator(), color::bold(title));
                println!("  {}", color::dim(url));
                print_warning(resp);
                return;
            }
            println!("{}", url);
            print_warning(resp);
            return;
        }
        if let Some(cdp_url) = data.get("cdpUrl").and_then(|v| v.as_str()) {
            println!("{}", cdp_url);
            return;
        }
        if let Some(pid) = data.get("pid").and_then(|v| v.as_u64()) {
            println!("{}", pid);
            return;
        }
        // Diff responses -- route by action to avoid fragile shape probing
        if let Some(obj) = data.as_object() {
            match action {
                Some("diff_snapshot") => {
                    print_snapshot_diff(obj);
                    return;
                }
                Some("diff_screenshot") => {
                    print_screenshot_diff(obj);
                    return;
                }
                Some("diff_url") => {
                    if let Some(snap_data) = obj.get("snapshot").and_then(|v| v.as_object()) {
                        println!("{}", color::bold("Snapshot diff:"));
                        print_snapshot_diff(snap_data);
                    }
                    if let Some(ss_data) = obj.get("screenshot").and_then(|v| v.as_object()) {
                        println!("\n{}", color::bold("Screenshot diff:"));
                        print_screenshot_diff(ss_data);
                    }
                    return;
                }
                _ => {}
            }
        }
        let origin = data.get("origin").and_then(|v| v.as_str());
        // Snapshot
        if let Some(snapshot) = data.get("snapshot").and_then(|v| v.as_str()) {
            print_with_boundaries(snapshot, origin, opts);
            return;
        }
        // Title
        if let Some(title) = data.get("title").and_then(|v| v.as_str()) {
            println!("{}", title);
            return;
        }
        // Text
        if let Some(text) = data.get("text").and_then(|v| v.as_str()) {
            print_with_boundaries(text, origin, opts);
            return;
        }
        // HTML
        if let Some(html) = data.get("html").and_then(|v| v.as_str()) {
            print_with_boundaries(html, origin, opts);
            return;
        }
        // Value
        if let Some(value) = data.get("value").and_then(|v| v.as_str()) {
            println!("{}", value);
            return;
        }
        // Count
        if let Some(count) = data.get("count").and_then(|v| v.as_i64()) {
            println!("{}", count);
            return;
        }
        // Boolean results
        if let Some(visible) = data.get("visible").and_then(|v| v.as_bool()) {
            println!("{}", visible);
            return;
        }
        if let Some(enabled) = data.get("enabled").and_then(|v| v.as_bool()) {
            println!("{}", enabled);
            return;
        }
        if let Some(checked) = data.get("checked").and_then(|v| v.as_bool()) {
            println!("{}", checked);
            return;
        }
        // Eval result
        if let Some(result) = data.get("result") {
            let formatted = serde_json::to_string_pretty(result).unwrap_or_default();
            print_with_boundaries(&formatted, origin, opts);
            return;
        }
        // iOS Devices
        if let Some(devices) = data.get("devices").and_then(|v| v.as_array()) {
            if devices.is_empty() {
                println!("No iOS devices available. Open Xcode to download simulator runtimes.");
                return;
            }

            // Separate real devices from simulators
            let real_devices: Vec<_> = devices
                .iter()
                .filter(|d| {
                    d.get("isRealDevice")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                })
                .collect();
            let simulators: Vec<_> = devices
                .iter()
                .filter(|d| {
                    !d.get("isRealDevice")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                })
                .collect();

            if !real_devices.is_empty() {
                println!("Connected Devices:\n");
                for device in real_devices.iter() {
                    let name = device
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown");
                    let runtime = device.get("runtime").and_then(|v| v.as_str()).unwrap_or("");
                    let udid = device.get("udid").and_then(|v| v.as_str()).unwrap_or("");
                    println!("  {} {} ({})", color::green("●"), name, runtime);
                    println!("    {}", color::dim(udid));
                }
                println!();
            }

            if !simulators.is_empty() {
                println!("Simulators:\n");
                for device in simulators.iter() {
                    let name = device
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown");
                    let runtime = device.get("runtime").and_then(|v| v.as_str()).unwrap_or("");
                    let state = device
                        .get("state")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown");
                    let udid = device.get("udid").and_then(|v| v.as_str()).unwrap_or("");
                    let state_indicator = if state == "Booted" {
                        color::green("●")
                    } else {
                        color::dim("○")
                    };
                    println!("  {} {} ({})", state_indicator, name, runtime);
                    println!("    {}", color::dim(udid));
                }
            }
            return;
        }
        // Tabs
        if let Some(tabs) = data.get("tabs").and_then(|v| v.as_array()) {
            for (i, tab) in tabs.iter().enumerate() {
                let title = tab
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Untitled");
                let url = tab.get("url").and_then(|v| v.as_str()).unwrap_or("");
                let active = tab.get("active").and_then(|v| v.as_bool()).unwrap_or(false);
                let marker = if active {
                    color::cyan("→")
                } else {
                    " ".to_string()
                };
                println!("{} [{}] {} - {}", marker, i, title, url);
                if let Some(target_id) = tab.get("targetId").and_then(|v| v.as_str()) {
                    let session_id = tab.get("sessionId").and_then(|v| v.as_str()).unwrap_or("");
                    println!(
                        "    {} {}  {} {}",
                        color::dim("targetId:"),
                        color::dim(target_id),
                        color::dim("sessionId:"),
                        color::dim(session_id)
                    );
                }
            }
            return;
        }
        // Console logs
        if let Some(logs) = data.get("messages").and_then(|v| v.as_array()) {
            if opts.content_boundaries {
                let mut console_output = String::new();
                for log in logs {
                    let level = log.get("type").and_then(|v| v.as_str()).unwrap_or("log");
                    let text = log.get("text").and_then(|v| v.as_str()).unwrap_or("");
                    console_output.push_str(&format!(
                        "{} {}\n",
                        color::console_level_prefix(level),
                        text
                    ));
                }
                if console_output.ends_with('\n') {
                    console_output.pop();
                }
                print_with_boundaries(&console_output, origin, opts);
            } else {
                for log in logs {
                    let level = log.get("type").and_then(|v| v.as_str()).unwrap_or("log");
                    let text = log.get("text").and_then(|v| v.as_str()).unwrap_or("");
                    println!("{} {}", color::console_level_prefix(level), text);
                }
            }
            return;
        }
        // Errors
        if let Some(errors) = data.get("errors").and_then(|v| v.as_array()) {
            for err in errors {
                let msg = err.get("message").and_then(|v| v.as_str()).unwrap_or("");
                println!("{} {}", color::error_indicator(), msg);
            }
            return;
        }
        // Cookies
        if let Some(cookies) = data.get("cookies").and_then(|v| v.as_array()) {
            for cookie in cookies {
                let name = cookie.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let value = cookie.get("value").and_then(|v| v.as_str()).unwrap_or("");
                println!("{}={}", name, value);
            }
            return;
        }
        // Network requests
        if let Some(requests) = data.get("requests").and_then(|v| v.as_array()) {
            if requests.is_empty() {
                println!("No requests captured");
            } else {
                for req in requests {
                    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
                    let url = req.get("url").and_then(|v| v.as_str()).unwrap_or("");
                    let resource_type = req
                        .get("resourceType")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let request_id = req.get("requestId").and_then(|v| v.as_str()).unwrap_or("");
                    let status = req.get("status").and_then(|v| v.as_i64());
                    match status {
                        Some(s) => println!(
                            "[{}] {} {} ({}) {}",
                            request_id, method, url, resource_type, s
                        ),
                        None => println!("[{}] {} {} ({})", request_id, method, url, resource_type),
                    }
                }
            }
            return;
        }
        // Cleared (cookies, console, or request log)
        if let Some(cleared) = data.get("cleared").and_then(|v| v.as_bool()) {
            if cleared {
                let label = match action {
                    Some("cookies_clear") => "Cookies cleared",
                    Some("console") => "Console log cleared",
                    _ => "Request log cleared",
                };
                println!("{} {}", color::success_indicator(), label);
                return;
            }
        }
        // Bounding box
        if let Some(box_data) = data.get("box") {
            println!(
                "{}",
                serde_json::to_string_pretty(box_data).unwrap_or_default()
            );
            return;
        }
        // Element styles
        if let Some(elements) = data.get("elements").and_then(|v| v.as_array()) {
            for (i, el) in elements.iter().enumerate() {
                let tag = el.get("tag").and_then(|v| v.as_str()).unwrap_or("?");
                let text = el.get("text").and_then(|v| v.as_str()).unwrap_or("");
                println!("[{}] {} \"{}\"", i, tag, text);

                if let Some(box_data) = el.get("box") {
                    let w = box_data.get("width").and_then(|v| v.as_i64()).unwrap_or(0);
                    let h = box_data.get("height").and_then(|v| v.as_i64()).unwrap_or(0);
                    let x = box_data.get("x").and_then(|v| v.as_i64()).unwrap_or(0);
                    let y = box_data.get("y").and_then(|v| v.as_i64()).unwrap_or(0);
                    println!("    box: {}x{} at ({}, {})", w, h, x, y);
                }

                if let Some(styles) = el.get("styles") {
                    let font_size = styles
                        .get("fontSize")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let font_weight = styles
                        .get("fontWeight")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let font_family = styles
                        .get("fontFamily")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let color = styles.get("color").and_then(|v| v.as_str()).unwrap_or("");
                    let bg = styles
                        .get("backgroundColor")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let radius = styles
                        .get("borderRadius")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");

                    println!("    font: {} {} {}", font_size, font_weight, font_family);
                    println!("    color: {}", color);
                    println!("    background: {}", bg);
                    if radius != "0px" {
                        println!("    border-radius: {}", radius);
                    }
                }
                println!();
            }
            return;
        }
        // Closed (browser or tab)
        if data.get("closed").is_some() {
            let label = match (
                action,
                data.get("disposition").and_then(serde_json::Value::as_str),
                data.get("taskRetained")
                    .and_then(serde_json::Value::as_bool),
            ) {
                (Some("tab_close"), _, _) => "Tab closed",
                (_, Some("browser_preserved"), Some(true)) => "Browser and task preserved",
                (_, Some("browser_preserved"), _) => "Task closed; browser preserved",
                _ => "Browser closed",
            };
            println!("{} {}", color::success_indicator(), label);
            return;
        }
        // Started actions (profiling, HAR, recording)
        if let Some(started) = data.get("started").and_then(|v| v.as_bool()) {
            if started {
                match action {
                    Some("profiler_start") => {
                        println!("{} Profiling started", color::success_indicator());
                    }
                    Some("har_start") => {
                        println!("{} HAR recording started", color::success_indicator());
                    }
                    _ => {
                        if let Some(path) = data.get("path").and_then(|v| v.as_str()) {
                            println!("{} Recording started: {}", color::success_indicator(), path);
                        } else {
                            println!("{} Recording started", color::success_indicator());
                        }
                    }
                }
                return;
            }
        }
        // Recording restart (has "stopped" field - from recording_restart action)
        if data.get("stopped").is_some() {
            let path = data
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            if let Some(prev_path) = data.get("previousPath").and_then(|v| v.as_str()) {
                println!(
                    "{} Recording restarted: {} (previous saved to {})",
                    color::success_indicator(),
                    path,
                    prev_path
                );
            } else {
                println!("{} Recording started: {}", color::success_indicator(), path);
            }
            return;
        }
        // Recording stop (has "frames" field - from recording_stop action)
        if data.get("frames").is_some() {
            if let Some(path) = data.get("path").and_then(|v| v.as_str()) {
                if let Some(error) = data.get("error").and_then(|v| v.as_str()) {
                    println!(
                        "{} Recording saved to {} - {}",
                        color::warning_indicator(),
                        path,
                        error
                    );
                } else {
                    println!("{} Recording saved to {}", color::success_indicator(), path);
                }
            } else {
                println!("{} Recording stopped", color::success_indicator());
            }
            return;
        }
        // Download response (has "suggestedFilename" or "filename" field)
        if data.get("suggestedFilename").is_some() || data.get("filename").is_some() {
            if let Some(path) = data.get("path").and_then(|v| v.as_str()) {
                let filename = data
                    .get("suggestedFilename")
                    .or_else(|| data.get("filename"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if filename.is_empty() {
                    println!(
                        "{} Downloaded to {}",
                        color::success_indicator(),
                        color::green(path)
                    );
                } else {
                    println!(
                        "{} Downloaded to {} ({})",
                        color::success_indicator(),
                        color::green(path),
                        filename
                    );
                }
                return;
            }
        }
        // Trace stop without path
        if data.get("traceStopped").is_some() {
            println!("{} Trace stopped", color::success_indicator());
            return;
        }
        // Path-based operations (screenshot/pdf/trace/har/download/state/video)
        if let Some(path) = data.get("path").and_then(|v| v.as_str()) {
            match action.unwrap_or("") {
                "screenshot" => {
                    println!(
                        "{} Screenshot saved to {}",
                        color::success_indicator(),
                        color::green(path)
                    );
                    if let Some(annotations) = data.get("annotations").and_then(|v| v.as_array()) {
                        for ann in annotations {
                            let num = ann.get("number").and_then(|n| n.as_u64()).unwrap_or(0);
                            let ref_id = ann.get("ref").and_then(|r| r.as_str()).unwrap_or("");
                            let role = ann.get("role").and_then(|r| r.as_str()).unwrap_or("");
                            let name = ann.get("name").and_then(|n| n.as_str()).unwrap_or("");
                            if name.is_empty() {
                                println!(
                                    "   {} @{} {}",
                                    color::dim(&format!("[{}]", num)),
                                    ref_id,
                                    role,
                                );
                            } else {
                                println!(
                                    "   {} @{} {} {:?}",
                                    color::dim(&format!("[{}]", num)),
                                    ref_id,
                                    role,
                                    name,
                                );
                            }
                        }
                    }
                }
                "pdf" => println!(
                    "{} PDF saved to {}",
                    color::success_indicator(),
                    color::green(path)
                ),
                "trace_stop" => println!(
                    "{} Trace saved to {}",
                    color::success_indicator(),
                    color::green(path)
                ),
                "profiler_stop" => println!(
                    "{} Profile saved to {} ({} events)",
                    color::success_indicator(),
                    color::green(path),
                    data.get("eventCount").and_then(|c| c.as_u64()).unwrap_or(0)
                ),
                "har_stop" => println!(
                    "{} HAR saved to {} ({} requests)",
                    color::success_indicator(),
                    color::green(path),
                    data.get("requestCount")
                        .and_then(|c| c.as_u64())
                        .unwrap_or(0)
                ),
                "download" | "waitfordownload" => println!(
                    "{} Download saved to {}",
                    color::success_indicator(),
                    color::green(path)
                ),
                "video_stop" => println!(
                    "{} Video saved to {}",
                    color::success_indicator(),
                    color::green(path)
                ),
                "state_save" => println!(
                    "{} State saved to {}",
                    color::success_indicator(),
                    color::green(path)
                ),
                "state_load" => {
                    if let Some(note) = data.get("note").and_then(|v| v.as_str()) {
                        println!("{}", note);
                    }
                    println!(
                        "{} State path set to {}",
                        color::success_indicator(),
                        color::green(path)
                    );
                }
                // video_start and other commands that provide a path with a note
                "video_start" => {
                    if let Some(note) = data.get("note").and_then(|v| v.as_str()) {
                        println!("{}", note);
                    }
                    println!("Path: {}", path);
                }
                _ => println!(
                    "{} Saved to {}",
                    color::success_indicator(),
                    color::green(path)
                ),
            }
            return;
        }

        // State list
        if let Some(files) = data.get("files").and_then(|v| v.as_array()) {
            if let Some(dir) = data.get("directory").and_then(|v| v.as_str()) {
                println!("{}", color::bold(&format!("Saved states in {}", dir)));
            }
            if files.is_empty() {
                println!("{}", color::dim("  No state files found"));
            } else {
                for file in files {
                    let filename = file.get("filename").and_then(|v| v.as_str()).unwrap_or("");
                    let size = file.get("size").and_then(|v| v.as_i64()).unwrap_or(0);
                    let modified = file.get("modified").and_then(|v| v.as_str()).unwrap_or("");
                    let encrypted = file
                        .get("encrypted")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let size_str = if size > 1024 {
                        format!("{:.1}KB", size as f64 / 1024.0)
                    } else {
                        format!("{}B", size)
                    };
                    let date_str = modified.split('T').next().unwrap_or(modified);
                    let enc_str = if encrypted { " [encrypted]" } else { "" };
                    println!(
                        "  {} {}",
                        filename,
                        color::dim(&format!("({}, {}){}", size_str, date_str, enc_str))
                    );
                }
            }
            return;
        }

        // State rename
        if let Some(true) = data.get("renamed").and_then(|v| v.as_bool()) {
            let old_name = data.get("oldName").and_then(|v| v.as_str()).unwrap_or("");
            let new_name = data.get("newName").and_then(|v| v.as_str()).unwrap_or("");
            println!(
                "{} Renamed {} -> {}",
                color::success_indicator(),
                old_name,
                new_name
            );
            return;
        }

        // State clear
        if let Some(cleared) = data.get("cleared").and_then(|v| v.as_i64()) {
            println!(
                "{} Cleared {} state file(s)",
                color::success_indicator(),
                cleared
            );
            return;
        }

        // State show summary
        if let Some(summary) = data.get("summary") {
            let cookies = summary.get("cookies").and_then(|v| v.as_i64()).unwrap_or(0);
            let origins = summary.get("origins").and_then(|v| v.as_i64()).unwrap_or(0);
            let encrypted = data
                .get("encrypted")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let enc_str = if encrypted { " (encrypted)" } else { "" };
            println!("State file summary{}:", enc_str);
            println!("  Cookies: {}", cookies);
            println!("  Origins with localStorage: {}", origins);
            return;
        }

        // State clean
        if let Some(cleaned) = data.get("cleaned").and_then(|v| v.as_i64()) {
            println!(
                "{} Cleaned {} old state file(s)",
                color::success_indicator(),
                cleaned
            );
            return;
        }

        // Informational note
        if let Some(note) = data.get("note").and_then(|v| v.as_str()) {
            println!("{}", note);
            return;
        }
        // Auth list
        if let Some(profiles) = data.get("profiles").and_then(|v| v.as_array()) {
            if profiles.is_empty() {
                println!("{}", color::dim("No auth profiles saved"));
            } else {
                println!("{}", color::bold("Auth profiles:"));
                for p in profiles {
                    let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let url = p.get("url").and_then(|v| v.as_str()).unwrap_or("");
                    let user = p.get("username").and_then(|v| v.as_str()).unwrap_or("");
                    println!(
                        "  {} {} {}",
                        color::green(name),
                        color::dim(user),
                        color::dim(url)
                    );
                }
            }
            return;
        }

        // Auth show
        if let Some(profile) = data.get("profile").and_then(|v| v.as_object()) {
            let name = profile.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let url = profile.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let user = profile
                .get("username")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let created = profile
                .get("createdAt")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let last_login = profile.get("lastLoginAt").and_then(|v| v.as_str());
            println!("Name: {}", name);
            println!("URL: {}", url);
            println!("Username: {}", user);
            println!("Created: {}", created);
            if let Some(ll) = last_login {
                println!("Last login: {}", ll);
            }
            return;
        }

        // Auth save/update/login/delete
        if data.get("saved").and_then(|v| v.as_bool()).unwrap_or(false) {
            let name = data.get("name").and_then(|v| v.as_str()).unwrap_or("");
            println!(
                "{} Auth profile '{}' saved",
                color::success_indicator(),
                name
            );
            return;
        }
        if data
            .get("updated")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            && !data.get("saved").and_then(|v| v.as_bool()).unwrap_or(false)
        {
            let name = data.get("name").and_then(|v| v.as_str()).unwrap_or("");
            println!(
                "{} Auth profile '{}' updated",
                color::success_indicator(),
                name
            );
            return;
        }
        if data
            .get("loggedIn")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            let name = data.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(title) = data.get("title").and_then(|v| v.as_str()) {
                println!(
                    "{} Logged in as '{}' - {}",
                    color::success_indicator(),
                    name,
                    title
                );
            } else {
                println!("{} Logged in as '{}'", color::success_indicator(), name);
            }
            return;
        }
        if data
            .get("deleted")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            if let Some(name) = data.get("name").and_then(|v| v.as_str()) {
                println!(
                    "{} Auth profile '{}' deleted",
                    color::success_indicator(),
                    name
                );
                return;
            }
        }

        // Confirmation required (for orchestrator use)
        if data
            .get("confirmation_required")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            let category = data.get("category").and_then(|v| v.as_str()).unwrap_or("");
            let description = data
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let cid = data
                .get("confirmation_id")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            println!("Confirmation required:");
            println!("  {}: {}", category, description);
            println!("  Run: agent-browser confirm {}", cid);
            println!("  Or:  agent-browser deny {}", cid);
            return;
        }
        if data
            .get("confirmed")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            println!("{} Action confirmed", color::success_indicator());
            return;
        }
        if data
            .get("denied")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            println!("{} Action denied", color::success_indicator());
            return;
        }

        // Default success
        println!("{} Done", color::success_indicator());
    }

    print_warning(resp);
}

fn print_warning(resp: &Response) {
    if let Some(ref warning) = resp.warning {
        eprintln!("{} {}", color::warning_indicator(), warning);
    }
}

/// Print command-specific help. Returns true if help was printed, false if command unknown.
pub fn print_command_help(command: &str) -> bool {
    let help = match command {
        // === Navigation ===
        "open" | "goto" | "navigate" => {
            r##"
agent-browser open - Navigate to a URL

Usage: agent-browser open <url>

Navigates the browser to the specified URL. If no protocol is provided,
https:// is automatically prepended.

Aliases: goto, navigate

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session
  --headers <json>     Set HTTP headers (scoped to this origin)
  --headed             Show browser window
  --browser-host <host> Launch host hint for a fresh daemon
  --view-stream-provider <provider> Remote view provider metadata
  --control-input-provider <provider> Remote control-input metadata
  --display-isolation <policy> Remote display allocation policy

Examples:
  agent-browser open example.com
  agent-browser open https://github.com
  agent-browser open localhost:3000
  agent-browser open api.example.com --headers '{"Authorization": "Bearer token"}'
    # ^ Headers only sent to api.example.com, not other domains
"##
        }
        "back" => {
            r##"
agent-browser back - Navigate back in history

Usage: agent-browser back

Goes back one page in the browser history, equivalent to clicking
the browser's back button.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser back
"##
        }
        "forward" => {
            r##"
agent-browser forward - Navigate forward in history

Usage: agent-browser forward

Goes forward one page in the browser history, equivalent to clicking
the browser's forward button.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser forward
"##
        }
        "reload" => {
            r##"
agent-browser reload - Reload the current page

Usage: agent-browser reload

Reloads the current page, equivalent to pressing F5 or clicking
the browser's reload button.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser reload
"##
        }

        // === Core Actions ===
        "click" => {
            r##"
agent-browser click - Click an element

Usage: agent-browser click <selector> [--new-tab] [--capture-clipboard-write]

Clicks on the specified element. The selector can be a CSS selector,
XPath, or an element reference from snapshot (e.g., @e1).
Button activation includes pointer press/release for pointer-down menus.
Read back the resulting page state to verify the site effect.

Options:
  --new-tab            Open link in a new tab instead of navigating current tab
                       (only works on elements with href attribute)
  --capture-clipboard-write
                       Explicitly capture the last Clipboard.writeText payload
                       during the click (4096-character response cap)

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser click "#submit-button"
  agent-browser click @e1
  agent-browser click "button.primary"
  agent-browser click "//button[@type='submit']"
  agent-browser click @e3 --new-tab
  agent-browser click @e4 --capture-clipboard-write --json
"##
        }
        "dblclick" => {
            r##"
agent-browser dblclick - Double-click an element

Usage: agent-browser dblclick <selector>

Double-clicks on the specified element. Useful for text selection
or triggering double-click handlers.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser dblclick "#editable-text"
  agent-browser dblclick @e5
"##
        }
        "fill" => {
            r##"
agent-browser fill - Clear and fill an input field

Usage: agent-browser fill <selector> <text>

Clears the input field and fills it with the specified text.
This replaces any existing content in the field.
Native date inputs use YYYY-MM-DD and emit input/change events.
Invalid dates and non-writable date inputs return errors.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser fill "#email" "user@example.com"
  agent-browser fill @e3 "Hello World"
  agent-browser fill "input[name='search']" "query"
"##
        }
        "type" => {
            r##"
agent-browser type - Type text into an element

Usage: agent-browser type <selector> <text>

Types text into the specified element character by character.
Unlike fill, this does not clear existing content first.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser type "#search" "hello"
  agent-browser type @e2 "additional text"

See Also:
  For typing into contenteditable editors (Lexical, ProseMirror, etc.)
  without a selector, use 'keyboard type' instead:
    agent-browser keyboard type "# My Heading"
"##
        }
        "hover" => {
            r##"
agent-browser hover - Hover over an element

Usage: agent-browser hover <selector>

Moves the mouse to hover over the specified element. Useful for
triggering hover states or dropdown menus.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser hover "#dropdown-trigger"
  agent-browser hover @e4
"##
        }
        "focus" => {
            r##"
agent-browser focus - Focus an element

Usage: agent-browser focus <selector>

Sets keyboard focus to the specified element.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser focus "#input-field"
  agent-browser focus @e2
"##
        }
        "check" => {
            r##"
agent-browser check - Check a checkbox

Usage: agent-browser check <selector>

Checks a checkbox element. If already checked, no action is taken.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser check "#terms-checkbox"
  agent-browser check @e7
"##
        }
        "uncheck" => {
            r##"
agent-browser uncheck - Uncheck a checkbox

Usage: agent-browser uncheck <selector>

Unchecks a checkbox element. If already unchecked, no action is taken.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser uncheck "#newsletter-opt-in"
  agent-browser uncheck @e8
"##
        }
        "select" => {
            r##"
agent-browser select - Select a dropdown option

Usage: agent-browser select <selector> <value...>

Selects one or more options in a <select> dropdown by value.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser select "#country" "US"
  agent-browser select @e5 "option2"
  agent-browser select "#menu" "opt1" "opt2" "opt3"
"##
        }
        "drag" => {
            r##"
agent-browser drag - Drag and drop

Usage: agent-browser drag <source> <target>

Drags an element from source to target location.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser drag "#draggable" "#drop-zone"
  agent-browser drag @e1 @e2
"##
        }
        "upload" => {
            r##"
agent-browser upload - Upload files

Usage: agent-browser upload <selector> <files...>

Uploads one or more files to a file input element.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser upload "#file-input" ./document.pdf
  agent-browser upload @e3 ./image1.png ./image2.png
"##
        }
        "download" => {
            r##"
agent-browser download - Download a file by clicking an element

Usage: agent-browser download <selector> <path>

Clicks an element that triggers a download and saves the file to the specified path.
Preserves the browser download policy and peer destinations. Only the requested
target's completed download is delivered. Existing destination files are preserved.
You can retry immediately if completion is uncertain. A copy may already exist.
Check browser Downloads and the destination to recover it, or use a new filename.
Uses the current browser process; no historical owner binding is required.
Ordinary task continuation reconciles interrupted publication of its live browser.
Ordinary updates ignore malformed launch history and unchanged peer release fences.
Local browser process proof is required for artifact delivery.
Qualified local attachments preserve original process/endpoint proof without
child-process ownership. Changed or unverified sources remain unavailable.

Arguments:
  selector             Element to click (CSS selector or @ref)
  path                 Path where the downloaded file will be saved

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser download "#download-btn" ./file.pdf
  agent-browser download @e5 ./report.xlsx
  agent-browser download "a[href$='.zip']" ./archive.zip
"##
        }

        // === Keyboard ===
        "press" | "key" => {
            r##"
agent-browser press - Press a key or key combination

Usage: agent-browser press <key>

Presses a key or key combination. Supports special keys and modifiers.

Aliases: key

Special Keys:
  Enter, Tab, Escape, Backspace, Delete, Space
  ArrowUp, ArrowDown, ArrowLeft, ArrowRight
  Home, End, PageUp, PageDown
  F1-F12

Modifiers (combine with +):
  Control, Alt, Shift, Meta

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser press Enter
  agent-browser press Tab
  agent-browser press Control+a
  agent-browser press Control+Shift+s
  agent-browser press Escape
"##
        }
        "keydown" => {
            r##"
agent-browser keydown - Press a key down (without release)

Usage: agent-browser keydown <key>

Presses a key down without releasing it. Use keyup to release.
Useful for holding modifier keys.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser keydown Shift
  agent-browser keydown Control
"##
        }
        "keyup" => {
            r##"
agent-browser keyup - Release a key

Usage: agent-browser keyup <key>

Releases a key that was pressed with keydown.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser keyup Shift
  agent-browser keyup Control
"##
        }
        "keyboard" => {
            r##"
agent-browser keyboard - Raw keyboard input (no selector needed)

Usage: agent-browser keyboard <subcommand> <text>

Sends keyboard input to whatever element currently has focus.
Unlike 'type' which requires a selector, 'keyboard' operates on
the current focus — essential for contenteditable editors like
Lexical, ProseMirror, CodeMirror, and Monaco.

Subcommands:
  type <text>          Type text character-by-character with real
                       key events (keydown, keypress, keyup per char)
  inserttext <text>    Insert text without key events (like paste)

Note: For key combos (Enter, Control+a), use the 'press' command
directly — it already operates on the current focus.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser keyboard type "Hello, World!"
  agent-browser keyboard type "# My Heading"
  agent-browser keyboard inserttext "pasted content"

Use Cases:
  # Type into a Lexical/ProseMirror contenteditable editor:
  agent-browser click "[contenteditable]"
  agent-browser keyboard type "# My Heading"
  agent-browser press Enter
  agent-browser keyboard type "Some paragraph text"
"##
        }

        // === Scroll ===
        "scroll" => {
            r##"
agent-browser scroll - Scroll the page

Usage: agent-browser scroll [direction] [amount] [options]

Scrolls the page or a specific element in the specified direction.

Arguments:
  direction            up, down, left, right (default: down)
  amount               Pixels to scroll (default: 300)

Options:
  -s, --selector <sel> CSS selector for a scrollable container

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser scroll
  agent-browser scroll down 500
  agent-browser scroll up 200
  agent-browser scroll left 100
  agent-browser scroll down 500 --selector "div.scroll-container"
"##
        }
        "scrollintoview" | "scrollinto" => {
            r##"
agent-browser scrollintoview - Scroll element into view

Usage: agent-browser scrollintoview <selector>

Scrolls the page until the specified element is visible in the viewport.

Aliases: scrollinto

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser scrollintoview "#footer"
  agent-browser scrollintoview @e15
"##
        }

        // === Wait ===
        "wait" => {
            r##"
agent-browser wait - Wait for condition

Usage: agent-browser wait <selector|ms|option>

Waits for an element to appear, a timeout, or other conditions.

Modes:
  <selector>           Wait for element to appear
  <ms>                 Wait for specified milliseconds
  --url <pattern>      Wait for URL to match pattern
  --load <state>       Wait for load state (load, domcontentloaded, networkidle)
  --fn <expression>    Wait for JavaScript expression to be truthy
  --text <text>        Wait for text to appear on page (substring match)
  --download [path]    Wait for a download to complete (optionally save to path)

Download Options (with --download):
  --timeout <ms>       Timeout in milliseconds for download to start

Wait for text to disappear:
  Use --fn or --state hidden to wait for text or elements to go away:
  wait --fn "!document.body.innerText.includes('Loading...')"
  wait "#spinner" --state hidden
  wait @e5 --state detached

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser wait "#loading-spinner"
  agent-browser wait 2000
  agent-browser wait --url "**/dashboard"
  agent-browser wait --load networkidle
  agent-browser wait --fn "window.appReady === true"
  agent-browser wait --text "Welcome back"
  agent-browser wait --download ./file.pdf
  agent-browser wait --download ./report.xlsx --timeout 30000
  agent-browser wait --fn "!document.body.innerText.includes('Loading...')"
"##
        }

        // === Screenshot/PDF ===
        "screenshot" => {
            r##"
agent-browser screenshot - Take a screenshot

Usage: agent-browser screenshot [selector] [path]

Captures a screenshot of the current page. If no path is provided,
saves to a temporary directory with a generated filename.

Options:
  --full, -f           Capture full page (not just viewport)
  --annotate           Overlay numbered labels on interactive elements.
                       Each label [N] corresponds to ref @eN from snapshot.
                       Prints a legend mapping labels to element roles/names.
                       With --json, annotations are included in the response.
                       Supported on Chromium and Lightpanda.
  --screenshot-dir <path>  Default output directory for screenshots
                       (or AGENT_BROWSER_SCREENSHOT_DIR env)
  --screenshot-quality <0-100>  JPEG quality (0-100, only applies to jpeg format)
                       (or AGENT_BROWSER_SCREENSHOT_QUALITY env)
  --screenshot-format <fmt>  Image format: png (default) or jpeg
                       (or AGENT_BROWSER_SCREENSHOT_FORMAT env)

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser screenshot
  agent-browser screenshot ./screenshot.png
  agent-browser screenshot --full ./full-page.png
  agent-browser screenshot --annotate              # Labeled screenshot + legend
  agent-browser screenshot --annotate ./page.png   # Save annotated screenshot
  agent-browser screenshot --annotate --json       # JSON output with annotations
  agent-browser screenshot --screenshot-dir ./shots # Save to custom directory
  agent-browser screenshot --screenshot-format jpeg --screenshot-quality 80
"##
        }
        "pdf" => {
            r##"
agent-browser pdf - Save page as PDF

Usage: agent-browser pdf <path>

Saves the current page as a PDF file.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser pdf ./page.pdf
  agent-browser pdf ~/Documents/report.pdf
"##
        }

        // === Snapshot ===
        "snapshot" => {
            r##"
agent-browser snapshot - Get accessibility tree snapshot

Usage: agent-browser snapshot [options]

Returns an accessibility tree representation of the page with element
references (like @e1, @e2) that can be used in subsequent commands.
Designed for AI agents to understand page structure.

Options:
  -i, --interactive    Only include interactive elements
  -u, --urls           Include href URLs for link elements
  -c, --compact        Remove empty structural elements
  -d, --depth <n>      Limit tree depth
  -s, --selector <sel> Scope snapshot to CSS selector

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser snapshot
  agent-browser snapshot -i
  agent-browser snapshot -i --urls
  agent-browser snapshot --compact --depth 5
  agent-browser snapshot -s "#main-content"
"##
        }

        // === Eval ===
        "eval" => {
            r##"
agent-browser eval - Execute JavaScript

Usage: agent-browser eval [options] <script>

Executes JavaScript code in the browser context and returns the result.

Options:
  -b, --base64         Decode script from base64 (avoids shell escaping issues)
  --stdin              Read script from stdin (useful for heredocs/multiline)

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser eval "document.title"
  agent-browser eval "window.location.href"
  agent-browser eval "document.querySelectorAll('a').length"
  agent-browser eval -b "ZG9jdW1lbnQudGl0bGU="

  # Read from stdin with heredoc
  cat <<'EOF' | agent-browser eval --stdin
  const links = document.querySelectorAll('a');
  links.length;
  EOF
"##
        }

        // === Close ===
        "close" | "quit" | "exit" => {
            r##"
agent-browser close - Close the browser

Usage: agent-browser close [options]

Closes the browser instance for the current session.

Aliases: quit, exit

Options:
  --all                Close all active sessions

`close --all` is global and cannot be combined with an explicit `--session`.
Unreachable daemons are signaled only when recorded process identity matches.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser close
  agent-browser close --session mysession
  agent-browser close --all
"##
        }

        // === Runtime executable handoff ===
        "handoff" => {
            r##"
agent-browser handoff - Transfer a live browser to a replacement daemon

Usage: agent-browser handoff <prepare|resume|abort|rollback|finalize>
       agent-browser handoff resume --source-session <session> [--logical-browser-id session:<session>]

Subcommands:
  prepare    Keep the old daemon authoritative and propose a candidate session
  resume     Attach the candidate observation, verify retained identity, and
             commit the next owner generation
  abort      Cancel the matching proposal before candidate commit
  rollback   Reverse a committed candidate to the old owner at a new generation
  finalize   Relinquish and stop the old daemon after candidate commit

This command is used by the canonical workstation transaction and runtime interlock.
The browser process, DevTools port, profile, and open tabs remain live during
the changeover. A later normal `close` still shuts down an owned browser.
If prepare returns prepared=false and browserPresent=false, no browser transfer
candidate exists. Retained handoff evidence and profile data stay preserved.
On Linux, inspect the existing preserve-mode recovery plan before retrying:
  agent-browser install workstation --dry-run --runtime-replacement-policy preserve --json
Local browser absence does not prove peer browsers or unresolved effects absent.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser --session work handoff prepare
  agent-browser --session <candidate> handoff resume --source-session work
  agent-browser --session <candidate> handoff resume --source-session orphan-prior --logical-browser-id session:work
  agent-browser --session work handoff abort
  agent-browser --session <candidate> handoff rollback --source-session work
  agent-browser --session work handoff finalize
"##
        }

        // === Inspect ===
        "inspect" => {
            r##"
agent-browser inspect - Open Chrome DevTools for the active page

Starts a local WebSocket proxy and opens Chrome's DevTools frontend in your
default browser. The proxy routes DevTools traffic through the daemon's
existing CDP connection, so both DevTools and agent-browser commands work
simultaneously.

Usage: agent-browser inspect

Examples:
  agent-browser open example.com
  agent-browser inspect          # opens DevTools in your browser
  agent-browser click "Submit"   # commands still work while DevTools is open
"##
        }

        // === Get ===
        "get" => {
            r##"
agent-browser get - Retrieve information from elements or page

Usage: agent-browser get <subcommand> [args]

Retrieves various types of information from elements or the page.

Subcommands:
  text <selector>            Get text content of element
  html <selector>            Get inner HTML of element
  value <selector>           Get value of input element
  attr <selector> <name>     Get attribute value
  title                      Get page title
  url                        Get current URL
  browser-pid                Get local browser process PID
  count <selector>           Count matching elements
  box <selector>             Get bounding box (x, y, width, height)
  styles <selector>          Get computed styles of elements
  cdp-url                    Get Chrome DevTools Protocol WebSocket URL

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser get text @e1
  agent-browser get html "#content"
  agent-browser get value "#email-input"
  agent-browser get browser-pid
  agent-browser get attr "#link" href
  agent-browser get title
  agent-browser get url
  agent-browser get count "li.item"
  agent-browser get box "#header"
  agent-browser get styles "button"
  agent-browser get styles @e1
"##
        }

        // === Is ===
        "is" => {
            r##"
agent-browser is - Check element state

Usage: agent-browser is <subcommand> <selector>

Checks the state of an element and returns true/false.

Subcommands:
  visible <selector>   Check if element is visible
  enabled <selector>   Check if element is enabled (not disabled)
  checked <selector>   Check if checkbox/radio is checked

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser is visible "#modal"
  agent-browser is enabled "#submit-btn"
  agent-browser is checked "#agree-checkbox"
"##
        }

        // === Find ===
        "find" => {
            r##"
agent-browser find - Find and interact with elements by locator

Usage: agent-browser find <locator> <value> [action] [text]

Finds elements using semantic locators and optionally performs an action.

Locators:
  role <role>              Find by ARIA role (--name <n>, --exact)
  text <text>              Find by text content (--exact)
  label <label>            Find by associated label (--exact)
  placeholder <text>       Find by placeholder text (--exact)
  alt <text>               Find by alt text (--exact)
  title <text>             Find by title attribute (--exact)
  testid <id>              Find by data-testid attribute
  first <selector>         First matching element
  last <selector>          Last matching element
  nth <index> <selector>   Nth matching element (0-based)

Actions (default: click):
  click, fill, type, hover, focus, check, uncheck

Options:
  --name <name>        Filter role by accessible name
  --exact              Require exact text match

Role locators use Chrome's accessibility tree rather than DOM text shortcuts.
Browser-computed names such as aria-labelledby and hidden referenced text are
therefore matched consistently with snapshots.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser find role button click --name Submit
  agent-browser find text "Sign In" click
  agent-browser find label "Email" fill "user@example.com"
  agent-browser find placeholder "Search..." type "query"
  agent-browser find testid "login-form" click
  agent-browser find first "li.item" click
  agent-browser find nth 2 ".card" hover
"##
        }

        // === Mouse ===
        "mouse" => {
            r##"
agent-browser mouse - Low-level mouse operations

Usage: agent-browser mouse <subcommand> [args]

Performs low-level mouse operations for precise control.

Subcommands:
  move <x> <y>         Move mouse to coordinates
  down [button]        Press mouse button (left, right, middle)
  up [button]          Release mouse button
  wheel <dy> [dx]      Scroll mouse wheel

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser mouse move 100 200
  agent-browser mouse down
  agent-browser mouse up
  agent-browser mouse down right
  agent-browser mouse wheel 100
  agent-browser mouse wheel -50 0
"##
        }

        // === Set ===
        "set" => {
            r##"
agent-browser set - Configure browser settings

Usage: agent-browser set <setting> [args]

Configures various browser settings and emulation options.

Settings:
  viewport <w> <h> [scale]   Set viewport size (scale = deviceScaleFactor, e.g. 2 for retina)
  device <name>              Emulate device (e.g., "iPhone 12")
  geo <lat> <lng>            Set geolocation
  offline [on|off]           Toggle offline mode
  headers <json>             Set extra HTTP headers
  credentials <user> <pass>  Set HTTP authentication
  media [dark|light]         Set color scheme preference
        [reduced-motion]     Enable reduced motion

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser set viewport 1920 1080
  agent-browser set viewport 1920 1080 2    # 2x retina
  agent-browser set device "iPhone 12"
  agent-browser set geo 37.7749 -122.4194
  agent-browser set offline on
  agent-browser set headers '{"X-Custom": "value"}'
  agent-browser set credentials admin secret123
  agent-browser set media dark
  agent-browser set media light reduced-motion
"##
        }

        // === Network ===
        "network" => {
            r##"
agent-browser network - Network interception and monitoring

Usage: agent-browser network <subcommand> [args]

Intercept, mock, or monitor network requests.

Subcommands:
  route <url> [options]      Intercept requests matching URL pattern
    --abort                  Abort matching requests
    --body <json>            Respond with custom body
  unroute [url]              Remove route (all if no URL)
  requests [options]         List captured requests
    --clear                  Clear request log
    --filter <pattern>       Filter by URL pattern
    --type <types>           Filter by resource type (comma-separated: xhr,fetch,document)
    --method <method>        Filter by HTTP method (GET, POST, etc.)
    --status <code>          Filter by status (200, 2xx, 400-499)
  request <requestId>        View full request/response detail (including body)
  har <start|stop> [path]    Record and export a HAR file

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser network route "**/api/*" --abort
  agent-browser network route "**/data.json" --body '{"mock": true}'
  agent-browser network unroute
  agent-browser network requests
  agent-browser network requests --filter "api"
  agent-browser network requests --type xhr,fetch
  agent-browser network requests --method POST --status 2xx
  agent-browser network requests --clear
  agent-browser network request 1234.5
  agent-browser network har start
  agent-browser network har stop ./capture.har
"##
        }

        // === Storage ===
        "storage" => {
            r##"
agent-browser storage - Manage web storage

Usage: agent-browser storage <type> [operation] [key] [value]

Manage localStorage and sessionStorage.

Types:
  local                localStorage
  session              sessionStorage

Operations:
  get [key]            Get all storage or specific key
  set <key> <value>    Set a key-value pair
  clear                Clear all storage

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser storage local
  agent-browser storage local get authToken
  agent-browser storage local set theme "dark"
  agent-browser storage local clear
  agent-browser storage session get userId
"##
        }

        // === Cookies ===
        "cookies" => {
            r##"
agent-browser cookies - Manage browser cookies

Usage: agent-browser cookies [operation] [args]

Manage browser cookies for the current context.

Operations:
  get                                Get all cookies (default)
  set <name> <value> [options]       Set a cookie with optional properties
  clear                              Clear all cookies

Cookie Set Options:
  --url <url>                        URL for the cookie (allows setting before page load)
  --domain <domain>                  Cookie domain (e.g., ".example.com")
  --path <path>                      Cookie path (e.g., "/api")
  --httpOnly                         Set HttpOnly flag (prevents JavaScript access)
  --secure                           Set Secure flag (HTTPS only)
  --sameSite <Strict|Lax|None>       SameSite policy
  --expires <timestamp>              Expiration time (Unix timestamp in seconds)

Note: If --url, --domain, and --path are all omitted, the cookie will be set
for the current page URL.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  # Simple cookie for current page
  agent-browser cookies set session_id "abc123"

  # Set cookie for a URL before loading it (useful for authentication)
  agent-browser cookies set session_id "abc123" --url https://app.example.com

  # Set secure, httpOnly cookie with domain and path
  agent-browser cookies set auth_token "xyz789" --domain example.com --path /api --httpOnly --secure

  # Set cookie with SameSite policy
  agent-browser cookies set tracking_consent "yes" --sameSite Strict

  # Set cookie with expiration (Unix timestamp)
  agent-browser cookies set temp_token "temp123" --expires 1735689600

  # Get all cookies
  agent-browser cookies

  # Clear all cookies
  agent-browser cookies clear
"##
        }

        // === Tabs ===
        "tab" => {
            r##"
agent-browser tab - Manage browser tabs

Usage: agent-browser tab [operation] [args]

Manage browser tabs in the current window.

For owner-managed sessions, new reconnects to the verified live browser after
an owner restart and preserves existing tabs.

Operations:
  list                 List all tabs (default)
  new [url]            Open new tab
  close [index]        Close tab (current if no index)
  <index>              Switch to tab by index

Options:
  --verbose            Include targetId and sessionId

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser tab
  agent-browser tab list
  agent-browser tab list --verbose
  agent-browser tab new
  agent-browser tab new https://example.com
  agent-browser tab 2
  agent-browser tab close
  agent-browser tab close 1
"##
        }

        // === Window ===
        "window" => {
            r##"
agent-browser window - Manage browser windows

Usage: agent-browser window <operation> [args]

Manage browser windows.

Operations:
  new [url]            Open new browser window

Options:
  --same-profile       Open the new window in the current browser profile

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser window new
  agent-browser window new https://example.com --same-profile
"##
        }

        // === Frame ===
        "frame" => {
            r##"
agent-browser frame - Switch frame context

Usage: agent-browser frame <selector|main>

Switch to an iframe or back to the main frame.

Arguments:
  <selector>           CSS selector for iframe
  main                 Switch back to main frame

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser frame "#embed-iframe"
  agent-browser frame "iframe[name='content']"
  agent-browser frame main
"##
        }

        // === Auth ===
        "auth" => {
            r##"
agent-browser auth - Manage authentication profiles

Standalone website login helpers consume the verified Auth Receipts client SDK.
Bots is not required; private discovery stays inside Auth Receipts.
SDK discoverLoginReadiness checks Auth recovery before manual unlock; permission visibility is not authority.
Extension sign-in and private-source readiness remain distinct.
auth_parent_unavailable is transport failure: inspect approvalDelivery, repair its notification connection,
then receive_credential_approval for the same requestId; current permission needs no transport-driven reapproval.
SDK verifyLoginAccess requires independent account and required organization proof.
Auth completion bookkeeping is separate; source ticket closure never proves access.
Local login workflow publication checks use the existing selector and worktree-local pre-push hook.
The focused gate never substitutes for full validation or private-site acceptance.
SDK resumeLoginContinuation extends an existing private record, preserving unknown attempts.
Callback acknowledgement is not human delivery; Wake readiness and cancellation stay separate.
SDK inspectLoginProgress reads an original loginId or requestId without private use.
SDK loginRecovery reconciles the original; failed-business completion preserves unknown input.
Distinct fresh preparation still requires Auth target/permission checks; no credential replay.
Selection, submission, confirmed actionable approval delivery and unknown input remain distinct.
Operator ownership is metadata, not proof of human activity; a review URL alone is not delivery.
Native progress points to the addressed task briefing or reports its missing binding.
Continuation preserves incomplete verifier evidence; broad executable changes retain login checks.
SDK: genuine Codex callers use connectHostedAuthHelper; enrolled applications use connectEnrolledAuthHelper with explicit discovery and operation context.
Current owner login uses discover_credentials with service/account intent.
Empty legacy scopes do not mean missing saved credentials. Missing authority,
unavailable/partial sources, no match and account choice remain distinct holds.
Owner login can renew an unchanged age-stale plan before any private-use intent.
Fresh validation and durable metadata preserve the original owner request;
changed proof or attempted/unknown input remains held without replacement approval.
After durable waiting, receive the Auth decision before use; save its approved
unused permission window and freshly validate the original receiving plan.
Original intent is unchanged; unknown input or failed persistence stays held.

Usage: agent-browser auth <subcommand> [args]

Subcommands:
  save <name>              Save credentials for a login profile
  login <name>             Login using saved credentials (waits for form fields)
  list                     List saved profiles (names and URLs only)
  show <name>              Show profile metadata (no passwords)
  delete <name>            Delete a saved profile

Save Options:
  --url <url>              Login page URL (required)
  --username <user>        Username (required)
  --password <pass>        Password (required unless --password-stdin)
  --password-stdin          Read password from stdin (recommended)
  --username-selector <s>  Custom CSS selector for username field
  --password-selector <s>  Custom CSS selector for password field
  --submit-selector <s>    Custom CSS selector for submit button

Login behavior:
  auth login waits for form selectors to appear before filling/clicking.
  Selector wait timeout follows the default action timeout.

Global Options:
  --json                   Output as JSON
  --session <name>         Use specific session

Examples:
  echo "pass" | agent-browser auth save github --url https://github.com/login --username user --password-stdin
  agent-browser auth save github --url https://github.com/login --username user --password pass
  agent-browser auth login github
  agent-browser auth list
  agent-browser auth show github
  agent-browser auth delete github
"##
        }

        // === Confirm/Deny ===
        "confirm" | "deny" => {
            r##"
agent-browser confirm/deny - Approve or deny pending actions

Usage:
  agent-browser confirm <confirmation-id>
  agent-browser deny <confirmation-id>

When --confirm-actions is set, certain action categories return a
confirmation_required response with a confirmation ID. Use confirm/deny
to approve or reject the action.

Pending confirmations auto-deny after 60 seconds.

Examples:
  agent-browser confirm c_8f3a1234
  agent-browser deny c_8f3a1234
"##
        }

        // === Dialog ===
        "dialog" => {
            r##"
agent-browser dialog - Handle browser dialogs

Usage: agent-browser dialog <accept|dismiss|status> [text]

Respond to or check for browser dialogs (alert, confirm, prompt).
Resolve a pending dialog before requesting another snapshot. Service callers
should keep the original authorized serviceTabHandle for dialog status/response.

Operations:
  accept [text]        Accept dialog, optionally with prompt text
  dismiss              Dismiss/cancel dialog
  status               Check if a dialog is currently open

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser dialog accept
  agent-browser dialog accept "my input"
  agent-browser dialog dismiss
  agent-browser dialog status
"##
        }

        // === Trace ===
        "trace" => {
            r##"
agent-browser trace - Record execution trace

Usage: agent-browser trace <operation> [path]

Record a Chrome DevTools trace for debugging.

Operations:
  start [path]         Start recording trace
  stop [path]          Stop recording and save trace

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser trace start
  agent-browser trace start ./my-trace
  agent-browser trace stop
  agent-browser trace stop ./debug-trace.zip
"##
        }

        // === Profile (CDP Tracing) ===
        "profiler" => {
            r##"
agent-browser profiler - Record Chrome DevTools performance profile

Usage: agent-browser profiler <operation> [options]

Record a performance profile using Chrome DevTools Protocol (CDP) Tracing.
The output JSON file can be loaded into Chrome DevTools Performance panel,
Perfetto UI (https://ui.perfetto.dev/), or other trace analysis tools.

Operations:
  start                Start profiling
  stop [path]          Stop profiling and save to file

Start Options:
  --categories <list>  Comma-separated trace categories (default includes
                       devtools.timeline, v8.execute, blink, and others)

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  # Basic profiling
  agent-browser profiler start
  agent-browser navigate https://example.com
  agent-browser click "#button"
  agent-browser profiler stop ./trace.json

  # With custom categories
  agent-browser profiler start --categories "devtools.timeline,v8.execute,blink.user_timing"
  agent-browser profiler stop ./custom-trace.json

The output file can be viewed in:
  - Chrome DevTools: Performance panel > Load profile
  - Perfetto: https://ui.perfetto.dev/
"##
        }

        // === Record (video) ===
        "record" => {
            r##"
agent-browser record - Record browser session to video

Usage: agent-browser record start <path.webm> [url]
       agent-browser record stop
       agent-browser record restart <path.webm> [url]

Record the browser to a WebM video file.
Creates a fresh browser context but preserves cookies and localStorage.
If no URL is provided, automatically navigates to your current page.

Operations:
  start <path> [url]     Start recording (defaults to current URL if omitted)
  stop                   Stop recording and save video
  restart <path> [url]   Stop current recording (if any) and start a new one

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  # Record from current page (preserves login state)
  agent-browser open https://app.example.com/dashboard
  agent-browser snapshot -i            # Explore and plan
  agent-browser record start ./demo.webm
  agent-browser click @e3              # Execute planned actions
  agent-browser record stop

  # Or specify a different URL
  agent-browser record start ./demo.webm https://example.com

  # Restart recording with a new file (stops previous, starts new)
  agent-browser record restart ./take2.webm
"##
        }

        // === Console/Errors ===
        "console" => {
            r##"
agent-browser console - View console logs

Usage: agent-browser console [--clear]

View browser console output (log, warn, error, info).

Options:
  --clear              Clear console log buffer

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser console
  agent-browser console --clear
"##
        }
        "errors" => {
            r##"
agent-browser errors - View page errors

Usage: agent-browser errors [--clear]

View JavaScript errors and uncaught exceptions.

Options:
  --clear              Clear error buffer

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser errors
  agent-browser errors --clear
"##
        }

        // === Highlight ===
        "highlight" => {
            r##"
agent-browser highlight - Highlight an element

Usage: agent-browser highlight <selector>

Visually highlights an element on the page for debugging.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser highlight "#target-element"
  agent-browser highlight @e5
"##
        }

        // === Clipboard ===
        "clipboard" => {
            r##"
agent-browser clipboard - Read and write clipboard

Usage: agent-browser clipboard <operation> [text]

Read from or write to the browser clipboard. Reads use a three-second renderer
deadline plus a short CDP response grace period. Empty text is a successful
read. JSON success includes text, empty, and clipboardOutcome. Read failures
append diagnostic JSON with code, recovery, and recommendedAction. When
recovery is replace_tab_required, replace only the affected tab before retrying.

Operations:
  read                 Read text from clipboard
  write <text>         Write text to clipboard
  copy                 Copy current selection (simulates Ctrl+C)
  paste                Paste from clipboard (simulates Ctrl+V)

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser clipboard read
  agent-browser clipboard write "Hello, World!"
  agent-browser clipboard copy
  agent-browser clipboard paste
"##
        }

        // === State ===
        "state" => {
            r##"
agent-browser state - Manage browser state

Usage: agent-browser state <operation> [args]

Save, restore, list, and manage browser state (cookies, localStorage, sessionStorage).

Operations:
  save <path>                        Save current state to file
  load <path>                        Load state from file
  list                               List saved state files
  show <filename>                    Show state summary
  rename <old-name> <new-name>       Rename state file
  clear [session-name] [--all]       Clear saved states
  clean --older-than <days>          Delete expired state files

Automatic State Persistence:
  Use --session-name to auto-save/restore state across restarts:
  agent-browser --session-name myapp open https://example.com
  Or set AGENT_BROWSER_SESSION_NAME environment variable.

State Encryption:
  Set AGENT_BROWSER_ENCRYPTION_KEY (64-char hex) for AES-256-GCM encryption.
  Generate a key: openssl rand -hex 32

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser state save ./auth-state.json
  agent-browser state load ./auth-state.json
  agent-browser state list
  agent-browser state show myapp-default.json
  agent-browser state rename old-name new-name
  agent-browser state clear --all
  agent-browser state clean --older-than 7
"##
        }

        // === Session ===
        "session" => {
            r##"
agent-browser session - Manage sessions

Usage: agent-browser session [operation]

Manage isolated browser sessions. Each session has its own browser
instance with separate cookies, storage, and state.

Supervisor rebinds target the accepted selected generation. A clean candidate
rollback may rebind only while that generation retains the authenticated
ingress presentation receipt. Other pre-acceptance drift fails closed.
Hot-upgrade acceptance stops the old supervisor unit, rebinds its manifests to
the selected generation, and leaves it enabled without launching another host.
The runtime-host unit uses KillMode=process to preserve retained browser and
display descendants. Browser and route cleanup still require ownership checks.
Supervisor startup recreates a missing socket directory with private
permissions before writing its authentication token, including after reboot.
Retained-task recovery rechecks interrupted launch custody without a host restart.
A settled original close may finish its exact Native retirement before the same
retained handoff recovers; task identity and control authority stay intact.
New ordinary task commands refresh stale clean session state before acting;
unpublished effects require reconciliation without automatic command replay.
MCP browser_command action launch_status accepts params.launchId from the
initial Open refusal and can inspect it before a managed task exists.
Launch status includes worker boot evidence. A distinct Open can settle a legacy
claim with no worker record after verifying the exact profile is vacant.
Optional browser_open requestId provides durable launch readback for identical MCP retries.
Native application-pool remote_view_open uses top-level openRequestId for initial launch readback.
Only proven process and profile absence settles occupancy; history is preserved.

Operations:
  (none)               Show current session name
  list                 List all active sessions
  supervisor install <session> --stream-port <port>
                       Install or rebind one named lane under the selected Linux runtime host
  supervisor status <session>
                       Report shared host, executable, restart, and lane-port readiness
  supervisor remove <session>
                       Close and remove only the named runtime lane

Environment:
  AGENT_BROWSER_SESSION    Default session name

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser session
  agent-browser session list
  agent-browser session supervisor install messages-v4 --stream-port 39716
  agent-browser session supervisor status messages-v4 --json
  agent-browser session supervisor recover-host --dry-run --json
  agent-browser session supervisor remove messages-v4
  agent-browser --session test open example.com
"##
        }

        // === Candidate orchestration ===
        "candidate" => {
            r##"
agent-browser candidate - Build, test, inspect, or explicitly install a sealed candidate

Usage: agent-browser candidate status [--json]
       agent-browser candidate inspect --manifest <path> --input-closure <path> [--json]
       agent-browser candidate build --repo-root <source-checkout> --artifact-class <fast_iteration|production_shaped> [--target <triple>] [--feature <name>] [--reviewed-environment-input <name=sha256>] [--retry-failed-operation <id>|--recover-active-operation <id>] <--dry-run|--apply> [--json]
       agent-browser candidate test --repo-root <source-checkout> --binary <path> --manifest <path> --input-closure <path> --sealed-artifact <path> --suite-revision <commit> --selection <candidate-kernel|candidate-build-adapter|candidate-cli> [--recover-active-run <id>] <--dry-run|--apply> [--json]
       agent-browser candidate install --binary <path> --manifest <path> --input-closure <path> --sealed-artifact <path> <--dry-run|--apply> [--json] [--progress-json]
       agent-browser candidate recover <resume|rollback|close> --transaction-id <id> --expected-revision <revision> --candidate-generation <generation> --census-digest <sha256|none> [--json]
       agent-browser candidate coordinate <queue|cancel-active|discard-queued|supersede|activate-queued> --request-id <id> --candidate-id <id> --artifact-id <id> [--operation-id <id>] --expected-revision <revision> --expected-fencing-generation <generation> [--json]

Status projects the current workstation install transaction and durable
coordination ledger into advisory candidate state. JSON output exposes that
ledger as `coordinationLedger`. Inspect validates an explicit candidate
manifest against its executable-input closure. Build dry-run reports the exact
isolated command plan without writing state or compiling. Build apply uses an
exclusive request claim, the repository Cargo safety wrapper, compiler dep-info,
and immutable manifests to produce a sealed artifact below `cli/target` without
touching an installed runtime. Production-shaped builds require clean source.
Retry a failed claim only by passing its exact operation ID with
`--retry-failed-operation`; the failed claim and any partial sealed directory
are archived before the replacement claim is created. Recover an abandoned
building claim with `--recover-active-operation <id>` only after its recorded
owner PID is no longer live; the claim and partial artifacts are archived.
Test dry-run validates the exact sealed artifact and source revision, then
reports whether the identity would join, reuse, or start. Test apply accepts
only the named provider-free suites, isolates HOME, runtime, temporary, Cargo,
log, and receipt paths below `cli/target`, and never launches a browser or
touches an installed runtime. Exact active runs join. Only successful hermetic
receipts with terminal cleanup proof are reused.
Recover an abandoned run with `--recover-active-run <id>` only after its exact
recorded owner PID is no longer live; its active claim is archived before a new
run may start.
Install dry-run additionally
validates the exact binary and sealed build artifact while creating no
transaction or runtime state. Install apply is an explicit production effect:
it binds the sealed artifact and coordination custody into the existing
workstation transaction. An identical concurrent request joins and performs no
second install.
Use --apply --json --progress-json for incremental stderr observations, beginning
with candidate review. Heartbeats report observer liveness, not durable progress.
Recover delegates the exact transaction guard to the existing workstation
resume, rollback, or zero-effect close action. It never selects the latest
transaction implicitly.
Coordinate applies one exact compare-and-swap ledger choice. Queue omits
`--operation-id`; cancel-active, discard-queued, supersede, and activate-queued
require it. These choices do not mutate a runtime.

Examples:
  agent-browser candidate status --json
  agent-browser candidate inspect --manifest ./candidate-manifest.json --input-closure ./executable-input-closure.json --json
  agent-browser candidate build --repo-root . --artifact-class fast_iteration --dry-run --json
  agent-browser candidate build --repo-root . --artifact-class production_shaped --apply --json
  agent-browser candidate test --repo-root . --binary ./agent-browser --manifest ./candidate-manifest.json --input-closure ./executable-input-closure.json --sealed-artifact ./sealed-artifact.json --suite-revision <commit> --selection candidate-kernel --dry-run --json
  agent-browser candidate install --binary ./agent-browser --manifest ./candidate-manifest.json --input-closure ./executable-input-closure.json --sealed-artifact ./sealed-artifact.json --dry-run --json
  agent-browser candidate install --binary ./agent-browser --manifest ./candidate-manifest.json --input-closure ./executable-input-closure.json --sealed-artifact ./sealed-artifact.json --apply --json
  agent-browser candidate recover resume --transaction-id upgrade-123 --expected-revision 7 --candidate-generation generation-123 --census-digest none --json
  agent-browser candidate coordinate queue --request-id queue-123 --candidate-id candidate-123 --artifact-id seal-123 --expected-revision 4 --expected-fencing-generation 2 --json
"##
        }

        // === Install ===
        "install" => {
            r##"
agent-browser install - Install browser binaries

Usage: agent-browser install [--with-deps] [--with-remote-view-privileges]
       agent-browser install workstation <--dry-run|--apply> [--json] [--progress-json] [--force-browserless-upgrade] [--runtime-replacement-policy <preserve|full-shutdown>] [--expected-runtime-replacement-plan-digest <sha256>] [--dashboard-port <port>] [--guacamole-port <port>]
       agent-browser install workstation shutdown plan [--preserve <browser-id>] [--close <browser-id>] [--json]
       agent-browser install workstation shutdown apply --plan <path> --expected-digest <sha256> [--json]
       agent-browser install workstation status [--json]
       agent-browser install workstation recover --transaction-id <id> [--json]
       agent-browser install workstation finalize [--json]
       agent-browser install workstation gc <--dry-run|--apply> [--json]
       agent-browser install workstation retain-generation <id> --reason <text> <--dry-run|--apply> [--release] [--json]
       agent-browser install workstation reconcile [--json]
       agent-browser install workstation backup [--json]
       agent-browser install transactions list [--json]
       agent-browser install transactions inspect --transaction-id <id> [--json]
       agent-browser install transactions <resume|rollback|close> --transaction-id <id> --expected-revision <revision> --candidate-generation <generation> --census-digest <sha256|none> [--json]
       agent-browser install chromiumQ [--force]
       agent-browser install doctor [--json]

Downloads and installs browser binaries required for automation. The doctor is
no-launch and also reports service-status, runtime multiplicity, duplicate
profile pressure, and remote-view privilege readiness. Warning-severity
observations remain visible but do not make doctor exit nonzero. Workstation
runtime multiplicity is scoped to the exact production socket namespace, so
an isolated `agent-browser-dev` host is not classified as production drift.
Development install doctor binds the selected generation, exact launcher bytes
and configured dashboard port. Republish that development installation when its
binding is missing or changed. A native Remote View binding uses read-only
provider inventory readiness; visible pixels and input require workflow checks.
Dashboard static text assets negotiate gzip; successful hashed Next assets use immutable browser caching. HTML and dynamic APIs keep their existing freshness and authentication behavior.
Headless development doctor does not require legacy RDP helpers. Required legacy
presentation remains an explicit development publication choice.
Workstation status reports recorded phase start, elapsed milliseconds, last
checkpoint time, and the runtime-host convergence deadline. Status observation
is separate from progress; an older unproven phase start remains null.
Post-commit install doctor has a 75-second command timeout. Other final doctors
have 45 seconds. Upgrade validation allows at most four attempts separated by
two seconds. A timed-out command returns immediately with
post_commit_validation_command_timeout; it does not consume the remaining retries.
Older SQLite migration evidence is read without replacing browser/profile state.
Sealed development publication retains its source commit and candidate manifest
digest independently of the original build path. Unsealed binaries have no source proof.
Native Remote View origin, pool, application and public origin load from
~/.agent-browser/.env or the process environment.
Native workstation upgrades verify the existing protected lease authority and
skip RDP helper, XRDP, Docker, Guacamole and legacy group provisioning.
Partial native settings fail validation; repair missing authority separately.
Live-browser upgrades prepare retained sources before verifying writer stability;
candidate startup remains blocked while a source writer is active.
Production and isolated development clients share one root-owned protected
lease-authority socket; a development runtime must verify that endpoint rather
than launching a second authority daemon.
Workstation installation and doctor reject missing or placeholder dashboard assets
with dashboard_build_incomplete. Rebuild the frontend and recompile the candidate;
pnpm build:development-candidate includes both steps. Rust-only compilation is
still available for source development.
If a dashboard startup script fails to load during an upgrade, the page reloads once.
If it still fails, use Reload dashboard to retry.
Workstation payload checks bind the installed binary and support assets to
recorded SHA-256 provenance. Runtime-host transition checks bind each host to its PID,
process start token, binary hash, generation, and socket identity. Real-host preflight
requires at least 6 GiB free before sudo, payload staging, or package mutation.

Linux workstation upgrades also retire older installed MCP servers after candidate
selection and verify their exit before acceptance. Shutdown allows five seconds
before exact-process force termination and five seconds for exit proof. Affected
MCP hosts must reconnect to start the selected generation. Install doctor reports
installedMcpClients and fails on stale or unproven client inventory. Current,
isolated development and foreign clients are preserved. Private install
transactions retain the targets and retirement outcome.
Inspect latestTransaction.mcpClientPopulation for installed MCP process counts
before retirement and after acceptance or rollback. An observed zero means no
processes were found. Unavailable counts are null. A null after sample means
no final observation was recorded. Counts alone cannot prove reconnection.
The adjacent mcpClientRecovery report counts exact prior process births
still running the selected generation (returnedCount), exact survivors outside
that generation or confirmed exits, including unreaped processes
(needsAttentionCount), and uncertain outcomes such as PID reuse (unknownCount).
Null counts mean comparison was unavailable. Check the connection in each
affected MCP host and reconnect there if needed.
These observations do not test the host connection or restart clients.

Fresh install and upgrade use one durable transaction engine. Before candidate
staging, real-host apply joins two read-only runtime census rounds across
service state, runtime profiles, supervisors, daemon and process identity,
bounded CDP identity and target evidence, displays, routes, streams, and
durable handoffs. On the first upgrade from a legacy mutable install, it seals
the exact installed binary, support assets, and user units as the rollback
generation before replacing stable entrypoints with generation-backed links.
Units introduced after the legacy install remain inert until the candidate is
selected. On Linux, a daemon identity affected by that controlled relocation
is repaired only when its exact start token and imported binary digest match.
If a census-proven browserless daemon does not finish graceful shutdown, apply
force-stops only that exact verified daemon process after the bounded grace.
For a Linux idle daemon whose executable was replaced after launch, apply
repairs the deleted proc-executable identity only when the PID, start token,
original path, and recorded executable digest match the live inode exactly.
For a schema-v1 live daemon with no owner record, exact census evidence permits
the candidate to create the first receipted owner only after daemon revocation.
Historical route, display, and stream identifiers are scoped to their browser
owner and cannot merge unrelated runtime candidates when providers reuse them.
Verified orphan adoption maps process-observed Chrome, Chromium, Brave, and
Edge family labels to the canonical chrome engine while rejecting Lightpanda
and unrelated family evidence.
Its temporary candidate session is scoped to the upgrade transaction, so a
retry cannot reuse a candidate daemon left by an earlier failed transaction.
A committed or finalized runtime handoff is forward-only. Transaction inspect
then advertises resume and refuses rollback; later candidate deployment
readiness failure retains the candidate and durable receipts for exact guarded
resume. Exact workstation recovery can also finish a healthy staged dashboard
promotion for the committed selected candidate under its original active install
custody, then repeat sealed-generation and physical runtime proof. It does not
create authenticated presentation evidence.
If service projection metadata omits the runtime-profile name, orphan adoption
recovers it only from one runtime-state record with the same exact process
identity and DevTools browser endpoint; zero or multiple matches fail closed.
Any conversion failure restores the original files and selector. It
installs host prerequisites before ownership transfer,
transfers cooperative and verified orphan runtimes through receipt-bearing
owner generations. The same atomic service-state transaction commits effect
authority to ~/.agent-browser/service/runtime-owner-registry.json. New
generations merge that durable registry on every read, so a legacy dashboard
or daemon that rewrites state.json cannot erase candidate ownership during the
shadow interval. It then selects the sealed candidate only
after every runtime has a proven disposition. Failure restores the old
selector and reverses committed owner transfers when that can be proved.
Verified live browsers without a session route remain preserve-only because
orphan resume has no source session to bind.
After acceptance, an exact ledger-backed manual-preservation session remains a
nonblocking active_runtime_manual_preservation doctor warning until its operator
closes it.
If an exact old-generation daemon reports that the cooperative handoff command
is unavailable, apply verifies its recorded executable identity, revokes only
that daemon's effect authority, advances the exact registry owner to an
orphaned generation, and sends the retained browser through the same
process, profile, endpoint, and target-verified orphan adoption path. The
browser process is not signaled. A later rollback after this irreversible
daemon revocation records operator recovery required instead of claiming the
old runtime owner was restored. A rollback after source finalization uses the
same recovery-only result.
Successful JSON output includes runtimeCensusTransaction. Use workstation
status for a redacted selected-generation, migration, blocker, terminal, and
seven-axis readiness projection without private paths or endpoint evidence.
currentSelectionEvidence reports whether a later selected Linux installation
proves its payload, dashboard and live host identity despite unrelated failed
upgrade history. Executing writers serialize conflicting changes; stale
PID diagnostics and uncertain history do not veto valid operator requests.
Renaming or unlinking an executing writer binary does not release its custody.
The workstation operator decides whether to upgrade. Run install workstation
live --json for a read-only observation of what Agent Browser currently thinks
is live. Incomplete observations and interruption warnings are advisory, with
remedial actions; they never veto a valid operator request. Apply does not
require a prior observation or acknowledgement. Upgrade/drain marker files are
never created, parsed or required. New apply does not auto-resume a historical
operation based on a marker. Inspect and explicitly select a durable transaction
to resume or recover it. Actual process targeting and transaction serialization
remain execution mechanics, rather than permission authority.
Every workstation dry-run includes serviceStateMigrationPreview. It reads
Service State without writing and reports exact changed IDs by record class,
candidate-led browser contamination, preserved unknown fields, recovery-artifact
compatibility, and the paths apply would use. Dry-run creates no backup or
migration receipt. Apply creates an exact backup and terminal migration receipt
only after candidate preflight and a stable runtime census. Default migration
does not delete governed profiles, browsers, sessions, displays, routes, leases,
handoffs, principals, capabilities, runtime owners, or lifecycle identities.
Unknown successor fields and action types remain preserved without effect
authority. An already advertised recovery action does not require an upgrade.
Legacy migration materializes a persistent placeholder profile only for an
inert session with no principal, work capability, browser, or tab. This repairs
referential identity without granting authority; effect-bearing missing-profile
references still block before commit.
An already-invalid browser_missing tab can retain its evidence through inert
not_started browser and released system-session placeholders. Terminal orphaned
or released remote-view evidence can do the same when any retained process
identity is confirmed absent and no active viewer, controller lease, or
existing session binding remains. A historical controller epoch does not count
as current controller authority after the controller lease is absent. A
registered principal binding at or behind
the unique retained owner generation stays non-effect-capable reconciliation
evidence until a live exact process is established. Effect-bearing references
still block.
A live selected runtime host with a missing or prior boot epoch is re-observed
and CAS-refreshed only when its exact process, socket, generation, and binary
remain in the selected scope. Ambiguous or changed identity still blocks.
Upgrade dry-run reports candidatePresentationPrerequisite with
proofPhase=bootstrap before any effect. It is ready when one opaque durable
handoff identifies an exact healthy browser process, target, and unique current
owner session that the staged candidate can adopt. Bootstrap does not require a
ready route, display, or old-generation presentation receipt. If persisted
health or tab validity lags a retained browser after rollback, bootstrap may
qualify it through one read-only loopback CDP observation only when the recorded
process identity, unique ready owner, active session, process digest, and exact
target still match. This observation does not write Service State or launch a
browser. When all durable handoff aliases are stale, bootstrap may instead use
an exact retained RDP browser whose ready owner, valid target, reattach
recommendation, and one unallocated ready route agree. Candidate staging reports
this evidence for the independent operator-presentation axis, but missing
evidence does not block executable deployment. The
installer reattach records the current workstation transaction ID and revision
for correlation; legacy admission metadata does not block ordinary clients. Apply
continues while reporting when neither bootstrap proof is available.
Recovery requalifies current provider inventory before reserving the route.
Fresh and isolated installs do not require a retained
presentation handoff. A structured
handoff never falls back to a stale session label when current owner evidence
is absent.
The legacy --force-browserless-upgrade flag remains accepted for compatibility.
It records the operator's choice; live work and uncertain observations are
advisory and do not veto the upgrade. Inspect optional live-work observations
with install workstation live --json.
Choose --runtime-replacement-policy full-shutdown to end owned runtime sessions
while preserving profiles and credentials. Dry-run inspection and the
--expected-runtime-replacement-plan-digest target pin are optional. The operator
explicitly chooses this policy; warnings do not choose it. Exact recorded
process targets are checked before effects. Live tabs and in-memory state end.
After a close receipt, recovery moves forward through the recorded transaction.
The default preserve policy retains cooperative continuity.
Reapplying the exact accepted installation with preserve returns already_selected
and the original transaction without restarting services. Check current health
with agent-browser install doctor. With the same binary and different settings,
same-binary-configuration-plan reports the proposal without changing settings.
For a reviewed candidate, the accepted receipt must also match the candidate
ID and artifact seal. If either is missing or differs, inspect the original
transaction before continuing.

Real-host apply starts a shadow candidate dashboard on the second port after
ingress. The shadow stays backend-only while all old-generation cooperative
lanes complete handoff prepare. A no-browser stream-status bootstrap starts the
transaction runtime host only after that batch finishes, preventing
cross-generation Service State lock contention. After runtime transfer it
commits the executable-bound candidate once that candidate's own live manifest
is healthy. Operator presentation remains an independent readiness axis and may
converge later. A ready response served by the selected candidate records its
generation-bound presentation receipt without changing backend custody. The explicit
dashboard ingress commit command remains a recovery path for an already-ready
receipt. Durable-handoff resolution prepares the exact retained owner lane
before using its saved HTTP port after a runtime-host restart. Failed preparation
returns durable_handoff_owner_prepare_failed before forwarding the request.
Before a workstation transaction becomes accepted, apply rewrites the
runtime-host lane manifests for the selected executable and completes an
identity-bound takeover into the user supervisor while installer coordination
remains active. Readiness requires one selected supervised host whose PID, executable,
ingress identity, configured stream ports, and sole production listener pass a
fresh census.
A Ready retained owner reconnects to the exact handoff target after identity checks.
Recovery preserves its known route and display across pending or orphaned
presentation when current-boot custody matches; physical ownership and visibility
must still pass before the view is ready.
Task continuation and handoff resolution reconcile resident and durable metadata without
replaying browser effects. Current resource identity wins overlapping observations;
private runtime receipts preserve their differences. Independent tasks continue.
Completed ordinary click/evaluate failures reconcile from exact terminal producer proof; no action is replayed.
Known occupied or reserved desktops can justify separate bounded capacity;
failed window observations never qualify a target or justify another acquisition.
Legacy Chrome lock ownership diagnostics are advisory and cannot veto an authorized
workflow. Continue through exact browser/process checks; actual execution failures
retain their request evidence and must be inspected before any effect replay.
Workstation gc remains available as a
reviewed operator operation. It retains the selected generation, exact live-process
and supervisor references, and active rollback dependencies. The latest transaction's
old payload remains retained while rollback readiness requires it, including failed
terminal history. Older terminal history alone does not pin payloads.
Dry run reports candidates without deleting them.
After finalization marks the old generation retirable, readiness no longer
requires that reviewed GC retain the obsolete rollback payload.
The installed runtime interlock and the operator-facing workstation reconcile
command run the same lightweight maintenance authority. Each pass reconciles
route-user credentials through the non-PAM helper, applies only identity-proven
unattended process and profile GC classes, finalizes eligible retention, and
removes unreferenced sealed generations. It does not install Chrome, recreate
Guacamole, quiesce user units, or restart the dashboard. Failures enter bounded
backoff, write runtime-monitor.json, and become a typed incident after three
consecutive effect failures. Reviewable and ambiguous resources remain visible
and untouched. Scheduled runs emit bounded single-line status, not a full JSON
census. Routine status and error lines stay below 1 KiB and retain nonzero
failure exits. Inspect details without effects with install doctor --json or
the private latest-pass runtime-monitor.json receipt, which is overwritten
rather than archived. Explicit workstation reconcile --json still emits full
detail and performs maintenance. A terminal rollback keeps its full candidate evidence in a
private terminal-detail artifact and projects only old-reader-compatible fields
into the active ledger. Reconciliation repairs older terminal records that
predate this projection without rewriting active or operator-recovery records.
The authenticated dashboard summarizes multiplicity, protected, reclaimable,
and unowned RSS, cleanup obligations, retention, monitor freshness, and blocking
incidents from these same receipts. Its Subsystem health SVG opens a detail
drawer separating inventory, runtime diagnostics, Native readiness and viewer
evidence. Intentionally stopped desktops count as capacity. Failed starts and
verification checks identify the desktop and recovery action. Checks run only
on open or refresh, expire after 30 seconds and never
repair services automatically. Embedded desktop failures distinguish handoff
preparation, unreadable access and a non-viewer page. Refresh reads inventory;
Retry explicitly prepares the selected task again without automatic focus replay.
Workstation installation selects one runtime host for ordinary named sessions.
The current binary can reach an existing legacy per-session daemon only for an
explicit handoff and rejects every new legacy daemon launch. If no runtime host
is selected, run `agent-browser install workstation --apply --json`.
Duplicate-profile pressure and inactive optional-supervisor drift remain
install-doctor advisories without failing workstation route readiness.
Before Compose can recreate Guacamole, reconciliation aligns the protected
PostgreSQL password with any retained database container without changing the
database and reuses its Compose project label. A retained container without a
usable password or project label fails closed.
On Linux, staged migration may discard a validated prior-boot process identity
only when its browser row is missing and no projection or runtime-owner reference
remains. It never signals a reused PID. Current-boot mismatches and uncertain
boot evidence retain the existing migration checks.
The packaged defaults extension hash is bound to Guacamole's Compose service
configuration. Changed extension code schedules web-container recreation during
upgrade reconciliation without changing PostgreSQL or guacd configuration.
Verify the served extension after applying the upgrade.
The packaged container entrypoint copies the sealed Guacamole extension
template into container-local writable storage before the upstream image
generates authentication extensions. The immutable host generation remains
read-only.
The first host bootstrap has one sudo authorization boundary. Later route-user,
XRDP restart, and display-access maintenance uses only the fixed passwordless
helper and fails closed instead of prompting. Compatible installed helper
versions are retained across byte-only bundle drift.
The protected lease-authority service has read-only home visibility so it can
prove an enrolled user-owned managed profile without modifying that profile.
Its only filesystem capability is CAP_DAC_READ_SEARCH, which permits canonical
identity and ownership checks through mode-0700 operator directories without
granting writes. A healthy privilege-installer rerun migrates only the exact
prior no-capability unit or ProtectHome=true unit to this contract. It can
recover the home-visibility migration's prior interrupted form when the unit
names any absent, well-formed banked generation and one valid retained banked
generation is uniquely proven, even when a later retry uses a different
candidate. Any other unit drift still fails closed.
Normal privilege-installer reruns retain an exact ready authority generation.
Use --upgrade-lease-authority with an explicit
AGENT_BROWSER_LEASE_AUTHORITY_BINARY_SOURCE to bank a reviewed replacement,
preserve protected state, and switch only the exact ready service unit.
Clients prove either the root PID 1 socket activator before service startup or
a root peer PID in the exact /system.slice/agent-browser-lease-authority.service
cgroup after startup. Both states bind the same protected socket before any
capability is sent. The active service independently validates its banked
executable before reading the request; ordinary clients do not need access to
the root process's /proc/<pid>/exe link.
Routine workstation reconciliation preserves live XRDP desktops and applies
route-user credential changes at the next login without restarting sesman.
Host preparation includes display inspection, visual-proof tools, and a
path-scoped AppArmor userns policy for managed Chrome on Ubuntu 24.04. It does
not require that policy when the kernel disables AppArmor or does not restrict
unprivileged user namespaces, including AppArmor-disabled WSL kernels. It does
not disable the host restriction or Chromium sandbox. Final readiness accepts
the pinned Compose guacd container and managed Chrome path, and remote-view
doctor reports managed Chrome sandbox-policy readiness separately. Standalone
doctor runs discover the versioned installed support-script root without a
checkout. Guacamole performs a one-time browser-origin migration that makes
text input the default for existing and new connections while preserving later
user overrides. Embedded viewers suppress declarative and controller-startup
autofocus and require explicit text-input focus. Standalone Guacamole autofocus
is unchanged.

Options:
  -d, --with-deps      Also install system dependencies (Linux only)
  --with-remote-view-privileges
                       Install the agent-browser group, root-owned helper, and sudoers rule used by RDP/Guacamole desktop setup (Linux only)
  --force              Replace an existing chromiumQ artifact
  --dry-run            Plan workstation payload installation without mutation
  --apply              Materialize the installed workstation payload
  --progress-json      Emit incremental observations on stderr; requires --apply --json
  --force-browserless-upgrade
                       Legacy operator-choice flag; runtime observations remain advisory
  --runtime-replacement-policy <preserve|full-shutdown>
                       Preserve live runtime continuity by default, or explicitly close owned runtime sessions
  --expected-runtime-replacement-plan-digest <sha256>
                       Optional full-shutdown target pin; if supplied, must equal the current observed plan digest
  --preserve <browser-id>
                       Keep the exact browser externally occupied during workstation shutdown (repeatable)
  --close <browser-id> End and close a positively owned browser during workstation shutdown (repeatable)
  --plan <path>        Read the reviewed workstation shutdown JSON plan
  --expected-digest <sha256>
                       Bind shutdown apply to the reviewed plan digest
  --dashboard-port <port>
                       Set the workstation dashboard port (default: 4848)
  --guacamole-port <port>
                       Set the loopback Guacamole port (default: 8092)
  --transaction-id <id>
                       Select the exact durable transaction to inspect or recover
  --expected-revision <revision>
                       Compare-and-swap revision required for install transaction mutations
  --candidate-generation <generation>
                       Exact immutable candidate generation recorded by the transaction
  --census-digest <sha256|none>
                       Exact runtimeCensusDigest from transaction inspect, or none when null
  --json               Output install or doctor results as JSON

Workstation shutdown apply requires exact retirement targets. Active managed
systemd user units block apply until their invocation can be addressed safely.

Examples:
  agent-browser install
  agent-browser install chromiumQ
  agent-browser install doctor
  agent-browser install doctor --json
  agent-browser install --with-deps
  agent-browser install --with-deps --with-remote-view-privileges
  agent-browser install workstation --dry-run --json
  agent-browser install workstation --apply --json
  agent-browser install workstation --apply --json --progress-json 2>install-progress.jsonl
  agent-browser install workstation --apply --force-browserless-upgrade --json
  agent-browser install workstation shutdown plan --preserve <browser-id> --json
  agent-browser install workstation shutdown apply --plan <private-absolute-path> --expected-digest <sha256> --json
  agent-browser install workstation --dry-run --runtime-replacement-policy full-shutdown --json
  agent-browser install workstation --apply --runtime-replacement-policy full-shutdown --expected-runtime-replacement-plan-digest <sha256> --json
  agent-browser install workstation live --json  # Advisory live-work observation
agent-browser install workstation status --json
  agent-browser install workstation recover --transaction-id upgrade-... --json
  agent-browser install workstation finalize --json
  agent-browser install workstation gc --dry-run --json
  agent-browser install workstation retain-generation <id> --reason "reviewed rollback" --dry-run --json
  agent-browser install workstation reconcile --json
  agent-browser install workstation backup --json
  agent-browser install transactions list --json
  agent-browser install transactions inspect --transaction-id upgrade-... --json
  agent-browser install transactions rollback --transaction-id upgrade-... --expected-revision 7 --candidate-generation 0.28.0-... --census-digest <sha256> --json
"##
        }

        // === Upgrade ===
        "upgrade" => {
            r##"
agent-browser upgrade - Upgrade to the latest version

Usage: agent-browser upgrade

Detects the current installation method (npm, Homebrew, or Cargo) and runs
the appropriate update command. Displays the version change on success, or
informs you if you are already on the latest version.

Examples:
  agent-browser upgrade
"##
        }

        // === Dashboard ===
        "dashboard" => {
            r##"
agent-browser dashboard - Observability dashboard

Usage: agent-browser dashboard [start|stop|ingress] [options]

Manage the observability dashboard, a local web UI that shows live
browser viewports and command activity feeds for all sessions.
The dashboard is bundled into the binary and requires no separate install.
Open / or /browsers for the default native browser workspace. Its compact,
resizable rail groups browsers and tabs; selecting a task opens its owned desktop
through native Remote View authentication. The tab menu provides Properties,
Copy URL, Share and scoped Close Tab. Handoffs opens retained links and their
independent policies on demand.
Tab descriptions use live page titles, then supplied task labels. Opaque data
URLs use readable document labels; Properties and Copy URL keep the original URL.
Inventory reads do not select tabs. Both HTTP listeners read current owner
workspace inventory directly, without diagnostic transport or a status cache.
Diagnostics at /service retains Service inspection, Selection, Activity, Chat,
Console, Network, Storage, Extensions and runtime health. /activity opens its
Activity tool. Viewing controls return to the same browser workspace.
Selected-workspace page evidence follows the exact selected tab; missing targets
do not substitute the browser default. Browser-wide activity keeps its owner scope.
Selection Focus requests native focus for a current owned tab. Stale or foreign
targets require refresh; an accepted request is not observed physical-focus proof.
Chat inspection reviews can be recorded as accepted or rejected in Activity.
Reviews retain scoped run/evidence/reviewer metadata without observation prose or
ledger paths and execute no action. Persistence stays opt-in; Clear is scoped to
the current session and unavailable storage is reported.
Diagnostic/chat exports omit URL userinfo, query strings, fragments and opaque
payloads. Live URLs and Copy URL stay unchanged; prose/path secrets are outside
this redaction scope.
Service record tabs retain ?view=service:<name>; selected workspace, browser,
session, tab, profile and job IDs remain in query parameters across refreshes.
Service clients opening remote views pass the access plan's browserId and
sessionName at the top level. The helper preserves daemon routing alongside
matching handoff metadata; nested action parameters alone do not select a session.
Reopening a durable URL preserves the original tab's client access record.
service_tab_route_mismatch rejects a handle/browser/session conflict at child
admission with no_effect. Compare the explicit session with the original handle,
or omit redundant routing selectors; do not change the handle identity.
profile_child_access_record_missing stops handle operations at child admission
before browser effects. Inspect the Service trace; a returned handle cannot
reconstruct a missing grant.
Detected non-owned browsers with reachable page CDP targets provide Screenshot
and a responsive Watch live image feed. A dashboard superuser can explicitly
Borrow pointer, keyboard, and wheel input for up to five minutes, then Release
it early. Borrow never enables Close, Kill, profile release, or lifecycle
ownership for the foreign browser.
The launcher defaults to
private remote display plus RDP gateway control; selecting RDP gateway forces a
remote_headed request so configured Guac stream metadata can open in the
embedded workspace viewport. Launch responses with browser or tab identity open
the embedded workspace viewport when retained stream metadata allows it;
job-only responses fall back to Service Jobs.
The Service view includes a remembered operator identity, optional notes, an incident history timeline,
a shared events/jobs/incidents/activity trace explorer for service, agent,
task, browser, profile, session, and time-window debugging with ownership
summary cards, a browser-health transition timeline, the backend-owned
profileAllocations view with detail inspection, a grouped incident browser
panel with acknowledgement and resolution actions, human-takeover lease
visibility, and incident filters for handling state plus crash, disconnect,
recovery, timeout, and cancellation signals.

Subcommands:
  start [--port <n>]   Start the dashboard server (default port: 4848)
  stop                 Stop the dashboard server
  ingress status       Show selected, candidate, fallback, and presentation state
  ingress stage        Validate and stage one shadow dashboard backend
  ingress commit       Select the staged backend from authenticated journey evidence or a durable handoff receipt

Authenticated ready handoff resolution records acceptance for the selected dashboard
after live manifest and ownership checks, preserving candidate and rollback custody.
Without an explicit generation setting, the dashboard must match its own runtime
manifest to the selected backend before recording acceptance.
  ingress rollback     Discard the matching staged backend before commit

Running 'agent-browser dashboard' with no subcommand is equivalent to 'dashboard start'.

The dashboard runs as a standalone background process, independent of
browser sessions. All sessions automatically stream to the dashboard.
The standalone dashboard proxies /api/service/* on the same origin, so service
views work through stable local or authenticated ingress instead of requiring
the operator's browser to reach per-session localhost ports.
The workspace reuses trusted ingress sign-in without a second password form.
Configure all three ingress settings below with a reviewed owner endpoint,
fixed workspace ACL target and explicit principal-to-local-user mapping.
Caller Remote-* headers never authenticate. Ingress identities never mint
local cookies. Owner redirects require sign-in without following Location;
denied/unmapped identities return403 and verification failures return503.
Missing, partial or invalid configuration fails closed. Native password login
and signed dashboard sessions are disabled until Remote View authentication
interoperates. Both services require the same Authelia guard. Old native cookies
cannot authenticate or renew; the login API returns native_auth_disabled.
Authelia admission grants workspace access; no local account or role is required.
Website accounts are separate.
After login, the dashboard polls authenticated /api/runtime/health every ten
seconds. Its agent-browser.runtime-health.v1 response warns when active daemon
executables, package versions, or stream metadata drift. Detection is read-only
and never restarts an active session automatically.

Options:
  --port <n>           Port for the dashboard server (default: 4848)

Environment:
  AGENT_BROWSER_DASHBOARD_AUTH_DIR
                       Override the dashboard auth directory for an isolated runtime
  AGENT_BROWSER_DASHBOARD_AUTH_FILE
                       Override the dashboard auth store path
  AGENT_BROWSER_DASHBOARD_INGRESS_VERIFY_URL
                       Trusted Authelia /api/authz/forward-auth URL; HTTPS or numeric-loopback HTTP
  AGENT_BROWSER_DASHBOARD_INGRESS_WORKSPACE_URL
                       Fixed reviewed public HTTPS workspace GET/ACL target, never caller-derived
  AGENT_BROWSER_DASHBOARD_INGRESS_USERS
                       Obsolete setting, ignored; actor identity is the verified Authelia principal
  AGENT_BROWSER_GUACAMOLE_HEADER_USER
                       Stable route-authorized Guacamole principal used as Remote-User for /guacamole/ forward auth; the dashboard actor remains in X-Agent-Browser-User
  AGENT_BROWSER_DASHBOARD_INGRESS_STATE
                       Override the private dashboard ingress registry path

Global Options:
  --json               Output as JSON

Examples:
  agent-browser dashboard start
  agent-browser dashboard start --port 8080
  agent-browser dashboard ingress status
  agent-browser dashboard ingress stage --expected-revision 1 --generation candidate-1 --port 4850 --manifest-sha256 <sha256>
  agent-browser dashboard ingress commit --expected-revision 2 --evidence <presentation-evidence.json>
  agent-browser dashboard ingress commit --expected-revision 2 --handoff-id <id>
  agent-browser dashboard ingress rollback --expected-revision 2 --generation candidate-1
  agent-browser dashboard stop
"##
        }

        // === Desktop observation ===
        "desktop" => {
            r##"
agent-browser desktop - Observe or run one guarded synthetic desktop transaction

Usage:
  agent-browser desktop capture --browser-id <id> [--max-bytes <bytes>]
  agent-browser desktop locate --browser-id <id> --locator-id <id> [--max-candidates <count>] [--include-visualization]
  agent-browser desktop evidence observe --browser-id <id> [--episode-id <id>] [--evidence-surface stacking_or_occlusion|passkey_chooser] [--service-tab-handle-json <json> --trigger-selector <css>] [--include-frame]
  agent-browser desktop prompt observe --browser-id <id> --prompt-profile-id p110-external-prompt-v1 [--include-visualization]
  agent-browser desktop interact --browser-id <id> --controller-lease-id <id> --operation-id <id> --recipe-id <p110-pointer-keyboard-v1|p110-foundation-stress-v1|p131-controlled-x11-v1|cloudflare-turnstile-v1|hcaptcha-checkbox-v1> --service-name <name> --agent-name <name> --task-name <name>

`desktop capture` asks the service worker to resolve one retained browser to
its exact ready stream, route, and display allocation. It captures one PNG of
the full desktop in physical pixels. This differs from `screenshot`, which
captures page content through the Chrome DevTools Protocol (CDP).

The caller cannot supply a display name, provider URL, output path, crop, or
input option. The default response limit is 4194304 bytes, and the hard maximum
is 16777216 bytes. Text output prints receipt metadata only. Add `--json` to
receive the bounded `imageBase64` value in the immediate response.

`desktop locate` captures a fresh bound frame and runs one registered,
deterministic locator profile. `cloudflare-turnstile-v1` uses bounded
Tesseract phrase evidence plus fixed checkbox geometry and performs no input.
`hcaptcha-checkbox-v1` separately requires a visible checkbox corroborated
by the human prompt and hCaptcha brand. Neither accepts caller-supplied pixels
or template paths or performs a pointer, keyboard, or challenge-solving effect. A result
status is `matched`, `not_found`, or `ambiguous`. Text output prints the stable
context, frame, geometry epoch, locator profile, selection, and candidate count
without base64. JSON retains structured candidates and, only when requested,
the response-only `visualizationBase64` value.

PoC 1 capture and PoC 2 location are source-only and have no live RDP or
Guacamole acceptance. Source presence is not installed-runtime proof.

`desktop prompt observe` is the PoC 4 source proof for the repository-owned
synthetic browser-external prompt fixture. It compares independently produced
desktop, fixture page screenshot, and normalized fixture DOM evidence through
the fixed `p110-external-prompt-v1` profile. Text output exposes typed status,
classification, handling, intervention, and blindness-receipt counts only. It
omits pixels, DOM content, prompt text, hashes, and visualization bytes.
Successful text receipts allow only `pageVisibility=absent` or `present`.

PoC 4 configures no production provider. The public-ingress guarantee applies
only after the corresponding ingress source is present in the build. That
ingress resolves provider unavailability before dispatching this action and
returns `desktop_prompt_provider_unavailable` before action-dispatch side
effects. Fixture results and source presence do not prove installed behavior or
detection of a real browser, extension popup, native dialog, credential
manager, passkey prompt, CAPTCHA, or challenge.

`desktop evidence observe` is the task-shaped product action. The
`stacking_or_occlusion` surface is read-only. On a development runtime only,
`passkey_chooser` binds an exact service tab, stages and proves its isolated
desktop scene, performs exactly one selector click expected to open the
chooser, confirms through paired CDP evidence that the surface is absent from
the page, captures the desktop, and restores the prior scene. It does not
activate the CDP target. Production remains read-only pending Plan 0110. Use
`--include-frame` only when response pixels are required. Pixels are removed
from durable job, stream, dashboard, event, and incident records.

`desktop interact` is the atomic observe, locate, act, and verify contract. It
accepts only a pre-existing controller lease, a caller-generated opaque
operation ID, and a registered recipe. It cannot request or take over
control and accepts no coordinates, event plan, arbitrary key, plaintext, or
provider selection. The `cloudflare-turnstile-v1` recipe uniquely locates the
visible phrase, moves through the controlled xdotool adapter, recaptures to
prove a hover-revealed checkbox before button-down, clicks once, and verifies
the challenge state disappeared. It never retries automatically.
The `hcaptcha-checkbox-v1` recipe applies the same one-click and no-keyboard
ceiling to its separately detected widget. A post-click `challenge_open` or
`inconclusive` state is terminal and never starts challenge solving.

The stress receipt covers source-only replay, cleanup, verification,
prompt-intervention, and opaque-handoff projections. Every individual receipt
keeps `closed_live_evidence_required` and cannot open planning. Only a separate
aggregate source-acceptance record may state
`planning_open_implementation_blocked` after the complete source corpus passes.
That aggregate state opens planning only; implementation and live capability
remain blocked pending separately authorized installed-provider proof.

Options:
  --browser-id <id>       Select one retained service-owned browser
  --max-bytes <bytes>     Bound the PNG response (default: 4194304; max: 16777216)
  --locator-id <id>       Select one registered deterministic locator profile
  --max-candidates <n>    Bound candidates (default: 8; max: 32)
  --include-visualization Include an annotated response-only visualization in JSON
  --episode-id <id>       Supply an opaque desktop evidence episode identity
  --evidence-surface <id> Select stacking_or_occlusion or passkey_chooser
  --service-tab-handle-json <json>
                          Bind passkey_chooser to an exact service-owned tab
  --trigger-selector <css>
                          Select the sole bounded page click for passkey_chooser
  --include-frame         Include response-only frame bytes in JSON
  --prompt-profile-id <id>
                          Select p110-external-prompt-v1 for synthetic fixture proof
  --controller-lease-id <id>
                          Require the exact current controller lease
  --operation-id <id>     Supply the opaque idempotency identity for this operation
  --recipe-id <id>        Select p110-pointer-keyboard-v1, p110-foundation-stress-v1, p131-controlled-x11-v1, cloudflare-turnstile-v1, or hcaptcha-checkbox-v1
  --service-name <name>   Desktop action service attribution
  --agent-name <name>     Desktop action agent attribution
  --task-name <name>      Desktop action task attribution

Global Options:
  --session <name>        Select the daemon lane; never sent as request evidence
  --session-name <name>   Select the optional retained browser session lane
  --json                  Include response-only structured payloads

Examples:
  agent-browser desktop capture --browser-id browser-123
  agent-browser desktop capture --browser-id browser-123 --max-bytes 8388608 --json
  agent-browser desktop locate --browser-id browser-123 --locator-id p110-control-v1
  agent-browser desktop locate --browser-id browser-123 --locator-id p110-control-v1 --include-visualization --json
  agent-browser desktop locate --browser-id browser-123 --locator-id cloudflare-turnstile-v1 --json
  agent-browser desktop locate --browser-id browser-123 --locator-id hcaptcha-checkbox-v1 --json
  agent-browser desktop evidence observe --browser-id browser-123 --episode-id scene-check-1 --service-name DesktopEvidence --agent-name codex --task-name inspect-stacking --json
  agent-browser --session fixture-daemon desktop prompt observe --browser-id browser-123 --session-name fixture-browser --prompt-profile-id p110-external-prompt-v1 --service-name DesktopPerception --agent-name fixture-agent --task-name observe-fixture
  agent-browser desktop prompt observe --browser-id browser-123 --prompt-profile-id p110-external-prompt-v1 --include-visualization --json
  agent-browser desktop interact --browser-id browser-123 --controller-lease-id viewer-7 --operation-id operation-7 --recipe-id p110-foundation-stress-v1 --service-name DesktopInteractor --agent-name fixture-agent --task-name stress-synthetic-control --json
  agent-browser desktop interact --browser-id browser-123 --controller-lease-id viewer-7 --operation-id turnstile-1 --recipe-id cloudflare-turnstile-v1 --service-name DesktopInteractor --agent-name codex --task-name verify-turnstile --json
  agent-browser desktop interact --browser-id browser-123 --controller-lease-id viewer-7 --operation-id hcaptcha-1 --recipe-id hcaptcha-checkbox-v1 --service-name DesktopInteractor --agent-name codex --task-name verify-hcaptcha-checkbox --json
"##
        }

        // === Remote View ===
        "remote-view" => {
            r##"
agent-browser remote-view - Route-bound remote-headed browser handoff
Retained view requests keep their key after interrupted replies. A provider-proven
terminal grant or a qualified published expiry renews once under the same handoff.
Revocation, identity mismatch and invalid issuance fail closed; ambiguous replies
stay pending. Dashboard presentation reads do not issue grants.

Usage: agent-browser remote-view open [url] [options]
       agent-browser remote-view resolve <handoff-id>
       agent-browser remote-view inspect <handoff-id>
       agent-browser remote-view extend <handoff-id> --ttl-ms <milliseconds>

Compatible Remote View gateways open administrator handoffs on the verified desktop generation without waiting for browser focus.
When existing assignments have no observable viewing target, a fresh browser open requests another desktop until it finds a usable one or reaches the pool limit, provided the previous acquisition is confirmed. A confirmed replacement remains eligible if another desktop leaves the pool. Before reporting that no target is usable, a fresh open rechecks transient observation failures once. At the limit, restore a viewing target or make capacity available before opening again.
For Native target or focus failures, check failure.providerCause. viewer_mapping_pending means Remote View has not confirmed the desktop connection. verification_overdue means its readiness proof expired. Check the original desktop before retrying. Focus may already have changed.

On remote_view_pool_provisioning_failed, submit a fresh browser open once Remote View provisioning is available (use a new request ID if supplied). Read the failure_log by occurrenceId for the provider cause and executable inspection.
Resolve addresses an existing logical handoff and refuses explicitly closed tasks.
A valid link recreates an automatically expired task tab from retained intent.
The same URL and link expiry are preserved; unrelated current tabs are not substituted.
Unknown creation outcomes require readback rather than blind retries.
Software callers set handoffOperation=set_tab_lifetime with tabInactivityMs.
Software inspect exposes original taskMetadata with supplied or unknown attribution.
firstHumanUseAtMs records qualified first use separately from creation attribution.
Handoff cards show task and profile/session context, omitting empty identity fields.
New remote-view tasks require --service-name, --agent-name, --task-name and --origin-kind.
MCP browser_open requires serviceName, agentName and taskName; origin is recorded as agent.
MCP browser_retention lets an owner service acquire, renew or release a bounded
exact-task/browser/PID context hold. ttlMs is 1 to 300000; renew uses the original
generation receipt. It changes neither explicit leave-open nor credential permission.
Supply service-name, agent-name and task-name at creation; later sharing does not
replace original provenance. Human identity is not inferred from the requester.
Native human handoffs prepare observation before the operator opens the link.
Mode relaunch retains the handoff and requalifies its replacement process.
Graceful close uses the current Native agent epoch without taking human control.
Completed mode changes retain the same handoff even without reconnecting between
changes. Rejoining requires continuous recorded replacements and current process
custody; it preserves the control epoch without taking human control.

A pending mode change does not block the same handoff to its exact live original;
reconnecting preserves the operation and does not close or replace that browser.
An exact producer missing-context read refreshes observation under current
assignment checks without changing the link, task or pending-human hold.
The public URL uses native Remote View authentication without a dashboard login.
Its read-only redirect carries qualified observation context; navigation alone
never acknowledges successful viewer use. Owner maintenance refreshes expired
context without extending the link expiry or the unused-human hold deadline.
Public service requests reject human-use evidence and the internal acknowledgement
operation. Native provider evidence and the exact browser owner establish actual use.
Managed commands accept serviceName, agentName, humanName, originKind, taskName,
purpose, requestId and jobId as descriptive context, never authenticated identity.
Optional pressureInactivityMs opts into measured disposable quota retirement;
0 disables it. Quota admission includes verified children of the selected browser;
unrelated or unverified profile processes still defer retirement.
Automatic retirement rechecks service activity under a close-effect
admission guard; newly admitted work defers close. Explicit close remains separate.
The automatic-close candidate persists intent and attempts before native exclusion
and close effects, then publishes session state with custody before fence completion.
Lost completion replies require original-fence readback; unresolved physical outcomes
retain custody. Native workflow and installed acceptance remain pending.
Pending scope changes are fenced inside SQLite publication and launch/recovery
admission transactions; unrelated profiles remain usable. The error
browser_session_publication_idle_retirement_fenced preserves the original operation
and does not authorize a fresh close or replacement launch.
Acknowledged activity publication retains its latest 4096 completion receipts.
Bookkeeping retries require an exact receipt and unchanged physical browser;
unknown or expired IDs remain rejected. Errors with browser_session_idle_publication_
use unavailable, invalid_record, activity_active or conflict to retain the cause.
Preserve original actions: these errors never authorize replay or activity clearing.
Opening a requested profile may finish a settled retirement after its logical scope
ended. Exact original Native fence readback and atomic publication precede completion;
physical close is never repeated and other profiles remain untouched. Unknown effects,
changed identity and unavailable Native proof retain their reconciliation requirement.
A stale actor cannot repeat an unresolved close. Same-command reopening completes
old retirement publication before launching its replacement.
Preparation also requires fresh atomic admission. Restart reads the original fence;
known preparation with no admitted close reconciles through unchanged task state.
A missing fence after an unknown prepare remains unresolved.
The candidate checks durable profile custody before tab acquisition, creation,
navigation, focus and commands; pending custody returns
browser_session_idle_readback_required. Process-liveness observation remains available.
Command activity and retirement share atomic Runtime SQLite admission. Activity
remains protected through publication; native composition acceptance is pending.
After sending a close to a reattached browser, Agent Browser checks for up to
five seconds that the original process exited. A missing process or a different
verified start identity at the same PID confirms exit, even if the reply was lost.
If observation remains unavailable, the service returns
browser_session_process_observation_unavailable with an unresolved outcome.
Launch custody retains optional original kernel identity across restart. Replayed
observations cannot replace it under the same PID or drop it. Legacy missing
evidence stays missing. The first recorded identity atomically promotes the
private database reader version. New retirement scopes freeze the stored launch
identity; SQLite checks the exact join during claim admission. Scope-bound effects
and readback verify the original process and target. A changed kernel start proves
the original ended without adopting its replacement. New groups missing legacy
identity defer before any new claim, native preparation or attempt. Existing
unresolved operations keep original readback obligations; a scoped runtime request
without identity returns browser_session_idle_original_identity_missing. Native
workflow and installed qualification remain pending.
Scheduled profile cleanup separately qualifies profile activity under a deletion
guard. Quota cleanup admits all selected profiles and browsers before any effect,
including profiles whose browser has ended. Process-census completeness, provider
admission and runtime acceptance are pending.
Software set_link_lifetime with ttlMs replaces a valid link lifetime; 0 is perpetual.
Positive durations set expiry from the edit time without recreating expired targets.
Invalid deadlines leave the link unchanged; expired links reject lifetime edits.
Software callers use handoffOperation=delete to revoke only the durable link.
Deletion preserves the tab, browser, session and pending-human hold across restart.
Closing the last live tab closes its owned browser and retains handoff records.
Automatic expiry retires unprotected empty peers without creating replacement tabs.
Active viewers defer retirement; shared browsers remain outside process custody.
Handoff presentation ignores released assignment history, but requires one active
assignment for the exact desktop generation matching published browser custody.
Software prepare_human with pendingHumanRetentionMs records a separate unused-tab hold.
Positive values set its maximum duration; 0 sets no automatic deadline.
Authenticated navigation registers a continuation with the native viewer. Redirects
and readiness preserve the hold. Only a delivered native display frame acknowledged
by its authenticated connection, joined to the exact current target, establishes use.
Private owner polling consumes qualified use; prefetch/background requests retain the hold.
Failed native observations preserve the hold. Eligible TTL cleanup still commits before
the observation error is reported; read current owner state after a failed reaper reply.
Borrowed browser task expiry retains service activity guards without requiring Native
launch custody. Only the owned task target closes; the borrowed browser remains.
Unavailable browser ownership observations defer that browser, not unrelated expiry.
Native remote_view_open prepares the human hold automatically. Configure its maximum
with pendingHumanRetentionMs or AGENT_BROWSER_PENDING_HUMAN_RETENTION_MS (default 0).
Invalid or overflowing pending deadlines are rejected before browser effects.
A positive value selects tab inactivity retention; 0 selects perpetual retention.
inspect reports tabLifetime separately from link expiry. Configuration does not
navigate or open a viewer; expiration preserves peer tabs and the handoff link.
Converging means pending readiness. Require opened plus operatorVisible.state=ready
before attachment. Native desktop links do not require a viewer grant.
Retained handoffs preserve logical tabs, not indefinite browser processes.
In the default browser workspace, a selected tab missing from current inventory
removes its stale viewer and offers Refresh browsers. The pending refresh is
shown explicitly. The requested selection and peer tabs remain unchanged;
refresh does not automatically choose another tab.
Dashboard/profile permission rejections offer access-check guidance before retrying.
In the default browser workspace, open a tab’s SVG overflow menu or use its
context menu (Shift+F10) for Properties and Copy URL. Properties shows supplied
origin and purpose alongside current browser, profile, desktop, URL, title and
status. Unrecorded historical attribution is explained; descriptive names are not
identity proof. Recorded creation time remains available independently. Properties
shows Throwaway or Durable profile retention, Save name edits the display label,
and Make durable retains a throwaway profile across tasks. IDs, directories and
open tabs are preserved; normal browser and tab idle policies still apply.
Copy URL copies the task URL without creating a handoff or changing selection.
Close Tab confirms one managed task before requesting its exact target through the
existing browser owner. It requires authenticated dashboard access and current
profile permission to close any tab. Cancelling sends no request. A confirmed
close preserves peer tabs; closing the final owned tab also closes its browser.
If close cannot be confirmed, refresh inventory and inspect permission before
trying again.

Selection and Share run in order on each native desktop.
After a service restart, task selection reconnects its verified recorded browser.
It preserves the process, tab and profile; unavailable browsers are not relaunched
by selection.
Share prepares the exact existing task through the public handoff helper and
shows its opaque native link in Handoffs. It preserves the selected peer and
does not navigate the task. Use the small Handoffs rail control to reopen the
panel, then copy or open the same link through existing Remote View authentication.

A valid closed-task handoff keeps its URL and offers Reopen task. A missing saved
profile requires a separate disclosed Reopen with a new profile choice for a
disposable task. Named profiles are never silently replaced; retries rejoin one
retained request. Reopening prepares interactive human assistance.

Handoffs shows compact task, profile and link-status rows. Search at the top
filters instantly by task, profile, session, creator or link ID, ignoring case.
Inspect expands full context, timestamps and independent link/tab lifetimes;
Copy and Open reuse the opaque link. A failed refresh retains the last reported
records. Unavailable inventory is distinct from an empty list.
The drawer expands on wide screens. Sort by task name, creation time or link
expiry using the column controls. Inactive links are amber and hidden until
Show inactive is enabled; an expired task can still have an active link.
Selecting another tab on the same browser desktop preserves the connected
viewer while the owner focuses the tab. A failed focus is reported separately.
Remote View owns the human viewer and its input controls.

Icon controls expose hover help. A task without a native desktop uses its
available browser stream; otherwise it reports desktop availability separately
from a missing tab.
The browser rail lists current browsers and their tabs. Session labels arrive
independently. A partial inventory keeps previously observed windows and shows
their observation time. A confirmed closure removes the row. The daemon owns
session attachment and tab expiry.
The dashboard reads the rail projection on startup and again three seconds
after each completed read. Opening Handoffs loads retained links separately.
Selecting a browser with a known desktop starts its native Remote View
connection immediately. Exact tab focus runs independently on that desktop.
If its signed request expires, the dashboard retries once while the same tab is selected.
If the route is missing, the dashboard requests the selected task's handoff.
Use Reconnect to desktop on a failed tile. It retries the selected connection
and shows Connecting while the viewer loads. Refresh browsers in the toolbar
updates the rail inventory.
Search matches displayed tab labels and URLs, excluding embedded document payloads.
The rail reports Remote View sign-in separately from dashboard sign-in.
Authentication failures ask you to sign in to Remote View; access denials ask
for an account permission check. Sign in through existing Remote View access,
then refresh browsers. The requested selection is preserved.
Native window reads refresh in one background worker. Initial reads can remain
unverified until it completes; cached samples retain their elapsed age and failed
refreshes do not establish presence. These observations never renew tab lifetime.
Automatic cleanup records its latest pass in the private
~/.agent-browser/service/browser-session-reaper.json with timestamps, counts and
bounded error codes. A running or stale receipt is not cleanup success. Retired
history cannot veto current retirement; earlier-allocation peers require proven
original exit. Orphan legacy tab records become closed without physical effects.




Policies opens link lifetime controls for a retained record. Choose Perpetual or
a finite duration in seconds; the finite window starts when saved. This leaves
tab lifetime and unused retention unchanged. Expired links remain revoked.

Tab inactivity and unused retention have separate saves in Policies. Tab expiry
uses the task's last activity; unused retention starts a new wait-for-human window
when saved. Choose finite seconds or keep the unused task until used. A current
wait appears as Awaiting use; Inspect preserves the original first-use timestamp.
The owner observes inactivity through StableTime. Once observed, the window
survives restart. Legacy records start a fresh window at their first observation.

Delete link asks for confirmation and revokes only the selected link. Its browser
and tabs stay open; Cancel has no effect. Unconfirmed deletion keeps the record
visible and offers refresh guidance without an automatic retry.


The five-minute idle reaper closes a browser when all peers are idle and no
active operation holds custody, including after service restart without a
client request. With the Remote View application provider, normal open and resolve prepare the
native desktop without issuing an extra Agent Browser viewer grant.
Clients briefly wait for an existing runtime host to publish its restarted endpoint.
Named-session batches preserve their selected runtime profile and browser build.
Explicit build choices persist per profile for launch and recovery across restart.
Retained recovery reconciles unobserved claims after exact profile process absence.
Provider read failures before launch create no new process claim.

New disposable links expire after seven days. Durable links default to perpetual validity.
Existing finite links keep their expiry. open --handoff-ttl-ms selects a new link's
positive lifetime. inspect reports expiry; extend --ttl-ms ensures at least that
much remaining time, including after target expiry, without recreating a tab or browser.
Expired links return remote_view_handoff_expired and cannot
be extended. Normal open can issue a new link to the same retained tab.
Link expiry does not close browsers or disconnect native viewers.
Upgrades preserve legacy link expiry, including perpetual links.
Reconnect using the same handoff URL. Opening it restores an idle-cleaned
retained browser before redirecting to its native desktop, without viewer grants.
Opening the same handoff uses native authentication before selecting its addressed tab.
The continuation waits for owner preparation; a delivered request is not replayed.
Ordinary automation also recovers retained idle browsers without opening the link first.
On Linux, exact-profile opens reconcile current process and CDP evidence before
placement. Stale inventory does not require manual attach or revision repair.
Tasks own separate tabs; closing a task preserves peers and borrowed browsers.
Retained local sessions can recover on a current native desktop when the profile
is free, keeping their logical session identity.
A lost managed browser can recover after positive process and profile absence.
A reused PID does not block recovery when current identity proves it unrelated
and a fresh census proves the retained profile absent. Unknown identity or
profile occupancy blocks recovery; unrelated processes remain untouched.
Logical browser, session, tab and handoff IDs remain stable; physical targets
and the CDP endpoint change. Interrupted recovery requires custody readback.
Explicitly closed sessions and tabs remain closed.
Valid retained handoffs preserve their exact sessions through inactivity and
client reconnect. Close the tab or session explicitly; invalid or closed
bindings do not prevent idle cleanup or grant additional access.


`remote-view open` selects a service-owned remote-view route, launches or
reuses a remote-headed browser on the bound display, opens the requested tab,
checks visible browser-window evidence, checks out the route, and returns
dashboard/external operator URLs.
Successful JSON responses include post-checkout operatorVisible; require
operatorVisible.state=ready before claiming the handoff is visible to the
operator. operatorVisible also includes selected target evidence and route,
display, browser, tab, stream, and Guacamole component states. A visible
browser with the wrong selected URL reports operatorVisible.state=wrong_tab.
Hosted dashboards rebase only a recognized loopback /guacamole/ iframe path
onto the configured public origin. The resulting iframe URL is internal
presentation plumbing and is never the durable operator handoff.
For simultaneous viewing, a connected direct frame retires its exact startup
reservation. Reconnect requires a current reservation revision and two fresh
empty provider snapshots before another primary is admitted. Unconfirmed
reservations expire after 30 seconds; the election deadline stays 15 seconds.
Repeat opens on the same route reuse a live same-origin target when available
and report tabAcquisitionDecision plus duplicateTargetCleanup evidence.
If the display and tab are ready but the Guacamole operator route is not,
operatorVisible.state=guacamole_route_unavailable.
If the selected tab has no CDP target id,
operatorVisible.state=cdp_target_unavailable.
If retained route-pool metadata points at a stale route allocation,
operatorVisible.state=stale_route_record.
Service reconciliation also compares every retained RDP route with its current
X11 socket. A missing display changes the route-pool entry to unavailable and
orphans its checked-out route before another browser launch is planned. Once
the operator restores the RDP desktop, reconciliation returns the pool entry
to available and clears the stale checkout.
Responses also include browserBuildProof with the requested browser build,
selected build, executable path when known, and mismatch state.
When a likely one-time operator handoff passes a new arbitrary runtime profile,
oneTimeProfileWarning recommends a managed one-time profile id.
For route-bound reconnect, keep the original link. A retained presentation
receipt or another tab at the same URL cannot establish current visibility.
Dry runs return operatorVisible.state=not_checked.
Simultaneous Guacamole viewers share a backend-owned primary connection bound
to the exact browser and display. Closing a viewer preserves that primary.
Same-handoff revalidation preserves an existing primary only with exact retained
acquisition proof; pending routes cannot start new primaries.
Provider inventory refresh preserves current reservations as pending.
Revalidation retains the same browser capacity slot and its recovery lease.
Dashboard ingress allows up to 21 seconds for the primary-start response;
reconcile an uncertain startup outcome before another attempt.
A failed primary remains explicit; reopening the durable URL does not restart it.
Dashboard Retry connection can replace the exact terminated attempt after fresh
ownership verification. It preserves live primaries, browsers and durable URLs;
changed ownership and stale terminal retries are refused.
Primary guards distinguish state/authority read failures from identity changes.
A lock timeout pauses provider writes for at most three fresh proof attempts,
100 ms apart. Changed ownership fails immediately; exhausted contention remains
terminal. No cached proof authorizes writes during the pause.
Primary termination records retain the typed cause, elapsed lifetime and
route/session/display references in the private failure journal.
Dashboard fetch-failure elapsedMs measures time until fetch resolves or rejects; delayed journal delivery does not inflate it. The client rounds the wire value to nonnegative whole milliseconds so the integer-only receiver accepts high-resolution browser timings.
The primary connection batches image acknowledgements and checks fresh ownership before each write. Slow ownership reads run off the dashboard asynchronous workers so they do not block unrelated requests.
Failed primary responses include occurrenceId and, when known, terminalOccurrenceId
for journal correlation; retrySafe remains false.

Options:
  --runtime-profile <id>       Use a managed runtime profile, for example last30days-facebook
  --browser-build <build>      Browser build: stock_chrome, chromiumQ, or cdp_free_headed
                              Linux managed opens verify the actual executable and reject incompatible reuse;
                              chromiumQ requires a ready configured build manifest.
  --view-stream-provider rdp_gateway
                               Use the Guacamole/RDP gateway view stream
  --provider rdp_gateway       Compatibility alias for --view-stream-provider rdp_gateway
  --route-pool-entry-id <id>   Select one retained route-pool entry
  --route-pool-entry-json <json>
                               Use one inline route-pool entry from doctor/readiness output
  --route-id <id>              Select an existing remote-view route id
  --display <name>             Bind to an explicit route display, for example :11
  --display-allocation-id <id> Bind to an explicit display allocation id
  --browser-id <id>            Reuse or bind a specific service browser id
  --session-name <name>        Browser state name for cookies/localStorage
  --service-name <name>        Caller service label for service trace records
  --agent-name <name>          Caller agent label for service trace records
  --task-name <name>           Caller task label for service trace records
  --job-timeout-ms <ms>        Positive per-request service job timeout for slow launches
  --service-state-lock-timeout-ms <ms>
                               Serialized Service State wait budget from 1 to 300000 ms
  --manual-login-launch        Use the minimal headed Chrome flag posture while keeping managed CDP
  --dry-run                    Show planned route, launch, tab, and checkout commands
  --json                       Output JSON

Environment:
  AGENT_BROWSER_RDP_ROUTE_POOL_JSON
                               JSON array emitted by route-pool readiness. When no
                               --route-pool-entry-json is supplied, remote-view
                               open carries this pool in the request so a fresh
                               caller preflight can override stale daemon state.
  AGENT_BROWSER_RDP_ROUTE_USER_POOL_JSON
                               Optional JSON array for workstation route-user
                               setup. Each entry declares id, connectionName,
                               routeUser, and optional legacyConnectionName.
                               Passwords are generated and stored in the
                               user-scoped Guacamole secret file.

Global placement:
  Global flags such as --runtime-profile, --session, --session-name,
  --browser-host, --view-stream-provider, --control-input-provider, and
  --display-isolation may appear before or after remote-view open.
  --session selects the agent-browser daemon session. --session-name selects
  saved browser state and is also copied into the remote-view open request.

Examples:
  agent-browser --json remote-view open https://www.facebook.com/ --view-stream-provider rdp_gateway --service-name codex --agent-name Codex --task-name "Open browser task" --origin-kind agent
  agent-browser remote-view open https://www.facebook.com/ --runtime-profile last30days-facebook --browser-build chromiumQ --view-stream-provider rdp_gateway --job-timeout-ms 120000 --service-name codex --agent-name Codex --task-name "Open browser task" --origin-kind agent
  agent-browser remote-view open https://messages.google.com/web/conversations --runtime-profile google-messages --browser-build stock_chrome --view-stream-provider rdp_gateway --manual-login-launch --service-name codex --agent-name Codex --task-name "Open browser task" --origin-kind agent
  agent-browser --session facebook-route remote-view open https://www.facebook.com/ --runtime-profile last30days-facebook --session-name last30days-facebook --view-stream-provider rdp_gateway --service-name codex --agent-name Codex --task-name "Open browser task" --origin-kind agent
  agent-browser remote-view open linkedin.com --route-pool-entry-id guacamole-rdp-a --display :11 --dry-run
"##
        }

        // === Doctor ===
        "doctor" => {
            r##"
agent-browser doctor - Diagnose local environment and browser connectivity

Usage: agent-browser doctor windows-browser [--port <port>] [--host <host>] [--scan-ports] [--firewall] [--json]
       agent-browser doctor remote-view [--session <name>] [--runtime-profile <id>] [--route-id <id>] [--allow-shared-target] [--json]
       agent-browser remote-view open [url] [--runtime-profile <id>] [--browser-build <build>] [--view-stream-provider rdp_gateway] [--route-pool-entry-id <id>] [--route-pool-entry-json <json>] [--display <name>] [--manual-login-launch] [--dry-run]

Subcommands:
  windows-browser       Diagnose WSL to Windows browser CDP routing without changing system state
  remote-view           Diagnose install, RDP gateway, private display allocator, Guacamole local/public routes, XRDP, RDP user, privilege, config, route-display, and display-access state
  remote-view open      Select a service-owned remote-view route, launch on the bound display, open a tab, and return dashboard/external route URLs

Options:
  --port <port>         Fixed CDP port to probe for operator-owned browsers (default: 9222)
  --host <host>         Probe one explicit host instead of route candidates
  --scan-ports          Run a bounded scan of common browser/debug ports and localhost listeners
  --firewall            Query Windows firewall and Hyper-V firewall state through PowerShell when available
  --allow-shared-target Treat shared Guacamole RDP targets as diagnostic-ready for route-pool inspection
  --session <name>      Report readiness for one retained remote-view daemon session
  --runtime-profile <id>
                       Report readiness for one retained runtime profile
  --route-id <id>       Report readiness for one retained remote-view route
  --browser-build <build>
                       Select the browser build for remote-view open, for example chromiumQ
  --view-stream-provider rdp_gateway
                       Select the RDP gateway view stream for remote-view open
  --provider rdp_gateway
                       Compatibility alias for --view-stream-provider rdp_gateway
  --route-pool-entry-id Select one retained route-pool entry for remote-view open
  --route-pool-entry-json
                       Use one inline route-pool entry, including route descriptor URL roles, for remote-view open
  --display <name>      Bind remote-view open to the selected route display, for example :11
  --manual-login-launch Use the minimal headed Chrome flag posture while keeping managed CDP
  --json               Output machine-readable diagnostics

Environment:
  AGENT_BROWSER_RDP_ROUTE_POOL_JSON
                       JSON route-pool array copied into remote-view open requests when no inline route entry is supplied
  AGENT_BROWSER_RDP_ROUTE_USER_POOL_JSON
                       Optional arbitrary-size route-user inventory consumed by workstation route setup

Post-setup validation:
  When profileSmoke.available is true, run pnpm test:wsl-windows-chromium-profile-live
  from the repo to verify Windows chromiumQ profile writes from WSL.

Timeout handling:
  remote-view doctor reports child-command timeouts with distinct *_timed_out
  issue codes. A timeout does not prove install or readiness drift. Run the
  issue's direct nextCommand, while a completed missing-display inspection
  remains the primary route-session remediation.

Remote-control install readiness:
  In JSON output, remoteControl.installDoctorReady is the raw embedded install
  result and remoteControl.installReady is the effective single-route gate.
  Duplicate-profile pressure is nonblocking only when it is the sole install
  issue and readiness-impacting resource candidates are zero; accepted warning
  codes remain visible in nonBlockingInstallIssueCodes and the embedded install
  report. The remote-view open request still rejects same-profile conflicts.

Runtime-health interlock:
  On Linux, bash scripts/install-dashboard-user-service.sh installs the
  dashboard, a recurring user-scoped interlock, and a daily Guacamole
  PostgreSQL backup timer. Use pnpm status:rdp-guac-postgres to verify mount
  and cluster identity continuity, pnpm backup:rdp-guac-postgres for an
  immediate checksummed dump, and pnpm drill:rdp-guac-postgres-restore for an
  isolated restore proof. The interlock invokes the installed lightweight
  workstation reconciler directly. It reconciles route users through the
  non-PAM helper, applies only identity-proven unattended cleanup, advances
  retention, and records bounded backoff without requiring a checkout or pnpm.

Examples:
  agent-browser doctor windows-browser
  agent-browser doctor windows-browser --port 9222
  agent-browser doctor windows-browser --scan-ports --firewall
  agent-browser doctor windows-browser --host 127.0.0.1 --port 9222 --json
  agent-browser doctor remote-view
  agent-browser doctor remote-view --json
  agent-browser doctor remote-view --session google-messages --route-id guacamole:1 --json
  agent-browser remote-view open https://www.linkedin.com/ --runtime-profile stealthcdp-default --browser-build chromiumQ --view-stream-provider rdp_gateway --service-name codex --agent-name Codex --task-name "Open browser task" --origin-kind agent
  agent-browser remote-view open linkedin.com --route-pool-entry-id pool-a --display :11 --dry-run
"##
        }

        // === Setup ===
        "setup" => {
            r##"
agent-browser setup - Generate reviewed setup helpers

Usage: agent-browser setup windows-browser --print-powershell [options]

Subcommands:
  windows-browser       Print a Windows PowerShell setup script for WSL to Windows browser CDP routing

Options:
  --print-powershell    Print the PowerShell script to stdout without changing system state
  --doctor              Embed current route diagnostics and infer mirrored vs nat when mode is not explicit
  --port <port>         Fixed CDP port for operator-owned Windows browsers (default: 9222)
  --mode <mode>         Route mode: mirrored, nat, or ssh (default: mirrored)
  --windows-user <user> User placeholder for the SSH tunnel command
  --windows-host <host> Host placeholder for the SSH tunnel command
  --rule-name <name>    Hyper-V firewall rule name (default: agent-browser-cdp-<port>)
  --json                Output the generated script and metadata as JSON

Safety:
  The agent-browser command is preview-only and never edits .wslconfig,
  firewall, SSH, or browser state. The generated script is dry-run by default
  and requires its own -Apply switch before creating a scoped Hyper-V firewall
  rule.

Post-setup validation:
  The generated script reminds operators to run doctor again, then run
  pnpm test:wsl-windows-chromium-profile-live when profileSmoke.available is true.

Examples:
  agent-browser setup windows-browser --print-powershell
  agent-browser setup windows-browser --print-powershell --doctor
  agent-browser setup windows-browser --print-powershell --port 9222 > windows-browser-setup.ps1
  agent-browser setup windows-browser --print-powershell --mode ssh --windows-user ecoch --windows-host winhost
"##
        }

        // === Connect ===
        "connect" => {
            r##"
agent-browser connect - Connect to browser via CDP

Usage: agent-browser connect <port|url>

Connects to a running browser instance via Chrome DevTools Protocol (CDP).
This allows controlling browsers, Electron apps, or remote browser services.

Arguments:
  <port>               Local port number (e.g., 9222)
  <url>                Full WebSocket URL (ws://, wss://, http://, https://)

Supported URL formats:
  - Port number: 9222 (connects to http://localhost:9222)
  - WebSocket URL: ws://localhost:9222/devtools/browser/...
  - Remote service: wss://remote-browser.example.com/cdp?token=...

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  # Connect to local Chrome with remote debugging
  # Start Chrome: google-chrome --remote-debugging-port=9222
  agent-browser connect 9222

  # Connect using WebSocket URL from /json/version endpoint
  agent-browser connect "ws://localhost:9222/devtools/browser/abc123"

  # Connect to remote browser service
  agent-browser connect "wss://browser-service.example.com/cdp?token=xyz"

  # After connecting, run commands normally
  agent-browser snapshot
  agent-browser click @e1
"##
        }

        // === Runtime streaming ===
        "stream" => {
            r##"
agent-browser stream - Manage live WebSocket browser streaming

Usage:
  agent-browser stream enable [--port <port>]
  agent-browser stream disable
  agent-browser stream status

Enables or disables the session-scoped WebSocket stream server without restarting
an already-running daemon. If --port is omitted, agent-browser binds an
available localhost port automatically and reports it back.

Notes:
  - 'stream enable' creates the WebSocket server or returns its existing status.
  - No port, port 0, or the current port reuses the listener; a different port requires disable first.
  - WebSocket clients trigger frame streaming automatically.
  - 'screencast_start' and 'screencast_stop' still control explicit CDP screencasts.
  - Service-owned local and attached CDP browsers can advertise cdp_screencast
    viewStreams backed by the session stream server, with readiness reasons
    when CDP or the stream server is unavailable.
  - Streaming is always enabled. Set AGENT_BROWSER_STREAM_PORT to bind to a
    specific port instead of the default OS-assigned port.
  - Service requests with params.browserHost=remote_headed launch headed Chrome
    through CDP while using a hidden Xvfb display on Linux by default. Set
    displayIsolation=shared_display with AGENT_BROWSER_REMOTE_HEADED_DISPLAY to
    reuse an existing display, and AGENT_BROWSER_REMOTE_VIEW_URL to record an
    external operator view URL.
    Use AGENT_BROWSER_REMOTE_VIEW_FRAME_URL, AGENT_BROWSER_REMOTE_VIEW_EXTERNAL_URL,
    AGENT_BROWSER_REMOTE_VIEW_ROUTE_ID, AGENT_BROWSER_GUACAMOLE_CONNECTION_ID, and
    AGENT_BROWSER_GUACAMOLE_CONNECTION_NAME when a Guacamole or RDP gateway stream
    has service-owned route metadata. A bare Guacamole root URL is preserved as a
    root URL rather than repaired with a built-in connection hash.
    Set AGENT_BROWSER_REMOTE_VIEW_PROVIDER=rdp_gateway for an HTML5 RDP gateway
    URL that the dashboard should embed.
  - Linux remote_headed launches disable Chromium's Vulkan/ANGLE path and force
    desktop GL so XRDP and Xvfb view streams paint the headed browser surface.
    Remote-headed launches suppress the crash-restore bubble without rewriting Profile exit state.
    Remote-headed launches start maximized by default and run the same native
    maximize step as view_focus so the browser tracks Guacamole or XRDP viewport
    resizing. Remote-headed launch commands also carry the remote display, view
    URL, view provider, and control-input environment hints into an existing
    daemon instead of relying on stale daemon environment.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser stream status
  agent-browser stream enable
  agent-browser stream enable --port 9223
  agent-browser stream disable
"##
        }

        "service recover" => {
            r##"
agent-browser service recover - Inspect local recovery evidence

Usage: agent-browser service recover [--restore] [--json]

Run as the Service owner. Inspection reports backup health, historical
registration evidence and the next step without dispatching a browser action.
Use --restore only when inspection recommends staging. A verified source or
matching configuration commit is required. The candidate stays separate.
Check configurationContinuation for exact reconstruction, backupCurrentness
for freshness and backup.throughRevision for the last known revision. Verify access, occupancy and earlier outcomes
independently before starting new work.
"##
        }

        "service" => {
            r##"
agent-browser service - Inspect service-mode state

Use a schema 10 reader with the upgraded database and its backups.
An older MCP client may report browser_runtime_database_schema_unsupported:10
before reaching the host. Restart that client with the current executable and reconnect.

Unknown effects retain their record. Automatic resource settlement
requires positive original-process exit and never replays the command.

CDP-free idle close uses original OS identity and confirms exit without debugging
or force kill. Explicit handoff can retain a verified live original after its idle
worker ends, preserving the attempted-close history and unsettled outcome.
An exact completed automatic close also permits a valid retained CDP-free handoff
to wake its logical browser through Native admission and restore Chrome's saved
session without CDP navigation replay. New launches use the configured startup
URL. CDP-free startup skips Chrome first-run and default-browser prompts. The profile and links survive; saved pages do not prove unsaved form state
or account authentication. Unknown close evidence or changed targets remain refused. Mode replacement
checks Native window readiness on its exact observed launch assignment before publication.
Window qualification observes only; input-policy readiness does not gate mode completion.
Handoff-link deletion wins concurrent lifetime edits without closing the target.

Use service --help or service -h for local help without starting a browser
or rewriting Service State. Unsupported subcommands remain typed errors.

Only the runtime host migrates older stores to schema 10 after verifying a
backup. Reconnect MCP with the current executable after upgrade. Keep the
new action receipts. Restoring older data could repeat completed actions.


Usage:
  agent-browser service recover [--restore] --json
  agent-browser service state validate --path <absolute-path> --json
  agent-browser service status [--full-tab-history]
  agent-browser service status --watch [--interval <ms>] [--count <n>]
  agent-browser service watch [--interval <ms>] [--count <n>]
  agent-browser service reconcile [--authoritative-route-pool-json <json-array>]
  agent-browser service runtime-backup status
  agent-browser service runtime-backup create
  agent-browser service resources [--monitor-summary|--write-monitor-summary]
  agent-browser service gc [--dry-run|--apply --review-token <token>|--apply --force-without-review]
  agent-browser service prune-retained [--dry-run|--apply] [--closed-tabs|--no-closed-tabs] [--not-started-browsers|--no-not-started-browsers] [--process-exited-browsers] [--released-sessions] [--abandoned-sessions] [--orphaned-profiles] [--display-allocations] [--abandoned-session-min-age-minutes <n>]
  agent-browser service repair-retained [--dry-run|--apply] [--missing-lease-observed-at|--no-missing-lease-observed-at]
  agent-browser service access-plan [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--session-name <name>] [--target-service-id <id>] [--site-id <id>] [--login-id <id>] [--account-id <id>] [--url <url>] [--site-policy-id <id>] [--challenge-id <id>] [--readiness-profile-id <id>] [--runtime-profile <id>] [--browser-build <stock_chrome|chromiumQ|cdp_free_headed>] [--browser-host <local_headless|local_headed|docker_headed|remote_headed|cloud_provider|attached_existing>] [--view-stream-provider <cdp_screencast|chrome_tab_webrtc|virtual_display_webrtc|novnc|rdp_gateway|external_url>] [--control-input-provider <cdp_input|webrtc_input|vnc_input|manual_attached_desktop>] [--display-isolation <private_virtual_display|shared_display|ambient_display>]
  agent-browser service browser-capability preflight --browser-build <stock_chrome|chromiumQ|cdp_free_headed> [--target-service-id <id>] [--site-id <id>] [--login-id <id>] [--account-id <id>] [--url <url>] [--runtime-profile <id>] [--profile <path>] [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--headed|--headless] [--cdp-free]
  agent-browser service browser-capability guide [--browser-build <stock_chrome|chromiumQ|cdp_free_headed>] [--target-service-id <id>] [--site-id <id>] [--login-id <id>] [--account-id <id>] [--service-name <name>] [--task-name <name>] [--reason <text>]
  agent-browser service browser-capability prefer --browser-build <stock_chrome|chromiumQ|cdp_free_headed> --preferred-executable-id <id> [--id <binding-id>] [--target-service-id <id>] [--site-id <id>] [--login-id <id>] [--account-id <id>] [--service-name <name>] [--task-name <name>] [--preferred-host-id <id>] [--preferred-capability-id <id>] [--priority <n>] [--reason <text>]
  agent-browser service profiles
  agent-browser service profiles <profile-id> diagnose
  agent-browser service profiles <profile-id> repair --capability-file /absolute/private/path/profile.cap
  agent-browser service profiles <profile-id> repair --apply --plan /absolute/path/repair-plan.json --session-name <daemon-route> --capability-file /absolute/private/path/profile.cap
  agent-browser service profiles <profile-id> reset --scope runtime --capability-file /absolute/private/path/profile.cap
  agent-browser service profiles <profile-id> reset --scope authentication --target-service-id <id> --capability-file /absolute/private/path/profile.cap
  agent-browser service profiles <profile-id> reset --scope <runtime|authentication> --apply --plan /absolute/path/reset-plan.json --capability-file /absolute/private/path/profile.cap
  agent-browser service leases
  agent-browser service leases doctor
  agent-browser service leases watch --interval 1000 --count 5
  agent-browser service leases capability-status --principal-id last30days --profile-id last30days-facebook
  agent-browser service leases register --principal-id odollo-fulfillment --profile-id fedex --capability-out /absolute/private/path/fedex.cap
  agent-browser service leases rotate-capability --principal-id last30days --profile-id last30days-facebook --expected-capability-id <id> --expected-registry-revision <n> --capability-out /absolute/private/path/last30days.cap
  agent-browser service leases <lease-id> explain
  agent-browser service leases <lease-id> rejoin --revision <lease-revision> --capability-file /absolute/private/path/fedex.cap --expires-at <rfc3339>
  agent-browser service leases <lease-id> renew --revision <lease-revision> --capability-file /absolute/private/path/fedex.cap --expires-at <rfc3339>
  agent-browser service leases <lease-id> release --revision <lease-revision> --capability-file /absolute/private/path/fedex.cap
  agent-browser service leases <lease-id> reconcile plan --revision <lease-revision> --capability-file /absolute/private/path/fedex.cap --expires-at <rfc3339>
  agent-browser service leases <lease-id> reconcile apply --revision <lease-revision> --capability-file /absolute/private/path/fedex.cap --plan-file /absolute/path/plan.json
  agent-browser service recovery acquire --profile-id <id> --capability-file /absolute/private/path/profile.cap
  agent-browser service recovery plan --profile-id <id> --capability-file /absolute/private/path/profile.cap --expires-at <rfc3339>
  agent-browser service recovery apply --plan-file /absolute/path/recovery-plan.json --capability-file /absolute/private/path/profile.cap --session-name <sealed-daemon-route>
  agent-browser service recovery status <recovery-id> --capability-file /absolute/private/path/profile.cap
  agent-browser service profiles lookup [--search <text>] [--hostname <host>] [--profile-id <id>] [--profile-name <name>] [--service-name <name>] [--target-service-id <id>] [--site-id <id>] [--login-id <id>] [--account-id <id>] [--authentication-state <state>] [--freshness-state <state>] [--tag <tag>] [--url <url>] [--browser-build <build>]
  agent-browser service sessions
  agent-browser service browsers

Resource census protects recognized production and isolated development install
surfaces. Stable dashboard ingress waits through service jobTimeoutMs plus
response grace; an indeterminate delivered mutation returns
mutation_outcome_unknown with retrySafe=false and must be inspected before retry.
Service-owned tab handles use cleanupPolicy=close_tabs; tab_handle_release closes
the exact authorized target, verifies removal and preserves observed peer tabs.
Unverified cleanup fails and retains the handle; inspect the request's service trace.
Explicit tab_close targetId/tabId/handle selectors never fall back to the active tab.
Conflicting selectors fail before close. The returned closed number is an index;
targetRemovalVerified proves physical removal. Release-only opts out of physical close.
Cold owned tab_new reuses an empty bootstrap about:blank target and reports
coldLaunch, tabAcquisitionDecision, initialTargetCount, and restoredTargetCount.
An explicit --browser-build selection wins over site, profile, preference, and
service defaults, including browserBuild nested under service request params.
Google and Gmail use headed chromiumQ for attachable first sign-in.
Only requiresCdpFree site policy forces detached CDP-free first login.
Access plans expose decision.lifecycleReplacement with owner generation, lifecycle
and cleanup states, terminal evidence, replacementEligible, requiredAction, and
the exact replacementBrowserId and replacementSessionName for an eligible
terminal owner. The copied launch request carries that session automatically.
Nonterminal lifecycle and owner rows remain diagnostic evidence and never block
a cold launch without a canonical current claim or fresh physical collision.
Reviewed --process-exited-browsers includes degraded browser placeholders only
without PID, CDP, or live tabs and preserves lifecycle aliases in candidateReasons.
  agent-browser service tabs
  agent-browser service monitors --summary --failed
  agent-browser service monitors run-due
  agent-browser service monitors pause <monitor-id>
  agent-browser service monitors resume <monitor-id>
  agent-browser service monitors reset <monitor-id>
  agent-browser service monitors triage <monitor-id> [--by <text>] [--note <text>]
  agent-browser service site-policies
  agent-browser service providers
  agent-browser service challenges
  agent-browser service cancel <job-id> [--reason <text>]
  agent-browser service retry <browser-id> [--by <text>] [--note <text>]
  agent-browser service acknowledge <incident-id> [--by <text>] [--note <text>]
  agent-browser service resolve <incident-id> [--by <text>] [--note <text>]
  agent-browser service activity <incident-id>
  agent-browser service trace [--limit <n>] [--browser-id <id>] [--profile-id <id>] [--session-id <id>] [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--since <timestamp>]
  agent-browser service jobs [--id <job-id>] [--limit <n>] [--state <state>] [--action <action>] [--profile-id <id>] [--session-id <id>] [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--since <timestamp>]
  agent-browser service incidents [--summary] [--remedies] [--id <incident-id>] [--limit <n>] [--state <state>] [--severity <severity>] [--escalation <escalation>] [--handling-state <state>] [--kind <kind>] [--browser-id <id>] [--profile-id <id>] [--session-id <id>] [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--since <timestamp>]
  agent-browser service remedies [--limit <n>] [--handling-state <state>] [--browser-id <id>] [--profile-id <id>] [--session-id <id>] [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--since <timestamp>]
  agent-browser service remedies apply --escalation <browser_degraded|monitor_attention|os_degraded_possible> [--by <text>] [--note <text>]
  agent-browser service events [--limit <n>] [--kind <kind>] [--browser-id <id>] [--profile-id <id>] [--session-id <id>] [--service-name <name>] [--agent-name <name>] [--task-name <name>] [--since <timestamp>]
  agent-browser service profiles <profile-id> seeding-handoff [target-service-id]
  agent-browser service profiles <profile-id> verify-seeding <target-service-id> [--state <fresh|stale|seeded_unknown_freshness|blocked_by_attached_devtools>] [--evidence <text>] [--account-id <id>] [--account-ids <id,id>]

During SQLite cutover, service_state_maintenance with no_effect means the
request was refused before dispatch. Retry that request after maintenance.
Check service status before continuing work with an uncertain outcome.

Commands:
  recover [--restore]   Inspect Service State recovery evidence locally. With --restore,
                        stage a separately verified configuration candidate only.
  state validate        Validate exact Service State bytes with this installed parser without writing or starting a service
  status                Show worker state, browser health, profile lease waits, redacted crash recovery progress, configured site policies, and providers
  watch                 Poll service status until interrupted
  reconcile             Probe persisted browser records and update service state
  prune-retained        Dry-run or apply removal of inert retained browser, closed-tab, orphaned profile, and display allocation records
  repair-retained       Dry-run or apply safe repair of legacy inert retained session evidence
  access-plan           Show the no-launch profile, readiness, site-policy, provider, challenge, and browser-build routing recommendation
  browser-capability    Preflight guarded executable routing for one requested browser build without launching
  browser-capability guide
                        List known executable IDs and copyable prefer commands derived from the current registry
  browser-capability prefer
                        Persist an advisory browserPreferenceBindings row for a primary browser on a site, account, service, or task filter
  profiles              Show retained service profile records and derived allocation state
  profiles lookup       Rank catalog profiles by identity, hostname, alias, account, auth, freshness, tag, and free text without launching
  profiles <id> diagnose
                        Join current profile, process, owner, lease, Chrome lock, readiness and presentation evidence without launching or changing state
  profiles <id> repair  Plan by default, or apply one sealed exact-profile repair with --apply, --plan, and the private capability file
  profiles <id> reset   Plan by default, or apply a sealed runtime or target-authentication reset; profile-data reset is unavailable
  profiles <id> seeding-handoff [target]
                        Show the detached runtime-login command and operator steps for profile seeding
  profiles <id> verify-seeding <target>
                        Record the bounded post-close auth probe result for a seeded profile
  sessions              Show retained service session records
  browsers              Show retained service browser records and latest health evidence
  tabs                  Show retained service tab records
  monitors             Show retained service monitor records, filters, and summary
  monitors run-due     Run due active service monitors now through the service worker
  monitors pause       Pause one noisy service monitor
  monitors resume      Resume one paused or faulted service monitor
  monitors reset       Clear one reviewed monitor failure count
  monitors triage      Acknowledge related monitor incident and clear reviewed failures
  site-policies         Show configured service site-policy records
  providers             Show configured service provider records
  challenges            Show retained auth, 2FA, captcha, passkey, and blocked-flow challenge records
  cancel                Cancel a queued job or request running job cancellation
  retry                 Enable one new recovery attempt for a faulted browser
  acknowledge           Record that an operator has seen a retained incident
  resolve               Mark a retained incident handled with operator metadata
  activity              Show a normalized incident timeline from related events, jobs, and handling metadata
  trace                 Show events, jobs, incidents, and activity for one service/task trace
  jobs                  Show recent service control-plane jobs
  incidents             Show grouped retained service incidents, summary groups, or remedy groups with --remedies
  remedies              Show active browser_degraded, monitor_attention, and os_degraded_possible remedy groups
  remedies apply        Apply supported active remedy groups through the service worker
  events                Show recent service reconciliation, launch, browser health, recovery, profile lease wait, and tab lifecycle events

Notes:
  - It does not launch a browser.
  - Retirement permits diagnostic snapshots while fencing controller and handoff writes. A blocked writer returns within its lock budget; inspect with agent-browser service jobs --json and refresh the access plan before retrying. Uncertain effects require reconciliation, not replay.
  - Lock-holder elapsed time is freshly observed on Unix; legacy or unsupported clocks report unknown. Retirement fence ownership is separate from shared Service State admission.
  - Verified local reboot expires prior process claims and attachments. Check current occupancy before reacquiring profiles. A service restart alone does not prove browser exit.
  - service_job_lookup_interrupted permits a new authorized profile lookup. For service_job_outcome_unknown verify original job and request IDs with the owning service before retrying.
  - Linux can reconcile a legacy read-only profile lookup after verified service host exit without replay. Active or uncertain work remains protected.
  - service recover inspects the local store and reports historical profiles and uncertainty.
    Use --restore only when advised. It never activates a candidate or repeats a prior operation.
  - Service State save diagnostics describe storage only. outcome=aborted means rollback succeeded, outcome=uncertain means recovery may publish the change, and outcome=committed means publication succeeded but journal cleanup failed. A prior transaction outcome applies to that earlier save. Preserve the journal. Use agent-browser service recover --json for SQLite. Use agent-browser service state validate --path <absolute-path> --json for legacy JSON without replay. Resolve the storage failure and verify the original request before continuing. Do not repeat an uncertain browser action.
  - service state validate reads only the supplied absolute path and the running executable. It returns the exact state SHA-256, the parser executable SHA-256, and an accepted or error classification. It never consults, locks, recovers, or writes the default Service State store.
  - service prune-retained defaults to dry-run and removes nothing unless --apply is present.
  - service prune-retained removes closed tabs and inert not_started browser records by default; process_exited and unreachable browser records require --process-exited-browsers because they may carry failure evidence. With --abandoned-sessions, that explicit flag can also remove old failed retained session lanes that have no retained tabs.
  - service prune-retained --released-sessions removes released or expired session records only when all linked browsers are inert not_started placeholders and the session has no retained tabs.
  - service prune-retained --abandoned-sessions extends that explicit session cleanup to shared or exclusive session records with a parseable lastLeaseObservedAt or createdAt older than --abandoned-session-min-age-minutes, which defaults to 1440; dry-runs also report skipped abandoned sessions that are too fresh or missing age evidence, plus grouped skippedSummary rows for triage.
  - service prune-retained --orphaned-profiles removes unreferenced ephemeral profile records. Present managed_one_time directories require 24 terminal hours; failed or quarantined directories require seven days and review; persistent profiles are never age-deleted. Apply uses an exact-root quarantine manifest and removes the record only after directory reclamation succeeds.
  - service prune-retained --display-allocations classifies retained display allocation records and removes only apply-safe orphan, stale-route, or historical-placeholder allocations.
  - service repair-retained defaults to dry-run and stamps current observation time onto legacy shared or exclusive inert session placeholders only when --apply is present; repaired sessions become too fresh for abandoned-session pruning until the minimum age guard elapses.
  - service access-plan prints the service-owned profile, browser-build, browser-host, view-stream, control-input, and display-isolation recommendation that HTTP GET /api/service/access-plan and MCP service_access_plan return.
  - Access-plan profileSelection is a typed no-effect result. Compatible registry evidence wins over an equally ranked incompatible retained profile; an incompatible explicit runtimeProfile returns reason=profile_compatibility_missing_or_blocked and no executable service request.
  - Access-plan permission and occupancy denials take priority over freshness or seeding advice. Follow decision.recommendedAction and the exact profileAccess.decision.nextAction to inspect the blocker.
  - service access-plan reports decision.oneTimeProfileRecommendation for RDP/manual/remote-headed one-time handoffs, planning managed_one_time when no durable profile is selected and warning on unknown operator_supplied runtimeProfile.
  - Text access-plan output includes compact browser_build_summary and profile_reuse fields for routing audit logs and minimal-profile handoffs.
  - service browser-capability preflight evaluates the same local host, executable, profile compatibility, and validation-evidence gates used by launch routing against effective configured service state, then prints whether a browser capability binding would be applied and why. Manifest-derived default executables do not count as explicit operator overrides.
  - service browser-capability guide is the read-only discovery step before prefer. It lists matching browserExecutables rows, existing bindings that already reference each executable, and an exact command when target/account/service/task filters are supplied.
  - service browser-capability prefer writes one browserPreferenceBindings row without hand-authored JSON. Populated filters are conjunctive, so passing --target-service-id and --account-id creates a primary browser route only for that site plus account combination.
  - On Linux, Service State automatically upgrades to ~/.agent-browser/service/state.json/service.sqlite3.
  - Keep the retained source and journal. Resume with a compatible binary after storage repair.
  - Other platforms retain JSON. Never overwrite the selected directory with legacy JSON.
  - The current control-plane snapshot is refreshed in the persisted service state.
  - Recent control-plane requests are retained as bounded job records with timestamps and final state.
  - Derived grouped incidents are retained with incident state, latest kind, and related event/job ids.
  - Incident operator metadata includes acknowledgement and resolution timestamps, actor names, and notes.
  - Acknowledgement and resolution append incident_acknowledged and incident_resolved service events.
  - Cancel marks queued or lease-waiting jobs before dispatch and requests cooperative cancellation for running jobs.
  - Monitor reset clears the reviewed failure count while preserving last failure evidence.
  - Monitor triage acknowledges the related monitor incident and clears reviewed failure counts in one queued service operation.
  - Job filters match state, action, profile ID, session ID, service name, agent name, task name, and RFC 3339 timestamps before applying --limit.
  - Incidents include severity, escalation, recommendedAction, and monitor metadata when a failed service monitor created the incident.
  - service incidents --summary groups the current filtered incident set by escalation, severity, and state with recommended next actions, browserIds, monitorIds, and remedyApplyCommand when a batch apply remedy is supported.
  - Failed service monitors use monitor_attention escalation and include monitorIds plus reset commands in summary groups.
  - Monitor filters match --state and --failed before rendering; --summary adds state, failure, repeated-failure, never-checked, and latest-failure totals.
  - service monitors run-due checks due active monitors immediately, returns per-monitor results, and updates retained health fields plus monitor incidents through the same runner as the scheduler.
  - profile_readiness monitor targets check retained no-launch target readiness, mark expired fresh rows stale, and remove the expired target from authenticatedServiceIds without launching Chrome.
  - Software clients can use upsertServiceProfileReadinessMonitor() for the standard profile_readiness monitor recipe when registering recurring managed login profiles.
  - service monitors pause and service monitors resume update only the retained monitor state, preserving health history for later triage.
  - service monitors triage <id> acknowledges the related monitor incident and resets reviewed failure counts in one service-owned operation.
  - service incidents --remedies and service remedies show active browser_degraded, monitor_attention, and os_degraded_possible groups for compact operator triage.
  - service remedies apply --escalation monitor_attention acknowledges related monitor incidents and resets reviewed monitor failures for all active monitor_attention remedies.
  - service remedies apply --escalation browser_degraded batches retry enablement for active degraded-browser incidents after operator review.
  - service remedies apply --escalation os_degraded_possible batches the existing faulted-browser retry remedy for active OS-degraded-possible incidents after host inspection.
  - Incident filters match incident state, severity, escalation, operator handling state, latest kind, browser ID, related profile ID, related session ID, related service name, related agent name, related task name, and RFC 3339 timestamps before applying --limit.
  - Incident lookup returns the matching retained incident together with expanded related events and jobs.
  - Incident activity returns a normalized chronological timeline for one retained incident.
  - Trace returns related events, jobs, incidents, normalized activity, profile lease wait summaries, and compact service, agent, task, browser, profile, session, target identity, control-plane mode, lifecycle-only ownership, and per-context attention metadata in one response.
  - Crash recovery traces expose browser_health_changed, browser_recovery_started, and browser_health_changed events in order, including structured reason, failureClass, processExitCause for process exits, browserStderrLogPath for locally owned Chrome launch or crash evidence when captured, retry-budget details, and recovery policy source metadata.
  - Operator-requested close health events include shutdownReasonKind, processExitCause, and polite-close and force-kill outcome metadata so clients can distinguish expected shutdown from unexpected process exit.
  - Service retry records a browser_recovery_override event and makes a faulted browser retryable again. HTTP retry requests accept service-name, agent-name, and task-name query parameters for filtered traces.
  - Text service status includes profile, profile allocation, browser, and session summary lines for operator traceability.
  - JSON service status includes browserRuntime.workspace: read-only managed browser, session and tab inventory with supplied task metadata. Its reported state is not process liveness or native viewer readiness; debugger endpoints and private launch environment are omitted.
  - Text service profiles includes the derived profileAllocations view with holder sessions, waiting jobs, conflicts, browser health summaries, and recommended actions.
  - Open the existing profile normally. When there is no runtime owner and a local Chrome lock points to a missing process, Agent Browser clears the stale lock during authorized startup. Do not delete lock files or request repair for that finding alone.
  - service profiles <id> diagnose reports whether the exact profile is ready, repairable, awaiting manual authentication, or blocked by current foreign or ambiguous custody. Historical records remain evidence and do not establish current occupancy by themselves. The same read is available from HTTP GET /api/service/profiles/<id>/diagnosis, MCP agent-browser://profiles/{profile_id}/diagnosis, and getServiceProfileDiagnosis().
  - service profiles <id> repair plans without effects and applies only an unchanged sealed plan with the private capability. The same operations are available from HTTP POST /api/service/profiles/<id>/repair/plan and /repair/apply, MCP service_profile_repair_plan and service_profile_repair_apply, and planServiceProfileRepair() and applyServiceProfileRepair().
  - service profiles <id> reset is scoped. Runtime reset retires only a proven inert service-owned lane while preserving profile data and peer lanes. Authentication reset removes only the selected target's retained authentication evidence, never erases browser cookies, and returns a manual-seeding handoff. Full profile-data reset fails closed until backup restore and rollback are supported. HTTP, MCP, and generated clients expose matching plan/apply operations.
  - Opening a durable handoff checks the current Agent Browser desktop assignment and navigates directly to Remote View's native desktop route. No original-tab activation or temporary Agent Browser viewer grant is required. Remote View owns authentication, input and viewer lifetime.
  - Native workspace embedding requires a shared public origin with Remote View. Iframe handoffs select its existing workspace mode while preserving native authentication and same-origin framing policy. Ordinary links retain the standalone viewer.
  - Development host activation preserves retained browser children and persistent private temporary storage. Managed handoffs require no intermediate dashboard workspace or Open desktop click. Runtime multiplicity reads the selected namespace dashboard backend rather than the default development unit.
  - Development-script install with --no-activate requires stopped host and dashboard units and refuses unknown unit state before changing executable bindings. Use normal pnpm development-runtime:install for coordinated activation.
  - Development ingress does not bootstrap a runtime host. A failed host unit with a dashboard-owned lane listener needs explicit supervisor recovery; preserve its browser processes.
  - An unconfigured optional development presentation provider starts with zero routes so headless work remains available; this is not presentation readiness. Staged provider inventory loss remains an error.
  - An older capability binding does not veto an independently permitted shared-local client reusing an exact current browser/profile. It remains unproven for the registered capability; guarded rejoin is required for that authority. Restricted profiles, mismatched identities and future-generation bindings still fail admission.
  - Reattaching to the same verified browser preserves its original host, display allocation, launch metadata and profile path. Preservation requires matching current-boot process identity, endpoint and profile; replacement processes receive fresh metadata.
  - Planned reuse retains caller-supplied posture constraints without adding replacement defaults. An exact selected route can restore erased headed host/display fields only after unique retained-allocation, current owner/process/endpoint and X11 window proof, followed by a state comparison. Permissions, readiness and isolation claims remain unchanged; retained_launch_recovery_failed names the failed predicate.
  - Private Xvfb displays are reserved by either filesystem or Linux abstract X11 sockets. Unknown socket observation cannot authorize allocation or lock cleanup. Startup failures include the first 4096 stderr bytes and a private log path under ~/.agent-browser/tmp/xvfb-launches; unavailable log capture does not itself block launch.
  - Supervised Linux hosts bind private mode-0700 user state directories at /tmp and /var/tmp so host retirement does not delete retained-browser storage. Keep this unit-scoped storage while browsers reference it; existing deleted namespaces need separate recovery.
  - Linux PrivateTmp ownership probes use a bounded read-only user-systemd observer when executable reads are denied. PID, boot and start identity must agree; observation never changes grants or browser ownership. Browser health retains processIdentityAssessmentReason and processObservationFailure, and access-plan profileReuse.unavailableBrowsers explains excluded browsers. Inspect these causes before retrying.
  - Exact terminal owner generations with satisfied cleanup, no browser projection and no active work remain read-only historical lease rows. Missing or conflicting proof remains blocking.
  - A valid registered capability with a resolved profile identity and no retained owner/browser/session/tab work reports registered_idle with acquire_profile recourse and no missing-binding finding. This observation-only row grants no runtime ownership; acquisition retains capability and current-owner checks. Diagnostics never bind identity or rotate capabilities.
  - service leases returns principal-scoped profile leases with exact owner generation, subordinate work, blocking identity axes, authorized actions, typed recourse, and doctor findings. A current canonical profile claim is the sole operational projection for that profile and reports state=active with recourse=continue_with_active_claim; retained sessions and owner rows remain context but cannot add blockers, and the logical claim does not prove a browser process exists. An authenticated rejoin can bind a capability registered before first launch, or repair one unproven live session, only when there is one unique exact uncontested ready owner session. If a replay advanced an existing binding's owner generation, rejoin compare-and-swaps only the same principal, profile, and capability binding to the current ready generation, then binds only that session and its same-browser active tabs through the supplied expiry. Reconcile plan can instead seal one refresh_principal_owner_binding transition when the same capability's binding is stale but the exact ready profile, browser, process, and session route agree and no subordinate session work remains. Apply rechecks every identity and the boot epoch before advancing the binding. After an unexpected browser exit, a non-expired registered session work lease preserves exact profile selection while replay establishes the next owner; labels and legacy observations do not. Rows backed only by released or expired legacy sessions report state=historical, expose read actions only, have no blocking identity axes, and do not make lease doctor unhealthy. Current nonterminal legacy session or owner evidence requires identity reconciliation only when no canonical claim exists. Observation-only current legacy and unbound identity rows advertise profile_acquire when the capability-bound acquisition coordinator is the executable recourse; they never advertise an impossible lease reconcile plan.
  - Reconcile plan seals rejoin_owned_browser when the current lease already authorizes rejoin. Apply reuses exact custody checks, rejects foreign or ambiguous work, and uses the plan expiry for the rejoined work lease. Profile-owner lease warnings do not determine ordinary tab permission. Profiles already represented by a canonical claim or registered-capability lease do not also produce a legacy owner row; a genuine missing-binding finding remains on the capability lease.
  - Strict canonical claims may advertise recover_plan, but the legacy CLI, HTTP, MCP, generated-client, and dashboard recovery plan/apply adapters currently fail closed with lease_authority_protected_recovery_surface_required. They cannot persist a recovery bearer in Service State. Public recovery becomes executable only after those adapters route principal registration, resource registration, claim acquisition, planning, and apply through the protected authority service.
  - service recovery acquire is the capability-bound high-level entry point. On Linux it enrolls the exact profile with the protected root authority, acquires one broker-managed ephemeral claim, and inspects reservation, holder, physical occupancy, and effect-channel custody as separate facts before choosing an effect. No protected owner selects a cold launch. An exact stale browser is reconciled before relaunch; a current foreign executor returns an exact conflict; and a live orphan is adopted only after the old effect channel is proven absent. Effect custody comes from the established connections to the exact CDP listener and their user-owned socket holders; inherited, additional, or unresolved holders remain uncertain, and completion requires the candidate to be the sole holder. An expired prepared or uncertain adoption with no effect holder is atomically aborted before a fresh candidate is admitted, and terminal receipts that do not back the current owner are compactable history rather than operational blockers. A launch or adoption commits the exact process plus owner generation before returning acquired. The response exposes only leaseAuthority claim and owner receipts through authorityReceiptId; it never exposes or serializes an executable bearer. Retained Service State sessions, owners, transitions, and warnings cannot select the route or block this acquisition. Completion uncertainty never triggers a blind retry. A confirmed close reconciles the exact protected owner; failed or unproven shutdown retains it. The daemon route is derived from the protected principal and profile and cannot be selected by the client. Non-Linux builds retain the compatibility acquisition path until the protected authority service is ported.
  - Canonical profile-lease release authenticates the exact capability and claim in one mutation, advances the fence, removes only that claim, and returns an idempotent canonicalTerminalReceipt. It does not conflict merely because an unrelated authority revision changed.
  - If the private capability file is lost, run service leases capability-status for the exact principal and profile. Rotation is admitted only with its current capabilityId and registryRevision, exactly one active grant, and no active profile claim or subordinate work. service leases rotate-capability revokes that grant, writes one new 0600 capability file, and rebinds only the same current owner identity when present. It never accepts a raw capability on argv.
  - Profile access defaults to shared-local with stable self-declared client IDs. If no durable profile is selected and site policy does not require one, the broker supplies a deterministic disposable managed-ephemeral profile and executable launch. Later labeled requests recover the same subject and may continue consistent shared-local sessions without strict owner proof. Legacy identity ambiguity migrates to that nonblocking default and appears only on the access health axis. Use service_profile_policy_mutate with expectedRevision plus mode and preset, or an exact targetPolicy, to change access. Administrator, participant, and observer are the human presets. Narrowing an occupied profile fences new admission until the caller clears incompatible users. Closed tab history does not block drain completion; disconnected or otherwise nonterminal tabs still count. service_profile_tab_evict accepts only one exact tab from a persisted eviction authorization.
  - Service client tab helpers carry target routing from the handle, but never borrow its owner subject or identity assurance. Supply the current caller labels or explicit identity on each request.
  - For interactive authentication, service request action service_profile_manual_seeding_acquire opens one route-bound headed browser without CDP and returns an opaque handoff. service_profile_manual_seeding_close requires the exact returned profileId, targetServiceId, handoffId, and pid, then returns attachable relaunch and separate authentication-probe guidance.
  - service_browser_contamination_report is a no-effect retained-record inventory. service_browser_retirement_plan returns a short-lived exact plan for one eligible PID-less row. service_browser_retirement_apply accepts only that unchanged plan and returns a terminal receipt. Retirement never closes or kills a live process.
  - Text service profiles includes targetReadiness for no-launch profile readiness; Google first-login profiles can report needs_manual_seeding with seedingMode=detached_headed_no_cdp, cdpAttachmentAllowedDuringSeeding=false, preferredKeyring=basic_password_store, and setup scopes for sign-in, Chrome sync, passkeys, and browser plugins. Explicit freshness rows are preserved through readiness refreshes.
  - service profiles <id> seeding-handoff [target] returns the exact detached runtime login command plus lifecycle, operator steps, and close-detection state for completing Google sign-in, Chrome sync, passkey, and plugin setup before CDP attaches.
  - Freshness updates preserve allocation, aliases and access policy. Invalid input reports profile_freshness_invalid with no_effect; inspect profiles and correct the request.
  - service profiles <id> verify-seeding <target> records a bounded post-close auth probe by reusing the serialized profile freshness update path. Fresh evidence moves a matching closed handoff to fresh; stale, blocked, or inconclusive evidence moves it to verification_pending. Pass --account-id or --account-ids to add account labels that later profile selection can match.
  - Text service profiles and sessions focus retained service-owned identity, lease, last lease observation timestamp, profile, profile selection reason, profile lease disposition, lease conflicts, and browser-linkage records.
  - Text service browsers focuses retained browser records and their lastHealthObservation fields. Its JSON response also returns protectedBrowserOwnerObservations keyed by browser ID when a protected authority receipt was projected. Each observation identifies its launch or adoption source through authorityReceiptId and remains freshness-bounded with operationalAuthority=false. Revalidate it through the protected root authority before adoption, cleanup, denial, or any other effect. Historical observations may outlive their browser row; valid history remains readable without creating a browser or granting current authority. Forged authority, invalid structure and inconsistent live PID bindings remain rejected.
  - Text service tabs focuses retained tab lifecycle, browser, session, target, URL, and title fields.
  - Text service monitors focuses monitor identity, target, interval, state, last health timestamps, and failure counts, including profile_readiness:<targetServiceId> freshness monitors.
  - Text service site-policies focuses origin, source, overrideability, host, CDP-free requirement, interaction, challenge, login, and profile-required policy fields.
  - Text service providers focuses provider identity, kind, enabled state, config reference, and capabilities.
  - Text service challenges focuses detected challenge kind, state, tab, provider, policy decision, human approval, and result.
  - Persisted browser records are probed for dead PIDs, unreachable CDP endpoints, and failed target-list probes.
  - Reconciliation completes an owned closing runtime lifecycle only when its exact owner generation still matches, the recorded process group is absent, the matching registered profile path is present, and its profile lock is absent. Live, locked, unmatched, and ambiguous lanes remain unchanged.
  - A managed launch may replace an exact terminal/satisfied owner under a new logical browser id only at the next generation with no pending transfer or lifecycle-key collision; the lifecycle record moves to the new id and retains one cleanup obligation.
  - Non-ready browsers close their known tabs during reconciliation so stale tab state does not look active.
  - Legacy profile-less degraded close rows retire only after exact terminal owner/process/lock cleanup proof with no surviving operational records. The terminal_degraded_placeholder_removed event retains the close failure; uncertain cleanup remains inspectable.
  - Reconciliation emits a reconciliation event with details.action=session_tab_ownership_repaired when it removes stale session/tab ownership links.
  - The reconciliation snapshot records lastReconciledAt, browserCount, changedBrowsers, and lastError. service_reconcile responses also include expiredSessionLeases, expiredSessionLeaseCount, remoteViewRepair counts, and routePoolRefresh results. Pass --authoritative-route-pool-json with a readiness-verified JSON array to refresh retained route definitions without replacing a conflicting active allocation.
  - The bounded events log records reconciliation summaries, browser launch metadata including profileSelectionReason and profileLeaseDisposition when known, browser health transitions, browser recovery starts, profile lease wait transitions, and tab lifecycle changes.
  - Event filters match kind, browser ID, profile ID, session ID, service name, agent name, task name, and RFC 3339 timestamps before applying --limit.
  - The stream server exposes named browser control endpoints at /api/browser/url, /api/browser/title, /api/browser/tabs, /api/browser/navigate, /api/browser/back, /api/browser/forward, /api/browser/reload, /api/browser/new-tab, /api/browser/switch-tab, /api/browser/close-tab, /api/browser/viewport, /api/browser/user-agent, /api/browser/media, /api/browser/timezone, /api/browser/locale, /api/browser/geolocation, /api/browser/permissions, /api/browser/cookies/get, /api/browser/cookies/set, /api/browser/cookies/clear, /api/browser/storage/get, /api/browser/storage/set, /api/browser/storage/clear, /api/browser/console, /api/browser/errors, /api/browser/set-content, /api/browser/headers, /api/browser/offline, /api/browser/dialog, /api/browser/clipboard, /api/browser/upload, /api/browser/download, /api/browser/wait-for-download, /api/browser/pdf, /api/browser/response-body, /api/browser/har/start, /api/browser/har/stop, /api/browser/route, /api/browser/unroute, /api/browser/requests, /api/browser/request-detail, /api/browser/snapshot, /api/browser/screenshot, /api/browser/click, /api/browser/fill, /api/browser/wait, /api/browser/type, /api/browser/press, /api/browser/hover, /api/browser/select, /api/browser/get-text, /api/browser/get-value, /api/browser/is-visible, /api/browser/get-attribute, /api/browser/get-html, /api/browser/get-styles, /api/browser/count, /api/browser/get-box, /api/browser/is-enabled, /api/browser/is-checked, /api/browser/check, /api/browser/uncheck, /api/browser/scroll, /api/browser/scroll-into-view, /api/browser/focus, and /api/browser/clear.
  - The stream server exposes the service surface at /api/service/status, /api/service/request, /api/service/profiles, /api/service/profiles/lookup, /api/service/profiles/<id>/allocation, /api/service/profiles/<id>/readiness, /api/service/profiles/<id>/seeding-handoff, /api/service/profiles/<id>, /api/service/profiles/<id>/freshness, /api/service/sessions, /api/service/sessions/<id>, /api/service/browsers, /api/service/tabs, /api/service/monitors, /api/service/monitors/run-due, /api/service/monitors/<id>/pause, /api/service/monitors/<id>/resume, /api/service/monitors/<id>/reset-failures, /api/service/monitors/<id>/triage, /api/service/site-policies, /api/service/site-policies/<id>, /api/service/providers, /api/service/providers/<id>, /api/service/challenges, /api/service/trace, /api/service/jobs, /api/service/jobs/<id>, /api/service/jobs/<id>/cancel, /api/service/incidents, /api/service/incidents/<id>, /api/service/incidents/<id>/activity, /api/service/incidents/<id>/acknowledge, /api/service/incidents/<id>/resolve, /api/service/events, and /api/service/reconcile. GET /api/service/monitors accepts state, failed, and summary query parameters.
  - POST /api/service/request accepts one intent object with serviceName, agentName, taskName, siteId/loginId, targetServiceId, accountId, url, browserBuild, browserHost, viewStreamProvider, controlInputProvider, displayIsolation, profile or runtimeProfile hints, top-level browserId/sessionName reuse route hints, profileLeasePolicy, profileLeaseWaitTimeoutMs, action, params, and jobTimeoutMs, then queues the browser command through the same service-owned control path. Top-level browserId/sessionName route ordinary commands to an existing daemon lane selected by access-plan profileReuse; params.browserId/params.sessionName remain action parameters. Direct launches that select a profile already backed by a live retained browser are rejected unless they use those route hints or allowDuplicateProfileLane=true for reviewed isolation or throwaway work. Use action=view_takeover with params.browserId, params.sessionName, params.streamId, params.provider, and params.openMode when an RDP or Guacamole viewer needs a service-owned takeover or reconnect request without closing or relaunching the browser. Use service_viewer_lease_request, service_viewer_lease_heartbeat, service_viewer_lease_release, and service_controller_lease_takeover when software clients need explicit observer heartbeat, release, and controller ownership state for retained remote-view routes.
  - Complete browserId/sessionName reuse hints are validated against the current access plan. A matching pair attaches the exact compatible retained browser; a contradictory pair fails before browser effects. Cold shared-local plans use a stable shared-profile-* session instead of inheriting the runtime host's ambient lane. HTTP normalization failures include structured recourse and exact route-conflict codes.
  - Dashboard viewer reconnect uses the browser's service-owned rdp_gateway stream as lease authority, never a selected CDP presentation stream or synthetic daemon route. Remote-view lifecycle requests receive a bounded extended proxy budget and preserve typed backend failure codes in operator output.
  - The client controller-lease takeover helper puts route/viewer convenience fields and expiresAt only in params, preserving top-level browser/session routing and caller input. Explicit convenience fields override matching params.
  - Effect-capable HTTP service requests require nonempty serviceName, agentName, and taskName labels or an authenticated dashboard identity. Unauthenticated unlabeled requests fail before relay. Local MCP stdio requests receive a local process principal and request ID. Label-optional service collection reads remain no-launch operations.
  - POST /api/service/profiles/<id>, POST /api/service/profiles/<id>/freshness, POST /api/service/sessions/<id>, POST /api/service/site-policies/<id>, POST /api/service/monitors/<id>, and POST /api/service/providers/<id> persist service config records through the service worker queue. POST /api/service/monitors/run-due runs due active monitors now. POST /api/service/monitors/<id>/pause and POST /api/service/monitors/<id>/resume update retained monitor state. POST /api/service/monitors/<id>/triage acknowledges related incidents and clears reviewed failures. DELETE on the same entity paths removes persisted records through the same queue.
  - Service config mutation uses the path ID as authoritative and rejects a request body whose nested id conflicts with the path.
  - Daemon background reconciliation runs every 60000 ms by default; set --service-reconcile-interval 0 or service.reconcileIntervalMs: 0 to disable it.
  - Due active service monitors are enqueued through the same service worker every 60000 ms by default; set --service-monitor-interval 0 or service.monitorIntervalMs: 0 to disable it.
  - In the dashboard workspace navigator, an available profile provides Open browser, which opens the launcher with that exact profile selected and runs the no-launch access-plan preflight. Every live service-owned browser provides Close in the workspace tree and Service browser table; detected non-owned browsers do not gain lifecycle controls.
  - Browser launch, close, and command-time stale-browser detection update the active session's persisted browser health record before relaunch.
  - MCP service_request routes handle-only browser operations using serviceTabHandle.sessionName or its session-prefixed browserId. Explicit route selectors still undergo conflict and ownership checks.
  - MCP daemon-backed results preserve id, failure and terminalOutcome when supplied. Correlate terminalOutcome.provenance.requestId/jobId with Service records and inspect failure recourse before retrying. Daemon IDs are distinct from MCP JSON-RPC IDs.
  - Controller takeover fence contention preserves desktop_input_route_fence_contended with file_lock_wait and no_effect before authority mutation. Inspect Service status and trace and resolve contention before a new attempt; inspect_before_retry does not authorize automatic replay. Other actions retain conservative effect recourse.
  - Authorized native Service lane title and URL reads observe the exact target without activating its native tab or raising the browser. Explicit workspace focus and tab selection activate the target; child ownership and permissions still apply to background reads.
  - Managed tasks sharing one browser preserve the visible peer tab during title and URL reads. Explicit focus selects the addressed task's tab.
  - Replaying a retained managed tab-creation request after task closure returns browser_session_tab_request_target_closed without launching a replacement browser.
  - Managed view_focus marked as an operator request requires current authenticated operator authority; unbound requests fail before selecting the target. Ordinary explicit managed focus retains its existing behavior.
  - Retained session-route authenticated operator focus queues by declared desktop across clients and runtime lanes within one host, then rechecks its proof before target preparation. Waits use the request timeout or a ten-second default; inspect pending focus before a new explicit selection after expiry. Different desktop allocations remain independent.
  - Original handles can reconnect after proven host death using service-generated connection lifetime evidence and unchanged subject/permission checks. Live owners, legacy IDs and unknown process evidence never permit automatic takeover.
  - The closed bill-login-v1 Authentication Run redirects only the exact signed-out Spend Page Not Found entry to its fixed BILL login URL before observation. Other unsupported pages remain operator intervention.
  - Local Linux operators: service connections reconcile --plan <absolute-path> previews a legacy connection repair; --apply uses native transactions after exact custody and systemd producer-lifetime checks. Keep the original custody snapshot timestamp. The receipt includes an audit eventId. This maintenance command is not a consumer HTTP/MCP action.
  - After runtime-host interruption, bounded evaluate, probe, and permitted cdp_attach reuse the original serviceTabHandle by reconnecting its exact retained target after child, owner, process, and endpoint checks. They never acquire another tab or fall back to a peer. For service_tab_recovery_* failures, inspect the Service trace and returned recourse before retrying; failed attachments retain uncertain effect status.
  - Close first attempts polite browser shutdown, then force kill for owned browser processes. Polite shutdown failure records degraded browser health; force-kill failure records faulted health with an OS-degraded warning.
  - pnpm test:service-shutdown-health-live validates the polite-shutdown failure remedy against live service state.
  - Runtime profile and custom profile launches populate linked service profile and session records, including profileSelectionReason, profileLeaseDisposition, profileLeaseConflictSessionIds, and browserCapabilityLaunch diagnostics when known. When an access plan supplies both, dashboard guided launches pass the runtime-profile identity and exact custom profile path together instead of substituting a same-named managed runtime directory.
  - Service-scoped launches reject active exclusive profile conflicts by default before browser start; set profileLeasePolicy=wait and profileLeaseWaitTimeoutMs to keep the job queued while polling for release, leaving the worker available for other commands. Same-session retained browser reuse remains allowed.
  - service status includes launchConfig, a no-launch diagnostic for service.defaultBrowserBuild and the resolved executablePath from config, AGENT_BROWSER_EXECUTABLE_PATH, or service.browserBuildManifests.<build>.manifestPath. launchConfig.profileSmoke tells API, MCP, and CLI clients whether the WSL Windows chromiumQ profile-write smoke is applicable. If chromiumQ is selected but no executable path or ready manifest exists, status reports a warning. Ordinary launch and queued tab paths consume service.defaultBrowserBuild through the service access-plan resolver unless the caller explicitly supplies a profile, browser host, headless mode, executable, or browser build. When no explicit default is configured and a ready chromiumQ manifest is available, fresh installs prefer that build automatically.
  - Ordinary service status retains every live or referenced tab and at most 50 unreferenced closed-tab rows. closedTabProjection reports retained, omitted, cap, and ordering metadata. Use --full-tab-history for the complete response-only diagnostic projection; persisted service state is never compacted by a status read.
  - Service profiles can set browserBuild to stock_chrome, chromiumQ, or cdp_free_headed. Lookup with --account-id requires a matching account ID or label. An authenticated target wins among eligible profiles. Launch planning can use a generic browserBuild default for a new identity.
  - service.browserCapabilityRegistry carries draft browser host, executable, capability, profile compatibility, preference binding, and validation evidence arrays into service_state.browserCapabilityRegistry for no-launch status consumers. Access-plan recommendations can use preference bindings for browserBuild selection, and populated target, account, service, and task filters are conjunctive. Guarded launches record browserCapabilityLaunch diagnostics explaining whether a local executable binding was applied or skipped. A matching failed, stale, incompatible, or operator-override row blocks launch routing even if another matching row passed.
  - service browser-capability preflight is the operator no-launch gate check for that same guarded launch path. It accepts the requested build, site/login/account hints, caller labels, profile hint, headed or headless posture, and CDP-free posture, evaluates effective configured service state, and returns browserCapabilityLaunch plus selected evidence IDs when the route passes. Manifest-derived default executables do not count as explicit operator overrides.
  - Commands should include serviceName, agentName, and taskName when available for traceability.
  - Configured profiles, sessions, site policies, and providers from agent-browser.json and ~/.agent-browser/config.json override matching persisted entries.

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser service state validate --path /tmp/candidate-state.json --json
  agent-browser service status
  agent-browser service status --full-tab-history
  agent-browser service status --watch --interval 1000
  agent-browser service watch --interval 1000 --count 5
  agent-browser service reconcile
  agent-browser service reconcile --authoritative-route-pool-json '[{"id":"guacamole-rdp-a","provider":"rdp_gateway","routeId":"guacamole:1","target":{"displayName":":11"}}]'
  agent-browser service prune-retained
  agent-browser service repair-retained
  agent-browser service access-plan --service-name CanvaCLI --agent-name codex --task-name openCanvaWorkspace --login-id canva
  agent-browser service browser-capability preflight --browser-build chromiumQ --target-service-id canva --runtime-profile canva-default --headed --service-name CanvaCLI --agent-name codex --task-name openCanvaWorkspace
  agent-browser service browser-capability guide --browser-build stock_chrome --target-service-id only-works-on-chrome --account-id myuser
  agent-browser service browser-capability prefer --browser-build stock_chrome --target-service-id only-works-on-chrome --account-id myuser --preferred-executable-id windows-chrome-stable --reason site_requires_stock_chrome
  agent-browser service profiles
  agent-browser service sessions
  agent-browser service browsers
  agent-browser service tabs
  agent-browser service monitors --state faulted
  agent-browser service site-policies
  agent-browser service providers
  agent-browser service challenges
  agent-browser service cancel <job-id> --reason stale
  agent-browser service retry browser-1 --by operator --note approved
  agent-browser service acknowledge browser-1 --by operator --note triaged
  agent-browser service resolve browser-1 --by operator --note recovered
  agent-browser service activity browser-1
  agent-browser service trace --service-name JournalDownloader --task-name probeACSwebsite
  agent-browser service jobs --limit 20
  agent-browser service jobs --id <job-id>
  agent-browser service jobs --state failed --action navigate
  agent-browser service incidents --limit 20
  agent-browser service incidents --summary --state active --handling-state unacknowledged
  agent-browser service incidents --remedies
  agent-browser service remedies
  agent-browser service remedies apply --escalation monitor_attention --by operator --note reviewed
  agent-browser service remedies apply --escalation browser_degraded --by operator --note reviewed
  agent-browser service remedies apply --escalation os_degraded_possible --by operator --note host-inspected
  agent-browser service incidents --id browser-1
  agent-browser service incidents --handling-state unacknowledged
  agent-browser service incidents --severity critical --escalation os_degraded_possible
  agent-browser service incidents --state active --kind service_job_timeout
  agent-browser service incidents --state recovered --handling-state resolved --browser-id browser-1
  agent-browser service events --limit 20
  agent-browser service events --kind browser_health_changed --browser-id browser-1 --since 2026-04-22T00:00:00Z
  agent-browser service events --kind browser_recovery_started
  agent-browser service events --kind browser_recovery_override
  agent-browser service events --kind profile_lease_wait_started
  agent-browser service events --kind tab_lifecycle_changed
  agent-browser --json service status
"##
        }

        "mcp" => {
            r##"
agent-browser mcp - Browser task workflow over stdio

A supervised disposable task uses the ordinary browser_open, browser_continue,
and browser_close tools. Use the returned taskId for page tools and status.
CLI equivalents in the enrolled runtime are open URL, continue TASK_ID, and
close TASK_ID. Agent Browser discovers the supervisor connection.
When Sanitizer integration is disabled, browser_command accepts action
evaluate with params.script (up to 4096 bytes) for the admitted tab.

Usage:
  agent-browser mcp serve
  agent-browser mcp resources
  agent-browser mcp read <uri>
  agent-browser --json mcp <command> [arguments]
  agent-browser --json mcp host-control TASK OP [epoch actor reason request-id]

Commands:
  serve             Run the MCP server
  resources/read    Diagnostics
  host-task TASK    Read app metadata
  task-briefing TASK Read retained task context without browser effects
  host-control TASK status|view reads any retained managed task; standalone return verifies the original process and freshly observes the same target before release; reconcile checks exact owned task and terminal dispatcher; takeover/override require hosted app binding.
  Status and task briefing include pending Browser dispatch scope. An exact terminal peer checkbox can qualify as other_target.
  Task briefing processPid is retained metadata; authentication verifies current physical ownership separately.
  Task briefing reports the effective tab inactivity window, qualified deadline, and current retention holds when available.
  task-operation TASK REQUEST [reconcile] Inspect original outcome, action and time. Reconcile checks new evidence without repeating input.
                                   The owner records its result even if the client exits first. If the owner also stopped, reconcile records an unknown outcome.
  failure-recovery JSON Inspect/packet/history/run/reconcile; live configure maxAttempts/maxNoProgress with actor/reason
  Retention/popup limits: live maximumRetentionClaims=4096, maximumPopupAdmissions=64; released history retained
  Popup overflow: bounded admission plus deferredEligibleTargetCount; increase policy and refresh same task
  Live reconnect/lane limits: maximumReconnectRequests=128; system-default maximumRuntimeLanes=64; retained originals/lanes preserved
  Legacy helper expiry: helper_grant_time_unqualified before new input; original readback/current owner SDK remain
  Legacy automatic expiry/profile deletion: deferred without qualified start time; inspect or explicit scoped close
  Recovery default budgets: 3 attempts, 2 without progress; 0 attempts disables automation; history survives extension
  Optional maxDurationMs qualifies dispatch intervals with StableTime; inspect/history stay available
  Recovery never replays original input; record_resume verifies exact owner ACK, not website/task completion
  Teaching evidence: client teaching-evidence / teaching-evidence-http; recheck Saved provenance before Speech ranges
  Manually staged teaching drafts: inspect_guide / client inspectTeachingDraft; inert until reviewed
  Teaching review: client teaching-review edits/reviews; MCP candidate validation stays inert
  Teaching capacity(): live maximumLineageRevisions/maximumRetainedContexts/maximumCatalogEntries; defaults 256/4096/4096
  Client options and trusted host JSON teachingCapacity preserve append-only originals and permissions
  Teaching repeat: recordFreshRepeat / promote; trusted review plus actual report proof
  Teaching grilling: client teaching-grilling; source-linked questions, authenticated answers
  Native challenge: bounded passive wait or one registered checkbox attempt per task
  Native OCR: high-confidence hCaptcha variants require same-frame brand and registered pixels
  Native readiness: native_ready separates owner authentication, consumer input policy and viewer delivery
  Auth owner metadata: browser_command native_paste_target reads the exact CDP-free window and control epoch. It carries no credentials.
  Native lifecycle: public ready and legacy local_ready require exact target and enabled policy; control stays separate
  Native setup: AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE and consumer selective_input; no borrowed desktop
  Native owner failures: observations report no input dispatched; only safe status/cause is retained
  Retained recovery: proven process absence plus exact owner released assignment permits fresh placement; no inferred cleanup
  Native input: stable original requestId; uncertain delivery forbids replay
  Native completion errors: inspect the original requestId and safe cause; never replay
  Native image: explicit provider membership; static 3x3 bus grid; returned IDs only
  Native image budget: one attempt, at most four tiles plus Verify, 60 seconds
  Native image rounds: separate two-round grant; originalRequestId anchors 60 seconds/10 clicks
  Native image timing: supported StableTime observation bounds; guest wall/boot clocks are diagnostic
  Native image ROI: declare complete_puzzle_region before capture; original region/hash stay fixed
  Native image expiry: safe observationClock timings diagnose refusal; inspect original, never replay
  Native policy: verified CDP origin/provider required; CDP-free uses human assistance
  Native return: original opaque handoff, explicit takeover/return, separate access checks
  browser-mode TASK Inspect mode
  Saved-login SDK: bounded overlapping window tiles, fresh selected region; same original budget.
  Native field outlines: pixel-proven duplicates only; conflicting mask/value stays unverified.
  Native saved login: capture loginControls english-chrome-v1; select opaque loginTarget
  Compact saved entries/dark submit: pinned bounded OCR; exact account/mask/ambiguity required
  Several saved accounts: only expectedAccount is selectable; its topmost copy is used
  Native params: ownerTimeoutMs100..300000; optional ownerDeadlineAtMs; no freshness/retry extension
  Native login episode: same task/episode; at most3 ordered inputs; unknown input never replays
  Login continuation: inspect the original request when the verification failure changes
  Shared service sign-in: check journeyRole on your own run. Only its owner can submit input.
  A waiting run can resume after qualified expiry of a run whose browser work never started.
  Verify access on your own tab without bringing it to the foreground.
  Saved-login allowance: configurable invocation timeout(default300s); explicit verified ACK-prefix resume
  Native login proof: no password/OCR/image export; independent account verification required
  browser-native TASK ACTION JSON Input/capture <=1Mpx
  browser-build JSON Inspect/select/open profile build
  Missing selected browsers: inspect browser_build for recovery.options[].cli.
  Explicit recovery uses the current ChromiumQ manifest and preserves retained tasks.
  Inspect original outcomes before selecting; profile reset is unnecessary.
  Workspace Open browser: rail header; disposable CDP-free is the default.
  The rail header also offers SiteGuides and health. Select a session for Teach and CDP.
  Close beside a session name ends that session and its tabs, preserving siblings.
  Set the profile, CDP mode and optional URL, then choose an installed browser.
  Installed Brave and alternate versions appear alongside Chrome and Chromium.
  Durable profiles retain data. Manual tabs use normal expiry unless Keep open is selected.
  Compatible connected profiles get an independent task/tab; conflicts need a choice.
  The rail shows the opening browser. Retry checks the original launch after a lost reply.
  Unrelated session metadata does not block activity on an unchanged browser.
  Profiles and SiteGuides manages intended site/account/workspace associations.
  SiteGuides shows 50 teaching jobs per page. Use Older teaching jobs to browse history.
  Teach this site in the browser rail records the selected desktop and optional microphone.
  Stop queues interpretation. See SiteGuides for progress, questions and Retry.
  Stop attaches finalized Remote View media to the teaching draft.
  Agents find working instructions using browser_discover with category playbooks, site and task.
  Open SiteGuides to inspect, correct, reteach or restore a procedure.
  Choose exact task/profile/site and intended identity; labels are not login proof.
  Scoped recording references require private server configuration; no automatic
  Remote View source discovery or new viewer/recording controls are introduced.
  Node >=18 and ffmpeg support installed bounded visual interpretation through
  the configured chat gateway, without browser tools. Review exact draft content
  and require a distinct receiving-verifier fresh repeat before acceptance.
  Intended labels, observed identity and authentication freshness remain distinct.
  profile-duplicate JSON Copy/inspect; retry_launch or finish_without_opening
  profile_duplicate_build_unavailable reports image, step and OS reason.
  Inspect the same operationId and sourceProfileId before another action.
  Build task counts describe retained records. Linux startup preserves uncertain ownership and human handoffs.
  Tab expiry: hover or focus a rail tab to see its timer or hold. Use normal expiry previews selected held tabs. Refresh an incomplete preview before applying.
  Browser mode: the rail code-brackets control shows observed CDP mode and reviews affected tabs before relaunch.
  Custom browser: browse the host or paste an executable path to inspect its browser and version.
  Profile Lab: Profiles and SiteGuides; choose source, target build/mode and copy name.
  Review affected source work; clean-source closure requires explicit confirmation.
  Owned manual copies close without desktop agent input. Inspect uncertain closes;
  cancel the original before a new attempt. Reboot absence is not clean-close proof.
  Copy window readiness is separate from agent input readiness.
  After normal copy close, dispose_copy uses its completed operationId and ownerConfirmed.
  Omit taskId; inspect interrupted disposal and continue the same operation.
  Disposal preserves source/peers; cancel does not remove a completed copy.
  Source configured mode is not physical-mode proof; unretained original mode is unknown.
  Copy/publication do not prove account identity, usable login or storage divergence.
  Reload/inspect reads the original operation; reconcile lost replies without replay.
  mode-convert JSON Inspect/relaunch/pause/cancel/restore_previous/select_build
    Existing Native handoff: keep the same desktop generation. At launch_absent, fix its assignment and confirm relaunch on the same operation.
    Operator restart: inspect current mode, prepare it unchanged, then relaunch with ownerConfirmed:true.
    Missing task tab: browser_tab new with a stable tabKey creates a recovery tab before prepare.
    Shared-browser restart retains all logical tasks; browser-scope close is not its recovery path.
    Confirmed restart retains tabs/session names and updates all tasks to the replacement process.
    Supported workspace choices exclude Chrome for Testing.
    Confirmed restore_previous can recover interrupted closing after exact original exit proof.
    Metadata remains available during human handoff; lifecycle choices keep confirmation checks.
    Conversion verifies mode/window without input; retained handoffs reconcile the original launch
    Fullscreen Native handoffs offer a top-row CDP on/off control with relaunch review
    After exact original exit, a pending graceful conversion opens controls only; explicitly reconcile.
    Retained CDP-free handoffs recover ordinary exit without debugging or CDP navigation replay.
  watch-host-task TASK Changed NDJSON; fresh reconnect
  host-control      Reconcile terminal uncertainty on the exact owned task; never replay.
  Completed DOM clicks may use exact owner-terminal producer provenance with a live shared supervisor; native/private input keeps its dispatcher-exit guard.
  Native saved login uses journaled MCP browser_command; convenience CLI refuses login controls/targets.
  host-reconnect TASK OP [options-json] Status/disconnect/reconnect/rebind/configure/reopen
  host-policy JSON  App/task rules and scoped override

  Lookup: <=256 operations, active/pending first; historyTruncated marks omissions.
  Published conversion needs a new ID.

Workflow tools (16):
  browser_open          Open/reuse task and profile
  browser_navigate      Navigate current page
  browser_snapshot      Read page and element references
  browser_click         Click an element
  browser_fill          Fill an input; native dates use YYYY-MM-DD
  browser_screenshot    Capture current page
  browser_tab           Task tabs; reuse tabKey for new
  browser_handoff       Share human input; green arrow controls agent input independently
  browser_wait          With agent input blocked, use selector, text, URL or load-state waits
  browser_continue      Observe task after human input
  browser_close         Close task; preserve peers/profile/borrowed process
  browser_control       Explicit takeover/return; view never pauses
  browser_reconnect     Exact-task status/reconnect; hosted explicit loss recovery
  browser_policy        App/task rules; scoped override, override_capacity/lookup
  browser_artifact      Screenshot/download to local handle; no publication
  browser_command       Advanced task action with params
    task_retirement     Linux exact cross-boot inspect/retire/status; stable operationId; no input replay
                        Inspect accepts reconciled history; actual retirement remains strict.
  browser_discover      Discover browser/playbook/diagnostic schemas

Rules:
  Use taskId on actions. Reuse taskKey on open; taskPolicy overrides app defaults.
  Open requires serviceName/agentName/taskName.
  manual_login: no CDP/DOM; ready Native agent control; human takeover separate.
  profileMode: persistent (default), existing or disposable.
  Hosted open: hostBinding v1, required/preferred placement; never silent fallback.
  Attachment: existing profile, exact app process/profile/page; omit url.
  Preserve borrowed pages/process; sharing requires sharedWith.
  AGENT_BROWSER_HOSTS_FILE sets app origin/providerApplication/policyDefaults.
  App: routing/capacity. Remote View: desktop/viewer/auth.
  Standalone handoff: AGENT_BROWSER_PUBLIC_ORIGIN in env or ~/.agent-browser/.env.
  Reconnect clients after startup config changes.
  Control: expectedEpoch, actor/reason; fresh observation on return; no auto-resume.
  Signed retained return observes only its exact target; pending mode changes stay pending.
  Retained mode targeting tolerates activity timestamps, preserving physical identity.
  Reconnect: requestId/expectedRevision, lossPolicy=report_only|reopen.
  Proven loss: rebind saves recoveryDesktop; verified reopen uses it.
  Reopen: borrowed needs fresh attachment; managed needs agent/no pending.
  Unknown effects stay pending; no replay or physical relocation.
  Policy v1: deniedActions/artifactDestinations; task replacement or clear_task.
  Changes: expectedRevision/actor/reason. Native: top-level policyOverrideId/requestId.
  No grant for unrestricted tasks. Artifacts: handle/relative name; download selector.
  Refuse existing files/symlinks/traversal; publication remains explicit.
  Close scope=browser needs actor/reason, no peers/borrowed custody; verify OS residue.
  Explicit owned close ends the verified original process; reopen the same profile for CDP.
  Watch DB/WAL every 250 ms, not provider polling; events have watchId/sequence.
  SiteGuide: prepare_login/validate_plan, verify_login, collect_posts.
  Keep secrets private; inspect unknown delivery.
  AGENT_BROWSER_SITEGUIDE_DIRECTORY selects guides.

Schemas: tools/list or browser_discover. Guide:
  agent-browser mcp read agent-browser://operating-guide
"##
        }

        // === iOS Commands ===
        "tap" => {
            r##"
agent-browser tap - Tap an element (touch gesture)

Usage: agent-browser tap <selector>

Taps an element. This is an alias for 'click' that provides semantic clarity
for touch-based interfaces like iOS Safari.

Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser tap "#submit-button"
  agent-browser tap @e1
  agent-browser -p ios tap "button:has-text('Sign In')"
"##
        }
        "swipe" => {
            r##"
agent-browser swipe - Swipe gesture (iOS)

Usage: agent-browser swipe <direction> [distance]

Performs a swipe gesture on iOS Safari. The direction determines
which way the content moves (swipe up scrolls down, etc.).

Arguments:
  direction    up, down, left, or right
  distance     Optional distance in pixels (default: 300)

Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser -p ios swipe up
  agent-browser -p ios swipe down 500
  agent-browser -p ios swipe left
"##
        }
        "device" => {
            r##"
agent-browser device - Manage iOS simulators

Usage: agent-browser device <subcommand>

Subcommands:
  list    List available iOS simulators

Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser device list
  agent-browser -p ios device list
"##
        }

        "diff" => {
            r##"
agent-browser diff - Compare page states

Subcommands:

  diff snapshot                   Compare current snapshot to last snapshot in session
  diff screenshot --baseline <f>  Visual pixel diff against a baseline image
  diff url <url1> <url2>          Compare two pages

Snapshot Diff:

  Usage: agent-browser diff snapshot [options]

  Options:
    -b, --baseline <file>    Compare against a saved snapshot file
    -s, --selector <sel>     Scope snapshot to a CSS selector or @ref
    -c, --compact            Use compact snapshot format
    -d, --depth <n>          Limit snapshot tree depth

  Without --baseline, compares against the last snapshot taken in this session.

Screenshot Diff:

  Usage: agent-browser diff screenshot --baseline <file> [options]

  Options:
    -b, --baseline <file>    Baseline image to compare against (required)
    -o, --output <file>      Path for the diff image (default: temp dir)
    -t, --threshold <0-1>    Color distance threshold (default: 0.1)
    -s, --selector <sel>     Scope screenshot to element
        --full               Full page screenshot

URL Diff:

  Usage: agent-browser diff url <url1> <url2> [options]

  Options:
    --screenshot             Also compare screenshots (default: snapshot only)
    --full                   Full page screenshots
    --wait-until <strategy>  Navigation wait strategy: load, domcontentloaded, networkidle (default: load)
    -s, --selector <sel>     Scope snapshots to a CSS selector or @ref
    -c, --compact            Use compact snapshot format
    -d, --depth <n>          Limit snapshot tree depth

Global Options:
  --json               Output as JSON
  --session <name>     Use specific session

Examples:
  agent-browser diff snapshot
  agent-browser diff snapshot --baseline before.txt
  agent-browser diff screenshot --baseline before.png
  agent-browser diff screenshot --baseline before.png --output diff.png --threshold 0.2
  agent-browser diff url https://staging.example.com https://prod.example.com
  agent-browser diff url https://v1.example.com https://v2.example.com --screenshot
"##
        }

        "batch" => {
            r##"
agent-browser batch - Execute multiple commands sequentially

Usage: agent-browser batch [options] "<cmd1>" "<cmd2>" ...
       echo '<json>' | agent-browser batch [options]

Runs multiple commands in sequence. Commands can be passed as quoted
arguments or piped as JSON via stdin. Results are printed in order,
separated by blank lines (or as a JSON array with --json).

Options:
  --bail               Stop on first error (default: continue all commands)
  --dependent          Send parsed steps as one daemon-owned queue job. Stable
                       steps must preserve target identity; target-changing
                       steps rebind before the next step.
  --json               Output results as a JSON array

Argument Mode:
  Each quoted argument is a full command string:
  agent-browser batch "open https://example.com" "snapshot -i" "screenshot"

Stdin Mode (JSON):
  A JSON array of string arrays. Each inner array is one command:
  [
    ["open", "https://example.com"],
    ["snapshot", "-i"],
    ["click", "@e1"],
    ["fill", "@e2", "test@example.com"],
    ["screenshot", "result.png"]
  ]

Examples:
  agent-browser batch "open https://example.com" "screenshot"
  agent-browser batch --bail "open https://example.com" "click @e1" "screenshot"
  agent-browser batch --dependent --bail "click @e1" "wait 1000" "screenshot"
  echo '[["open", "https://example.com"], ["snapshot"]]' | agent-browser batch
  agent-browser batch --bail < commands.json
"##
        }

        "profiles" => {
            r##"
agent-browser profiles - List available Chrome profiles

Usage: agent-browser profiles

Lists all Chrome profiles found in your Chrome user data directory, showing
the directory name and display name for each profile. This is useful for
inspection and migration planning, but agent-browser's persistent automation
state now lives in runtime profiles under ~/.agent-browser/runtime-profiles.

Global Options:
  --json               Output as JSON

Examples:
  agent-browser profiles
  agent-browser profiles --json
"##
        }

        "runtime create" => {
            r##"
agent-browser runtime create - Create or reuse a named persistent profile

Usage: agent-browser runtime create [name] [--browser-family <family>] [--set-default]

The profile is registered for runtime and service access planning. Repeating
creation preserves its user-data directory and existing profile configuration.

Options:
  --browser-family <family>  chrome, chromium, brave, edge, or unknown
  --set-default              Select this profile as the default
  --json                     Return the creation record as JSON

Example:
  agent-browser runtime create editorial --browser-family chromium
"##
        }

        "runtime history" => {
            r##"
agent-browser runtime history - Read archived completed task evidence

Usage: agent-browser runtime history [sessions|tabs] [limit] [before-sequence] --json

Reads an existing SQLite archive without launching, migrating or mutating runtime state.
Limit defaults to 100 and must be 1 through 1000. Use data.nextCursor as the
next before-sequence. Recent completed records remain in the active projection.
The runtime owner applies one 64 MiB diagnostic budget to active and archived
records. Navigation details default to 7 days and completed summaries to 30 days.
Inspect effective policy, removal reasons, protected evidence and physical bytes:
  agent-browser runtime history retention --json
Update selected fields in the running owner's policy:
  agent-browser runtime history retention set '{"navigationDays":7,"summaryDays":30,"maximumBytes":67108864}' --json
"##
        }
        "runtime" => {
            r##"
agent-browser runtime - Manage persistent runtime profiles

Usage:
  agent-browser runtime create [name] [--browser-family <family>] [--set-default]
  agent-browser runtime list
  agent-browser runtime status [name]
  agent-browser runtime login [url] [--attachable]
  agent-browser runtime attach [name]
  agent-browser runtime history [sessions|tabs] [limit] [before-sequence] --json
  agent-browser runtime history retention [set '<policy-json>'] --json
  agent-browser runtime reset [--dry-run|--apply] [--resume <reset-id>] --json

Commands:
  create [name]         Create a named persistent profile for runtime and service planning
  list                  Show configured and on-disk runtime profiles
  status [name]         Show PID, profile path, DevTools reachability, and targets
  login [url]           Launch a detached headed browser for manual sign-in
  attach [name]         Bind the current automation session to a runtime profile
  history               Read a bounded page of archived completed session or tab records
  reset                 Preview or explicitly reset production tasks and owned browsers

Runtime reset (Linux user-systemd production workstation):
  Preview is read-only. --apply ends active tasks and unsaved page work, stops
  production writers, backs up the runtime database and closes only verified
  production-owned browser processes. Profiles, logins, history, links and
  uncertain operation journals remain. Development and foreign browsers remain.
  Resume an interrupted receipt with --apply --resume <reset-id>. Completed
  resume is idempotent. Receipts and backups are private under
  ~/.agent-browser/service/runtime-resets/<reset-id>/.
  An interrupted reset may leave production services stopped until resumed.
  Remote View desktops and infrastructure are independently owned.

Locked profiles:
  If the default runtime profile is locked by a live browser PID and the task
  needs existing login state, inspect `service status` or `runtime status`,
  then reuse the managed browser through service/session control or attach to
  the intended runtime profile. Use `--profile <path>` only for separate
  browser identities or unauthenticated throwaway work.
  Profile-lock errors include diagnostic JSON with the lock PID, matching
  runtime profile, matching service browser/session when known, and safe
  reuse, close, inspect, or separate-profile remedies.
  Normal launch commands automatically reuse a selected managed runtime
  browser only when agent-browser runtime state shows a live PID and a
  reachable DevTools port.
  On Unix, runtime login records its effective X11 display, including an
  inherited DISPLAY value, so service status can join the detached browser to
  the governed remote-view route for that display.
  Runtime profiles can be marked with browserFamily values such as chrome or
  chromium. agent-browser refuses a mismatched resolved browser family by
  default. Set AGENT_BROWSER_ALLOW_PROFILE_BROWSER_MISMATCH=true only when an
  operator intentionally accepts the unsafe profile mix.

Global Options:
  --json                        Output as JSON
  --runtime-profile <name>      Select runtime profile name
  --profile <path>              Use a custom persistent user-data-dir path, distinct from named runtime profiles
                                Native cold launch requires an absolute directory; path/capacity preflight failures can be retried after correction.
  --leave-open                  Preserve the managed browser and task on close; false ends the task
  --executable-path <path>      Custom browser executable
  --headed                      Ignored for runtime login; manual login is always headed
  --attachable                  Keep DevTools enabled for runtime login so a later runtime attach can bind to the live browser; avoid for initial Google sign-in, sync, passkey, or plugin setup
  --browser-family <family>     Mark a created runtime profile as chrome, chromium, brave, edge, or unknown
  --set-default                 Set a created runtime profile as default in user config

Examples:
  agent-browser runtime create work --browser-family chrome --set-default
  agent-browser runtime create canva-stealthcdp-chromium --browser-family chromium
  agent-browser runtime list
  agent-browser runtime status
  agent-browser --runtime-profile work runtime status
  agent-browser runtime login https://accounts.google.com
  agent-browser runtime login https://example.com --attachable
  agent-browser runtime attach work
  agent-browser --runtime-profile work runtime login https://app.example.com

Google and similar SSO setup:
  Seed new Google-capable profiles in headed Chrome before CDP is attached.
  Do not use --attachable or a remote debugging port for the first sign-in,
  Chrome sync, passkey setup, or browser plugin setup. Close Chrome after
  seeding, then relaunch or request tabs through service-owned automation.
  Non-attachable runtime login records the seeding browser PID when it maps to
  a service profile target; later runtime or service reads mark the handoff
  closed but unverified once that PID exits.
  Prefer keyring=basic_password_store for managed profiles so OS keyring
  modals do not block unattended workflows.
"##
        }

        "chat" => {
            r##"
agent-browser chat - Natural language browser control via AI

Usage:
  agent-browser chat <message>         Single-shot: execute instruction and exit
  agent-browser chat                   Interactive REPL (when stdin is a TTY)
  echo "instruction" | agent-browser chat   Piped input

Sends natural language instructions to an AI model that translates them
into agent-browser commands and executes them against the active session.
Requires AI_GATEWAY_API_KEY to be set.

In interactive mode, type "quit", "exit", or "q" to leave the REPL.

Chat Options:
  --model <name>         AI model (or AI_GATEWAY_MODEL env, default: anthropic/claude-sonnet-4.6)
  -v, --verbose          Show tool commands and their raw output
  -q, --quiet            Show only the AI text response (hide tool calls)

Global Options:
  --json                 Structured JSON output per turn
  --session <name>       Target session for commands

Examples:
  agent-browser chat "open google.com and search for cats"
  agent-browser chat "take a screenshot of the current page"
  agent-browser -q chat "summarize this page"
  agent-browser -v chat "fill in the login form with test@example.com"
  agent-browser --model openai/gpt-4o chat "navigate to hacker news"
  agent-browser chat
"##
        }

        _ => return false,
    };
    println!("{}", help.trim());
    true
}

pub fn print_help() {
    println!(
        r#"
agent-browser - fast browser automation CLI for AI agents

Usage: agent-browser <command> [args] [options]

Core Commands:
  open <url>                 Navigate to URL
  click <sel>                Click element (or @ref)
  dblclick <sel>             Double-click element
  type <sel> <text>          Type into element
  fill <sel> <text>          Clear and fill
  press <key>                Press key (Enter, Tab, Control+a)
  keyboard type <text>       Type text with real keystrokes (no selector)
  keyboard inserttext <text> Insert text without key events
  hover <sel>                Hover element
  focus <sel>                Focus element
  check <sel>                Check checkbox
  uncheck <sel>              Uncheck checkbox
  select <sel> <val...>      Select dropdown option
  drag <src> <dst>           Drag and drop
  upload <sel> <files...>    Upload files
  download <sel> <path>      Download file by clicking element
  scroll <dir> [px]          Scroll (up/down/left/right)
  scrollintoview <sel>       Scroll element into view
  wait <sel|ms>              Wait for element or time
  screenshot [path]          Take screenshot
  pdf <path>                 Save as PDF
  snapshot                   Accessibility tree with refs (for AI)
  eval <js>                  Run JavaScript
  connect <port|url>         Connect to browser via CDP
  handoff <prepare|resume|abort|rollback|finalize>
                             Transfer a live browser to a replacement daemon
  close [--all]              Close browser (--all closes every session)

Navigation:
  back                       Go back
  forward                    Go forward
  reload                     Reload page

Get Info:  agent-browser get <what> [selector]
  text, html, value, attr <name>, title, url, browser-pid, count, box, styles, cdp-url

Check State:  agent-browser is <what> <selector>
  visible, enabled, checked

Find Elements:  agent-browser find <locator> <value> <action> [text]
  role, text, label, placeholder, alt, title, testid, first, last, nth

Mouse:  agent-browser mouse <action> [args]
  move <x> <y>, down [btn], up [btn], wheel <dy> [dx]

Browser Settings:  agent-browser set <setting> [value]
  viewport <w> <h>, device <name>, geo <lat> <lng>
  offline [on|off], headers <json>, credentials <user> <pass>
  media [dark|light] [reduced-motion]

Network:  agent-browser network <action>
  route <url> [--abort|--body <json>]
  unroute [url]
  requests [--clear] [--filter <pattern>]
  har <start|stop> [path]

Storage:
  cookies [get|set|clear]    Manage cookies (set supports --url, --domain, --path, --httpOnly, --secure, --sameSite, --expires)
  storage <local|session>    Manage web storage

Tabs:
  tab [new|list|close|<n>]   Manage tabs

Diff:
  diff snapshot              Compare current vs last snapshot
  diff screenshot --baseline Compare current vs baseline image
  diff url <u1> <u2>         Compare two pages

Debug:
  trace start|stop [path]    Record Chrome DevTools trace
  profiler start|stop [path] Record Chrome DevTools profile
  record start <path> [url]  Start video recording (WebM)
  record stop                Stop and save video
  console [--clear]          View console logs
  errors [--clear]           View page errors
  highlight <sel>            Highlight element
  inspect                    Open Chrome DevTools for the active page
  clipboard <op> [text]      Read/write clipboard (read, write, copy, paste)

Streaming:
  stream enable [--port <n>] Start runtime WebSocket streaming for this session
  stream disable             Stop runtime WebSocket streaming
  stream status              Show streaming status and active port

Desktop observation:
  desktop capture --browser-id <id>
                             Capture one service-bound desktop PNG receipt
  desktop locate --browser-id <id> --locator-id <id>
                             Locate deterministic candidates without input
  desktop evidence observe --browser-id <id>
                             Run one bounded service-owned evidence episode
  desktop prompt observe --browser-id <id> --prompt-profile-id p110-external-prompt-v1
                             Observe the source-only synthetic external-prompt fixture
  desktop interact --browser-id <id> --controller-lease-id <id> --operation-id <id> --recipe-id <id> --service-name <name> --agent-name <name> --task-name <name>
                             Run one guarded synthetic recipe; production input is unavailable

Service:
  service recover [--restore]  Inspect offline recovery or stage verified configuration
  service state validate     Validate an absolute-path Service State file with the installed parser without writes
  service status             Show service worker health, profile lease waits, and configured service state
  service watch              Poll service worker health and reconciliation state
  service reconcile          Probe persisted records and optionally refresh authoritative route definitions
  service resources          Inspect boot-scoped processes, runtime lanes, and cleanup obligations
                             Kinds follow executable names; classification does not authorize cleanup
                             Uncorrelated displays remain protected until package ownership is proven
                             Verified retained-browser descendants are protected by exact owner and ancestry evidence
                             Read commands do not persist seeding refreshes; Service reconciliation does
                             Diagnostic disconnects with no active profile tabs do not rewrite authority state
  service gc                 Review or reclaim exact lifecycle-owned closing process trees
  service prune-retained     Dry-run or apply retained closed-tab, inert-browser, orphaned-profile, and display-allocation cleanup
  service repair-retained    Dry-run or apply retained session evidence repair
  service access-plan        Show no-launch profile, retained-owner, and browser-build routing recommendation
  service recovery           Acquire a profile, or plan, apply, and inspect capability-bound recovery
  service profiles           Show retained profile records and allocation state
  service sessions           Show retained service session records
  service browsers           Show retained browser health records
  service tabs               Show retained service tab records
  service monitors           Show retained service monitor records (--summary, --failed, --state)
  service monitors run-due   Run due active service monitors now
  service monitors pause     Pause one noisy service monitor
  service monitors resume    Resume one paused or faulted service monitor
  service monitors reset     Clear one reviewed monitor failure count
  service site-policies      Show configured service site-policy records
  service providers          Show configured service provider records
  service challenges         Show retained service challenge records
  service cancel             Cancel a queued job or request running job cancellation
  service acknowledge        Record that an operator has seen a retained incident
  service resolve            Mark a retained incident handled
  service activity           Show a normalized retained incident timeline
  service trace              Show related service trace records in one response
  service jobs               Show recent service control-plane jobs
  service incidents          Show grouped retained service incidents; add --summary for operator remedy groups
  service remedies           Show active degraded-browser, monitor, and possible OS-degraded remedy groups
  service remedies apply     Apply supported active remedy groups through the service worker
  service events             Show recent service events

MCP:
  mcp serve                  Run the MCP stdio server
  Workflow catalog: open, navigate, snapshot, click, fill, screenshot, tab, handoff, continue, close.
  browser_command runs task page actions; browser_discover loads advanced metadata on demand.
  Auth SDK discoverLoginChannels reads IM/Mail proposals; see auth-receipts://guides/login-orchestration.
  Every page action uses taskId; browser_tab preserves peers and replays a stable tabKey.
  Tab close rejects a changed selection; refresh and select the intended tab again.
  Retired authority MCP operations and the legacy catalog are unavailable.
  mcp resources              List read-only service resource contracts
  mcp read <uri>             Read a service resource as JSON
                             On storage failure, inspect recovery.obstacle and recovery.nextAction

Batch:
  batch [--bail] [--dependent] ["cmd" ...]
                              Execute multiple commands sequentially (args or stdin)
                              --bail stops on first error (default: continue all)

Auth Vault:
  auth save <name> [opts]    Save auth profile (--url, --username, --password/--password-stdin)
  auth login <name>          Login using saved credentials (waits for form fields)
  auth list                  List saved auth profiles
  auth show <name>           Show auth profile metadata
  auth delete <name>         Delete auth profile

Confirmation:
  confirm <id>               Approve a pending action
  deny <id>                  Deny a pending action

Sessions:
  Unlabeled native browser commands use agent-browser-cli/session attribution.
  First open requires profile_use and tab_create; retained tabs require custody.
  Native eval keeps its CLI arguments and per-command deadline after tab binding.
  session                    Show current session name
  session list               List active sessions
  session supervisor install Install one named lane under the Linux runtime host
  session supervisor status  Report shared host and lane-port readiness
  session supervisor recover-host
                             Transfer the selected host into supervisor custody
  session supervisor remove  Close and remove only one named runtime lane

Chat (AI):
  chat <message>             Send a natural language instruction (single-shot)
  chat                       Start interactive chat (REPL mode when stdin is a TTY)
  Options: --model <name>, -v/--verbose, -q/--quiet

Dashboard:
  dashboard [start]          Start the dashboard server (default port: 4848)
  dashboard start --port <n> Start on a specific port
  dashboard ingress status  Show stable-ingress and presentation readiness
  service browsers           List legacy and managed browser identities with canonical CDP endpoints; inventory is not fresh health proof.
  dashboard stop             Stop the dashboard server
  Linux repo installs can run bash scripts/install-dashboard-user-service.sh
  to enable the dashboard, recurring runtime-health interlock, and daily
  Guacamole PostgreSQL backup timer.

Setup:
  candidate status            Inspect advisory candidate and workstation state
  candidate inspect           Validate a manifest against an executable-input closure
  candidate build             Plan or explicitly build one isolated sealed artifact
  candidate test              Plan or explicitly run named provider-free candidate suites
  candidate install           Validate or explicitly install an exact sealed binary
  candidate recover           Resume, roll back, or close one exact install transaction
  candidate coordinate        Apply an exact queued, cancellation, discard, supersede, or activation choice
  install                    Install browser binaries
  install workstation        Install and reconcile the source-free Linux workstation
  install transactions       Inspect, resume, rollback, or close exact install transactions; zero-effect close uses an old-reader-safe terminal state
  install doctor             Check install drift, runtime multiplicity, and launch readiness
  doctor windows-browser     Diagnose WSL to Windows browser CDP routing
  doctor remote-view         Diagnose Guacamole and RDP remote-view setup
  remote-view open <url>     Open a route-bound remote-headed browser and return view URLs
  setup windows-browser      Print a reviewed PowerShell setup script for Windows browser routing
  install --with-deps        Also install system dependencies (Linux)
  install --with-remote-view-privileges
                             Install the Linux privilege helper for RDP/Guacamole desktop setup
  upgrade                    Upgrade to the latest version
  dashboard start            Start the observability dashboard
  profiles                   List available Chrome profiles
  runtime <op>               Runtime profile workflow, history, or production reset

Snapshot Options:
  -i, --interactive          Only interactive elements
  -c, --compact              Remove empty structural elements
  -d, --depth <n>            Limit tree depth
  -s, --selector <sel>       Scope to CSS selector

Authentication:
  --runtime-profile <name>   Managed runtime profile under
                             ~/.agent-browser/runtime-profiles/<name>/user-data
                             (or AGENT_BROWSER_RUNTIME_PROFILE env)
  --profile <path>           Custom persistent Chrome user-data-dir path
                             (or AGENT_BROWSER_PROFILE env). If omitted,
                             agent-browser uses the selected runtime profile,
                             defaulting to ~/.agent-browser/runtime-profiles/default/user-data
  --leave-open              Preserve the managed browser and task on close;
                            --leave-open false close ends the task
  --session-name <name>      Auto-save/restore cookies and localStorage by name
                             (or AGENT_BROWSER_SESSION_NAME env)
  --state <path>             Load saved auth state (cookies + storage) from JSON file
                             (or AGENT_BROWSER_STATE env)
  --auto-connect             Connect to a running Chrome to reuse its auth state
                             Tip: agent-browser --auto-connect state save ./auth.json
  --headers <json>           HTTP headers scoped to URL's origin (e.g., Authorization bearer token)

Options:
  --session <name>           Isolated session (or AGENT_BROWSER_SESSION env)
  --executable-path <path>   Custom browser executable (or AGENT_BROWSER_EXECUTABLE_PATH)
  --extension <path>         Load browser extensions (repeatable)
  --args <args>              Browser launch args, comma or newline separated (or AGENT_BROWSER_ARGS)
                             Applied only to commands that can launch a browser
                             Normal popup blocking is retained; explicit opt-out:
                             --args "--disable-popup-blocking"
                             e.g., --args "--no-sandbox,--disable-gpu"
  --user-agent <ua>          Custom User-Agent (or AGENT_BROWSER_USER_AGENT)
  --proxy <server>           Proxy server URL (or AGENT_BROWSER_PROXY, HTTP_PROXY, HTTPS_PROXY, ALL_PROXY)
                             Supports authenticated proxies: --proxy "http://user:pass@127.0.0.1:7890"
  --proxy-bypass <hosts>     Bypass proxy for these hosts (or AGENT_BROWSER_PROXY_BYPASS, NO_PROXY)
                             e.g., --proxy-bypass "localhost,*.internal.com"
  --ignore-https-errors      Ignore HTTPS certificate errors
  --allow-file-access        Allow file:// URLs to access local files (Chromium only)
  -p, --provider <name>      Browser provider: ios, browserbase, kernel, browseruse, browserless, agentcore
  --device <name>            iOS device name (e.g., "iPhone 15 Pro")
  --json                     JSON output
  --annotate                 Annotated screenshot with numbered labels and legend
  --screenshot-dir <path>    Default screenshot output directory (or AGENT_BROWSER_SCREENSHOT_DIR)
  --screenshot-quality <n>   JPEG quality 0-100; ignored for PNG (or AGENT_BROWSER_SCREENSHOT_QUALITY)
  --screenshot-format <fmt>  Screenshot format: png, jpeg (or AGENT_BROWSER_SCREENSHOT_FORMAT)
  --headed                   Show browser window (not headless). On Unix,
                             defaults DISPLAY to :0.0 if DISPLAY is unset
                             (or AGENT_BROWSER_HEADED env)
  --browser-build <build>    Browser build hint: stock_chrome, chromiumQ, cdp_free_headed
  --browser-host <host>      Launch host hint: local_headless, local_headed, docker_headed, remote_headed, cloud_provider, attached_existing
  --view-stream-provider <provider> Remote view metadata: cdp_screencast, chrome_tab_webrtc, virtual_display_webrtc, novnc, rdp_gateway, external_url
  --control-input-provider <provider> Remote input metadata: cdp_input, webrtc_input, vnc_input, manual_attached_desktop
  --display-isolation <policy> Remote display policy: private_virtual_display, shared_display, ambient_display
  --cdp <port>               Connect via CDP (Chrome DevTools Protocol)
  --color-scheme <scheme>    Color scheme: dark, light, no-preference (or AGENT_BROWSER_COLOR_SCHEME)
  --download-path <path>     Default download directory (or AGENT_BROWSER_DOWNLOAD_PATH)
  --content-boundaries       Wrap page output in boundary markers (or AGENT_BROWSER_CONTENT_BOUNDARIES)
  --max-output <chars>       Truncate page output to N chars (or AGENT_BROWSER_MAX_OUTPUT)
  --allowed-domains <list>   Restrict navigation domains (or AGENT_BROWSER_ALLOWED_DOMAINS)
  --action-policy <path>     Action policy JSON file (or AGENT_BROWSER_ACTION_POLICY)
  --confirm-actions <list>   Categories requiring confirmation (or AGENT_BROWSER_CONFIRM_ACTIONS)
  --confirm-interactive      Interactive confirmation prompts; auto-denies if stdin is not a TTY (or AGENT_BROWSER_CONFIRM_INTERACTIVE)
  --engine <name>            Browser engine: chrome (default), lightpanda (or AGENT_BROWSER_ENGINE)
  --service-reconcile-interval <ms> Background service browser-health reconciliation interval (default: 60000); 0 disables it
  --service-monitor-interval <ms> Background active service-monitor scheduling interval (default: 60000); 0 disables it
  --service-job-timeout <ms> Timeout for dispatched service control jobs (default: 900000); 0 selects the default
  --job-timeout-ms <ms>     Worker deadline for this command; keep it shorter than any caller process deadline
  --service-state-lock-timeout-ms <ms>
                             Wait 1 to 300000 ms for the serialized Service State mutation lane
  --service-recovery-retry-budget <n> Browser recovery attempts before faulting (default: 3)
  --service-recovery-base-backoff <ms> Browser recovery backoff base delay (default: 1000)
  --service-recovery-max-backoff <ms> Browser recovery backoff ceiling (default: 30000)
  --no-auto-dialog           Disable automatic dismissal of alert/beforeunload dialogs (or AGENT_BROWSER_NO_AUTO_DIALOG)
  --model <name>             AI model for chat (or AI_GATEWAY_MODEL env)
  -v, --verbose              Show tool commands and their raw output
  -q, --quiet                Show only AI text responses (hide tool calls)
  --config <path>            Use a custom config file (or AGENT_BROWSER_CONFIG env)
  --debug                    Debug output
  --version, -V              Show version

Configuration:
  agent-browser looks for agent-browser.json in these locations (lowest to highest priority):
    1. ~/.agent-browser/config.json      User-level defaults
    2. ./agent-browser.json              Project-level overrides
    3. Environment variables             Override config file values
    4. CLI flags                         Override everything

  Use --config <path> to load a specific config file instead of the defaults.
  If --config points to a missing or invalid file, agent-browser exits with an error.

  Boolean flags accept an optional true/false value to override config:
    --headed           (same as --headed true)
    --headed false     (disables "headed": true from config)

  Extensions from user and project configs are merged (not replaced).
  Set service.defaultBrowserBuild to chromiumQ after executablePath, AGENT_BROWSER_EXECUTABLE_PATH, or service.browserBuildManifests.chromiumQ.manifestPath points at the patched Chromium artifact. Managed MCP tasks, including disposable profiles, honor that executable default and reject unavailable required StealthCDP instead of discovering another Chrome executable. If no explicit default is configured and a ready chromiumQ manifest is available, fresh installs prefer that build automatically.
  Set service.profiles.<id>.browserBuild when a profile must stay on stock_chrome, chromiumQ, or cdp_free_headed.
  Development provider staging requires AGENT_BROWSER_DEV_PUBLIC_OPERATOR_URL to be a reviewed public HTTPS origin and AGENT_BROWSER_DEV_EXTERNAL_INGRESS_REVISION to identify the immutable reviewed ingress deployment. Both must be set together; loopback remains local diagnostics only.
  An installed v1 development provider is upgradeable only when its loopback URL equals the new local diagnostic URL and every other provider identity matches. Status remains drifted until explicit provider apply writes v2 authority; all other manifest drift remains blocking.
  Plan 0158 external ingress evidence uses the manual Plan 0158 External Vantage GitHub Actions workflow. Its protected environment supplies the handoff, dashboard credentials, and expected identity as secrets; both client jobs must pass before the aggregate receipt is accepted.
  Development provider readiness requires the served Guacamole extension to match staged source, not only healthy containers.
  In embedded Guacamole text-input mode, click the remote display to direct keyboard input there. Opening the view preserves dashboard focus.
  Scaled synthetic markers use remote-view-display native desktop coordinates with fixed CSS sampleWidth/sampleHeight; capture and input map through Guacamole display geometry without changing the independent PNG oracle.
  Failed launches, terminal service actions, Guacamole loads, durable handoffs, CDP frame streams, and dashboard actions are recorded in ~/.agent-browser/service/failure-journal.jsonl. Authenticated clients can read GET /api/service/failures and submit restricted external observations to POST /api/service/failure-observation. Raw operator URLs, handoff IDs, credentials, page content, headers, bearer values, and query strings are forbidden.
  Private browser launch failures retain a fixed details.phase label without raw errors or private environment values. Unknown outcomes require readback before another attempt.
  Authenticated service requests preserve the validated principal and assurance in job and terminal provenance, including policy mutations; service, agent, and task labels remain separate attribution.
  Pre-dispatch validation failures return the journal code, ingress_validation phase, no_effect, and a correlation ID (HTTP id or MCP error data.requestId). Correct invalid requests before resubmitting. runtimeEnvironmentId is server-owned provenance, not a client request field.
  desktop_interaction_authority_required stops before input and reports profile_access, child_admission, and no_effect. Inspect the Service trace and compare the controller viewerId with the interaction agentName before any new attempt; never change identity labels to borrow controller authority.
  Retained-browser identity rejection (runtime_handoff_orphan_browser_hint_mismatch) fails resolution with no_effect and inspect_profile_recovery_plan recourse. Preserve the handoff identity; do not blindly retry or reopen a replacement. This does not establish permanent browser loss.
  Configure retained operation capacity with browser_command action task_operation, params.operation=capacity, scope=task|defaults, and optional policy {{initialCapacity,extensionIncrement,maximumCapacity}}. Defaults256/256/4096; omit policy to inspect. Completed operations archive before extension; uncertain records remain active. Set retryWindowMs to change the default seven-day completed-result window. Use task_operation new_request_id before retryable dispatch. An expired ID sends no input. The first background receipt migration needs schema 9. First archival requires runtime schema6; do not downgrade to an older binary that cannot read it.
  Optional capacity policy maximumLoginSteps (default32) updates the existing task immediately; settled login episodes can renew, uncertain input must reconcile first.
  Optional maximumArtifactReferences (default256) controls new artifact admission on existing tasks; inspect count/limit or raise live without restart. Completed artifact metadata is always retained; no deletion or destination permission expansion.
  Native input requires qualified StableTime capture evidence; fresh native_capture repairs legacy/expired evidence. Capture timing failures preserve readback, ordinary CDP and task inspection.
  Finite handoff/Auth/challenge deadlines retain trusted service origins; legacy handoffs need explicit same-link set_link_lifetime. Inspect returns timeRecovery without a new occurrence. Qualified handoff retention requires schema8; older readers refuse it.
  Profile plans retain sealed absolute expiry; uncertain bounds pause new effects, completed authenticated receipts replay without time access. Time repair never extends permission.
  Cold startup uses a persistent kernel lock; healthy exact warm continuation bypasses it. Legacy marker age proves no ownership; follow diagnosis/preserve-mode replacement recourse.
  Running jobs with unqualified legacy start times are not automatically terminalized from guest-clock age; inspect service jobs --id JOB and preserve original uncertainty.


  browser_policy override_capacity uses scope app|task and capacity {{activeLimit:256}}, with expectedRevision, actor and reason. Archived grants preserve exact authorization; override_lookup with overrideId inspects originals. Capacity updates require no restart or permission expansion.
  Ordinary browser_reconnect status returns exact-task continuity and a fresh-facade command; reconnect observes the retained page without reopening closed tasks or replaying uncertain requests.

  Public workflow refusals retain failure recourse and occurrenceId. logging.state distinguishes durable_pending custody from failed logging. Read recent task records using browser_command action failure_log with params.occurrenceId and optional limit1..1000. The task view filters before limiting and never starts a browser. A known occurrenceId permits lookup without taskId; HTTP accepts GET /api/service/failures?occurrenceId=ID. Follow executableNextAction for inspection; uncertain originals are not replay authority.
  Failure records enter private failure-journal.pending custody before asynchronous projection. Unix writes sync the file and directory; daemon startup replays pending occurrences without request resubmission. pendingRecordCount reports pending projection. custody_failed reports persistence failure. Journal reads wait up to 250 ms for a concurrent writer, then report lock contention if it persists.
  Profile ACL admission denials report profile_access_denied / profile_access / no_effect and preserve profileAccessDecision. Follow the policy-inspection action using the same credential; do not change labels or retry to bypass access. Join pre-dispatch request IDs to the failure journal; no job exists.
  Child authority denials report profile_access / child_admission / no_effect with the exact profile_child_* cause. Follow recommendedAction using your own handle or connection; never change identity labels to borrow a peer's tab.
  Service diagnostics use GET /api/service/status?projection=dashboard-summary for a bounded, non-exhaustive view. Lifecycle inventory and reconciliation receipts are omitted with counts and a full-status detail route; health and resource totals remain. Ordinary status remains complete. Failure readback reports delivery pressure and delivery failures; queued writes backpressure instead of silently dropping accepted records.

  Runtime profiles can also be declared in config:
    {{
      "defaultRuntimeProfile": "work",
      "runtimeProfiles": {{
        "work": {{
          "userDataDir": "~/.agent-browser/runtime-profiles/work/user-data",
          "launch": {{ "headed": true, "leaveOpen": true }},
          "services": {{
            "google": {{ "manualLoginPreferred": true }}
          }},
          "preferences": {{
            "defaultViewport": "960x640"
          }}
        }}
      }},
      "service": {{
        "reconcileIntervalMs": 60000,
        "jobTimeoutMs": 120000,
        "profiles": {{
          "work": {{
            "name": "Work",
            "allocation": "per_service",
            "keyring": "basic_password_store",
            "sharedServiceIds": ["JournalDownloader"],
            "manualLoginPreferred": true
          }}
        }},
        "sessions": {{
          "journal-session": {{
            "serviceName": "JournalDownloader",
            "agentName": "article-probe-agent",
            "taskName": "probeACSwebsite",
            "profileId": "work",
            "lease": "exclusive",
            "cleanup": "close_tabs"
          }}
        }}
      }}
    }}

  service.profiles and service.sessions are contract metadata for the service
  control plane. They describe allocation, keyring posture, caller ownership,
  and cleanup policy; current launch behavior still comes from runtimeProfiles,
  --runtime-profile, --profile, and existing launch flags.

  Service hints are advisory. When a configured service marks
  manualLoginPreferred, navigation to known login hosts emits a warning that
  points agents to detached `runtime login`. Built-in Google and Gmail use
  headed chromiumQ and allow CDP during first sign-in. Only an
  effective requiresCdpFree site policy requires a detached first login. Prefer
  keyring=basic_password_store for managed profiles so OS keyring modals do
  not block unattended workflows. For ordinary sites, agents can use the
  attachable manual-login flow when DevTools during login is accepted.
  Set `launch.leaveOpen` or pass `--leave-open` when you want `close` to
  preserve the managed browser and task for continuation, including idle
  protection across host restart. Use `--leave-open false close` to end the task.
  After a graceful runtime-host stop, the next command on the same session and
  profile reattaches its retained browser.
  Upgrade/drain markers have no control-plane role and are never created.
  Warnings are advisory; valid operator requests proceed. Use install workstation
  live --json to inspect current live-work observations before deciding to upgrade.
  Set `preferences.defaultViewport` to a WIDTHxHEIGHT value such as 960x640
  to resize the browser content area after launch and before the command runs.
  Set `service.reconcileIntervalMs` or pass `--service-reconcile-interval`
  to run persisted browser-health reconciliation in the daemon background.
  Set `service.monitorIntervalMs` or pass `--service-monitor-interval` to
  enqueue due active service monitors through the daemon worker.
  Service control jobs default to a 900000 ms worker deadline. Set
  `service.jobTimeoutMs` or pass `--service-job-timeout` to override it.
  A zero or absent configured value selects that default, so every job has a
  recovery horizon. Reconcile terminalizes stranded running records after
  their persisted deadline.
  Authenticated launch-new plans may reserve a deterministic session before
  its record exists; execution proves the internal route receipt and rejects
  only conflicting owner, profile, capability, or live-work evidence.
  Pass `--job-timeout-ms` on one CLI command when its worker deadline must be
  shorter than an outer subprocess or client deadline. The worker cancels the
  dispatched operation and releases the serialized command queue first.
  If a caller exits before the worker reaches a terminal result, the daemon
  releases only that transport connection's profile custody. The accepted job
  continues to its recorded terminal state without being replayed.
  Set `service.recoveryRetryBudget`, `service.recoveryBaseBackoffMs`, and
  `service.recoveryMaxBackoffMs` or pass the matching service recovery flags
  to control when repeated browser relaunch attempts become faulted. Recovery
  trace events include policySource fields showing whether active recovery
  values came from defaults, config, environment, or CLI flags.

  Use `agent-browser runtime create <name>` to register a managed profile in
  ~/.agent-browser/config.json.
  Exact native assignment release permits fresh desktop demand; missing or
  changed assignment identity still requires acquisition readback.
  With a configured Remote View provider, ordinary open and remote-view open
  register an explicit --runtime-profile name plus --profile absolute-directory
  binding. Create the directory first; conflicting name/path bindings fail
  before browser allocation. A symlink and its target identify the same
  physical directory. Keep the original profile ID. Linux skips version
  probes for Windows .exe files, so version evidence may be unavailable.

  Use `agent-browser runtime list` to inspect the merged runtime-profile view
  from config plus on-disk managed profiles.

  Example agent-browser.json:
    {{"headed": true, "proxy": "http://localhost:8080", "profile": "./browser-data"}}

Environment:
  AGENT_BROWSER_DASHBOARD_INGRESS_VERIFY_URL
                       Trusted Authelia /api/authz/forward-auth URL; HTTPS or numeric-loopback HTTP
  AGENT_BROWSER_DASHBOARD_INGRESS_WORKSPACE_URL
                       Fixed reviewed public HTTPS workspace GET/ACL target, never caller-derived
  AGENT_BROWSER_DASHBOARD_INGRESS_USERS
                       Obsolete setting, ignored; actor identity is the verified Authelia principal
  AGENT_BROWSER_CONFIG           Path to config file (or use --config)
  AGENT_BROWSER_SESSION          Session name (default: "default")
  AGENT_BROWSER_SESSION_NAME     Auto-save/restore state persistence name
  AGENT_BROWSER_ENCRYPTION_KEY   64-char hex key for AES-256-GCM state encryption
  AGENT_BROWSER_STATE_EXPIRE_DAYS Auto-delete states older than N days (default: 30)
  AGENT_BROWSER_EXECUTABLE_PATH  Custom browser executable path
  AGENT_BROWSER_HOST_MEMORY_RESERVE_BYTES Override adaptive launch reserve (default: max 1 GiB or 5% RAM)
  AGENT_BROWSER_LAUNCH_PRESSURE_WAIT_MS Memory-pressure wait budget, 0 through 60000 (default: 5000)
  AGENT_BROWSER_RUNTIME_MEMORY_HIGH_BYTES Supervisor soft memory threshold (default: 25% RAM; no hard cap)
  AGENT_BROWSER_TERMINAL_HISTORY_LIMIT Recent unreferenced records per kind in active memory (default: 1000)
  AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE Absolute private owner-only regular token file for native control authentication (16–256 visible ASCII bytes).
  AGENT_BROWSER_REMOTE_VIEW_ORIGIN Loopback HTTP origin for managed-session Remote View
                                 Configured remote-view open uses managed placement; explicit runtime-profile/profile binds a persistent directory.
                                 Conflicting profile bindings fail. Open reports converging until operator presentation is proved.
  AGENT_BROWSER_REMOTE_VIEW_POOL   Application pool name (required with origin; same-key terminal acquisition readback preserves history)
  AGENT_BROWSER_REMOTE_VIEW_APPLICATION Application selector (default: agent-browser)
  AGENT_BROWSER_REMOTE_VIEW_DESKTOP_COUNT Warm desktop minimum (default: 1; demand grows to pool limit)
                                 Replacement launches prefer vacant desktops after proven process absence, then wrap at capacity. Live reuse and explicit placement keep their desktop constraints.
  AGENT_BROWSER_DURABLE_HANDOFF_TTL_MS Durable handoff TTL; 0 means unlimited (default: 0)
  AGENT_BROWSER_DISPOSABLE_HANDOFF_TTL_MS Disposable link TTL; 0 is perpetual (default: 604800000 ms)
  AGENT_BROWSER_DISPOSABLE_INACTIVITY_MS Positive disposable inactivity retention (default: 86400000)
  Explicit retention settings persist in SQLite; omission preserves configured values.
                                 Configured Remote View admits ordinary open requests as managed sessions.
                                 Socket and queued commands share the managed owner; queued policy and confirmation still apply.
                                 Managed tab_new retains one request; params.tabRequestId is a stable service retry key.
                                 Unknown creation remains pending across restart and requires exact readback.
                                 Select an exact catalog profile with --runtime-profile; omitted selectors use a disposable profile, including remote-view open.
                                 Expired links return HTTP 410; a valid link can recreate an expired target through native authenticated recovery.
                                 Managed JSON responses include browserSession identity; successful navigation records durable URL history.
                                 Remote View retains browserSession.handoffId and a durable dashboard-relative handoffUrl for the exact tab.
                                 Resolving that ID retains provider view issuance; status stays converging until tab visibility is proved.
  AGENT_BROWSER_HOSTS_FILE       Versioned hosted-app origin/provider registry for transport and runtime.
  AGENT_BROWSER_PUBLIC_ORIGIN    Authenticated public HTTPS origin of this Agent Browser service, used by MCP browser_handoff.
  AGENT_BROWSER_REMOTE_VIEW_PUBLIC_ORIGIN Reviewed external HTTPS origin for click-driven top-level viewing.
                                 The authenticated handoff page opens an already-published grant; browser lifecycle needs no public origin.
                                 Managed open readiness joins addressed-tab owned-window proof with current installed Remote View transport and matching public HTTPS origin. Viewer pixels/input require live acceptance.
                                 Native operator-journey acceptance records provider-qualified viewer use and exact owner confirmation for the selected installation; link or route readiness alone does not qualify.
  AGENT_BROWSER_NATIVE_HANDOFF_TOKEN_FILE Dedicated private bearer file for Remote View's loopback native-resume callback.
                                 Match REMOTE_VIEW_AGENT_BROWSER_HANDOFF_TOKEN_FILE in the gateway; configure its numeric-loopback REMOTE_VIEW_AGENT_BROWSER_HANDOFF_ENDPOINT.
                                 The public locator stays read-only. Native authentication precedes recovery; browser cookies cannot authorize the callback.
  AGENT_BROWSER_EXTERNAL_BROWSER_DISCOVERY
                                 Host browser discovery: enabled (default) or disabled. Invalid explicit values disable discovery. Development runtime pins disabled.
  AGENT_BROWSER_DEV_NAMESPACE    Optional isolated development-script namespace (1-8 lowercase letters/digits, starting with a letter). Requires seven explicit development port bindings; see configuration docs.
  AGENT_BROWSER_CDP_BOOTSTRAP_MODE Local Chrome CDP bootstrap: eager (default) or experimental navigation_minimal
  AGENT_BROWSER_ALLOW_PROFILE_BROWSER_MISMATCH
                                 Force an unsafe launch when a runtime profile browserFamily does not match the resolved executable family
  Owner upgrade and rollback order (package root, read only):
    python3 scripts/sanitizer/upgrade.py --owner OWNER --inventory FILE --reviewed-releases FILE
    Use absolute private paths. Each product owner applies its own step.

  AGENT_BROWSER_SANITIZER_JOB_SOCKET  Private supervisor listener for one scheduled worker.
  AGENT_BROWSER_SANITIZER_JOB_BINDING Canonical session ID for that worker.
  AGENT_BROWSER_SANITIZER_JOB_CLIENT  Enrolled CLI worker name. Inspect service jobs --id ID.
                                     Never repeat an uncertain action.
  AGENT_BROWSER_SANITIZER_SOCKET  Supervised Unix socket. Use sanitizer status,
                                  snapshot, click @e1 or screenshot (inline JSON).
                                  Site rules work without profile-specific masking.
                                  Use retained read ID with an owner-issued retained record ID.
                                  Use sanitizer status --delegation-id ID for a host-issued grant.
                                  Private session only: sanitizer original CAPTURE-ID --delegation-id ID.
                                  Requires a separate operator grant for that capture and recipient.
                                  The Codex status host redeems direct and standing grants privately.
                                  The trusted operator host supplies a connected input descriptor
                                  for sanitizer status, settings and overrides with --operator.
                                  Settings commands: master on|off, global on|off,
                                  profile PROFILE inherit|enabled|disabled.
                                  Redeem a host-issued settings grant using the exact setting
                                  command followed by --delegation-id ID.
                                  Protected mode requires supervisor isolation.
                                  Conflicting modes on a shared browser withhold commands.
                                  Get fresh references after a mode change.
                                  Owner: sanitizer overrides suspend SECONDS --operator (1 to 86400).
                                  Use sanitizer overrides activity --operator to inspect changes.
                                  Use sanitizer settings master on --operator to end a suspension.
                                  Unsupported commands are withheld.
  AGENT_BROWSER_SANITIZER_DASHBOARD_SOCKET  Private Unix listener for a supervised dashboard backend.
  AGENT_BROWSER_SANITIZER_DASHBOARD_AGENT   Verified ingress username for that backend.
  AGENT_BROWSER_SANITIZER_OPERATOR_SOCKET  Private dashboard socket for selected tab status, settings and overrides.
                                  A trusted operator binding can supply an HTTPS /editor URL
                                  and a private /sanitizer/diagnostics URL on the editor origin.
                                  The bound human can compare the selected tab against active and draft rules.
                                  Profile-specific rules depend on shared Sanitizer support.
                                  A mounted Native viewer shield opens the same shared editor for its current page.
                                  Open it again after switching tabs, navigation or reconnect.
  AGENT_BROWSER_PROFILE_LEASE_MODE
                                 Emergency service acquisition mode. fail_open_ephemeral redirects duplicate or exclusively leased requests to an isolated unauthenticated profile. unsafe_claim_any lets an attributable client reuse an explicitly named session/profile across principal-continuity and profile-lease conflicts. Upgrade, action-policy, owner-generation, viewer, and controller authority remain enforced.
  AGENT_BROWSER_EXTENSIONS       Comma-separated browser extension paths
  AGENT_BROWSER_HEADED           Show browser window (not headless)
  AGENT_BROWSER_JSON             JSON output
  AGENT_BROWSER_ANNOTATE         Annotated screenshot with numbered labels and legend
  AGENT_BROWSER_DEBUG            Debug output
  AGENT_BROWSER_STABLE_TIME_CLIENT
                                 Absolute supported Native freshness client config (default: ~/.local/share/stable-time/client.json)
  AGENT_BROWSER_STABLE_TIME_BINARY
                                 Supported Native freshness executable (standalone default: stable-time)
                                 Workstation and generated development installations use their generation launcher.
  AGENT_BROWSER_LATENCY_PHASE    Optional StableTime phase: routing, state_read, readiness, startup_lock, cdp, persistence, queue
  AGENT_BROWSER_LATENCY_STABLE_TIME_CLIENT
                                 Absolute supported StableTime MCP client config; selected samples only, no guest-time fallback
  AGENT_BROWSER_LATENCY_STABLE_TIME_BINARY
                                 Supported timing client executable (default: stable-time); bounded helper failure preserves browser result
  AGENT_BROWSER_IGNORE_HTTPS_ERRORS Ignore HTTPS certificate errors
  AGENT_BROWSER_PROVIDER         Browser provider (ios, browserbase, kernel, browseruse, browserless, agentcore)
  AGENT_BROWSER_AUTO_CONNECT     Auto-discover and connect to running Chrome
  AGENT_BROWSER_ALLOW_FILE_ACCESS Allow file:// URLs to access local files
  AGENT_BROWSER_COLOR_SCHEME     Color scheme preference (dark, light, no-preference)
  AGENT_BROWSER_DOWNLOAD_PATH    Default download directory for browser downloads
  AGENT_BROWSER_DEFAULT_TIMEOUT  Default action timeout in ms (default: 25000)
  AGENT_BROWSER_SESSION_NAME     Auto-save/load state persistence name
  AGENT_BROWSER_RUNTIME_HOST     Enable guarded single-host admission for named runtime lanes
  AGENT_BROWSER_STATE_EXPIRE_DAYS Auto-delete saved states older than N days (default: 30)
  AGENT_BROWSER_ENCRYPTION_KEY   64-char hex key for AES-256-GCM session encryption
  AGENT_BROWSER_STREAM_PORT      Override WebSocket streaming port (default: OS-assigned)
  AGENT_BROWSER_REMOTE_HEADED_DISPLAY Shared display for explicit remote_headed shared_display launches (default: private Xvfb on Linux)
  AGENT_BROWSER_REMOTE_VIEW_URL  External operator view URL recorded on remote_headed browser records
  AGENT_BROWSER_REMOTE_VIEW_FRAME_URL Embeddable route URL recorded on remote_headed browser records
  AGENT_BROWSER_REMOTE_VIEW_EXTERNAL_URL External route URL recorded on remote_headed browser records
  AGENT_BROWSER_REMOTE_VIEW_ROUTE_ID Service-owned remote-view route id
  AGENT_BROWSER_GUACAMOLE_CONNECTION_ID Guacamole connection id or route token for rdp_gateway streams
  AGENT_BROWSER_GUACAMOLE_CONNECTION_NAME Human-readable Guacamole connection name for rdp_gateway streams
  AGENT_BROWSER_GUACAMOLE_HEADER_USER Stable route-authorized provider principal for /guacamole/ forward auth
  AGENT_BROWSER_REMOTE_VIEW_PROVIDER View stream provider label for remote_headed records
  AGENT_BROWSER_REMOTE_CONTROL_INPUT_PROVIDER Control-input provider label for remote_headed records
  AGENT_BROWSER_IDLE_TIMEOUT_MS  Auto-shutdown daemon after N ms of inactivity (disabled by default)
  AGENT_BROWSER_SERVICE_RECONCILE_INTERVAL_MS Background service browser-health reconciliation interval in ms (default: 60000; 0 disables it)
  AGENT_BROWSER_SERVICE_MONITOR_INTERVAL_MS Background active service-monitor scheduling interval in ms (default: 60000; 0 disables it)
  AGENT_BROWSER_SERVICE_JOB_TIMEOUT_MS Timeout for dispatched service control jobs in ms (default: 900000; 0 selects the default)
  AGENT_BROWSER_SERVICE_RECOVERY_RETRY_BUDGET Browser recovery attempts before faulting (default: 3)
  AGENT_BROWSER_SERVICE_RECOVERY_BASE_BACKOFF_MS Browser recovery backoff base delay in ms (default: 1000)
  AGENT_BROWSER_SERVICE_RECOVERY_MAX_BACKOFF_MS Browser recovery backoff ceiling in ms (default: 30000)
  AGENT_BROWSER_RESOURCE_INACTIVITY_MIN_SECONDS Minimum inactivity for abandoned-lane retirement eligibility (default: 300; range: 60-86400)
  AGENT_BROWSER_RESOURCE_PER_BROWSER_MAX_RSS_BYTES Per-browser RSS warning threshold in bytes (default: 4294967296; range: 67108864-68719476736)
  AGENT_BROWSER_RESOURCE_PER_BROWSER_MAX_DESCENDANTS Per-browser descendant warning threshold (default: 64; range: 1-4096)
  AGENT_BROWSER_RESOURCE_PER_BROWSER_MAX_TABS Per-browser tab warning threshold (default: 128; range: 1-16384)
  AGENT_BROWSER_RESOURCE_WORKSTATION_MAX_LANES Workstation browser-lane warning threshold (default: 16; range: 1-4096)
  AGENT_BROWSER_RESOURCE_WORKSTATION_MAX_PROCESSES Workstation process warning threshold (default: 256; range: 1-65536)
  AGENT_BROWSER_RESOURCE_WORKSTATION_MAX_RSS_BYTES Workstation RSS warning threshold in bytes (default: 68719476736; range: 67108864-1099511627776)
  AGENT_BROWSER_IOS_DEVICE       Default iOS device name
  AGENT_BROWSER_IOS_UDID         Default iOS device UDID
  AGENT_BROWSER_RUNTIME_PROFILE  Managed runtime profile name
  AGENT_BROWSER_ENV_FILE         Optional dotenv file for agent-browser runtime secrets
  IM_RECEIPTS_LOCAL_API_BASE_URL Loopback Im Receipts API for sealed authentication and dashboard live viewers
  IM_RECEIPTS_SEALED_AUTH_CAPABILITY Bearer capability for one-time sealed OTP consumption; minimum 32 characters
  AGENT_BROWSER_USE_REAL_KEYCHAIN Use the real OS keychain instead of mock/basic storage
  AGENT_BROWSER_KEYCHAIN_PASSWORD Password used to unlock the macOS login keychain or Linux GNOME Keyring before launch
  AGENT_BROWSER_CONTENT_BOUNDARIES Wrap page output in boundary markers
  AGENT_BROWSER_MAX_OUTPUT       Max characters for page output
  AGENT_BROWSER_ALLOWED_DOMAINS  Comma-separated allowed domain patterns
  AGENT_BROWSER_ACTION_POLICY    Path to action policy JSON file
  AGENT_BROWSER_CONFIRM_ACTIONS  Action categories requiring confirmation
  AGENT_BROWSER_CONFIRM_INTERACTIVE Enable interactive confirmation prompts
  AGENT_BROWSER_NO_AUTO_DIALOG   Disable automatic dismissal of alert/beforeunload dialogs
  AGENT_BROWSER_ENGINE           Browser engine: chrome (default), lightpanda
  AGENT_BROWSER_PRODUCTION_PRESENTATION_INVENTORY_PATH  Absolute path to boot-bound production route inventory; recognized in the CLI dotenv file
                                 Validation failure fences presentation; Service State admissionError reports the cause
  HTTP_PROXY / HTTPS_PROXY       Standard proxy env vars (fallback if AGENT_BROWSER_PROXY not set)
  ALL_PROXY                      SOCKS proxy (fallback for proxy)
  NO_PROXY                       Bypass proxy for hosts (fallback for proxy-bypass)
  AGENT_BROWSER_SCREENSHOT_DIR   Default screenshot output directory
  AGENT_BROWSER_SCREENSHOT_QUALITY JPEG quality 0-100
  AGENT_BROWSER_SCREENSHOT_FORMAT Screenshot format: png, jpeg
  AGENT_BROWSER_SITEGUIDES_CONFIG Absolute private JSON path for installed SiteGuides source/Speech/verifier configuration
  AI_GATEWAY_URL                 Vercel AI Gateway base URL (default: https://ai-gateway.vercel.sh)
  AI_GATEWAY_API_KEY             API key for the AI Gateway (enables chat command and dashboard AI chat)
  AI_GATEWAY_MODEL               Default AI model (default: anthropic/claude-sonnet-4.6, or --model flag)

Install:
  npm install -g agent-browser           # npm
  brew install agent-browser             # Homebrew
  cargo install agent-browser            # Cargo
  agent-browser install                  # Check for installed Stock Chrome or configured Chromium StealthCDP

Examples:
  agent-browser open example.com
  agent-browser snapshot -i              # Interactive elements only
  agent-browser click @e2                # Click by ref from snapshot
  agent-browser fill @e3 "test@example.com"
  agent-browser find role button click --name Submit
  agent-browser get text @e1
  agent-browser screenshot --full
  agent-browser screenshot --annotate    # Labeled screenshot for vision models
  agent-browser wait 2000               # Wait for slow pages to settle
  agent-browser --cdp 9222 snapshot      # Connect via CDP port
  agent-browser --auto-connect snapshot  # Auto-discover running Chrome
  agent-browser stream enable            # Start runtime streaming on an auto-selected port
  agent-browser stream status            # Inspect runtime streaming state
  agent-browser retained read ID         # Read a retained observation in an admitted Sanitizer session
  agent-browser sanitizer status         # Discover setup or inspect your supervised session
  agent-browser sanitizer status --delegation-id ID # Or supervised MCP sanitizer_status with delegationId
  agent-browser sanitizer status --operator # From the authenticated operator host
  agent-browser sanitizer settings --operator # Read persistent settings
  agent-browser sanitizer settings master off --operator # Restore ordinary automation
  agent-browser sanitizer settings profile PROFILE inherit --operator # Use the global default
  agent-browser sanitizer override off task --delegation-id ID # Redeem a temporary host grant
  agent-browser sanitizer overrides --operator # List active temporary overrides
  agent-browser sanitizer overrides revoke ID --operator # Restore current preferences
  agent-browser service status           # Inspect service control-plane state
  agent-browser service watch            # Watch service health until interrupted
  agent-browser service reconcile        # Refresh persisted browser health and retained route definitions
  agent-browser service prune-retained   # Preview retained closed-tab and inert-browser cleanup
  agent-browser service prune-retained --orphaned-profiles # Preview orphaned custom profile cleanup
  agent-browser service prune-retained --display-allocations # Preview retained display allocation cleanup
  agent-browser service repair-retained  # Preview safe retained session evidence repair
  agent-browser service access-plan --login-id canva # Inspect broker routing before browser work
  agent-browser service profiles         # Inspect retained service profiles and allocation state
  agent-browser service sessions         # Inspect retained service session records
  agent-browser service browsers         # Inspect retained browser health records
  agent-browser service tabs             # Inspect retained service tab records
  agent-browser service monitors --summary --failed # Inspect retained failing monitor records
  agent-browser service monitors run-due # Run due active service monitors now
  agent-browser service monitors pause google-login-freshness # Quiet a noisy monitor
  agent-browser service monitors resume google-login-freshness # Resume monitor checks
  agent-browser service monitors reset google-login-freshness # Clear reviewed failures
  agent-browser service site-policies    # Inspect configured service site-policy records
  agent-browser service providers        # Inspect configured service provider records
  agent-browser service challenges       # Inspect retained service challenge records
  agent-browser service cancel <job-id>  # Cancel a queued, waiting, or running service job
  agent-browser service acknowledge      # Mark a retained incident acknowledged
  agent-browser service resolve          # Mark a retained incident resolved
  agent-browser service activity         # Inspect a retained incident timeline
  agent-browser service trace            # Inspect related service trace records
  agent-browser service jobs             # Inspect recent service control jobs
  agent-browser service incidents        # Inspect grouped retained service incidents
  agent-browser service incidents --summary # Inspect grouped operator remedies
  agent-browser service remedies         # Inspect degraded-browser, monitor, and OS-degraded remedies
  agent-browser service remedies apply --escalation monitor_attention # Apply monitor remedies
  agent-browser service remedies apply --escalation browser_degraded # Enable retry for degraded browsers after review
  agent-browser service remedies apply --escalation os_degraded_possible # Retry faulted browsers after host inspection
  agent-browser service events           # Inspect recent service events
  agent-browser --color-scheme dark open example.com  # Dark mode
  agent-browser runtime login https://accounts.google.com  # Manual login on the default runtime profile
  agent-browser runtime login https://example.com --attachable # DevTools-enabled manual login for ordinary sites
  agent-browser --runtime-profile work --leave-open open https://app.example.com  # Leave the managed runtime browser running on close
  agent-browser runtime create work --set-default          # Register a named runtime profile in user config
  agent-browser runtime attach work                        # Bind automation to a runtime profile
  agent-browser runtime list                               # Show configured and discovered runtime profiles
  agent-browser --runtime-profile work runtime status      # Inspect a named runtime profile
  agent-browser --profile ~/.myapp open example.com        # Persistent custom profile path
  # The same session and custom path preserve profile identity across commands and clean closes.
  agent-browser profiles                               # List available Chrome profiles
  agent-browser --session-name myapp open example.com  # Auto-save/restore state
  agent-browser chat "open google.com and search for cats"  # AI chat (single-shot)
  agent-browser chat                                        # AI chat (interactive REPL)
  agent-browser -q chat "summarize this page"               # Quiet mode (text only)

Command Chaining:
  Chain commands with && in a single shell call (browser persists via daemon):

  agent-browser open example.com && agent-browser snapshot -i
  agent-browser fill @e1 "user@example.com" && agent-browser fill @e2 "pass" && agent-browser click @e3
  agent-browser open example.com && agent-browser screenshot

iOS Simulator (requires Xcode and Appium):
  agent-browser -p ios open example.com                    # Use default iPhone
  agent-browser -p ios --device "iPhone 15 Pro" open url   # Specific device
  agent-browser -p ios device list                         # List simulators
  agent-browser -p ios swipe up                            # Swipe gesture
  agent-browser -p ios tap @e1                             # Touch element
"#
    );
}

fn print_snapshot_diff(data: &serde_json::Map<String, serde_json::Value>) {
    let changed = data
        .get("changed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !changed {
        println!("{} No changes detected", color::success_indicator());
        return;
    }
    if let Some(diff) = data.get("diff").and_then(|v| v.as_str()) {
        for line in diff.lines() {
            if line.starts_with("+ ") {
                println!("{}", color::green(line));
            } else if line.starts_with("- ") {
                println!("{}", color::red(line));
            } else {
                println!("{}", color::dim(line));
            }
        }
        let additions = data.get("additions").and_then(|v| v.as_i64()).unwrap_or(0);
        let removals = data.get("removals").and_then(|v| v.as_i64()).unwrap_or(0);
        let unchanged = data.get("unchanged").and_then(|v| v.as_i64()).unwrap_or(0);
        println!(
            "\n{} additions, {} removals, {} unchanged",
            color::green(&additions.to_string()),
            color::red(&removals.to_string()),
            unchanged
        );
    }
}

fn print_screenshot_diff(data: &serde_json::Map<String, serde_json::Value>) {
    let mismatch = data
        .get("mismatchPercentage")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let is_match = data.get("match").and_then(|v| v.as_bool()).unwrap_or(false);
    let dim_mismatch = data
        .get("dimensionMismatch")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if dim_mismatch {
        println!(
            "{} Images have different dimensions",
            color::error_indicator()
        );
    } else if is_match {
        println!(
            "{} Images match (0% difference)",
            color::success_indicator()
        );
    } else {
        println!(
            "{} {:.2}% pixels differ",
            color::error_indicator(),
            mismatch
        );
    }
    if let Some(diff_path) = data.get("diffPath").and_then(|v| v.as_str()) {
        println!("  Diff image: {}", color::green(diff_path));
    }
    let total = data
        .get("totalPixels")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let different = data
        .get("differentPixels")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    println!(
        "  {} different / {} total pixels",
        color::red(&different.to_string()),
        total
    );
}

pub fn print_version() {
    println!("agent-browser {}", env!("CARGO_PKG_VERSION"));
}

#[cfg(test)]
mod tests {
    #[test]
    fn browserless_handoff_renders_actionable_legacy_noop_without_inventing_candidate() {
        let legacy = serde_json::json!({"prepared":false,"browserPresent":false});
        let text =
            super::format_runtime_handoff_prepare_text(Some("runtime_handoff_prepare"), &legacy)
                .unwrap();
        assert!(text.contains("no handoff candidate was prepared"));
        if cfg!(target_os = "linux") {
            assert!(text.contains(crate::connection::RUNTIME_HANDOFF_RECOVERY_COMMAND));
        } else {
            assert!(text.contains("unavailable on this platform"));
        }
        assert!(!text.contains("Done"));
        assert!(super::format_runtime_handoff_prepare_text(
            Some("runtime_handoff_prepare"),
            &serde_json::json!({"prepared":true,"browserPresent":true}),
        )
        .is_none());
        assert!(super::format_runtime_handoff_prepare_text(Some("close"), &legacy).is_none());
    }
    use super::{
        format_desktop_capture_text, format_desktop_evidence_observe_text,
        format_desktop_interact_text, format_desktop_locate_text,
        format_desktop_prompt_observe_text, format_service_access_plan_text,
        format_service_browser_capability_preflight_text, format_service_browsers_text,
        format_service_challenges_text, format_service_events_text, format_service_incidents_text,
        format_service_jobs_text, format_service_monitor_state_text,
        format_service_monitors_run_due_text, format_service_monitors_text,
        format_service_profile_diagnosis_text, format_service_profile_lifecycle_text,
        format_service_profile_seeding_handoff_text, format_service_profiles_text,
        format_service_providers_text, format_service_prune_retained_text,
        format_service_repair_retained_text, format_service_sessions_text,
        format_service_site_policies_text, format_service_status_text, format_service_tabs_text,
        format_service_trace_text, format_storage_text,
    };
    use serde_json::json;

    #[test]
    fn desktop_command_help_is_registered() {
        assert!(super::print_command_help("desktop"));
    }

    #[test]
    fn desktop_capture_text_prints_receipt_without_image_payload() {
        let data = json!({
            "ok": true,
            "action": "desktop_capture",
            "context": {
                "contextId": "desktop-context-1",
                "browserId": "browser-123"
            },
            "frameReceipt": {
                "frameId": "desktop-frame-1",
                "width": 1920,
                "height": 1080,
                "byteLength": 256,
                "sha256": "abc123",
                "freshness": "fresh",
                "retention": "ephemeral",
                "persisted": false
            },
            "imageBase64": "sensitive-frame-bytes"
        });

        let rendered = format_desktop_capture_text(&data).unwrap();

        assert!(rendered.contains("Desktop frame captured"));
        assert!(rendered.contains("Browser: browser-123"));
        assert!(rendered.contains("Dimensions: 1920x1080"));
        assert!(rendered.contains("SHA-256: abc123"));
        assert!(rendered.contains("Retention: ephemeral (persisted: false)"));
        assert!(!rendered.contains("sensitive-frame-bytes"));
    }

    #[test]
    fn desktop_evidence_text_reports_episode_receipts_without_pixels() {
        let data = json!({
            "action": "desktop_evidence_observe",
            "evidenceSurface": "stacking_or_occlusion",
            "episode": {
                "outcome": "desktop",
                "receipt": {
                    "episodeId": "episode-1",
                    "captureReceiptId": "capture-1",
                    "slotReleaseReceiptId": "release-1",
                    "cleanupReceiptId": "cleanup-1"
                }
            },
            "frameBase64": "PRIVATE_PIXELS"
        });

        let rendered = format_desktop_evidence_observe_text(&data).unwrap();
        assert!(rendered.contains("Desktop evidence episode desktop"));
        assert!(rendered.contains("Episode: episode-1"));
        assert!(rendered.contains("Slot release: release-1"));
        assert!(!rendered.contains("PRIVATE_PIXELS"));
    }

    #[test]
    fn desktop_locate_text_prints_stable_receipt_without_visualization_payload() {
        let data = json!({
            "ok": true,
            "action": "desktop_locate",
            "context": {
                "contextId": "desktop-context-1",
                "geometryEpoch": "geometry-1"
            },
            "frameReceipt": {
                "frameId": "desktop-frame-1"
            },
            "observation": {
                "locatorId": "p110-control-v1",
                "profileVersion": "1",
                "status": "matched",
                "selectedCandidateId": "candidate-1",
                "candidates": [{
                    "candidateId": "candidate-1",
                    "targetClass": "checkbox",
                    "rank": 1,
                    "bounds": { "x": 100, "y": 200, "width": 24, "height": 24 },
                    "center": { "x": 112, "y": 212 },
                    "score": 1000,
                    "supportingEvidence": [{
                        "detectorId": "square-outline",
                        "evidenceId": "evidence-1",
                        "score": 1000
                    }],
                    "decoyEvidence": [],
                    "ambiguityEvidence": []
                }]
            },
            "visualizationBase64": "sensitive-visualization-bytes"
        });

        let rendered = format_desktop_locate_text(&data).unwrap();

        assert!(rendered.contains("Desktop locator matched"));
        assert!(rendered.contains("Context: desktop-context-1"));
        assert!(rendered.contains("Frame: desktop-frame-1"));
        assert!(rendered.contains("Geometry epoch: geometry-1"));
        assert!(rendered.contains("Locator: p110-control-v1 (profile version: 1)"));
        assert!(rendered.contains("Selected candidate: candidate-1"));
        assert!(rendered.contains("Candidates: 1"));
        assert!(!rendered.contains("sensitive-visualization-bytes"));
    }

    #[test]
    fn desktop_locate_text_distinguishes_not_found_and_ambiguous() {
        for (status, heading) in [
            ("not_found", "Desktop locator found no match"),
            ("ambiguous", "Desktop locator was ambiguous"),
        ] {
            let data = json!({
                "context": {
                    "contextId": "desktop-context-1",
                    "geometryEpoch": "geometry-1"
                },
                "frameReceipt": { "frameId": "desktop-frame-1" },
                "observation": {
                    "locatorId": "p110-control-v1",
                    "profileVersion": "1",
                    "status": status,
                    "selectedCandidateId": null,
                    "candidates": []
                }
            });

            let rendered = format_desktop_locate_text(&data).unwrap();
            assert!(rendered.contains(heading));
            assert!(rendered.contains("Selected candidate: none"));
        }
    }

    #[test]
    fn desktop_interact_text_is_redacted_and_reports_effect_state() {
        let data = json!({
            "action": "desktop_interact",
            "interactionReceipt": {
                "transactionId": "interaction-request-7",
                "operationId": "operation-secret-7",
                "operationRequestSha256": "request-hash-secret",
                "recipeId": "p110-foundation-stress-v1",
                "effectState": "effect_uncertain",
                "replayState": "first_execution",
                "cleanupState": "not_needed",
                "entryGate": "closed_live_evidence_required",
                "effectKeyCount": 2,
                "promptDisposition": {
                    "state": "actionable_observation",
                    "reasonCode": "synthetic_prompt_actionable",
                    "observationSha256": "prompt-hash-secret"
                },
                "humanHandoff": {
                    "state": "ready",
                    "reason": "effect_uncertain",
                    "handoffId": "handoff-opaque-7",
                    "handoffUrl": "https://provider.invalid/raw-route"
                },
                "stopReason": "completed",
                "controllerEpoch": 4,
                "acknowledgementIds": ["ack-1", "ack-2"],
                "plaintext": "must-not-render",
                "fullPath": [[1, 2], [3, 4]],
                "verificationState": "not_verified"
            }
        });

        let rendered = format_desktop_interact_text(&data).unwrap();
        assert!(rendered.contains("Transaction: interaction-request-7"));
        assert!(rendered.contains("Controller epoch: 4"));
        assert!(rendered.contains("Acknowledged events: 2"));
        assert!(rendered.contains("Effect state: effect_uncertain"));
        assert!(rendered.contains("Operation identity: recorded"));
        assert!(rendered.contains("Replay: first_execution"));
        assert!(rendered.contains("Cleanup: not_needed"));
        assert!(rendered.contains("Verification: not_verified"));
        assert!(rendered.contains("Live entry gate: closed_live_evidence_required"));
        assert!(rendered.contains("per-operation receipt cannot open planning"));
        assert!(rendered.contains("Handoff: ready (handoff-opaque-7)"));
        assert!(!rendered.contains("operation-secret-7"));
        assert!(!rendered.contains("request-hash-secret"));
        assert!(!rendered.contains("prompt-hash-secret"));
        assert!(!rendered.contains("provider.invalid"));
        assert!(!rendered.contains("must-not-render"));
        assert!(!rendered.contains("[1,2]"));
    }

    #[test]
    fn desktop_prompt_observe_text_reports_typed_fixture_proof_without_raw_evidence() {
        let data = json!({
            "ok": true,
            "action": "desktop_prompt_observe",
            "context": { "contextId": "desktop-context-1" },
            "frameReceipt": { "frameId": "desktop-frame-1" },
            "promptObservation": {
                "detectionStatus": "matched",
                "pageVisibility": "absent",
                "classification": "browser_external",
                "handlingOutcome": "actionable_observation",
                "selectedCandidateId": "candidate-1",
                "operatorIntervention": null,
                "blindnessReceipt": {
                    "proofClass": "repository_fixture",
                    "claim": "absent_from_fixture_page_inputs",
                    "correspondenceState": "verified",
                    "desktopPromptMatchCount": 1,
                    "pageScreenshotPromptMatchCount": 0,
                    "domPromptMatchCount": 0,
                    "desktopFrameSha256": "desktop-hash",
                    "pageFrameSha256": "page-hash",
                    "domManifestSha256": "dom-hash",
                    "promptSignatureSha256": "signature-hash",
                    "bindingSha256": "binding-hash"
                },
                "rawDom": "must-not-render",
                "normalizedPromptText": "must-not-render-either"
            },
            "visualizationBase64": "sensitive-visualization-bytes"
        });

        let rendered = format_desktop_prompt_observe_text(&data).unwrap();

        assert!(rendered.contains("Desktop prompt observation matched"));
        assert!(rendered.contains("Page visibility: absent"));
        assert!(rendered.contains("Classification: browser_external"));
        assert!(rendered.contains("Handling outcome: actionable_observation"));
        assert!(rendered.contains("Selected candidate: candidate-1"));
        assert!(rendered.contains("Proof class: repository_fixture"));
        assert!(rendered.contains("Claim: absent_from_fixture_page_inputs"));
        assert!(rendered.contains("Correspondence: verified"));
        assert!(rendered.contains("Evidence matches: desktop=1, page=0, DOM=0"));
        assert!(!rendered.contains("sensitive-visualization-bytes"));
        assert!(!rendered.contains("must-not-render"));
        assert!(!rendered.contains("desktop-hash"));
    }

    #[test]
    fn desktop_prompt_observe_text_tolerates_optional_visualization_and_intervention() {
        let data = json!({
            "promptObservation": {
                "detectionStatus": "ambiguous",
                "pageVisibility": "absent",
                "classification": "unclassified",
                "handlingOutcome": "operator_intervention_required",
                "selectedCandidateId": null,
                "operatorIntervention": {
                    "state": "required",
                    "reasonCode": "synthetic_prompt_requires_operator_review",
                    "title": "private prompt title must not render",
                    "message": "private prompt text must not render",
                    "actions": [{
                        "id": "review_in_remote_view",
                        "label": "private action label must not render",
                        "kind": "operator_instruction",
                        "safety": "safe",
                        "description": "private action description must not render"
                    }]
                },
                "blindnessReceipt": {
                    "proofClass": "repository_fixture",
                    "claim": "absent_from_fixture_page_inputs",
                    "correspondenceState": "verified",
                    "desktopPromptMatchCount": 2,
                    "pageScreenshotPromptMatchCount": 0,
                    "domPromptMatchCount": 0
                }
            }
        });

        let rendered = format_desktop_prompt_observe_text(&data).unwrap();
        assert!(rendered.contains("Operator intervention: required"));
        assert!(rendered.contains("Reason: synthetic_prompt_requires_operator_review"));
        assert!(!rendered.contains("private prompt text"));
        assert!(!rendered.contains("private action"));
    }

    #[test]
    fn desktop_prompt_observe_text_fails_closed_for_non_public_page_visibility() {
        let data = json!({
            "promptObservation": {
                "detectionStatus": "ambiguous",
                "pageVisibility": "unsupported",
                "classification": "unclassified",
                "handlingOutcome": "operator_intervention_required",
                "selectedCandidateId": null,
                "blindnessReceipt": {
                    "proofClass": "repository_fixture",
                    "claim": "absent_from_fixture_page_inputs",
                    "correspondenceState": "verified",
                    "desktopPromptMatchCount": 2,
                    "pageScreenshotPromptMatchCount": 0,
                    "domPromptMatchCount": 0
                }
            }
        });

        assert!(format_desktop_prompt_observe_text(&data).is_none());
    }

    #[test]
    fn desktop_prompt_observe_text_accepts_page_present_receipts() {
        let data = json!({
            "promptObservation": {
                "detectionStatus": "matched",
                "pageVisibility": "present",
                "classification": "page_surface",
                "handlingOutcome": "none",
                "selectedCandidateId": null,
                "blindnessReceipt": {
                    "proofClass": "repository_fixture",
                    "claim": "absent_from_fixture_page_inputs",
                    "correspondenceState": "verified",
                    "desktopPromptMatchCount": 1,
                    "pageScreenshotPromptMatchCount": 1,
                    "domPromptMatchCount": 1
                }
            }
        });

        let rendered = format_desktop_prompt_observe_text(&data).unwrap();
        assert!(rendered.contains("Page visibility: present"));
        assert!(rendered.contains("Classification: page_surface"));
    }

    #[test]
    fn test_format_stream_status_text_for_enabled_stream() {
        let data = json!({
            "enabled": true,
            "port": 9223,
            "connected": true,
            "screencasting": false
        });

        let rendered = super::format_stream_status_text(Some("stream_status"), &data).unwrap();

        assert_eq!(
            rendered,
            "Streaming enabled on ws://127.0.0.1:9223\nConnected: true\nScreencasting: false"
        );
    }

    #[test]
    fn test_format_stream_status_text_for_disabled_stream() {
        let data =
            json!({ "enabled": false, "port": null, "connected": false, "screencasting": false });

        let rendered = super::format_stream_status_text(Some("stream_status"), &data).unwrap();

        assert_eq!(rendered, "Streaming disabled");
    }

    #[test]
    fn test_format_storage_text_for_all_entries() {
        let data = json!({
            "data": {
                "token": "abc123",
                "user": "alice"
            }
        });

        let rendered = format_storage_text(&data).unwrap();

        assert_eq!(rendered, "token: abc123\nuser: alice");
    }

    #[test]
    fn test_format_storage_text_for_key_lookup() {
        let data = json!({
            "key": "token",
            "value": "abc123"
        });

        let rendered = format_storage_text(&data).unwrap();

        assert_eq!(rendered, "token: abc123");
    }

    #[test]
    fn test_format_storage_text_for_empty_store() {
        let data = json!({
            "data": {}
        });

        let rendered = format_storage_text(&data).unwrap();

        assert_eq!(rendered, "No storage entries");
    }

    #[test]
    fn test_format_service_status_text_includes_profile_and_session_summaries() {
        let data = json!({
            "service_state": {
                "controlPlane": {
                    "workerState": "idle",
                    "browserHealth": "ready",
                    "queueDepth": 1,
                    "queueCapacity": 64,
                    "waitingProfileLeaseJobCount": 2
                },
                "reconciliation": {
                    "lastReconciledAt": "2026-04-25T00:00:00Z",
                    "browserCount": 1,
                    "changedBrowsers": 0,
                    "lastError": null
                },
                "profiles": {
                    "work": {
                        "id": "work",
                        "name": "Work",
                        "allocation": "per_service",
                        "keyring": "basic_password_store",
                        "persistent": true,
                        "manualLoginPreferred": false,
                        "sharedServiceIds": ["JournalDownloader"],
                        "targetServiceIds": ["acs"],
                        "authenticatedServiceIds": ["acs"],
                        "userDataDir": "/tmp/work-profile"
                    }
                },
                "sessions": {
                    "runtime-session": {
                        "id": "runtime-session",
                        "serviceName": "JournalDownloader",
                        "agentName": "codex",
                        "taskName": "probeACSwebsite",
                        "profileId": "work",
                        "profileSelectionReason": "authenticated_target",
                        "profileLeaseDisposition": "new_browser",
                        "profileLeaseConflictSessionIds": [],
                        "lease": "exclusive",
                        "lastLeaseObservedAt": "2026-05-16T12:00:00Z",
                        "cleanup": "close_browser",
                        "browserIds": ["session:runtime-session"]
                    }
                },
                "browsers": {
                    "session:runtime-session": {
                        "id": "session:runtime-session"
                    }
                },
                "tabs": {}
            },
            "launchConfig": {
                "defaultBrowserBuild": "chromiumQ",
                "stealthCdpChromiumRequired": true,
                "stealthCdpChromiumReady": false,
                "executablePath": "/missing/chrome",
                "executablePathSource": "config",
                "executablePathExists": false,
                "browserBuildManifests": {},
                "profileSmoke": {
                    "available": false,
                    "command": "pnpm test:wsl-windows-chromium-profile-live",
                    "reason": "stealthcdp_executable_not_found",
                    "isWsl": true,
                    "executableOnWindowsMount": false,
                    "description": "Launches Windows chromiumQ from WSL with an isolated daemon socket and Windows-mounted profile, then verifies profile writes and Chrome stderr path hygiene."
                },
                "warnings": [{
                    "code": "stealthcdp_executable_not_found",
                    "message": "chromiumQ is selected, but the configured executable path does not exist"
                }]
            },
            "retainedDisplayAllocations": {
                "count": 3,
                "applySafeCount": 2,
                "retainedCount": 1,
                "classCounts": {
                    "safe-orphan-display": 1,
                    "stale-route-reference": 1,
                    "diagnostic-retained": 1
                },
                "applySafeIds": ["display-orphan", "display-stale"],
                "retainedIds": ["display-diagnostic"],
                "candidateReasons": {},
                "explanation": "Retained display allocations are historical service-state records.",
                "cleanupCommand": "agent-browser service prune-retained --display-allocations --dry-run"
            },
            "presentationCapacity": {
                "totalSlots": 4,
                "configuredHardMaximum": 6,
                "pressureAdmittedMaximum": 4,
                "slotCounts": { "warm_idle": 2, "active": 2 },
                "humanProtectedCapacity": 1,
                "recoveryReservedCapacity": 1,
                "queuedByPriority": { "observation": 2 },
                "oldestWaitTicks": 3,
                "bindingWarnings": []
            },
            "desktopEvidencePolicy": {
                "pageEvidenceTransport": "cdp",
                "captureReadyProofRequired": true,
                "pairedPageAbsenceRequired": true,
                "genericCdpFailureAuthorizesDesktop": false,
                "configuredProductionInput": "controlled_x11_exact_generation_required"
            }
        });

        let rendered = format_service_status_text(&data).unwrap();

        assert!(
            rendered.contains("Service: worker=idle browser=ready queue=1/64 waiting_profile_leases=2 browsers=1 tabs=0")
        );
        assert!(rendered.contains(
            "Launch config: browser_build=chromiumQ executable=/missing/chrome executable_source=config executable_exists=no stealthcdp_ready=no"
        ));
        assert!(rendered.contains(
            "warning stealthcdp_executable_not_found: chromiumQ is selected, but the configured executable path does not exist"
        ));
        assert!(rendered.contains(
            "Retained display allocations: total=3 apply_safe=2 retained=1 classes=diagnostic-retained=1,safe-orphan-display=1,stale-route-reference=1"
        ));
        assert!(rendered.contains(
            "Presentation capacity: warm=2/4 admitted=4 hard_max=6 human_reserved=1 recovery_reserved=1 queued=2 binding_warnings=0"
        ));
        assert!(rendered.contains(
            "Desktop evidence: page_transport=cdp capture_ready_proof=true paired_page_absence=true generic_cdp_failure_fallback=false configured_input=controlled_x11_exact_generation_required"
        ));
        assert!(rendered.contains("Profiles: 1"));
        assert!(rendered.contains(
            "work name=Work allocation=per_service keyring=basic_password_store persistent=yes manual_login=no services=JournalDownloader targets=acs authenticated=acs readiness=none user_data=/tmp/work-profile"
        ));
        assert!(rendered.contains("Sessions: 1"));
        assert!(rendered.contains(
            "runtime-session service=JournalDownloader agent=codex task=probeACSwebsite profile=work profile_reason=authenticated_target lease_disposition=new_browser lease_conflicts=none lease=exclusive lease_observed=2026-05-16T12:00:00Z cleanup=close_browser browsers=session:runtime-session"
        ));
    }

    #[test]
    fn test_format_service_events_text_includes_trace_context() {
        let data = json!({
            "events": [{
                "timestamp": "2026-04-25T00:00:00Z",
                "kind": "browser_launch_recorded",
                "browserId": "session:runtime-session",
                "profileId": "work",
                "sessionId": "runtime-session",
                "serviceName": "JournalDownloader",
                "agentName": "codex",
                "taskName": "probeACSwebsite",
                "message": "Browser session:runtime-session launch metadata recorded"
            }]
        });

        let rendered = format_service_events_text(&data).unwrap();

        assert_eq!(
            rendered,
            "2026-04-25T00:00:00Z browser_launch_recorded browser=session:runtime-session profile=work session=runtime-session service=JournalDownloader agent=codex task=probeACSwebsite Browser session:runtime-session launch metadata recorded"
        );
    }

    #[test]
    fn test_format_service_browsers_text_includes_last_health_observation() {
        let data = json!({
            "browsers": [{
                "id": "session:runtime-session",
                "health": "degraded",
                "host": "owned_process",
                "profileId": "work",
                "pid": 1234,
                "lastError": "Polite browser close failed; force kill was required",
                "lastHealthObservation": {
                    "observedAt": "2026-04-25T00:00:00Z",
                    "failureClass": "browser_shutdown_degraded",
                    "processExitCause": "operator_requested_close"
                }
            }]
        });

        let rendered = format_service_browsers_text(&data).unwrap();

        assert_eq!(
            rendered,
            "Browsers: 1\n  session:runtime-session health=degraded host=owned_process profile=work pid=1234 observed=2026-04-25T00:00:00Z failure=browser_shutdown_degraded exit_cause=operator_requested_close error=Polite browser close failed; force kill was required"
        );
    }

    #[test]
    fn test_format_service_browser_capability_preflight_text_includes_gate_evidence() {
        let data = json!({
            "wouldApplyExecutable": true,
            "request": {
                "headless": false,
                "cdpFree": false
            },
            "browserCapabilityLaunch": {
                "applied": true,
                "reason": "validated_binding_applied",
                "browserBuild": "chromiumQ",
                "profileId": "canva-default",
                "bindingId": "canva-stealth",
                "hostId": "linux-local",
                "executableId": "stealth-current",
                "capabilityId": "stealth-cdp",
                "executablePath": "/opt/chromium-stealthcdp/chrome",
                "profileCompatibilityIds": ["canva-profile-compatible"],
                "validationEvidenceIds": ["stealth-launch-smoke"]
            }
        });

        let rendered = format_service_browser_capability_preflight_text(&data).unwrap();

        assert!(rendered.contains("apply=yes"));
        assert!(rendered.contains("reason=validated_binding_applied"));
        assert!(rendered.contains("binding=canva-stealth"));
        assert!(rendered.contains("profile_compatibility=canva-profile-compatible"));
        assert!(rendered.contains("validation_evidence=stealth-launch-smoke"));
    }

    #[test]
    fn test_format_service_access_plan_text_includes_browser_build_summary() {
        let data = json!({
            "selectedProfile": {
                "id": "canva-default"
            },
            "profileSelection": {
                "status": "selected",
                "reason": "target_match",
                "effect": "no_effect",
                "selectedProfileId": "canva-default",
                "rejectedProfileId": null,
                "compatibilityIds": ["canva-profile-compatible"]
            },
            "decision": {
                "recommendedAction": "use_selected_profile",
                "manualActionRequired": false,
                "manualSeedingRequired": false,
                "attention": {
                    "required": false,
                    "owner": "none",
                    "severity": "info",
                    "reason": "use_selected_profile"
                },
                "profileReuse": {
                    "recommendedAction": "reuse_existing_browser",
                    "reusableBrowserId": "browser-canva",
                    "compatibleLiveBrowserCount": 1,
                    "activeLeaseSessionIds": [],
                    "duplicatePressure": false
                },
                "serviceRequest": {
                    "available": true,
                    "requiresCdpFree": false,
                    "blockedByManualAction": false,
                    "request": {
                        "action": "tab_new"
                    }
                }
            },
            "browserBuildSelectionSummary": {
                "browserBuild": "chromiumQ",
                "source": "browser_preference_binding",
                "evidenceSource": "service.browserCapabilityRegistry",
                "operatorOverride": false,
                "profileCompatibilityStatus": "compatible",
                "validationEvidenceStatus": "passed",
                "selectedPreferenceBindingId": "canva-stealth-preference",
                "compact": "build=chromiumQ source=browser_preference_binding evidence=service.browserCapabilityRegistry override=no profileCompatibility=compatible validation=passed preferenceBinding=canva-stealth-preference"
            }
        });

        let rendered = format_service_access_plan_text(&data).unwrap();

        assert!(rendered.contains("Access plan: action=use_selected_profile profile=canva-default"));
        assert!(rendered.contains("browser_build=chromiumQ"));
        assert!(rendered
            .contains("profile_selection status=selected reason=target_match effect=no_effect"));
        assert!(rendered.contains("preference_binding=canva-stealth-preference"));
        assert!(rendered.contains("browser_build_summary=build=chromiumQ"));
        assert!(
            rendered.contains("profile_reuse action=reuse_existing_browser browser=browser-canva")
        );
        assert!(rendered.contains(
            "service_request available=yes action=tab_new cdp_free=no blocked_manual=no"
        ));
    }

    #[test]
    fn test_format_service_profiles_text_includes_profile_contract_fields() {
        let data = json!({
            "profiles": [{
                "id": "work",
                "name": "Work",
                "allocation": "per_service",
                "keyring": "basic_password_store",
                "persistent": true,
                "manualLoginPreferred": false,
                "sharedServiceIds": ["JournalDownloader"],
                "targetServiceIds": ["acs"],
                "authenticatedServiceIds": ["acs"],
                "userDataDir": "/tmp/work-profile"
            }],
            "profileAllocations": [{
                "profileId": "work",
                "leaseState": "conflicted",
                "recommendedAction": "release_holder_or_redirect_waiting_jobs",
                "holderSessionIds": ["runtime-session"],
                "waitingJobIds": ["job-1"],
                "conflictSessionIds": ["runtime-session"],
                "serviceNames": ["JournalDownloader"],
                "agentNames": ["codex"],
                "taskNames": ["probeACSwebsite"],
                "browserIds": ["browser-1"],
                "browserSummaries": [{
                    "browserId": "browser-1",
                    "host": "local_headed",
                    "health": "process_exited",
                    "pid": null,
                    "hasCdpEndpoint": false,
                    "activeSessionIds": ["runtime-session"]
                }],
                "tabIds": ["tab-1"]
            }]
        });

        let rendered = format_service_profiles_text(&data).unwrap();

        assert_eq!(
            rendered,
            "Profiles: 1\n  work name=Work allocation=per_service keyring=basic_password_store persistent=yes manual_login=no services=JournalDownloader targets=acs authenticated=acs readiness=none user_data=/tmp/work-profile\nProfile allocations: 1\n  work state=conflicted action=release_holder_or_redirect_waiting_jobs readiness=none holders=runtime-session waiting=job-1 conflicts=runtime-session services=JournalDownloader agents=codex tasks=probeACSwebsite browsers=browser-1 browser_health=browser-1:process_exited:host=local_headed:cdp=no tabs=tab-1"
        );
    }

    #[test]
    fn test_format_service_profile_diagnosis_text_includes_recourse() {
        let data = json!({
            "state": "repairable",
            "profile": {"id": "shared-books"},
            "decision": {
                "dominantBlocker": "chrome_singleton_lock_proven_stale",
                "recourse": "service_profile_repair_plan"
            },
            "findings": [
                {"code": "chrome_singleton_lock_proven_stale"},
                {"code": "runtime_owner_principal_binding_missing"}
            ]
        });

        assert_eq!(
            format_service_profile_diagnosis_text(&data).unwrap(),
            "Profile diagnosis: profile=shared-books state=repairable blocker=chrome_singleton_lock_proven_stale recourse=service_profile_repair_plan findings=chrome_singleton_lock_proven_stale,runtime_owner_principal_binding_missing"
        );
    }

    #[test]
    fn test_format_service_profile_lifecycle_text_names_scope_effects_and_trace() {
        let data = json!({
            "state": "reset_available",
            "requestId": "request-1",
            "jobId": "job-1",
            "plan": {
                "profileId": "qbo",
                "scope": "authentication",
                "preservedData": ["profile_directory", "cookies"],
                "proposedEffects": ["remove_selected_target_authentication_evidence"]
            }
        });

        let rendered =
            format_service_profile_lifecycle_text("service_profile_reset_plan", &data).unwrap();

        assert!(rendered.contains("profile=qbo state=reset_available scope=authentication"));
        assert!(rendered.contains("preserved=profile_directory,cookies"));
        assert!(rendered.contains("effects=remove_selected_target_authentication_evidence"));
        assert!(rendered.contains("request_id=request-1 job_id=job-1"));
    }

    #[test]
    fn test_format_service_profile_seeding_handoff_text_includes_command() {
        let data = json!({
            "profileId": "google-new",
            "targetServiceId": "google",
            "seedingMode": "detached_headed_no_cdp",
            "cdpAttachmentAllowedDuringSeeding": false,
            "preferredKeyring": "basic_password_store",
            "command": "agent-browser --runtime-profile google-new runtime login https://accounts.google.com",
            "operatorSteps": ["Run the command exactly as shown."],
            "operatorIntervention": {
                "state": "needs_manual_seeding",
                "severity": "action_required",
                "desktopPopupPolicy": "optional_policy_controlled",
                "blocksProfileLease": true
            },
            "warnings": ["Do not add --attachable."]
        });

        let rendered = format_service_profile_seeding_handoff_text(&data).unwrap();

        assert!(rendered.contains("profile=google-new target=google"));
        assert!(rendered.contains(
            "Command: agent-browser --runtime-profile google-new runtime login https://accounts.google.com"
        ));
        assert!(
            rendered.contains("Intervention: state=needs_manual_seeding severity=action_required")
        );
        assert!(rendered.contains("desktop_popup=optional_policy_controlled"));
        assert!(rendered.contains("Do not add --attachable."));
    }

    #[test]
    fn test_format_service_sessions_text_includes_trace_context() {
        let data = json!({
            "sessions": [{
                "id": "runtime-session",
                "serviceName": "JournalDownloader",
                "agentName": "codex",
                "taskName": "probeACSwebsite",
                "profileId": "work",
                "profileSelectionReason": "authenticated_target",
                "profileLeaseDisposition": "new_browser",
                "profileLeaseConflictSessionIds": [],
                "lease": "exclusive",
                "lastLeaseObservedAt": "2026-05-16T12:00:00Z",
                "cleanup": "close_browser",
                "browserIds": ["session:runtime-session"]
            }]
        });

        let rendered = format_service_sessions_text(&data).unwrap();

        assert_eq!(
            rendered,
            "Sessions: 1\n  runtime-session service=JournalDownloader agent=codex task=probeACSwebsite profile=work profile_reason=authenticated_target lease_disposition=new_browser lease_conflicts=none lease=exclusive lease_observed=2026-05-16T12:00:00Z cleanup=close_browser browsers=session:runtime-session"
        );
    }

    #[test]
    fn test_format_service_tabs_text_includes_tab_metadata() {
        let data = json!({
            "tabs": [{
                "id": "tab-1",
                "browserId": "browser-1",
                "sessionId": "cdp-session-1",
                "ownerSessionId": "runtime-session",
                "lifecycle": "ready",
                "targetId": "target-1",
                "title": "Example",
                "url": "https://example.com/"
            }]
        });

        let rendered = format_service_tabs_text(&data).unwrap();

        assert_eq!(
            rendered,
            "Tabs: 1\n  tab-1 browser=browser-1 session=cdp-session-1 owner=runtime-session lifecycle=ready target=target-1 title=Example url=https://example.com/"
        );
    }

    #[test]
    fn test_format_service_prune_retained_text_includes_counts_and_next_step() {
        let data = json!({
            "dryRun": true,
            "candidateCounts": {
                "closedTabs": 3,
                "browsers": 2,
                "sessions": 1,
                "orphanedProfiles": 4,
                "displayAllocations": 5,
                "total": 15
            },
            "skippedCounts": {
                "abandonedSessionsMissingAgeTimestamp": 4,
                "abandonedSessionsTooFresh": 5
            },
            "skippedSummary": {
                "abandonedSessionsMissingAgeTimestamp": {
                    "groupCount": 2,
                    "omittedGroupCount": 0,
                    "groups": [
                        {"group": "receipts-live", "count": 3, "examples": ["receipts-live-1"]},
                        {"group": "auracall", "count": 1, "examples": ["auracall-1"]}
                    ]
                },
                "abandonedSessionsTooFresh": {
                    "groupCount": 1,
                    "omittedGroupCount": 0,
                    "groups": [
                        {"group": "canva", "count": 5, "examples": ["canva-1"]}
                    ]
                }
            },
            "removed": {
                "closedTabs": 0,
                "browsers": 0,
                "sessions": 0,
                "orphanedProfiles": 0,
                "displayAllocations": 0
            },
            "before": {
                "profileCount": 20,
                "browserCount": 10,
                "tabCount": 30,
                "displayAllocationCount": 8
            },
            "after": {
                "profileCount": 20,
                "browserCount": 10,
                "tabCount": 30,
                "displayAllocationCount": 8
            },
            "recommendedNextStep": "Review candidates."
        });

        let rendered = format_service_prune_retained_text(&data).unwrap();

        assert!(rendered.contains(
            "Retained service prune dry-run: candidates=15 closed_tabs=3 browsers=2 sessions=1 orphaned_profiles=4 display_allocations=5"
        ));
        assert!(rendered.contains("Before: profiles=20 browsers=10 tabs=30 display_allocations=8"));
        assert!(rendered.contains("Skipped: abandoned_missing_age=4 abandoned_too_fresh=5"));
        assert!(rendered.contains("abandoned_missing_age_groups: receipts-live:3,auracall:1"));
        assert!(rendered.contains("abandoned_too_fresh_groups: canva:5"));
        assert!(rendered.contains(
            "Removed: profiles=0 browsers=0 closed_tabs=0 sessions=0 display_allocations=0"
        ));
        assert!(rendered.contains("After: profiles=20 browsers=10 tabs=30 display_allocations=8"));
        assert!(rendered.contains("Next: Review candidates."));
    }

    #[test]
    fn test_format_service_repair_retained_text_includes_counts_and_next_step() {
        let data = json!({
            "dryRun": true,
            "observedAt": "2026-05-17T12:00:00Z",
            "candidateCounts": {
                "missingLeaseObservedAt": 7,
                "total": 7
            },
            "repairedCounts": {
                "missingLeaseObservedAt": 0,
                "total": 0
            },
            "before": {
                "sessionCount": 140
            },
            "after": {
                "sessionCount": 140
            },
            "recommendedNextStep": "Review candidates."
        });

        let rendered = format_service_repair_retained_text(&data).unwrap();

        assert!(rendered
            .contains("Retained service repair dry-run: candidates=7 missing_lease_observed_at=7"));
        assert!(rendered.contains("Observed at: 2026-05-17T12:00:00Z"));
        assert!(rendered.contains("Repaired: missing_lease_observed_at=0"));
        assert!(rendered.contains("Next: Review candidates."));
    }

    #[test]
    fn test_format_service_monitors_text_includes_monitor_fields() {
        let data = json!({
            "monitors": [{
                "id": "login-freshness",
                "name": "Login freshness",
                "target": {
                    "site_policy": "google"
                },
                "intervalMs": 60000,
                "state": "paused",
                "lastCheckedAt": "2026-05-07T00:00:00Z",
                "lastSucceededAt": "2026-05-07T00:00:00Z",
                "lastFailedAt": null,
                "lastResult": "fresh",
                "consecutiveFailures": 0
            }]
        });

        let rendered = format_service_monitors_text(&data).unwrap();

        assert_eq!(
            rendered,
            "Monitors: 1 of 1\n  login-freshness name=Login freshness state=paused target=site_policy:google interval_ms=60000 last_checked=2026-05-07T00:00:00Z last_succeeded=2026-05-07T00:00:00Z last_failed=never last_result=fresh consecutive_failures=0"
        );
    }

    #[test]
    fn test_format_service_monitors_text_includes_profile_readiness_target() {
        let data = json!({
            "monitors": [{
                "id": "acs-readiness",
                "name": "ACS readiness",
                "target": {
                    "profile_readiness": "acs"
                },
                "intervalMs": 60000,
                "state": "active",
                "lastCheckedAt": null,
                "lastSucceededAt": null,
                "lastFailedAt": null,
                "lastResult": null,
                "consecutiveFailures": 0
            }],
            "matched": 1,
            "total": 1
        });
        let rendered = format_service_monitors_text(&data).unwrap();

        assert!(rendered.contains("target=profile_readiness:acs"));
    }

    #[test]
    fn test_format_service_monitors_run_due_text_includes_summary() {
        let data = json!({
            "checked": 2,
            "succeeded": 1,
            "failed": 1,
            "monitorIds": ["google-login", "github-heartbeat"],
            "results": [
                {
                    "monitorId": "google-login",
                    "checkedAt": "2026-05-07T00:00:00Z",
                    "success": false,
                    "result": "profile_readiness_expired",
                    "target": { "profile_readiness": "google" },
                    "staleProfileIds": ["work-google"]
                },
                {
                    "monitorId": "github-heartbeat",
                    "checkedAt": "2026-05-07T00:00:00Z",
                    "success": true,
                    "result": "http_200",
                    "target": { "url": "https://github.com/" },
                    "staleProfileIds": []
                }
            ]
        });

        let rendered = format_service_monitors_run_due_text(&data).unwrap();

        assert_eq!(
            rendered,
            "Monitor run: checked=2 succeeded=1 failed=1\nMonitor IDs: google-login,github-heartbeat\n  google-login failed result=profile_readiness_expired stale_profiles=work-google\n  github-heartbeat ok result=http_200 stale_profiles=none"
        );
    }

    #[test]
    fn test_format_service_monitor_state_text_includes_monitor() {
        let data = json!({
            "id": "login-freshness",
            "state": "paused",
            "updated": true,
            "monitor": {
                "id": "login-freshness",
                "name": "Login freshness",
                "target": {
                    "site_policy": "google"
                },
                "intervalMs": 60000,
                "state": "paused",
                "lastCheckedAt": null,
                "lastSucceededAt": null,
                "lastFailedAt": "2026-05-07T00:00:00Z",
                "lastResult": "login_stale",
                "consecutiveFailures": 3
            }
        });

        let rendered = format_service_monitor_state_text(&data).unwrap();

        assert!(rendered.contains("Monitor login-freshness: state=paused"));
        assert!(rendered.contains("consecutive_failures=3"));
    }

    #[test]
    fn test_format_service_site_policies_text_includes_policy_fields() {
        let data = json!({
            "sitePolicies": [{
                "id": "google",
                "originPattern": "https://accounts.google.com",
                "browserHost": "local_headed",
                "interactionMode": "human_like_input",
                "challengePolicy": "avoid_first",
                "manualLoginPreferred": true,
                "profileRequired": true
            }],
            "sitePolicySources": [{
                "id": "google",
                "source": "config",
                "overrideable": false,
                "precedence": ["config", "persisted_state", "builtin"]
            }]
        });

        let rendered = format_service_site_policies_text(&data).unwrap();

        assert_eq!(
            rendered,
            "Site policies: 1\n  google origin=https://accounts.google.com source=config overrideable=no host=local_headed build=default cdp_free=no interaction=human_like_input challenge=avoid_first manual_login=yes profile_required=yes"
        );
    }

    #[test]
    fn test_format_service_providers_text_includes_provider_fields() {
        let data = json!({
            "providers": [{
                "id": "manual",
                "kind": "manual_approval",
                "displayName": "Dashboard approval",
                "enabled": true,
                "configRef": "service.providers.manual",
                "capabilities": ["human_approval"]
            }]
        });

        let rendered = format_service_providers_text(&data).unwrap();

        assert_eq!(
            rendered,
            "Providers: 1\n  manual name=Dashboard approval kind=manual_approval enabled=yes config=service.providers.manual capabilities=human_approval"
        );
    }

    #[test]
    fn test_format_service_challenges_text_includes_challenge_fields() {
        let data = json!({
            "challenges": [{
                "id": "challenge-1",
                "kind": "captcha",
                "state": "waiting_for_provider",
                "tabId": "tab-1",
                "providerId": "captcha-api",
                "policyDecision": "provider_allowed",
                "humanApproved": false,
                "result": "pending"
            }]
        });

        let rendered = format_service_challenges_text(&data).unwrap();

        assert_eq!(
            rendered,
            "Challenges: 1\n  challenge-1 kind=captcha state=waiting_for_provider tab=tab-1 provider=captcha-api decision=provider_allowed human_approved=no result=pending"
        );
    }

    #[test]
    fn test_format_service_jobs_text_includes_naming_warnings() {
        let data = json!({
            "jobs": [{
                "id": "job-1",
                "action": "navigate",
                "state": "queued",
                "submittedAt": "2026-04-25T00:00:00Z",
                "controlPlaneMode": "cdp_free",
                "lifecycleOnly": true,
                "hasNamingWarning": true,
                "namingWarnings": ["missing_agent_name"]
            }]
        });

        let rendered = format_service_jobs_text(&data).unwrap();

        assert_eq!(
            rendered,
            "2026-04-25T00:00:00Z queued action=navigate id=job-1 control=cdp_free lifecycleOnly=yes namingWarnings=missing_agent_name"
        );
    }

    #[test]
    fn test_format_service_incidents_text_prefers_summary_groups() {
        let data = json!({
            "summary": {
                "groups": [{
                    "escalation": "os_degraded_possible",
                    "severity": "critical",
                    "state": "active",
                    "count": 2,
                    "latestTimestamp": "2026-05-01T00:00:00Z",
                    "recommendedAction": "Inspect the host OS.",
                    "incidentIds": ["browser-1", "browser-2"],
                    "browserIds": ["browser-1", "browser-2"],
                    "monitorIds": [],
                    "monitorResetCommands": [],
                    "remedyApplyCommand": "agent-browser service remedies apply --escalation os_degraded_possible"
                }]
            },
            "incidents": []
        });

        let rendered = format_service_incidents_text(&data).unwrap();

        assert_eq!(
            rendered,
            "Incident groups: 1\ncritical escalation=os_degraded_possible state=active count=2 latest=2026-05-01T00:00:00Z incidents=browser-1,browser-2 browsers=browser-1,browser-2 monitors=none\n  next=Inspect the host OS.\n  apply=agent-browser service remedies apply --escalation os_degraded_possible"
        );
    }

    #[test]
    fn test_format_service_trace_text_includes_activity_trace_context() {
        let data = json!({
            "counts": {
                "events": 2,
                "jobs": 1,
                "incidents": 1,
                "activity": 1
            },
            "summary": {
                "contextCount": 1,
                "hasTraceContext": true,
                "namingWarningCount": 0,
                "browserCapabilityLaunches": {
                    "count": 1,
                    "appliedCount": 1,
                    "skippedCount": 0,
                    "launches": [{
                        "source": "session",
                        "timestamp": "2026-04-25T00:00:00Z",
                        "serviceName": "JournalDownloader",
                        "agentName": "codex",
                        "taskName": "probeACSwebsite",
                        "browserId": "browser-1",
                        "profileId": "work",
                        "sessionId": "session-1",
                        "applied": true,
                        "reason": "validated_binding_applied",
                        "browserBuild": "chromiumQ",
                        "bindingId": "binding-1",
                        "hostId": "local",
                        "executableId": "stealth-current",
                        "capabilityId": "stealth-cdp",
                        "executablePath": "/opt/chromium-stealthcdp/chrome"
                    }]
                },
                "displayAllocations": {
                    "count": 1,
                    "recordedCount": 1,
                    "unrecordedCount": 0,
                    "privateVirtualDisplayCount": 1,
                    "sharedDisplayCount": 0,
                    "ambientDisplayCount": 0,
                    "allocations": [{
                        "displayIsolation": "private_virtual_display",
                        "label": "private display",
                        "count": 1,
                        "jobIds": ["job-1"]
                    }],
                    "unrecordedJobIds": []
                },
                "contexts": [{
                    "serviceName": "JournalDownloader",
                    "agentName": "codex",
                    "taskName": "probeACSwebsite",
                    "browserId": "browser-1",
                    "profileId": "work",
                    "sessionId": "session-1",
                    "eventCount": 1,
                    "jobCount": 1,
                    "incidentCount": 1,
                    "activityCount": 1,
                    "targetIdentityCount": 2,
                    "targetServiceIds": ["acs", "google"],
                    "controlPlaneModes": ["cdp", "cdp_free"],
                    "displayAllocations": ["private_virtual_display"],
                    "unrecordedDisplayAllocationJobCount": 0,
                    "lifecycleOnlyJobCount": 1,
                    "attention": {
                        "required": true,
                        "owner": "operator",
                        "severity": "warning",
                        "reason": "incidents_present",
                        "message": "Trace context has retained incidents; inspect related incidents and activity before reusing this browser context.",
                        "suggestedActions": [
                            "inspect_incidents",
                            "review_trace_activity",
                            "apply_remedy_if_available"
                        ],
                        "presentation": "client_decides"
                    },
                    "hasNamingWarning": false,
                    "namingWarnings": [],
                    "latestTimestamp": "2026-04-25T00:00:00Z"
                }],
                "profileLeaseWaits": {
                    "count": 1,
                    "activeCount": 0,
                    "completedCount": 1,
                    "waits": [{
                        "jobId": "job-1",
                        "profileId": "work",
                        "outcome": "ready",
                        "startedAt": "2026-04-25T00:00:00Z",
                        "endedAt": "2026-04-25T00:00:03Z",
                        "waitedMs": 3000,
                        "retryAfterMs": 50,
                        "conflictSessionIds": ["active-session"],
                        "serviceName": "JournalDownloader",
                        "agentName": "codex",
                        "taskName": "probeACSwebsite"
                    }]
                }
            },
            "activity": [{
                "id": "activity-1",
                "source": "event",
                "timestamp": "2026-04-25T00:00:00Z",
                "kind": "browser_health_changed",
                "browserId": "browser-1",
                "profileId": "work",
                "sessionId": "session-1",
                "serviceName": "JournalDownloader",
                "agentName": "codex",
                "taskName": "probeACSwebsite",
                "message": "Browser failed"
            }],
            "events": [{
                "id": "event-wait-started",
                "timestamp": "2026-04-25T00:00:00Z",
                "kind": "profile_lease_wait_started",
                "profileId": "work",
                "serviceName": "JournalDownloader",
                "agentName": "codex",
                "taskName": "probeACSwebsite",
                "details": {
                    "jobId": "job-1",
                    "outcome": "started",
                    "conflictSessionIds": ["active-session"],
                    "retryAfterMs": 50
                }
            }, {
                "id": "event-wait-ended",
                "timestamp": "2026-04-25T00:00:03Z",
                "kind": "profile_lease_wait_ended",
                "profileId": "work",
                "serviceName": "JournalDownloader",
                "agentName": "codex",
                "taskName": "probeACSwebsite",
                "details": {
                    "jobId": "job-1",
                    "outcome": "ready",
                    "conflictSessionIds": ["active-session"],
                    "retryAfterMs": 50,
                    "waitedMs": 3000
                }
            }]
        });

        let rendered = format_service_trace_text(&data).unwrap();

        assert_eq!(
            rendered,
            "Trace: events=2 jobs=1 incidents=1 activity=1\nSummary: contexts=1 namingWarnings=0\n  context service=JournalDownloader agent=codex task=probeACSwebsite browser=browser-1 profile=work session=session-1 targets=acs,google control=cdp,cdp_free display=private_virtual_display lifecycleOnlyJobs=1 attention=incidents_present events=1 jobs=1 incidents=1 activity=1\nBrowser capability launches: 1\n  source=session session=session-1 browser=browser-1 profile=work build=chromiumQ applied=true reason=validated_binding_applied binding=binding-1 host=local executable=stealth-current\nDisplay allocations: recorded=1 unrecorded=0\n  display=private_virtual_display count=1 jobs=job-1\nProfile lease waits: 1\n  2026-04-25T00:00:03Z profile_lease_wait job=job-1 profile=work outcome=ready waited_ms=3000 retry_after_ms=50 conflicts=active-session service=JournalDownloader agent=codex task=probeACSwebsite\n2026-04-25T00:00:00Z browser_health_changed source=event id=activity-1 browser=browser-1 profile=work session=session-1 service=JournalDownloader agent=codex task=probeACSwebsite Browser failed"
        );
    }

    #[test]
    fn test_format_service_status_text_handles_empty_profiles_and_sessions() {
        let data = json!({
            "service_state": {
                "profiles": {},
                "sessions": {},
                "browsers": {},
                "tabs": {}
            }
        });

        let rendered = format_service_status_text(&data).unwrap();

        assert!(rendered.contains("Profiles: 0\n  none"));
        assert!(rendered.contains("Sessions: 0\n  none"));
    }
}
