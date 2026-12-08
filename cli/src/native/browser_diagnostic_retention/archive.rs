//! Incrementally index legacy archive rows. Once indexed, a sweep gets totals
//! from counters and reads only the oldest candidates instead of sorting an
//! ever-growing archive at each cleanup interval.
use super::*;

const BACKFILL: &str = "diagnostic_retention_archive_backfill";
const INDEX_READY: &str = "diagnostic_retention_archive_v1";

pub(super) fn table_exists(db: &Connection, name: &str) -> Result<bool, String> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |r| r.get(0),
    )
    .map_err(database_error)
}

pub(super) fn prepare(db: &mut Connection, now: &ServiceTimeOrigin) -> Result<bool, String> {
    if metadata(db, INDEX_READY)?.is_none() {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        // Another owner can finish setup between the unlocked check and our lock.
        if metadata(&tx, INDEX_READY)?.is_none() {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS terminal_history_archive (
                    sequence INTEGER PRIMARY KEY, kind TEXT NOT NULL,digest TEXT NOT NULL,
                    json TEXT NOT NULL,UNIQUE(kind,digest));
                 CREATE TABLE diagnostic_archive_rows (
                    sequence INTEGER PRIMARY KEY, kind TEXT NOT NULL, record_id TEXT NOT NULL,
                    recorded_ms INTEGER NOT NULL, logical_bytes INTEGER NOT NULL);
                 CREATE INDEX diagnostic_archive_by_age ON diagnostic_archive_rows(kind,recorded_ms,sequence);
                 CREATE INDEX diagnostic_archive_by_id ON diagnostic_archive_rows(kind,record_id);
                 CREATE TABLE diagnostic_archive_totals(kind TEXT PRIMARY KEY, records INTEGER NOT NULL, bytes INTEGER NOT NULL);
                 CREATE VIEW diagnostic_archive_source AS
                    SELECT sequence,kind,COALESCE(json_extract(json,'$.id'),'') AS record_id,
                      CASE WHEN kind='sessionHistory' THEN
                        CASE WHEN json_type(json,'$.endedAtMs')='integer' AND typeof(json_extract(json,'$.endedAtMs'))='integer' THEN max(json_extract(json,'$.endedAtMs'),0) ELSE 0 END
                      ELSE CASE WHEN json_type(json,'$.closedAtMs')='integer' AND typeof(json_extract(json,'$.closedAtMs'))='integer' THEN max(json_extract(json,'$.closedAtMs'),0) ELSE 0 END END AS recorded_ms,
                      length(CAST(json AS BLOB)) AS logical_bytes
                    FROM terminal_history_archive WHERE kind IN ('sessionHistory','tabHistory');
                 CREATE TRIGGER diagnostic_archive_insert AFTER INSERT ON terminal_history_archive BEGIN
                    INSERT INTO diagnostic_archive_rows SELECT * FROM diagnostic_archive_source WHERE sequence=NEW.sequence;
                 END;
                 CREATE TRIGGER diagnostic_archive_delete AFTER DELETE ON terminal_history_archive BEGIN
                    DELETE FROM diagnostic_archive_rows WHERE sequence=OLD.sequence;
                    INSERT INTO runtime_metadata(key,value) VALUES('terminal_history_archive_last_deleted',CAST(OLD.sequence AS TEXT))
                    ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE CAST(value AS INTEGER)<OLD.sequence;
                 END;
                 CREATE TRIGGER diagnostic_archive_update AFTER UPDATE ON terminal_history_archive BEGIN
                    DELETE FROM diagnostic_archive_rows WHERE sequence=OLD.sequence;
                    INSERT INTO diagnostic_archive_rows SELECT * FROM diagnostic_archive_source WHERE sequence=NEW.sequence;
                 END;
                 CREATE TRIGGER diagnostic_archive_total_insert AFTER INSERT ON diagnostic_archive_rows BEGIN
                    INSERT INTO diagnostic_archive_totals VALUES(NEW.kind,1,NEW.logical_bytes)
                    ON CONFLICT(kind) DO UPDATE SET records=records+1, bytes=bytes+NEW.logical_bytes;
                 END;
                 CREATE TRIGGER diagnostic_archive_total_delete AFTER DELETE ON diagnostic_archive_rows BEGIN
                    UPDATE diagnostic_archive_totals SET records=records-1, bytes=bytes-OLD.logical_bytes WHERE kind=OLD.kind;
                 END;"
            ).map_err(database_error)?;
            let high: i64 = tx
                .query_row(
                    "SELECT COALESCE(MAX(sequence),0) FROM terminal_history_archive",
                    [],
                    |r| r.get(0),
                )
                .map_err(database_error)?;
            if high > 0 {
                put(&tx, BACKFILL, &json!([0, high]).to_string())?;
            }
            tx.execute(
                "INSERT OR IGNORE INTO runtime_metadata VALUES (?1,?2)",
                params![GRACE_ORIGIN, now.latest_utc_ms.to_string()],
            )
            .map_err(database_error)?;
            put(&tx, INDEX_READY, "1")?;
        }
        tx.commit().map_err(database_error)?;
    }
    let tx = db.transaction().map_err(database_error)?;
    let Some(pending) = metadata(&tx, BACKFILL)? else {
        return Ok(false);
    };
    let [after, high]: [i64; 2] = serde_json::from_str(&pending)
        .map_err(|_| "diagnostic_retention_archive_cursor_invalid")?;
    let last: Option<i64> = tx
        .query_row(
            "SELECT MAX(sequence) FROM (
        SELECT sequence FROM terminal_history_archive WHERE sequence>?1 AND sequence<=?2
        ORDER BY sequence LIMIT ?3)",
            params![after, high, MAX_BATCH as i64],
            |r| r.get(0),
        )
        .map_err(database_error)?;
    if let Some(last) = last {
        tx.execute(
            "INSERT OR IGNORE INTO diagnostic_archive_rows SELECT * FROM diagnostic_archive_source
                    WHERE sequence>?1 AND sequence<=?2",
            params![after, last],
        )
        .map_err(database_error)?;
        if last < high {
            put(&tx, BACKFILL, &json!([last, high]).to_string())?;
            tx.commit().map_err(database_error)?;
            return Ok(true);
        }
    }
    tx.execute("DELETE FROM runtime_metadata WHERE key=?1", [BACKFILL])
        .map_err(database_error)?;
    tx.commit().map_err(database_error)?;
    Ok(false)
}

