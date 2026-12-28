//! Age and byte limits for diagnostic history. The runtime owner calls this on
//! a separate SQLite connection. A sweep never locks the browser command host,
//! opens a desktop, issues input, or rewrites an operation receipt.
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::path::Path;

use agent_browser_service_model::{RemoteViewTabHandoff, ServiceTimeOrigin};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::browser_session_store::BrowserSessionSqliteStore;

mod active;
mod archive;
#[cfg(test)]
mod tests;

const MAX_BATCH: usize = 128;
const DAY_MS: u64 = 86_400_000;
const POLICY: &str = "diagnostic_retention_policy";
const LAST_BATCH: &str = "diagnostic_retention_last_batch";
const GRACE_ORIGIN: &str = "diagnostic_retention_origin_ms";
const LAST_RECLAMATION: &str = "diagnostic_retention_last_reclamation";
pub(super) const YIELDED_TO_WRITER: &str = "diagnostic_retention_yielded_to_writer";
const LAST_ERROR: &str = "diagnostic_retention_error";

#[derive(Debug, Serialize, Deserialize, Copy, Clone, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policy {
    navigation_days: u32,
    summary_days: u32,
    maximum_bytes: u64,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            navigation_days: 7,
            summary_days: 30,
            maximum_bytes: 64 * 1024 * 1024,
        }
    }
}

fn database_error(error: rusqlite::Error) -> String {
    match error.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
            YIELDED_TO_WRITER.into()
        }
        _ => format!("diagnostic_retention_storage_error:{error}"),
    }
}

fn metadata(db: &Connection, key: &str) -> Result<Option<String>, String> {
    db.query_row(
        "SELECT value FROM runtime_metadata WHERE key=?1",
        [key],
        |r| r.get(0),
    )
    .optional()
    .map_err(database_error)
}
fn put(db: &Connection, key: &str, value: &str) -> Result<(), String> {
    db.execute(
        "INSERT INTO runtime_metadata(key,value) VALUES(?1,?2)
        ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, value],
    )
    .map(|_| ())
    .map_err(database_error)
}
fn read_policy(db: &Connection) -> Result<Policy, String> {
    metadata(db, POLICY)?
        .map(|data| {
            serde_json::from_str(&data).map_err(|_| {
                "diagnostic_retention_stored_policy_invalid: reset the retention policy".to_string()
            })
        })
        .transpose()
        .map(|v| v.unwrap_or_default())
}

fn set_policy(db: &mut Connection, patch: &str) -> Result<(), String> {
    let patch: Value =
        serde_json::from_str(patch).map_err(|_| "provide a JSON retention policy object")?;
    let fields = patch
        .as_object()
        .filter(|v| !v.is_empty())
        .ok_or("provide at least one of navigationDays, summaryDays, maximumBytes")?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(database_error)?;
    let mut next = json!(read_policy(&tx)?);
    for (key, value) in fields {
        if next.get(key).is_none() {
            return Err(format!("unknown diagnostic retention setting: {key}"));
        }
        next[key] = value.clone();
    }
    serde_json::from_value::<Policy>(next.clone())
        .map_err(|_| "retention settings require nonnegative integer days and bytes")?;
    put(&tx, POLICY, &next.to_string())?;
    tx.commit().map_err(database_error)
}

