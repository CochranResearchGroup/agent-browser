//! Optional, authenticated callback evidence. The opaque IDs carry no authority.
use crate::connection::stable_time::Stamp;
use std::sync::{Arc, Mutex};

const HEADER: &str = "x-remote-view-takeover-diagnostics";

#[derive(Clone, Copy, Default)]
pub(super) enum Outcome {
    Accepted,
    #[default]
    Rejected,
    Unknown,
}

#[derive(Default)]
struct Progress {
    outcome: Outcome,
    elapsed_ms: Option<u64>,
}

#[derive(Clone)]
pub(super) struct Trace {
    correlation: String,
    progress: Arc<Mutex<Progress>>,
}

impl Trace {
    pub(super) fn from_headers(headers: &[(String, String)]) -> Option<Self> {
        let mut values = headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(HEADER))
            .map(|(_, value)| value);
        let correlation = values.next()?;
        let (reference, attempt) = correlation.split_once('.')?;
        let valid = |id: &str| {
            id.len() == 32
                && id
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        };
        (values.next().is_none() && valid(reference) && valid(attempt)).then(|| Self {
            correlation: correlation.clone(),
            progress: Arc::default(),
        })
    }

    pub(super) fn claim_started(&self) {
        self.set_outcome(Outcome::Unknown);
    }

    pub(super) fn claim_result(&self, result: &Result<(), String>) {
        let outcome = match result {
            Ok(()) => Outcome::Accepted,
            Err(reason)
                if matches!(
                    reason.as_str(),
                    "browser_handoff_takeover_request_invalid"
                        | "browser_handoff_takeover_request_stale"
                        | "browser_handoff_target_changed"
                        | "browser_handoff_control_already_held"
                        | "browser_control_epoch_exhausted"
                ) =>
            {
                Outcome::Rejected
            }
            // The transaction can fail after rename during directory sync.
            Err(_) => Outcome::Unknown,
        };
        self.set_outcome(outcome);
    }

    fn set_outcome(&self, outcome: Outcome) {
        if let Ok(mut progress) = self.progress.lock() {
            progress.outcome = outcome;
        }
    }

    /// The two existing finite-link validation observations bracket only the
    /// intervening callback work. No guest clock or extra timing RPC is used.
    pub(super) fn validated_interval(&self, start: &Stamp, end: &Stamp) {
        if let Ok(mut progress) = self.progress.lock() {
            progress.elapsed_ms = qualified_interval(start, end);
        }
    }

    pub(super) fn response_header(&self) -> String {
        let Ok(progress) = self.progress.lock() else {
            return String::new();
        };
        let outcome = match progress.outcome {
            Outcome::Accepted => "accepted",
            Outcome::Rejected => "rejected",
            Outcome::Unknown => "unknown",
        };
        let elapsed = progress
            .elapsed_ms
            .map_or_else(String::new, |ms| format!(".{ms}"));
        format!("{HEADER}: {}.{outcome}{elapsed}\r\n", self.correlation)
    }
}

fn qualified_interval(start: &Stamp, end: &Stamp) -> Option<u64> {
    start.validate().ok()?;
    end.validate().ok()?;
    if start.epoch != end.epoch || start.frequency_hz != end.frequency_hz {
        return None;
    }
    let elapsed_ticks = end.counter.checked_sub(start.counter)?;
    let elapsed_ms = u128::from(elapsed_ticks) * 1000 / u128::from(start.frequency_hz);
    u64::try_from(elapsed_ms).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_interval_requires_continuous_non_regressing_service_samples() {
        let start = crate::connection::stable_time::fixture_stamp(25);
        let end = crate::connection::stable_time::fixture_stamp(42);
        assert_eq!(qualified_interval(&start, &end), Some(17));
        assert_eq!(qualified_interval(&end, &start), None);
        let mut changed = end;
        changed.frequency_hz *= 2;
        assert_eq!(qualified_interval(&start, &changed), None);
    }
}
