//! Measurements for one synchronous maintenance pass on its blocking worker.
use serde_json::{json, Value};
use std::{cell::RefCell, time::Instant};

struct Stage {
    name: &'static str,
    started: Instant,
    read_bytes: Option<u64>,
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