/// Operator-requested accounting includes current receipt payload sizes. The
/// background worker never scans operation payloads to produce diagnostics.
pub(super) fn status(db: &Connection) -> Result<Value, String> {
    let last: Option<Value> = metadata(db, LAST_BATCH)?
        .map(|s| serde_json::from_str(&s).map_err(|_| "diagnostic_retention_receipt_invalid"))
        .transpose()?;
    let last_reclamation: Option<Value> = metadata(db, LAST_RECLAMATION)?
        .map(|s| serde_json::from_str(&s).map_err(|_| "diagnostic_retention_receipt_invalid"))
        .transpose()?;
    let mut result = json!({"schemaVersion":"agent-browser.diagnostic-retention.v1",
        "policy":read_policy(db)?,"lastReclamation":last_reclamation,"lastBatch":last,"lastError":metadata(db,LAST_ERROR)?,
        "migrationGraceOriginMs":metadata(db,GRACE_ORIGIN)?.map(|n|n.parse::<u64>()).transpose()
            .map_err(|_|"diagnostic_retention_grace_origin_invalid")?});
    if result["lastBatch"].is_object() {
        let active_bytes: i64 = db.query_row("SELECT COALESCE(SUM(length(CAST(json AS BLOB))),0) FROM session_records WHERE collection='taskOperations'",[],|r|r.get(0)).map_err(database_error)?;
        let archive_bytes: i64 = if archive::table_exists(db, "task_operation_archive")? {
            db.query_row(
                "SELECT COALESCE(SUM(length(CAST(json AS BLOB))),0) FROM task_operation_archive",
                [],
                |r| r.get(0),
            )
            .map_err(database_error)?
        } else {
            0
        };
        result["lastBatch"]["separateObligations"]["activeOperationBytes"] = json!(active_bytes);
        result["lastBatch"]["separateObligations"]["archivedOperationBytes"] = json!(archive_bytes);
    }
    result["operationReceipts"] = super::browser_task_operation_retention::stats(db)?;
    if let Some(path) = db.path().filter(|path| !path.is_empty()) {
        let file_size = |p: &Path| -> Result<u64, String> {
            match std::fs::metadata(p) {
                Ok(metadata) => Ok(metadata.len()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
                Err(e) => Err(format!("diagnostic_retention_size_unavailable:{e}")),
            }
        };
        let main = file_size(Path::new(path))?;
        let wal = file_size(Path::new(&format!("{path}-wal")))?;
        result["physicalDatabaseBytes"] = json!(main + wal);
        result["mainDatabaseBytes"] = json!(main);
        result["walBytes"] = json!(wal);
    }
    Ok(result)
}

/// Operator readback does not create a runtime. An explicit policy edit updates
/// only the provided fields and is picked up by the existing background owner.
pub(crate) fn command(args: &[String]) -> Result<Value, String> {
    let path = BrowserSessionSqliteStore::default_sqlite_path()?;
    match args {
        [] if !path
            .try_exists()
            .map_err(|_| "diagnostic_retention_database_unavailable")? =>
        {
            Ok(
                json!({"schemaVersion":"agent-browser.diagnostic-retention.v1","policy":Policy::default(),
                "lastBatch":null,"lastReclamation":null,"lastError":null,"migrationGraceOriginMs":null,"physicalDatabaseBytes":0,
                "mainDatabaseBytes":0,"walBytes":0}),
            )
        }
        [] => {
            let mut store = BrowserSessionSqliteStore::open_read_only(&path)?;
            status(store.remote_view_mutation_connection())
        }
        [set, patch] if set == "set" => {
            let mut store = BrowserSessionSqliteStore::default_sqlite()?;
            let db = store.remote_view_mutation_connection();
            set_policy(db, patch)?;
            status(db)
        }
        _ => Err("use runtime history retention [set '<JSON policy fields>']".into()),
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Hash, Ord, PartialOrd, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Navigation,
    NavigationDailySummary,
    SessionSummary,
    TabSummary,
}
impl Kind {
    const ALL: [Self; 4] = [
        Self::Navigation,
        Self::NavigationDailySummary,
        Self::SessionSummary,
        Self::TabSummary,
    ];
    fn field(self) -> &'static str {
        match self {
            Self::Navigation => "navigationHistory",
            Self::NavigationDailySummary => "navigationDailySummaries",
            Self::SessionSummary => "sessionHistory",
            Self::TabSummary => "tabHistory",
        }
    }
    fn time_field(self) -> &'static str {
        match self {
            Self::Navigation => "visitedAtMs",
            Self::NavigationDailySummary => "lastVisitedAtMs",
            Self::SessionSummary => "endedAtMs",
            Self::TabSummary => "closedAtMs",
        }
    }
    fn lifetime(self, policy: Policy) -> u64 {
        u64::from(match self {
            Self::Navigation | Self::NavigationDailySummary => policy.navigation_days,
            Self::SessionSummary | Self::TabSummary => policy.summary_days,
        }) * DAY_MS
    }
}

#[derive(Copy, Clone, Debug, Default, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Usage {
    records: u64,
    logical_bytes: u64,
}
impl Usage {
    fn add(&mut self, other: Self) {
        self.records += other.records;
        self.logical_bytes += other.logical_bytes;
    }
    fn subtract(&mut self, other: Self) {
        self.records -= other.records;
        self.logical_bytes -= other.logical_bytes;
    }
    fn row(bytes: u64) -> Self {
        Self {
            records: 1,
            logical_bytes: bytes,
        }
    }
}

