//! Measurements for one synchronous maintenance pass on its blocking worker.
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, time::Instant};

struct Stage {
    name: &'static str,
    started: Instant,
    read_bytes: Option<u64>,
    operations: BTreeMap<&'static str, Operation>,
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Operation {
    calls: u64,
    elapsed_micros: u128,
    #[serde(skip_serializing_if = "Option::is_none")]
    thread_read_bytes: Option<u64>,
}

#[cfg(target_os = "linux")]
fn worker_read_bytes() -> Option<u64> {
    let io = std::fs::read_to_string("/proc/thread-self/io").ok()?;
    io.lines()
        .find_map(|line| line.strip_prefix("rchar: ")?.parse().ok())
}
#[cfg(not(target_os = "linux"))]
fn worker_read_bytes() -> Option<u64> {
    None
}

impl Stage {
    fn start(name: &'static str) -> Self {
        Self {
            name,
            started: Instant::now(),
            read_bytes: worker_read_bytes(),
            operations: BTreeMap::new(),
        }
    }
    fn finish(self) -> Value {
        let mut row = json!({"stage":self.name,"elapsedMs":self.started.elapsed().as_millis()});
        if let Some(bytes) = self
            .read_bytes
            .zip(worker_read_bytes())
            .and_then(|(a, b)| b.checked_sub(a))
        {
            row["threadReadBytes"] = json!(bytes);
        }
        if !self.operations.is_empty() {
            row["operations"] = json!(self.operations);
        }
        row
    }
}

thread_local! {
    static PASS: RefCell<Option<(Stage, Vec<Value>)>> = const { RefCell::new(None) };
}

/// Only the periodic worker records stages. Manual operations share the same
/// maintenance methods and skip sampling outside a receipt.
pub(super) fn record<T>(run: impl FnOnce() -> T) -> (T, Vec<Value>) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            PASS.take();
        }
    }
    PASS.set(Some((Stage::start("loadOwner"), Vec::new())));
    let _reset = Reset;
    let result = run();
    let (last, mut rows) = PASS.take().expect("maintenance pass started");
    rows.push(last.finish());
    (result, rows)
}

pub(in crate::native) fn stage(name: &'static str) {
    PASS.with_borrow_mut(|pass| {
        if let Some((current, rows)) = pass {
            let previous = std::mem::replace(current, Stage::start(name));
            rows.push(previous.finish());
        }
    });
}

/// Aggregate selected synchronous calls within their existing stage. Outside
/// periodic maintenance the wrapped operation runs without any measurement.
pub(in crate::native) fn measure<T>(name: &'static str, run: impl FnOnce() -> T) -> T {
    if !PASS.with_borrow(Option::is_some) {
        return run();
    }
    let before = worker_read_bytes();
    let started = Instant::now();
    let result = run();
    let elapsed = started.elapsed().as_micros();
    let bytes = before
        .zip(worker_read_bytes())
        .and_then(|(a, b)| b.checked_sub(a));
    PASS.with_borrow_mut(|pass| {
        if let Some((stage, _)) = pass {
            let operation = stage.operations.entry(name).or_default();
            operation.calls += 1;
            operation.elapsed_micros += elapsed;
            if let Some(bytes) = bytes {
                *operation.thread_read_bytes.get_or_insert(0) += bytes;
            }
        }
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_measurements_preserve_stage_and_error() {
        let (result, rows) = record(|| {
            stage("browserMaintenance");
            measure("read", || ());
            measure("read", || Err::<(), _>("unavailable"))
        });
        assert_eq!(result, Err("unavailable"));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1]["operations"]["read"]["calls"], 2);
        assert!(rows[0].get("operations").is_none());
    }
}