fn sum_usage(row: &rusqlite::Row<'_>) -> rusqlite::Result<Usage> {
    Ok(Usage {
        records: row.get::<_, i64>(0)? as u64,
        logical_bytes: row.get::<_, i64>(1)? as u64,
    })
}

pub(super) fn scan(db: &Connection, sweep: &mut Sweep<'_>, pins: &Pins) -> Result<(), String> {
    db.execute_batch("CREATE TEMP TABLE IF NOT EXISTS diagnostic_pins (kind TEXT,id TEXT,PRIMARY KEY(kind,id)) WITHOUT ROWID;
                       DELETE FROM temp.diagnostic_pins;").map_err(database_error)?;
    {
        let mut insert = db
            .prepare("INSERT INTO temp.diagnostic_pins VALUES(?1,?2)")
            .map_err(database_error)?;
        for (kind, ids) in [
            (Kind::SessionSummary, &pins.sessions),
            (Kind::TabSummary, &pins.tabs),
        ] {
            for id in ids {
                insert
                    .execute(params![kind.field(), id])
                    .map_err(database_error)?;
            }
        }
    }
    for kind in [Kind::SessionSummary, Kind::TabSummary] {
        let totals = db
            .query_row(
                "SELECT records,bytes FROM diagnostic_archive_totals WHERE kind=?1",
                [kind.field()],
                sum_usage,
            )
            .optional()
            .map_err(database_error)?
            .unwrap_or_default();
        sweep.whole_class(kind, true, totals);
        if totals.records == 0 {
            continue;
        }
        let pinned=db.query_row(
            "SELECT COUNT(*),COALESCE(SUM(a.logical_bytes),0)
             FROM temp.diagnostic_pins p CROSS JOIN diagnostic_archive_rows a INDEXED BY diagnostic_archive_by_id
             WHERE p.kind=?1 AND a.kind=p.kind AND a.record_id=p.id",
            [kind.field()],sum_usage).map_err(database_error)?;
        sweep.protected_handoff.add(pinned);

        // Each kind has one lifetime, so its oldest MAX_BATCH+1 eligible rows
        // suffice to select a global bounded batch across active and archive.
        const BASE:&str="FROM diagnostic_archive_rows a WHERE kind=?1 AND
            NOT EXISTS(SELECT 1 FROM temp.diagnostic_pins p WHERE p.kind=a.kind AND p.id=a.record_id)";
        let latest_sql_ms = i64::try_from(sweep.now.latest_utc_ms).unwrap_or(i64::MAX);
        let grace_active = sweep.under_age_limit(kind, sweep.grace_ms);
        for date_range in [
            "recorded_ms>0 AND recorded_ms<=?2",
            "recorded_ms=0 AND recorded_ms<=?2",
            "recorded_ms>?2",
        ] {
            if date_range != "recorded_ms>0 AND recorded_ms<=?2" && grace_active {
                let uncategorized=db.query_row(&format!("SELECT COUNT(*),COALESCE(SUM(logical_bytes),0) {BASE} AND {date_range}"),
                    params![kind.field(),latest_sql_ms],sum_usage).map_err(database_error)?;
                sweep.protected_grace.add(uncategorized);
                if uncategorized.records > 0 {
                    sweep.wake.lower = sweep
                        .wake
                        .lower
                        .min(sweep.grace_ms.saturating_add(kind.lifetime(sweep.policy)));
                    if date_range == "recorded_ms>?2" {
                        let next: i64 = db
                            .query_row(
                                &format!("SELECT MIN(recorded_ms) {BASE} AND {date_range}"),
                                params![kind.field(), latest_sql_ms],
                                |r| r.get(0),
                            )
                            .map_err(database_error)?;
                        sweep.wake.upper = sweep.wake.upper.min(next as u64);
                    }
                }
                continue;
            }
            let sql = format!(
                "SELECT sequence,recorded_ms,logical_bytes {BASE} AND {date_range}
                     ORDER BY recorded_ms,sequence LIMIT ?3"
            );
            let mut statement = db.prepare(&sql).map_err(database_error)?;
            let rows = statement
                .query_map(
                    params![kind.field(), latest_sql_ms, (MAX_BATCH + 1) as i64],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)? as u64,
                            r.get::<_, i64>(2)? as u64,
                        ))
                    },
                )
                .map_err(database_error)?;
            for row in rows {
                let (sequence, at, bytes) = row.map_err(database_error)?;
                sweep.consider(kind, Location::Archive(kind, sequence), at, bytes);
            }
        }
    }
    Ok(())
}