#[derive(Debug, Clone, Copy, Ord, PartialOrd, Eq, PartialEq)]
enum Location {
    Active(Kind, usize),
    Archive(Kind, i64),
}
#[derive(Debug, Clone, Copy, Ord, PartialOrd, Eq, PartialEq)]
struct Candidate {
    // Expired items sort before those eligible only under byte pressure.
    under_age_limit: bool,
    at_ms: u64,
    location: Location,
    bytes: u64,
}
struct Sweep<'a> {
    now: &'a ServiceTimeOrigin,
    grace_ms: u64,
    policy: Policy,
    total: Usage,
    active: BTreeMap<Kind, Usage>,
    archived: BTreeMap<Kind, Usage>,
    protected_handoff: Usage,
    protected_recovery: Usage,
    protected_grace: Usage,
    candidates: BinaryHeap<Candidate>,
    wake: active::Wake,
}
impl<'a> Sweep<'a> {
    fn new(now: &'a ServiceTimeOrigin, grace_ms: u64, policy: Policy) -> Self {
        Self {
            now,
            grace_ms,
            policy,
            total: Usage::default(),
            active: BTreeMap::new(),
            archived: BTreeMap::new(),
            protected_handoff: Usage::default(),
            protected_recovery: Usage::default(),
            protected_grace: Usage::default(),
            candidates: BinaryHeap::with_capacity(MAX_BATCH + 2),
            wake: active::Wake::default(),
        }
    }
    fn whole_class(&mut self, kind: Kind, archived: bool, usage: Usage) {
        self.total.add(usage);
        let map = if archived {
            &mut self.archived
        } else {
            &mut self.active
        };
        map.entry(kind).or_default().add(usage);
    }
    fn under_age_limit(&self, kind: Kind, at: u64) -> bool {
        self.now.earliest_utc_ms < at.saturating_add(kind.lifetime(self.policy))
    }
    fn dated(&self, at: u64) -> bool {
        at > 0 && at <= self.now.latest_utc_ms
    }
    fn consider(&mut self, kind: Kind, location: Location, at: u64, bytes: u64) {
        let effective = if self.dated(at) { at } else { self.grace_ms };
        let due = effective.saturating_add(kind.lifetime(self.policy));
        if due > self.now.earliest_utc_ms {
            self.wake.lower = self.wake.lower.min(due);
        }
        if at > self.now.latest_utc_ms {
            self.wake.upper = self.wake.upper.min(at);
        }
        let candidate = Candidate {
            under_age_limit: self.under_age_limit(kind, effective),
            at_ms: effective,
            location,
            bytes,
        };
        self.candidates.push(candidate);
        if self.candidates.len() > MAX_BATCH + 1 {
            self.candidates.pop();
        }
    }
}

#[derive(Default)]
struct Pins {
    sessions: BTreeSet<String>,
    tabs: BTreeSet<String>,
    fallback_urls: BTreeSet<String>,
    live_tabs: BTreeMap<String, (String, String)>,
    valid_links: Usage,
    expired_links: Usage,
    next_expiry: Option<u64>,
}

fn read_pins(snapshot: &Value, now: &ServiceTimeOrigin) -> Result<Pins, String> {
    let mut pins = Pins::default();
    if let Some(links) = snapshot["handoffs"].as_array() {
        for raw in links {
            let link: RemoteViewTabHandoff = serde_json::from_value(raw["link"].clone())
                .map_err(|_| "diagnostic_retention_handoff_invalid")?;
            let usage = Usage::row(
                raw["bytes"]
                    .as_u64()
                    .ok_or("diagnostic_retention_handoff_size_invalid")?,
            );
            if !link.pins_history_at(now) {
                pins.expired_links.add(usage);
                continue;
            }
            if let Some(expiry) = link
                .expires_at_ms
                .filter(|end| *end > now.earliest_utc_ms && link.retention_time.is_some())
            {
                pins.next_expiry = Some(pins.next_expiry.map_or(expiry, |prior| prior.min(expiry)));
            }
            pins.valid_links.add(usage);
            if raw["hasUrl"] != 1 {
                pins.fallback_urls.insert(link.tab_id.clone());
            }
            pins.sessions.insert(link.session_id);
            pins.tabs.insert(link.tab_id);
        }
    }
    if let Some(tabs) = snapshot["tabs"].as_object() {
        for (id, tab) in tabs {
            if let (Some(session), Some(browser)) =
                (tab["sessionId"].as_str(), tab["browserId"].as_str())
            {
                pins.live_tabs
                    .insert(id.clone(), (session.into(), browser.into()));
            }
        }
    }
    Ok(pins)
}

