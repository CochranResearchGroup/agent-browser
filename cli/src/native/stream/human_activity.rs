//! Report a person's validated work in a tab to that tab's browser owner.
//!
//! Input arrives far more often than a tab's inactivity window needs renewing.
//! One reporter per exact target writes at the start of work, then at most once
//! per interval. Work that arrives in between is covered by a write at the end
//! of the interval, so the final input always gets a full quiet window.
use agent_browser_service_model::{BrowserSessionState, RemoteViewTabHandoffTarget};
use std::collections::{hash_map::Entry, HashMap};
use std::future::Future;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

const LONGEST_INTERVAL_MS: u64 = 30_000;
const SHORTEST_INTERVAL_MS: u64 = 1_000;
const OWNER_REPLY_LIMIT: Duration = Duration::from_secs(20);

pub(super) struct Work {
    owner: String,
    handoff: String,
    digest: String,
    interval: Duration,
}

impl Work {
    pub(super) fn new(
        handoff: &str,
        digest: String,
        state: &BrowserSessionState,
        target: &RemoteViewTabHandoffTarget,
    ) -> Self {
        let tab_window = state
            .tab_lifetimes
            .get(&target.tab.id)
            .and_then(|lifetime| lifetime.inactivity_ms);
        let task_window = target
            .session
            .expires_at_ms
            .saturating_sub(target.session.last_activity_at_ms);
        Self {
            owner: target.session.name.clone(),
            handoff: handoff.to_owned(),
            digest,
            interval: report_interval(tab_window.unwrap_or(u64::MAX).min(task_window)),
        }
    }

    pub(super) fn record(self) {
        let command = serde_json::json!({"action":"service_remote_view_handoff_resolve",
            "handoffId":self.handoff,"handoffOperation":"record_human_activity",
            "expectedTargetDigest":self.digest})
        .to_string();
        let owner = self.owner;
        coalesce(
            format!("{}:{}", self.handoff, self.digest),
            self.interval,
            move || {
                let (owner, command) = (owner.clone(), command.clone());
                async move {
                    let reply = tokio::time::timeout(
                        OWNER_REPLY_LIMIT,
                        super::http::relay_command_to_daemon(&owner, &command),
                    )
                    .await;
                    let recorded = matches!(&reply, Ok(Ok(reply))
                        if serde_json::from_str::<serde_json::Value>(reply)
                            .is_ok_and(|reply| reply["success"] == true));
                    if !recorded {
                        eprintln!("Human tab activity was not recorded; later input will retry");
                    }
                }
            },
        );
    }
}

/// Report several times within the shortest window that could close the tab.
fn report_interval(window_ms: u64) -> Duration {
    Duration::from_millis((window_ms / 4).clamp(SHORTEST_INTERVAL_MS, LONGEST_INTERVAL_MS))
}

/// Start one reporter for `key`, or tell the running one that more work arrived.
fn coalesce<F, Fut>(key: String, interval: Duration, report: F)
where
    F: Fn() -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send,
{
    static MORE_WORK: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(Mutex::default);
    let reporters = || MORE_WORK.lock().unwrap_or_else(PoisonError::into_inner);
    match reporters().entry(key.clone()) {
        Entry::Occupied(mut running) => {
            running.insert(true);
            return;
        }
        Entry::Vacant(idle) => {
            idle.insert(false);
        }
    }
    tokio::spawn(async move {
        loop {
            report().await;
            tokio::time::sleep(interval).await;
            let mut reporters = reporters();
            match reporters.get_mut(&key) {
                Some(more) if *more => *more = false,
                _ => {
                    reporters.remove(&key);
                    return;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[tokio::test]
    async fn a_burst_of_work_reports_first_and_last_then_goes_quiet() {
        let reports = Arc::new(AtomicUsize::new(0));
        let work = || {
            let reports = reports.clone();
            coalesce("burst".into(), Duration::from_millis(50), move || {
                reports.fetch_add(1, Ordering::SeqCst);
                std::future::ready(())
            });
        };
        let settled_at = |count| {
            let reports = reports.clone();
            async move {
                tokio::time::timeout(Duration::from_secs(30), async {
                    while reports.load(Ordering::SeqCst) < count {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect("work must be reported");
                tokio::time::sleep(Duration::from_millis(500)).await;
                assert_eq!(reports.load(Ordering::SeqCst), count);
            }
        };
        // Nothing yields during the burst, so it all lands in one interval.
        for _ in 0..50 {
            work();
        }
        settled_at(2).await;
        work();
        settled_at(3).await;
    }

    #[test]
    fn reports_fit_inside_the_shortest_window() {
        assert_eq!(report_interval(20_000), Duration::from_secs(5));
        assert_eq!(report_interval(86_400_000), Duration::from_secs(30));
        assert_eq!(report_interval(0), Duration::from_secs(1));
    }
}
