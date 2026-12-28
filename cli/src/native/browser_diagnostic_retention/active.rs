//! The canonical document remains the reader/writer contract. Classify its
//! active history once per publication; subsequent batches keep only compact
//! dates, byte counts and positions, never a second copy of URLs or payloads.
use super::*;

pub(super) const REVISION: &str = "diagnostic_retention_revision";

pub(super) fn revision(db: &Connection) -> Result<String, String> {
    // Older stores invalidate the entire history on every activity timestamp.
    // Replace that trigger atomically before the first cached read.
    if let Some(id) = db
        .query_row(
            "SELECT value FROM runtime_metadata WHERE key=?1 AND EXISTS(
                SELECT 1 FROM sqlite_schema WHERE name='diagnostic_pin_update' AND type='trigger')",
            [REVISION],
            |row| row.get(0),
        )
        .optional()
        .map_err(database_error)?
    {
        return Ok(id);
    }
    // History lives in state_documents; tabs and links pin it from their rows.
    // Invalidation adds a fixed-size change token, with no foreground JSON walk.
    let install = db.unchecked_transaction().map_err(database_error)?;
    install.execute_batch("CREATE TRIGGER IF NOT EXISTS diagnostic_doc_insert AFTER INSERT ON state_documents WHEN NEW.kind='browser_session_state'
            BEGIN UPDATE runtime_metadata SET value=lower(hex(randomblob(16))) WHERE key='diagnostic_retention_revision'; END;
        CREATE TRIGGER IF NOT EXISTS diagnostic_doc_update AFTER UPDATE ON state_documents WHEN NEW.kind='browser_session_state'
            BEGIN UPDATE runtime_metadata SET value=lower(hex(randomblob(16))) WHERE key='diagnostic_retention_revision'; END;
        CREATE TRIGGER IF NOT EXISTS diagnostic_doc_delete AFTER DELETE ON state_documents WHEN OLD.kind='browser_session_state'
            BEGIN UPDATE runtime_metadata SET value=lower(hex(randomblob(16))) WHERE key='diagnostic_retention_revision'; END;
        CREATE TRIGGER IF NOT EXISTS diagnostic_record_insert AFTER INSERT ON session_records WHEN NEW.collection IN('tabs','remoteViewTabHandoffs')
            BEGIN UPDATE runtime_metadata SET value=lower(hex(randomblob(16))) WHERE key='diagnostic_retention_revision'; END;
        DROP TRIGGER IF EXISTS diagnostic_record_update;
        CREATE TRIGGER IF NOT EXISTS diagnostic_pin_update AFTER UPDATE ON session_records
        WHEN OLD.collection='remoteViewTabHandoffs' OR NEW.collection='remoteViewTabHandoffs'
          OR ((OLD.collection='tabs' OR NEW.collection='tabs') AND (
              OLD.collection<>NEW.collection OR OLD.key<>NEW.key
              OR json_extract(OLD.json,'$.sessionId') IS NOT json_extract(NEW.json,'$.sessionId')
              OR json_extract(OLD.json,'$.browserId') IS NOT json_extract(NEW.json,'$.browserId')))
            BEGIN UPDATE runtime_metadata SET value=lower(hex(randomblob(16))) WHERE key='diagnostic_retention_revision'; END;
        CREATE TRIGGER IF NOT EXISTS diagnostic_record_delete AFTER DELETE ON session_records WHEN OLD.collection IN('tabs','remoteViewTabHandoffs')
            BEGIN UPDATE runtime_metadata SET value=lower(hex(randomblob(16))) WHERE key='diagnostic_retention_revision'; END;
        CREATE TRIGGER IF NOT EXISTS diagnostic_change_insert AFTER INSERT ON terminal_history_archive
            BEGIN UPDATE runtime_metadata SET value=lower(hex(randomblob(16))) WHERE key='diagnostic_retention_revision'; END;
        CREATE TRIGGER IF NOT EXISTS diagnostic_change_delete AFTER DELETE ON terminal_history_archive
            BEGIN UPDATE runtime_metadata SET value=lower(hex(randomblob(16))) WHERE key='diagnostic_retention_revision'; END;
        CREATE TRIGGER IF NOT EXISTS diagnostic_change_update AFTER UPDATE ON terminal_history_archive
            BEGIN UPDATE runtime_metadata SET value=lower(hex(randomblob(16))) WHERE key='diagnostic_retention_revision'; END;
        INSERT OR IGNORE INTO runtime_metadata VALUES('diagnostic_retention_revision',lower(hex(randomblob(16))));").map_err(database_error)?;
    install.commit().map_err(database_error)?;
    metadata(db, REVISION)?.ok_or_else(|| "diagnostic_retention_revision_missing".into())
}