fn required_navigation(records: &[Value], pins: &Pins) -> (BTreeSet<usize>, BTreeSet<usize>) {
    let mut recovery = BTreeMap::new();
    let mut handoff = BTreeMap::new();
    for (index, r) in records.iter().enumerate() {
        let Some(id) = r["tabId"].as_str() else {
            continue;
        };
        let version = (r["visitedAtMs"].as_u64().unwrap_or(0), index);
        if pins.fallback_urls.contains(id) {
            let best = handoff.entry(id).or_insert(version);
            *best = (*best).max(version);
        }
        if pins.live_tabs.get(id).is_some_and(|(session, browser)| {
            r["sessionId"].as_str() == Some(session.as_str())
                && r["browserId"].as_str() == Some(browser.as_str())
        }) {
            let best = recovery.entry(id).or_insert(version);
            *best = (*best).max(version);
        }
    }
    (
        recovery.values().map(|(_, i)| *i).collect(),
        handoff.values().map(|(_, i)| *i).collect(),
    )
}

/// Read and choose candidates while WAL writers remain free. SQLite refuses a
/// stale read transaction's promotion to writer, so a concurrent renewal,
/// selection, policy edit or publication always wins without replay or waiting.
#[cfg(test)]
fn run_batch(db: &mut Connection, now: &ServiceTimeOrigin) -> Result<bool, String> {
    run_batch_cached(db, now, &mut None)
}

fn run_batch_cached(
    db: &mut Connection,
    now: &ServiceTimeOrigin,
    cache: &mut Option<active::Active>,
) -> Result<bool, String> {
    now.validate().map_err(str::to_owned)?;
    if archive::prepare(db, now)? {
        return Ok(true);
    }
    // Finish first-time trigger installation before opening the read snapshot.
    active::revision(db)?;
    let tx = db.transaction().map_err(database_error)?;
    let policy = read_policy(&tx)?;
    let grace_ms = metadata(&tx, GRACE_ORIGIN)?
        .ok_or("diagnostic_retention_grace_origin_missing")?
        .parse::<u64>()
        .map_err(|_| "diagnostic_retention_grace_origin_invalid")?;
    let revision = active::revision(&tx)?;
    if cache
        .as_ref()
        .is_none_or(|previous| !previous.matches(&revision, now))
    {
        *cache = Some(active::Active::load(&tx, revision, now)?);
    }
    let active = cache.as_mut().expect("classified active history");
    if active
        .idle
        .is_some_and(|(last, wake)| last == policy && wake.before(now))
    {
        if metadata(&tx, LAST_ERROR)?.is_some() {
            tx.execute("DELETE FROM runtime_metadata WHERE key=?1", [LAST_ERROR])
                .map_err(database_error)?;
            tx.commit().map_err(database_error)?;
        }
        return Ok(false);
    }
    let mut sweep = Sweep::new(now, grace_ms, policy);
    active.scan(&mut sweep);
    archive::scan(&tx, &mut sweep, &active.pins)?;
    let pins = &active.pins;

    let mut removed_age = Usage::default();
    let mut removed_budget = Usage::default();
    let mut active_removals = Vec::new();
    let mut archive_removals = Vec::new();
    let mut pending = false;
    for row in std::mem::take(&mut sweep.candidates).into_sorted_vec() {
        if row.under_age_limit && sweep.total.logical_bytes <= policy.maximum_bytes {
            break;
        }
        if removed_age.records + removed_budget.records >= MAX_BATCH as u64 {
            pending = true;
            break;
        }
        let usage = Usage::row(row.bytes);
        sweep.total.subtract(usage);
        if row.under_age_limit {
            removed_budget.add(usage)
        } else {
            removed_age.add(usage)
        }
        match row.location {
            Location::Active(kind, _) => {
                active_removals.push(row);
                sweep
                    .active
                    .get_mut(&kind)
                    .expect("counted active class")
                    .subtract(usage);
            }
            Location::Archive(kind, sequence) => {
                archive_removals.push(sequence);
                sweep
                    .archived
                    .get_mut(&kind)
                    .expect("counted archived class")
                    .subtract(usage);
            }
        }
    }
    let protected_bytes = sweep.protected_handoff.logical_bytes
        + sweep.protected_recovery.logical_bytes
        + sweep.protected_grace.logical_bytes;
    let receipt = json!({"evaluatedAtMs":now.earliest_utc_ms,"policy":policy,"remaining":sweep.total,
        "active":sweep.active,"archived":sweep.archived,"removedByAge":removed_age,"removedForBudget":removed_budget,
        "protected":{"handoffTarget":sweep.protected_handoff,"liveTabRecovery":sweep.protected_recovery,"undatedGrace":sweep.protected_grace},
        "separateObligations":{"retainedHandoffs":pins.valid_links,"expiredHandoffs":pins.expired_links},
        "overBudgetBytes":sweep.total.logical_bytes.saturating_sub(policy.maximum_bytes),
        "protectedOverBudgetBytes":protected_bytes.saturating_sub(policy.maximum_bytes),"moreEligible":pending});
    active.delete_rows(&tx, &active_removals)?;
    for id in archive_removals {
        tx.execute(
            "DELETE FROM terminal_history_archive WHERE sequence=?1",
            [id],
        )
        .map_err(database_error)?;
    }
    put(&tx, LAST_BATCH, &receipt.to_string())?;
    if removed_age.records + removed_budget.records > 0 {
        put(
            &tx,
            LAST_RECLAMATION,
            &json!({"evaluatedAtMs":now.earliest_utc_ms,
            "removedByAge":removed_age,"removedForBudget":removed_budget})
            .to_string(),
        )?;
    }
    tx.execute("DELETE FROM runtime_metadata WHERE key=?1", [LAST_ERROR])
        .map_err(database_error)?;
    let next_revision = active::revision(&tx)?;
    tx.commit().map_err(database_error)?;
    active.remove(&active_removals);
    active.revision = next_revision;
    active.idle = (!pending).then_some((policy, sweep.wake));
    Ok(pending)
}

