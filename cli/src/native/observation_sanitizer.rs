use agent_browser_cdp::{
    client::CdpClient,
    types::{EvaluateParams, EvaluateResult},
};
use agent_browser_sanitizer::{Sanitizer, FAILED};
use serde::Deserialize;
use serde_json::Value;
use std::{future::Future, path::PathBuf, sync::Arc, time::Duration};
use tokio::{sync::Mutex, time::timeout};

static DOM_CAPTURE: Mutex<()> = Mutex::const_new(());

pub(super) fn enabled() -> bool {
    std::env::var_os("AGENT_BROWSER_SANITIZER").is_some_and(|value| value == "1")
}

pub(super) fn load_if_enabled() -> Result<Option<Arc<Sanitizer>>, String> {
    enabled().then(load).transpose()
}

pub(super) fn load() -> Result<Arc<Sanitizer>, String> {
    let directory = std::env::var_os("AGENT_BROWSER_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".agent-browser")))
        .ok_or(FAILED)?;
    Sanitizer::load(&directory).map_err(str::to_owned)
}

pub(crate) fn sanitize_json(value: Value) -> Result<Value, String> {
    match load_if_enabled()? {
        Some(sanitizer) => sanitizer.sanitize_json(value).map_err(str::to_owned),
        None => Ok(value),
    }
}

#[derive(Deserialize)]
struct DomObservation {
    ok: bool,
    expected: Vec<String>,
    originals: Vec<String>,
    text: String,
}

impl DomObservation {
    fn parse(value: Value) -> Result<Self, String> {
        let observation: Self = serde_json::from_value(value).map_err(|_| FAILED)?;
        if !observation.ok {
            return Err(FAILED.into());
        }
        Ok(observation)
    }
}

async fn evaluate(
    client: &CdpClient,
    session: Option<&str>,
    expression: String,
) -> Result<Value, String> {
    let result: EvaluateResult = client
        .send_command_typed(
            "Runtime.evaluate",
            &EvaluateParams {
                expression,
                return_by_value: Some(true),
                await_promise: Some(false),
            },
            session,
        )
        .await?;
    if result.exception_details.is_some() {
        return Err(FAILED.into());
    }
    result.result.value.ok_or_else(|| FAILED.into())
}

async fn verify_image(
    sanitizer: &Sanitizer,
    encoded: &str,
    observation: &DomObservation,
) -> Result<(), String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| agent_browser_sanitizer::INCONCLUSIVE)?;
    sanitizer
        .verify_with_originals(
            &bytes,
            &observation.text,
            &observation.expected,
            &observation.originals,
        )
        .await
        .map_err(str::to_owned)
}

/// Apply the same gate to CDP exports that return bytes without saving a file.
pub(crate) async fn capture_cdp(
    client: &CdpClient,
    session: Option<&str>,
    capture: impl Future<Output = Result<String, String>>,
) -> Result<String, String> {
    capture_with_dom(|expression| evaluate(client, session, expression), capture).await
}

pub(super) async fn capture_with_dom<F>(
    evaluate: impl Fn(String) -> F,
    capture: impl Future<Output = Result<String, String>>,
) -> Result<String, String>
where
    F: Future<Output = Result<Value, String>>,
{
    let Some(sanitizer) = load_if_enabled()? else {
        return capture.await;
    };
    let key = format!("__agent_browser_redact_{}", uuid::Uuid::new_v4().simple());
    let capture_lock = DOM_CAPTURE.lock().await;
    let observation = match evaluate(sanitizer.sanitize_dom(&key)).await {
        Ok(observed) => DomObservation::parse(observed),
        Err(error) if super::action_runtime::runtime::is_stale_page_session_error(&error) => {
            Err("No session with given id".into())
        }
        Err(_) => Err(FAILED.into()),
    };
    let observation = match observation {
        Ok(observation) => observation,
        Err(error) => {
            let _ = evaluate(Sanitizer::restore_dom(&key)).await;
            return Err(error);
        }
    };
    if let Err(error) = sanitizer.verify_text(&observation.text, &observation.expected) {
        let _ = evaluate(Sanitizer::restore_dom(&key)).await;
        return Err(error.into());
    }
    let captured = timeout(Duration::from_secs(20), capture).await;
    let restored = evaluate(Sanitizer::restore_dom(&key)).await;
    drop(capture_lock);
    let encoded = captured.map_err(|_| agent_browser_sanitizer::INCONCLUSIVE)??;
    if restored.ok() != Some(Value::Bool(true)) {
        return Err(FAILED.into());
    }
    verify_image(&sanitizer, &encoded, &observation).await?;
    Ok(encoded)
}