type Entry = (u64, usize, u64);

#[derive(Default)]
struct ActiveClass {
    total: Usage,
    dated: BTreeSet<Entry>,
    undated: BTreeSet<Entry>,
    undated_usage: Usage,
    // Fenwick tree of deletions. Recover the current JSON array position from
    // an original ordinal in O(log n), regardless of the order of expiry.
    deleted: Vec<usize>,
}

impl ActiveClass {
    fn current(&self, index: usize) -> usize {
        let mut removed = 0;
        let mut i = index;
        while i > 0 {
            removed += self.deleted[i];
            i &= i - 1;
        }
        index - removed
    }
    fn remove(&mut self, index: usize, at: u64, usage: Usage) {
        if !self.dated.remove(&(at, index, usage.logical_bytes)) {
            assert!(self.undated.remove(&(0, index, usage.logical_bytes)));
            self.undated_usage.subtract(usage);
        }
        self.total.subtract(usage);
        let mut i = index + 1;
        while i < self.deleted.len() {
            self.deleted[i] += 1;
            i += i & i.wrapping_neg();
        }
    }
}

pub(super) struct Active {
    pub(super) revision: String,
    pub(super) pins: Pins,
    pub(super) idle: Option<(Policy, Wake)>,
    classes: BTreeMap<Kind, ActiveClass>,
    protected_links: Usage,
    protected_live: Usage,
    validity: Wake,
    earliest: u64,
    latest: u64,
}

#[derive(Clone, Copy)]
pub(super) struct Wake {
    pub(super) lower: u64,
    pub(super) upper: u64,
}
impl Default for Wake {
    fn default() -> Self {
        Self {
            lower: u64::MAX,
            upper: u64::MAX,
        }
    }
}
impl Wake {
    pub(super) fn before(self, now: &ServiceTimeOrigin) -> bool {
        now.earliest_utc_ms < self.lower && now.latest_utc_ms < self.upper
    }
}