/// Run outside every request/foreground session lock. Existing stores only:
/// starting a daemon with no managed workspace creates no retention database.
#[cfg(test)]
pub(crate) fn owner_pass() -> Result<bool, String> {
    owner_pass_with_cache(&mut None)
}
fn owner_pass_with_cache(cache: &mut Option<active::Active>) -> Result<bool, String> {
    let Some(mut store) = BrowserSessionSqliteStore::open_existing_for_maintenance()? else {
        return Ok(false);
    };
    let mut diagnostic_backlog = false;
    let result: Result<bool, String> = (|| {
        let retention = crate::connection::stable_time::authority_now()
            .and_then(|observation| observation.service_origin())
            .and_then(|now| {
                let db = store.remote_view_mutation_connection();
                let diagnostics = run_batch_cached(db, &now, cache);
                let receipts =
                    super::browser_task_operation_retention::cleanup_expired_receipts(db, &now);
                diagnostic_backlog = diagnostics?;
                receipts
            });
        // Original dispatch evidence can be examined without measuring its age.
        let investigations = store.investigate_task_operations(32);
        retention?;
        investigations?;
        Ok(diagnostic_backlog)
    })();
    if let Err(error) = &result {
        if error != YIELDED_TO_WRITER {
            // Keep only the bounded stage code, never provider paths or payloads.
            let code = error
                .split(':')
                .next()
                .unwrap_or("diagnostic_retention_failed");
            let _ = put(
                store.remote_view_mutation_connection(),
                LAST_ERROR,
                &code.chars().take(96).collect::<String>(),
            );
        }
        // A separate receipt or investigation failure cannot undo the
        // committed diagnostic batch or postpone its already-known backlog.
        if diagnostic_backlog {
            return Ok(true);
        }
    }
    result
}

/// One independent timer per runtime owner. A busy SQLite writer always wins;
/// the next pass recomputes eligibility from a new snapshot. Cleanup backlog
/// runs one bounded batch per second instead of monopolizing the worker pool.
pub(super) fn spawn_worker() -> tokio::task::JoinHandle<()> {
    tokio::spawn(async {
        let mut delay = std::time::Duration::from_secs(60);
        let mut cache = None;
        loop {
            tokio::time::sleep(delay).await;
            let mut owned = cache.take();
            let pass = tokio::task::spawn_blocking(move || {
                let result = owner_pass_with_cache(&mut owned);
                (result, owned)
            })
            .await;
            delay = match pass.map(|(result, next)| {
                cache = next;
                result
            }) {
                Ok(Ok(true)) => std::time::Duration::from_secs(1),
                Ok(Err(error)) if error == YIELDED_TO_WRITER => std::time::Duration::from_secs(5),
                _ => std::time::Duration::from_secs(60),
            };
        }
    })
}
