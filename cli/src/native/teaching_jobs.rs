//! Interpretation continues on the dashboard backend after the recording tab closes.
//! One locked worker per draft, with all user-visible transitions committed to SQLite.
use super::teaching_capture::{open, store_path};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[path = "teaching_job_media.rs"]
mod media;
#[path = "teaching_revisions.rs"]
pub(crate) mod revisions;

pub(super) fn initialize(db: &Connection) -> Result<(), String> {
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if version >= 3 {
        return Ok(());
    }
    // Upgrade attachments predating the queue once. Table creation, pending
    // jobs and the marker survive or roll back together on a process restart.
    if version == 0 {
        db.execute_batch(
        "BEGIN IMMEDIATE;
         CREATE TABLE IF NOT EXISTS teaching_jobs(
           draft TEXT PRIMARY KEY REFERENCES teaching_captures(id),
           status TEXT NOT NULL DEFAULT 'processing', guide TEXT, question TEXT,
           answers TEXT NOT NULL DEFAULT '[]', failure TEXT);
         CREATE INDEX IF NOT EXISTS teaching_captures_actor ON teaching_captures(actor,id);
         CREATE INDEX IF NOT EXISTS teaching_jobs_status ON teaching_jobs(status);
         CREATE TRIGGER IF NOT EXISTS enqueue_teaching_interpretation
           AFTER UPDATE OF media ON teaching_captures WHEN OLD.media IS NULL AND NEW.media IS NOT NULL
           BEGIN INSERT OR IGNORE INTO teaching_jobs(draft) VALUES(NEW.id); END;
         INSERT OR IGNORE INTO teaching_jobs(draft) SELECT id FROM teaching_captures WHERE media IS NOT NULL;
         PRAGMA user_version=1;
         COMMIT;"
    ).map_err(|e|e.to_string())?;
    }
    if version < 2 {
        db.execute_batch("BEGIN IMMEDIATE;
        CREATE TABLE IF NOT EXISTS teaching_revisions(root TEXT NOT NULL,revision INTEGER NOT NULL,guide TEXT NOT NULL,actor TEXT NOT NULL,PRIMARY KEY(root,revision));
        CREATE TABLE IF NOT EXISTS teaching_conflicts(draft TEXT PRIMARY KEY,base_revision INTEGER NOT NULL);
        PRAGMA user_version=2;
        COMMIT;").map_err(|e|e.to_string())?;
    }
    db.execute_batch("BEGIN IMMEDIATE;
        CREATE INDEX IF NOT EXISTS teaching_capture_history ON teaching_captures(actor);
        CREATE INDEX IF NOT EXISTS teaching_ready_revision ON teaching_jobs(
            json_extract(guide,'$.guideId'),CAST(json_extract(guide,'$.revision') AS INTEGER) DESC,draft DESC
        ) WHERE status='ready';
        PRAGMA user_version=3;
        COMMIT;").map_err(|e|e.to_string())
}

fn parse(s: &str) -> Result<Value, String> {
    serde_json::from_str(s).map_err(|e| e.to_string())
}

/// Published procedure content only. Private capture, question history, and grants stay local.
pub(crate) fn ready_guides() -> Result<Vec<Value>, String> {
    let path = store_path()?;
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    let initialized: bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='teaching_jobs')",[],|r|r.get(0)).map_err(|e|e.to_string())?;
    if !initialized {
        return Ok(Vec::new());
    }
    published(&db)
}

fn published(db: &Connection) -> Result<Vec<Value>, String> {
    let mut q = db
        .prepare("SELECT guide FROM (SELECT guide,draft,row_number() OVER(PARTITION BY json_extract(guide,'$.guideId') ORDER BY CAST(json_extract(guide,'$.revision') AS INTEGER) DESC) AS rank FROM teaching_jobs WHERE status='ready') WHERE rank=1 ORDER BY draft")
        .map_err(|e| e.to_string())?;
    let rows = q
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.map(|s| parse(&s.map_err(|e| e.to_string())?))
        .collect()
}

pub(super) fn operation(input: &Value, actor: &str) -> Result<Value, String> {
    let path = store_path()?;
    let mut db = open(&path)?;
    if input["operation"] == "answer_capture" && input["question"] == revisions::SITE_QUESTION {
        return revisions::supply_site(&mut db, input, actor);
    }
    if matches!(
        input["operation"].as_str(),
        Some("inspect_taught" | "correct_taught" | "recover_taught" | "resolve_taught")
    ) {
        return revisions::manage(&mut db, input, actor);
    }
    if input["operation"] == "list_capture_jobs" {
        return list_page(&db, actor, input);
    }
    update(&db, input, actor)?;
    start(
        path,
        input["draftId"].as_str().unwrap_or_default().to_owned(),
    );
    Ok(json!({"status":"processing"}))
}

#[cfg(test)]
fn list(db: &Connection, actor: &str) -> Result<Value, String> {
    list_page(db, actor, &Value::Null)
}

fn list_page(db: &Connection, actor: &str, input: &Value) -> Result<Value, String> {
    const PAGE_SIZE: usize = 50;
    let (source, selection, bound) = if let Some(value) = input.get("draftIds") {
        let ids = value.as_array().ok_or("Select the drafts to refresh")?;
        if ids.len() > PAGE_SIZE
            || ids
                .iter()
                .any(|id| id.as_str().is_none_or(|s| s.len() > 256))
        {
            return Err("Select up to 50 drafts to refresh".into());
        }
        let unique: std::collections::HashSet<_> = ids.iter().filter_map(Value::as_str).collect();
        if unique.len() != ids.len() {
            return Err("Select each teaching draft once".into());
        }
        ("json_each(?2) requested CROSS JOIN teaching_captures c INDEXED BY teaching_captures_actor", "c.id=requested.value", rusqlite::types::Value::Text(value.to_string()))
    } else {
        let before = match input.get("before") {
            Some(value) => value
                .as_i64()
                .filter(|id| *id > 0)
                .ok_or("Invalid teaching history position")?,
            None => i64::MAX,
        };
        (
            "teaching_captures c INDEXED BY teaching_capture_history",
            "c.rowid < ?2",
            rusqlite::types::Value::Integer(before),
        )
    };
    let query = format!("SELECT j.draft,j.status,json_extract(c.target,'$.site'),json_extract(j.guide,'$.name'),
           json_extract(j.guide,'$.guideId'),j.question,j.failure,
           EXISTS(SELECT 1 FROM teaching_conflicts WHERE draft=j.draft),c.rowid
        FROM {source} CROSS JOIN teaching_jobs j ON j.draft=c.id
        WHERE c.actor=?1 AND {selection} AND (j.status!='ready' OR j.draft=(
           SELECT v.draft FROM teaching_jobs v INDEXED BY teaching_ready_revision CROSS JOIN teaching_captures owner ON owner.id=v.draft
           WHERE v.status='ready' AND owner.actor=c.actor AND json_extract(v.guide,'$.guideId')=json_extract(j.guide,'$.guideId')
           ORDER BY CAST(json_extract(v.guide,'$.revision') AS INTEGER) DESC,v.draft DESC LIMIT 1))
        ORDER BY c.rowid DESC LIMIT ?3");
    let mut q = db.prepare(&query).map_err(|e| e.to_string())?;
    let rows = q.query_map(params![actor,bound,(PAGE_SIZE + 1) as i64], |r| {
        let text = |i| r.get::<_, Option<String>>(i);
        Ok((r.get::<_,i64>(8)?,json!({"draftId":text(0)?,"status":text(1)?,"site":text(2)?,
            "name":text(3)?,"guideId":text(4)?,"question":text(5)?,"failure":text(6)?,"conflict":r.get::<_,bool>(7)?})))
    }).map_err(|e|e.to_string())?;
    let mut jobs = Vec::new();
    let mut last = None;
    let mut next = None;
    for row in rows {
        let (cursor, job) = row.map_err(|e| e.to_string())?;
        if jobs.len() == PAGE_SIZE {
            next = last;
            break;
        }
        jobs.push(job);
        last = Some(cursor);
    }
    Ok(json!({"jobs":jobs,"nextCursor":next}))
}

fn update(db: &Connection, input: &Value, actor: &str) -> Result<(), String> {
    let id = input["draftId"].as_str().ok_or("Select a teaching job")?;
    let count=if input["operation"]=="retry_capture" {
        db.execute("UPDATE teaching_jobs SET status='processing',failure=NULL WHERE draft=? AND status='failed' AND draft IN(SELECT id FROM teaching_captures WHERE actor=?)",params![id,actor])
    } else {
        let answer=input["answer"].as_str().map(str::trim).filter(|s|!s.is_empty()&&s.len()<=4000).ok_or("Enter a short answer")?;
        let question=input["question"].as_str().ok_or("Select the current question")?;
        db.execute("UPDATE teaching_jobs SET status='processing',answers=json_insert(answers,'$[#]',json_object('question',question,'answer',?)),question=NULL WHERE draft=? AND status='needs_answer' AND question=? AND NOT EXISTS(SELECT 1 FROM teaching_conflicts WHERE teaching_conflicts.draft=teaching_jobs.draft) AND draft IN(SELECT id FROM teaching_captures WHERE actor=?)",params![answer,id,question,actor])
    }.map_err(|e|e.to_string())?;
    if count != 1 {
        return Err("The teaching job changed. Reopen it to see its current status.".into());
    }
    Ok(())
}

/// A successful Stop acknowledges durable bytes. Model work can take minutes
/// and runs independently after this acknowledgment.
pub(super) async fn retain_and_start(
    path: &Path,
    id: &str,
    recording: &Value,
    grant: &str,
) -> Result<(), String> {
    let dir = path.with_file_name(id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if let Err(error) = media::sources(&dir, recording, Some(grant)).await {
        open(path)?.execute("UPDATE teaching_jobs SET status='failed',failure=? WHERE draft=? AND status='processing'",params![error,id]).map_err(|e|e.to_string())?;
        return Err(error);
    }
    open(path)?
        .execute(
            "UPDATE teaching_captures SET read_grant=NULL WHERE id=? AND read_grant=?",
            params![id, grant],
        )
        .map_err(|e| e.to_string())?;
    start(path.to_owned(), id.to_owned());
    Ok(())
}

pub(super) fn start(path: PathBuf, id: String) {
    schedule(path, Some(id));
}

pub(super) fn wake(path: PathBuf) {
    schedule(path, None);
}

fn schedule(path: PathBuf, first: Option<String>) {
    use std::collections::HashMap;
    use std::sync::{Arc, LazyLock, Mutex, Weak};
    use tokio::sync::Notify;

    type Workers = Mutex<HashMap<PathBuf, Weak<Notify>>>;
    static WORKERS: LazyLock<Workers> = LazyLock::new(Mutex::default);
    let mut workers = WORKERS.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(worker) = workers.get(&path).and_then(Weak::upgrade) {
        worker.notify_one();
        return;
    }
    workers.retain(|_, worker| worker.strong_count() > 0);
    let signal = Arc::new(Notify::new());
    workers.insert(path.clone(), Arc::downgrade(&signal));
    tokio::spawn(async move {
        if let Some(id) = first {
            run_and_record_failure(&path, &id).await;
        }
        loop {
            if let Err(error) = drain(&path).await {
                eprintln!("Could not resume teaching jobs: {error}");
            }
            // A wake during a drain retains one permit. SQLite holds all the work.
            signal.notified().await;
        }
    });
}

async fn drain(path: &Path) -> Result<(), String> {
    let db = open(path)?;
    let mut cursor = 0_i64;
    loop {
        let next: Option<(i64, String)> = db
            .query_row(
                "SELECT rowid,draft FROM teaching_jobs WHERE status='processing' AND rowid>? ORDER BY rowid LIMIT 1",
                [cursor],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let Some((rowid, id)) = next else {
            return Ok(());
        };
        cursor = rowid;
        run_and_record_failure(path, &id).await;
    }
}

async fn run_and_record_failure(path: &Path, id: &str) {
    if let Err(error) = run(path, id).await {
        let message = format!(
            "Could not resume interpretation. Check the service state directory and retry. {error}"
        );
        if let Err(error) = open(path).and_then(|db| {
            db.execute("UPDATE teaching_jobs SET status='failed',failure=? WHERE draft=? AND status='processing'",params![message,id]).map_err(|e|e.to_string())
        }) {
            eprintln!("Could not save teaching job status: {error}");
        }
    }
}

async fn run(path: &Path, id: &str) -> Result<(), String> {
    uuid::Uuid::parse_str(id).map_err(|_| "Invalid stored draft ID")?;
    let dir = path.with_file_name(id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("worker.lock"))
        .map_err(|e| e.to_string())?;
    let _owner = tokio::task::spawn_blocking(move || {
        lock.lock().map_err(|e| e.to_string())?;
        Ok::<_, String>(lock)
    })
    .await
    .map_err(|e| e.to_string())??;
    let row=open(path)?.query_row("SELECT target,media,read_grant,guide,answers FROM teaching_captures JOIN teaching_jobs ON id=draft WHERE draft=? AND status='processing'",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,String>(4)?))).optional().map_err(|e|e.to_string())?;
    let Some((target, recording, grant, prior, answers)) = row else {
        return Ok(());
    };
    let mut target = parse(&target)?;
    if let Some(root) = target["priorGuideId"].as_str() {
        let db = open(path)?;
        target["workingProcedure"] =
            revisions::current(&db, root, &revisions::actor_for(&db, id)?)?;
    }
    let result = media::interpret(
        &dir,
        &target,
        &parse(&recording)?,
        grant.as_deref(),
        prior.as_deref(),
        &parse(&answers)?,
    )
    .await;
    let mut db = open(path)?;
    match result.and_then(|value| {
        let conflict = (value["materialConflict"].as_bool() == Some(true))
            .then(|| value["conflictPaths"].clone());
        procedure(&target, &value).map(|(guide, question)| (guide, question, conflict))
    }) {
        Ok((guide, question, conflict)) => revisions::complete(
            &mut db,
            id,
            &target,
            &guide,
            question.as_deref(),
            conflict.as_ref(),
        )?,
        Err(error) => {
            db.execute(
                "UPDATE teaching_jobs SET status='failed',failure=? WHERE draft=?",
                params![error, id],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn procedure(target: &Value, result: &Value) -> Result<(Value, Option<String>), String> {
    let failure = "The interpretation was incomplete. Retry to use the saved recording.";
    let field = |v: &Value, k: &str| {
        v[k].as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 8000)
            .map(str::to_owned)
            .ok_or_else(|| failure.to_string())
    };
    let name = field(result, "name")?;
    let goal = field(result, "goal")?;
    let steps = result["steps"]
        .as_array()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or(failure)?
        .iter()
        .map(|s| {
            Ok(json!({"action":field(s,"action")?,"expectedResult":field(s,"expectedResult")?}))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let question = if result["question"].is_null() {
        None
    } else {
        Some(field(result, "question")?)
    };
    let origin = target["site"]
        .as_str()
        .or(result["site"].as_str())
        .and_then(revisions::site_origin);
    let question = question.or_else(|| {
        origin
            .is_none()
            .then(|| revisions::SITE_QUESTION.to_string())
    });
    let guide = json!({"guideId":format!("taught-{}",target["draftId"].as_str().ok_or(failure)?),"name":name,"goal":goal,"allowedOrigins":origin.into_iter().collect::<Vec<_>>(),"steps":steps,"revision":1});
    Ok((guide, question))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn teaching_jobs_bound_restart_and_new_submissions_and_drain_all() {
        use std::time::Duration;
        let root = std::env::temp_dir().join(format!("teaching-drain-{}", uuid::Uuid::new_v4()));
        let path = root.join("drafts.sqlite3");
        let db = open(&path).unwrap();
        let mut ids = Vec::new();
        let mut held = Vec::new();
        for index in 0..9 {
            let id = uuid::Uuid::new_v4().to_string();
            let dir = root.join(&id);
            std::fs::create_dir(&dir).unwrap();
            let lock = std::fs::File::create(dir.join("media.lock")).unwrap();
            lock.lock().unwrap();
            held.push(lock);
            db.execute(
                "INSERT INTO teaching_captures(id,actor,target) VALUES(?,'owner','{}')",
                [&id],
            )
            .unwrap();
            db.execute("UPDATE teaching_captures SET media='{}' WHERE id=?", [&id])
                .unwrap();
            if index == 5 {
                wake(path.clone());
                tokio::time::timeout(Duration::from_secs(5), async {
                    while !root.join(&ids[0]).join("worker.lock").exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
            } else if index > 5 {
                start(path.clone(), id.clone());
            }
            ids.push(id);
        }
        // Hold the first interpretation at the real media boundary so every
        // competing startup and normal submission has time to request a worker.
        tokio::time::sleep(Duration::from_millis(150)).await;
        let acquired = ids
            .iter()
            .filter(|id| root.join(id).join("worker.lock").exists())
            .count();
        drop(held);
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let pending: i64 = db
                    .query_row(
                        "SELECT COUNT(*) FROM teaching_jobs WHERE status='processing'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                if pending == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let failed: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM teaching_jobs WHERE status='failed'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            failed, 9,
            "each synthetic recording was processed exactly to its missing-media result"
        );
        assert_eq!(
            acquired, 1,
            "new and recovered jobs must share one interpretation worker"
        );
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn teaching_progress_reads_only_requested_drafts_and_pages_history() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let db = open(&dir.join("drafts.sqlite3")).unwrap();
        for n in 0..53 {
            let actor = if n == 51 { "other" } else { "owner" };
            db.execute(
                "INSERT INTO teaching_captures(id,actor,target) VALUES(?,?,'{}')",
                params![n.to_string(), actor],
            )
            .unwrap();
            db.execute(
                "UPDATE teaching_captures SET media='{}' WHERE id=?",
                [n.to_string()],
            )
            .unwrap();
        }
        let first = list_page(&db, "owner", &json!({})).unwrap();
        assert_eq!(first["jobs"].as_array().unwrap().len(), 50);
        let second = list_page(&db, "owner", &json!({"before":first["nextCursor"]})).unwrap();
        assert_eq!(second["jobs"].as_array().unwrap().len(), 2);
        assert!(second["nextCursor"].is_null());
        let exact = list_page(&db, "owner", &json!({"draftIds":["0","51","missing"]})).unwrap();
        assert_eq!(exact["jobs"].as_array().unwrap().len(), 1);
        assert_eq!(exact["jobs"][0]["draftId"], "0");
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn teaching_jobs_keep_prior_work_private_until_the_answer_is_resolved() {
        let dir = std::env::temp_dir().join(format!("teaching-job-{}", uuid::Uuid::new_v4()));
        let path = dir.join("drafts.sqlite3");
        let id = uuid::Uuid::new_v4().to_string();
        let target = json!({"draftId":id,"site":"https://example.test"});
        let db = open(&path).unwrap();
        db.execute(
            "INSERT INTO teaching_captures(id,actor,target) VALUES(?,?,?)",
            params![id, "operator", target.to_string()],
        )
        .unwrap();
        assert!(list(&db, "operator").unwrap()["jobs"]
            .as_array()
            .unwrap()
            .is_empty());
        db.execute("UPDATE teaching_captures SET media='{}' WHERE id=?", [&id])
            .unwrap();
        drop(db);
        let db = open(&path).unwrap();
        assert_eq!(
            list(&db, "operator").unwrap()["jobs"][0]["status"],
            "processing"
        );
        assert_eq!(list(&db, "other").unwrap()["jobs"], json!([]));
        let result = json!({"name":"Reports","goal":"Read a report","steps":[{"action":"Open Reports","expectedResult":"Reports appear"}],"question":"Which report?"});
        let (guide, question) = procedure(&target, &result).unwrap();
        db.execute(
            "UPDATE teaching_jobs SET guide=?,status='needs_answer',question=? WHERE draft=?",
            params![guide.to_string(), question, id],
        )
        .unwrap();
        assert!(published(&db).unwrap().is_empty());
        let answer = json!({"operation":"answer_capture","draftId":id,"question":question,"answer":"Open the newest unpaid invoice"});
        assert!(update(&db, &answer, "other").is_err());
        update(&db, &answer, "operator").unwrap();
        assert!(update(&db, &answer, "operator").is_err());
        let (stored, answers): (String, String) = db
            .query_row(
                "SELECT guide,answers FROM teaching_jobs WHERE draft=?",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(parse(&stored).unwrap(), guide);
        assert_eq!(parse(&answers).unwrap()[0]["answer"], answer["answer"]);
        db.execute(
            "UPDATE teaching_jobs SET status='failed',failure='Gateway unavailable' WHERE draft=?",
            [&id],
        )
        .unwrap();
        let retry = json!({"operation":"retry_capture","draftId":id});
        assert!(update(&db, &retry, "other").is_err());
        update(&db, &retry, "operator").unwrap();
        db.execute(
            "UPDATE teaching_jobs SET status='ready' WHERE draft=?",
            [&id],
        )
        .unwrap();
        assert_eq!(published(&db).unwrap(), vec![guide]);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Exercises the actual capture dispatch, backend wakeup, private fetch,
    /// decoder, transcriber, gateway request, recovery and registry. The
    /// external fixture serves only synthetic owner media and gateway traffic.
    #[tokio::test]
    #[ignore = "requires synthetic recording owner and test gateway"]
    async fn teaching_jobs_workflow_from_stop_with_narration_failure_and_answer() {
        assert_ne!(
            std::env::var("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME").as_deref(),
            Ok("1")
        );
        let input: Value = serde_json::from_slice(
            &std::fs::read(
                std::env::var_os("AGENT_BROWSER_TEST_TEACH_JOB")
                    .expect("fixture descriptor required"),
            )
            .unwrap(),
        )
        .unwrap();
        let actor = "teaching-test-operator";
        let dispatch = super::super::workspace_siteguides::handle_workspace_siteguides;
        let mut draft = input["begin"].clone();
        let reteach = std::env::var_os("AGENT_BROWSER_TEST_TEACH_RETEACH").is_some();
        if reteach {
            let original = uuid::Uuid::new_v4().to_string();
            let target = json!({"draftId":original,"site":"https://example.test"});
            let mut db = open(&store_path().unwrap()).unwrap();
            db.execute(
                "INSERT INTO teaching_captures(id,actor,target) VALUES(?,?,?)",
                params![original, actor, target.to_string()],
            )
            .unwrap();
            db.execute("INSERT INTO teaching_jobs(draft) VALUES(?)", [&original])
                .unwrap();
            let (working,_)=procedure(&target,&json!({"name":"Choose result tab","goal":"Open the result tab","steps":[{"action":"Choose the red tab","expectedResult":"Red page appears"}]})).unwrap();
            revisions::complete(&mut db, &original, &target, &working, None, None).unwrap();
            draft["priorGuideId"] = working["guideId"].clone();
        }
        let id = draft["draftId"].as_str().unwrap();
        let begun = dispatch(&draft, actor, None).await.unwrap();
        if reteach {
            assert_eq!(begun["baseRevision"], 1);
            assert_eq!(begun["priorGuideId"], draft["priorGuideId"]);
        }
        let saved = dispatch(&input["attach"], actor, None).await.unwrap();
        assert_eq!(saved["media"]["narrated"], true);
        // The dashboard closes here: no client calls drive the background work.
        let path = store_path().unwrap();
        async fn wait(path: &Path, actor: &str, want: &str) -> Value {
            tokio::time::timeout(std::time::Duration::from_secs(1500), async {
                loop {
                    let row = list(&open(path).unwrap(), actor).unwrap()["jobs"][0].clone();
                    if row["status"] == want {
                        return row;
                    }
                    assert_eq!(
                        row["status"], "processing",
                        "unexpected teaching state: {row}"
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            })
            .await
            .unwrap()
        }
        if reteach {
            let active = ready_guides().unwrap();
            assert_eq!(active.len(), 1);
            assert_eq!(active[0]["revision"], 1);
            let q = wait(&path, actor, "needs_answer").await;
            assert_eq!(q["conflict"], true, "{q}");
            assert_eq!(ready_guides().unwrap(), active);
            let resolved=dispatch(&json!({"operation":"resolve_taught","draftId":id,"question":q["question"],"choice":"recorded","expectedRevision":1}),actor,None).await.unwrap();
            assert_eq!(resolved["guide"]["revision"], 2);
            let current = ready_guides().unwrap();
            assert_eq!(current.len(), 1);
            assert_eq!(current[0]["guideId"], active[0]["guideId"]);
            assert!(current[0]["steps"]
                .to_string()
                .to_lowercase()
                .contains("green"));
            let restored=dispatch(&json!({"operation":"recover_taught","draftId":id,"expectedRevision":2,"revision":1}),actor,None).await.unwrap();
            assert_eq!(restored["guide"]["steps"], active[0]["steps"]);
            println!("Active guide stayed ready throughout narrated reteaching; the origin-bound capture retained lineage, a focused answer activated the green procedure, and recovery restored the red steps.");
            return;
        }
        if std::env::var("AGENT_BROWSER_TEST_TEACH_REAL_MODEL").as_deref() == Ok("1") {
            let ready = wait(&path, actor, "ready").await;
            let guides = ready_guides().unwrap();
            assert_eq!(guides.len(), 1);
            assert!(guides[0]["steps"]
                .to_string()
                .to_lowercase()
                .contains("green"));
            println!(
                "Real interpreter published {} with {} steps",
                ready["name"],
                guides[0]["steps"].as_array().unwrap().len()
            );
            return;
        }
        let failure = wait(&path, actor, "failed").await;
        assert!(
            failure["failure"].as_str().unwrap().contains("503"),
            "{failure}"
        );
        let db = open(&path).unwrap();
        db.execute(
            "UPDATE teaching_captures SET read_grant=NULL WHERE id=?",
            [id],
        )
        .unwrap();
        drop(db);
        dispatch(
            &json!({"operation":"retry_capture","draftId":id}),
            actor,
            None,
        )
        .await
        .unwrap();
        let question = wait(&path, actor, "needs_answer").await;
        assert!(ready_guides().unwrap().is_empty());
        assert_eq!(
            dispatch(&json!({"operation":"list_capture_jobs"}), "other", None)
                .await
                .unwrap()["jobs"],
            json!([])
        );
        dispatch(&json!({"operation":"answer_capture","draftId":id,"question":question["question"],"answer":"Use the green tab."}),actor,None).await.unwrap();
        wait(&path, actor, "ready").await;
        let guides = ready_guides().unwrap();
        assert_eq!(guides.len(), 1);
        assert!(guides[0]["steps"].to_string().contains("green"));
        println!("Stop queued the job, retained both tracks, recovered from HTTP 503 without a grant, resumed the focused answer, and published the procedure.");
    }
}