impl Active {
    pub(super) fn load(
        db: &Connection,
        revision: String,
        now: &ServiceTimeOrigin,
    ) -> Result<Self, String> {
        let raw: String=db.query_row("SELECT json_object(
            'navigationHistory',json_extract(json,'$.navigationHistory'),
            'navigationDailySummaries',json_extract(json,'$.navigationDailySummaries'),
            'sessionHistory',json_extract(json,'$.sessionHistory'),'tabHistory',json_extract(json,'$.tabHistory'),
            'handoffs',(SELECT json_group_object(key,json(json)) FROM session_records WHERE collection='remoteViewTabHandoffs'),
            'tabs',(SELECT json_group_object(key,json(json)) FROM session_records WHERE collection='tabs'))
            FROM state_documents WHERE kind='browser_session_state'",[],|r|r.get(0)).map_err(database_error)?;
        let snapshot: Value =
            serde_json::from_str(&raw).map_err(|_| "diagnostic_retention_history_invalid")?;
        let pins = read_pins(&snapshot, now)?;
        let mut cache = Self {
            revision,
            validity: Wake {
                lower: pins.next_expiry.unwrap_or(u64::MAX),
                ..Wake::default()
            },
            pins,
            idle: None,
            classes: BTreeMap::new(),
            protected_links: Usage::default(),
            protected_live: Usage::default(),
            earliest: now.earliest_utc_ms,
            latest: now.latest_utc_ms,
        };
        for kind in Kind::ALL {
            let Some(rows) = snapshot[kind.field()].as_array() else {
                continue;
            };
            let mut class = ActiveClass {
                deleted: vec![0; rows.len() + 1],
                ..Default::default()
            };
            let (live, links) = if kind == Kind::Navigation {
                required_navigation(rows, &cache.pins)
            } else {
                Default::default()
            };
            for (index, row) in rows.iter().enumerate() {
                let id = row["id"].as_str().unwrap_or("");
                let at = row[kind.time_field()].as_u64().unwrap_or(0);
                let bytes = row.to_string().len() as u64;
                let usage = Usage::row(bytes);
                class.total.add(usage);
                if links.contains(&index)
                    || (kind == Kind::SessionSummary && cache.pins.sessions.contains(id))
                    || (kind == Kind::TabSummary && cache.pins.tabs.contains(id))
                {
                    cache.protected_links.add(usage);
                } else if live.contains(&index) {
                    cache.protected_live.add(usage);
                } else if at == 0 || at > now.latest_utc_ms {
                    if at > 0 {
                        cache.validity.upper = cache.validity.upper.min(at);
                    }
                    class.undated.insert((0, index, bytes));
                    class.undated_usage.add(usage);
                } else {
                    class.dated.insert((at, index, bytes));
                }
            }
            cache.classes.insert(kind, class);
        }
        Ok(cache)
    }
    pub(super) fn matches(&self, revision: &str, now: &ServiceTimeOrigin) -> bool {
        self.revision == revision
            && self.validity.before(now)
            && now.earliest_utc_ms >= self.earliest
            && now.latest_utc_ms >= self.latest
    }
    pub(super) fn scan(&self, sweep: &mut Sweep<'_>) {
        sweep.protected_handoff.add(self.protected_links);
        sweep.protected_recovery.add(self.protected_live);
        for (&kind, class) in &self.classes {
            sweep.whole_class(kind, false, class.total);
            for &(at, index, bytes) in class.dated.iter().take(MAX_BATCH + 1) {
                sweep.consider(kind, Location::Active(kind, index), at, bytes);
            }
            if class.undated_usage.records == 0 {
                continue;
            }
            if sweep.under_age_limit(kind, sweep.grace_ms) {
                sweep.protected_grace.add(class.undated_usage);
                sweep.wake.lower = sweep
                    .wake
                    .lower
                    .min(sweep.grace_ms.saturating_add(kind.lifetime(sweep.policy)));
            } else {
                for &(at, index, bytes) in class.undated.iter().take(MAX_BATCH + 1) {
                    sweep.consider(kind, Location::Active(kind, index), at, bytes);
                }
            }
        }
    }

    pub(super) fn remove(&mut self, rows: &[Candidate]) {
        for r in rows {
            if let Location::Active(kind, index) = r.location {
                self.classes
                    .get_mut(&kind)
                    .unwrap()
                    .remove(index, r.at_ms, Usage::row(r.bytes));
            }
        }
    }

    pub(super) fn delete_rows(&self, tx: &Connection, rows: &[Candidate]) -> Result<(), String> {
        let mut positions: Vec<(Kind, usize)> = rows
            .iter()
            .filter_map(|r| match r.location {
                Location::Active(kind, index) => Some((kind, self.classes[&kind].current(index))),
                _ => None,
            })
            .collect();
        // json_remove processes paths left to right. Descending positions keep
        // all other paths valid within this bounded write, including duplicates.
        positions.sort_unstable_by(|a, b| b.cmp(a));
        for chunk in positions.chunks(64) {
            let args = vec!["?"; chunk.len()].join(",");
            let paths = chunk
                .iter()
                .map(|(kind, index)| format!("$.{}[{index}]", kind.field()));
            tx.execute(&format!("UPDATE state_documents SET json=json_remove(json,{args}) WHERE kind='browser_session_state'"),rusqlite::params_from_iter(paths)).map_err(database_error)?;
        }
        Ok(())
    }
}
