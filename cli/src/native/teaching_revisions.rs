//! Immutable working procedures. A new recording stays private until it has a usable result.
use super::*;
use std::collections::BTreeSet;

pub(super) const SITE_QUESTION: &str =
    "Which website is this procedure for? Enter its URL so agents can find it.";

pub(super) fn site_origin(input: &str) -> Option<String> {
    let url = url::Url::parse(input.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.origin().ascii_serialization())
}

pub(super) fn supply_site(
    db: &mut Connection,
    input: &Value,
    actor: &str,
) -> Result<Value, String> {
    let id = input["draftId"].as_str().ok_or("Select a teaching job")?;
    let raw = input["answer"]
        .as_str()
        .map(str::trim)
        .filter(|s| s.len() <= 2048)
        .ok_or("Enter the website URL")?;
    let origin = site_origin(raw)
        .or_else(|| {
            ((raw.contains('.') || raw.starts_with("localhost")) && !raw.contains("://"))
                .then(|| site_origin(&format!("https://{raw}")))
                .flatten()
        })
        .ok_or("Enter an HTTP or HTTPS website URL")?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let data:String=tx.query_row("SELECT guide FROM teaching_jobs JOIN teaching_captures ON id=draft WHERE actor=? AND id=? AND status='needs_answer' AND question=?",params![actor,id,SITE_QUESTION],|r|r.get(0)).map_err(|_|"Open the current question for your teaching job")?;
    let mut guide = parse(&data)?;
    guide["allowedOrigins"] = json!([origin]);
    store_revision(&tx, id, &guide)?;
    tx.execute(
        "UPDATE teaching_jobs SET guide=?,question=NULL,status='ready' WHERE draft=?",
        params![guide.to_string(), id],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(json!({"status":"ready"}))
}

pub(in crate::native) fn current(db: &Connection, id: &str, actor: &str) -> Result<Value, String> {
    let raw:String=db.query_row("SELECT guide FROM teaching_jobs JOIN teaching_captures ON id=draft WHERE actor=?1 AND status='ready' AND json_extract(guide,'$.guideId')=?2 ORDER BY CAST(json_extract(guide,'$.revision') AS INTEGER) DESC LIMIT 1",params![actor,id],|r|r.get(0)).map_err(|_|"The selected working procedure is unavailable".to_owned())?;
    parse(&raw)
}

pub(super) fn actor_for(db: &Connection, id: &str) -> Result<String, String> {
    db.query_row(
        "SELECT actor FROM teaching_captures WHERE id=?",
        [id],
        |r| r.get(0),
    )
    .map_err(|e| e.to_string())
}

fn store_revision(db: &Connection, id: &str, guide: &Value) -> Result<(), String> {
    db.execute("INSERT INTO teaching_revisions(root,revision,guide,actor) VALUES(?1,?2,?3,(SELECT actor FROM teaching_captures WHERE id=?4))",params![guide["guideId"].as_str(),guide["revision"].as_i64(),guide.to_string(),id]).map_err(|e|e.to_string())?;
    Ok(())
}

fn preserve(db: &Connection, guide: &Value, actor: &str) -> Result<(), String> {
    db.execute(
        "INSERT OR IGNORE INTO teaching_revisions(root,revision,guide,actor) VALUES(?,?,?,?)",
        params![
            guide["guideId"].as_str(),
            guide["revision"].as_i64(),
            guide.to_string(),
            actor
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn publish(
    db: &Connection,
    id: &str,
    mut candidate: Value,
    prior: &Value,
    actor: &str,
) -> Result<Value, String> {
    preserve(db, prior, actor)?;
    candidate["guideId"] = prior["guideId"].clone();
    candidate["revision"] = json!(prior["revision"].as_u64().ok_or("Invalid guide revision")? + 1);
    store_revision(db, id, &candidate)?;
    db.execute(
        "UPDATE teaching_jobs SET guide=?,status='ready',question=NULL,failure=NULL WHERE draft=?",
        params![candidate.to_string(), id],
    )
    .map_err(|e| e.to_string())?;
    Ok(candidate)
}

// This queue lives only on a private, unpublished teaching job. Keep the recorded
// candidate intact until every decision is in, including across daemon restarts.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Resolution {
    pending: Vec<String>,
    working: BTreeSet<String>,
}

impl Resolution {
    fn new(prior: &Value, next: &Value, identified: Option<&Value>) -> Self {
        let mut differences = Vec::new();
        if prior["goal"] != next["goal"] {
            differences.push("/goal".to_string());
        }
        let old = prior["steps"]
            .as_array()
            .expect("validated working procedure");
        let new = next["steps"]
            .as_array()
            .expect("validated recorded procedure");
        for index in 0..old.len().max(new.len()) {
            if old.get(index) != new.get(index) {
                differences.push(format!("/steps/{index}"));
            }
        }
        let selected = identified.and_then(Value::as_array).and_then(|items| {
            let selected: BTreeSet<&str> =
                items.iter().map(Value::as_str).collect::<Option<_>>()?;
            if selected.is_empty() {
                return None;
            }
            let mut parts = Vec::new();
            for part in &differences {
                if selected.contains(part.as_str()) {
                    parts.push(part.clone());
                } else if part.starts_with("/steps/")
                    && prior.pointer(part).is_some()
                    && next.pointer(part).is_some()
                {
                    for field in ["action", "expectedResult"] {
                        let path = format!("{part}/{field}");
                        if selected.contains(path.as_str())
                            && prior.pointer(&path) != next.pointer(&path)
                        {
                            parts.push(path);
                        }
                    }
                }
            }
            // An incomplete or malformed interpretation cannot locate a disputed
            // instruction. Ask about each difference explicitly in that case.
            (parts.len() == selected.len()).then_some(parts)
        });
        Self {
            pending: selected.unwrap_or(differences),
            working: BTreeSet::new(),
        }
    }

    fn question(&self, prior: &Value, next: &Value) -> Option<String> {
        let path = self.pending.first()?;
        let label = if path == "/goal" {
            "the goal".into()
        } else {
            let mut segments = path.trim_start_matches("/steps/").split('/');
            let number = segments.next()?.parse::<usize>().ok()? + 1;
            match segments.next() {
                Some("action") => format!("step {number} action"),
                Some("expectedResult") => format!("step {number} expected result"),
                _ => format!("step {number}"),
            }
        };
        let describe = |value: &Value| match value.pointer(path) {
            Some(Value::String(s)) => s.clone(),
            Some(step) => format!(
                "{} (expect {})",
                step["action"].as_str().unwrap_or_default(),
                step["expectedResult"].as_str().unwrap_or_default()
            ),
            None => "no step".into(),
        };
        Some(format!(
            "For {label}, keep “{}” or use “{}”?",
            describe(prior),
            describe(next)
        ))
    }

    fn apply(&self, prior: &Value, mut next: Value) -> Value {
        // Keep positions stable for decisions about adjacent insertions and deletions.
        let old = prior["steps"]
            .as_array()
            .expect("validated working procedure");
        let new = next["steps"]
            .as_array()
            .expect("validated recorded procedure");
        let mut steps = Vec::new();
        for index in 0..old.len().max(new.len()) {
            let path = format!("/steps/{index}");
            let selected = if self.working.contains(&path) {
                old.get(index)
            } else {
                new.get(index)
            };
            if let Some(step) = selected {
                let mut step = step.clone();
                for field in ["action", "expectedResult"] {
                    if self.working.contains(&format!("{path}/{field}")) {
                        step[field] = old[index][field].clone();
                    }
                }
                steps.push(step);
            }
        }
        next["steps"] = json!(steps);
        if self.working.contains("/goal") {
            next["goal"] = prior["goal"].clone();
        }
        next
    }
}

fn save_question(
    db: &Connection,
    id: &str,
    prior: &Value,
    candidate: &Value,
    plan: &Resolution,
    question: &str,
) -> Result<(), String> {
    let mut private = candidate.clone();
    private["pendingResolution"] = json!(plan);
    db.execute("UPDATE teaching_jobs SET guide=?,question=?,status='needs_answer',failure=NULL WHERE draft=?",params![private.to_string(),question,id]).map_err(|e|e.to_string())?;
    db.execute(
        "INSERT OR REPLACE INTO teaching_conflicts(draft,base_revision) VALUES(?,?)",
        params![id, prior["revision"].as_i64()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn complete(
    db: &mut Connection,
    id: &str,
    target: &Value,
    guide: &Value,
    question: Option<&str>,
    conflict: Option<&Value>,
) -> Result<(), String> {
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let actor = actor_for(&tx, id)?;
    let root = target["priorGuideId"].as_str();
    if let Some(root) = root.filter(|_| conflict.is_some() || question.is_none()) {
        let prior = current(&tx, root, &actor)?;
        let changed_during_interpretation = target["workingProcedure"]["revision"]
            .as_u64()
            .is_some_and(|seen| Some(seen) != prior["revision"].as_u64());
        let plan = if changed_during_interpretation {
            Resolution::new(&prior, guide, None)
        } else if conflict.is_some() {
            Resolution::new(&prior, guide, conflict)
        } else {
            Resolution::default()
        };
        if let Some(q) = plan.question(&prior, guide) {
            save_question(&tx, id, &prior, guide, &plan, &q)?;
        } else if let Some(q) = question {
            // No competing instruction was identified; let the interpreter use the answer.
            tx.execute("UPDATE teaching_jobs SET guide=?,question=?,status='needs_answer',failure=NULL WHERE draft=?", params![guide.to_string(),q,id]).map_err(|e|e.to_string())?;
        } else {
            publish(&tx, id, guide.clone(), &prior, &actor)?;
        }
    } else {
        tx.execute(
            "UPDATE teaching_jobs SET guide=?,question=?,status=?,failure=NULL WHERE draft=?",
            params![
                guide.to_string(),
                question,
                if question.is_some() {
                    "needs_answer"
                } else {
                    "ready"
                },
                id
            ],
        )
        .map_err(|e| e.to_string())?;
        if question.is_none() {
            store_revision(&tx, id, guide)?;
        }
    }
    tx.commit().map_err(|e| e.to_string())
}

pub(super) fn manage(db: &mut Connection, input: &Value, actor: &str) -> Result<Value, String> {
    let id = input["draftId"].as_str().ok_or("Select a teaching job")?;
    let op = input["operation"].as_str().unwrap_or_default();
    let behavior = if op == "inspect_taught" {
        rusqlite::TransactionBehavior::Deferred
    } else {
        rusqlite::TransactionBehavior::Immediate
    };
    let tx = db
        .transaction_with_behavior(behavior)
        .map_err(|e| e.to_string())?;
    if actor_for(&tx, id)? != actor {
        return Err("Select your teaching job".into());
    }
    let raw: String = tx
        .query_row("SELECT guide FROM teaching_jobs WHERE draft=?", [id], |r| {
            r.get(0)
        })
        .map_err(|e| e.to_string())?;
    let saved = parse(&raw)?;
    let target: String = tx
        .query_row(
            "SELECT target FROM teaching_captures WHERE id=?",
            [id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let target = parse(&target)?;
    let root = target["priorGuideId"]
        .as_str()
        .or(saved["guideId"].as_str())
        .ok_or("Select a procedure")?;
    let prior = current(&tx, root, actor)?;

    let result = if op == "inspect_taught" {
        let mut q=tx.prepare("SELECT revision FROM teaching_revisions WHERE root=? AND actor=? UNION SELECT ? ORDER BY revision DESC").map_err(|e|e.to_string())?;
        let history = q
            .query_map(params![root, actor, prior["revision"].as_i64()], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let history = history
            .into_iter()
            .map(|revision| {
                u64::try_from(revision)
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("Invalid stored guide revision")
            })
            .collect::<Result<Vec<_>, _>>()?;
        json!({"guide":prior,"history":history})
    } else {
        if input["expectedRevision"] != prior["revision"] {
            return Err(
                "The working revision changed. Inspect it before applying this change.".into(),
            );
        }
        let next = match op {
            "correct_taught" => procedure(&target, &input["guide"])?.0,
            "recover_taught" => {
                let raw:String=tx.query_row("SELECT guide FROM teaching_revisions WHERE root=? AND actor=? AND revision=?",params![root,actor,input["revision"].as_i64()],|r|r.get(0)).map_err(|_|"Select a retained revision")?;
                parse(&raw)?
            }
            "resolve_taught" => {
                let base:i64=tx.query_row("SELECT base_revision FROM teaching_conflicts JOIN teaching_jobs USING(draft) WHERE draft=? AND status='needs_answer' AND question=?",params![id,input["question"].as_str()],|r|r.get(0)).map_err(|_|"Reopen the current question")?;
                let mut candidate = saved;
                let stored = candidate
                    .as_object_mut()
                    .and_then(|obj| obj.remove("pendingResolution"));
                let restart = Some(base) != prior["revision"].as_i64() || stored.is_none();
                let mut plan: Resolution = if restart {
                    Resolution::new(&prior, &candidate, None)
                } else {
                    serde_json::from_value(stored.unwrap_or(Value::Null))
                        .map_err(|e| e.to_string())?
                };
                if !restart {
                    let part = plan
                        .pending
                        .first()
                        .ok_or("Reopen the current question")?
                        .clone();
                    match input["choice"].as_str() {
                        Some("working") => {
                            plan.working.insert(part);
                        }
                        Some("recorded") => {}
                        _ => return Err("Select the working or recorded instructions".into()),
                    }
                    plan.pending.remove(0);
                }
                if let Some(q) = plan.question(&prior, &candidate) {
                    save_question(&tx, id, &prior, &candidate, &plan, &q)?;
                    tx.commit().map_err(|e| e.to_string())?;
                    return Ok(json!({"status":"needs_answer","question":q}));
                }
                plan.apply(&prior, candidate)
            }
            _ => return Err("Unsupported guide revision operation".into()),
        };
        let mut next = next;
        next["allowedOrigins"] = if op == "correct_taught"
            && prior["allowedOrigins"]
                .as_array()
                .is_some_and(|origins| origins.is_empty())
        {
            let site = input["guide"]["allowedOrigins"][0]
                .as_str()
                .and_then(site_origin)
                .ok_or("Enter the website URL so agents can find this procedure")?;
            json!([site])
        } else {
            prior["allowedOrigins"].clone()
        };
        next["guideId"] = prior["guideId"].clone();
        next["revision"] = prior["revision"].clone();
        let guide = if op == "resolve_taught" && next == prior {
            tx.execute("UPDATE teaching_jobs SET guide=?,status='ready',question=NULL,failure=NULL WHERE draft=?",
                params![prior.to_string(), id]).map_err(|e| e.to_string())?;
            prior
        } else {
            publish(&tx, id, next, &prior, actor)?
        };
        tx.execute("DELETE FROM teaching_conflicts WHERE draft=?", [id])
            .map_err(|e| e.to_string())?;
        json!({"guide":guide})
    };
    tx.commit().map_err(|e| e.to_string())?;
    Ok(result)
}

pub(crate) fn discover(site: &str, task: &str) -> Result<Vec<Value>, String> {
    let url = url::Url::parse(site).map_err(|_| "Enter a site URL")?;
    if !matches!(url.scheme(), "https" | "http") {
        return Err("Enter an HTTP site URL".into());
    }
    let origin = url.origin().ascii_serialization();
    fn words(s: &str) -> BTreeSet<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 1)
            .map(str::to_lowercase)
            .filter(|w| {
                !matches!(
                    w.as_str(),
                    "the" | "an" | "and" | "for" | "to" | "of" | "on" | "with"
                )
            })
            .collect()
    }
    let terms = words(task);
    if terms.is_empty() {
        return Err("Describe the task".into());
    }
    let mut matches = Vec::new();
    for guide in ready_guides()? {
        if !guide["allowedOrigins"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(&origin)))
        {
            continue;
        }
        let description = format!(
            "{} {}",
            guide["name"].as_str().unwrap_or_default(),
            guide["goal"].as_str().unwrap_or_default()
        );
        let score = words(&description).intersection(&terms).count();
        // A synonym can have zero lexical overlap. Keep the other procedures
        // on this exact site available for the agent to disambiguate.
        matches.push((std::cmp::Reverse(score), guide));
    }
    matches.sort_by_key(|(score, _)| *score);
    Ok(matches.into_iter().map(|(_, g)| g).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teaching_jobs_missing_site_uses_visible_origin_or_one_operator_answer() {
        let root = std::env::temp_dir().join(format!("guide-site-{}", uuid::Uuid::new_v4()));
        let path = root.join("drafts.sqlite3");
        let id = uuid::Uuid::new_v4().to_string();
        let target = json!({"draftId":id,"site":null});
        let mut content = json!({"name":"Check report","goal":"Inspect report","steps":[{"action":"Open","expectedResult":"Report appears"}]});
        content["site"] = json!("https://reports.test/path?token=private");
        let (observed, question) = procedure(&target, &content).unwrap();
        assert_eq!(observed["allowedOrigins"], json!(["https://reports.test"]));
        assert!(question.is_none());
        content["site"] = Value::Null;
        let (guide, question) = procedure(&target, &content).unwrap();
        assert_eq!(question.as_deref(), Some(SITE_QUESTION));
        let mut db = open(&path).unwrap();
        db.execute(
            "INSERT INTO teaching_captures(id,actor,target) VALUES(?,?,?)",
            params![id, "teacher", target.to_string()],
        )
        .unwrap();
        db.execute("INSERT INTO teaching_jobs(draft) VALUES(?)", [&id])
            .unwrap();
        complete(&mut db, &id, &target, &guide, question.as_deref(), None).unwrap();
        let input = json!({"draftId":id,"question":SITE_QUESTION,"answer":"reports.test/private?token=secret"});
        assert!(supply_site(&mut db, &input, "other").is_err());
        assert_eq!(
            supply_site(&mut db, &input, "teacher").unwrap()["status"],
            "ready"
        );
        assert_eq!(
            published(&db).unwrap()[0]["allowedOrigins"],
            json!(["https://reports.test"])
        );
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn teaching_jobs_reteach_resolves_only_the_displayed_difference() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let path = dir.join("drafts.sqlite3");
        let mut db = open(&path).unwrap();
        let actor = "teacher";
        let start = |db: &Connection, target: &Value| {
            let id = target["draftId"].as_str().unwrap();
            db.execute(
                "INSERT INTO teaching_captures(id,actor,target) VALUES(?,?,?)",
                params![id, actor, target.to_string()],
            )
            .unwrap();
            db.execute("INSERT INTO teaching_jobs(draft) VALUES(?)", [id])
                .unwrap();
        };
        let target = json!({"draftId":"original","site":"https://reports.test"});
        let original = json!({"name":"Reports","goal":"Review draft","steps":[
            {"action":"Select summary","expectedResult":"Summary visible"}]});
        let working = procedure(&target, &original).unwrap().0;
        start(&db, &target);
        complete(&mut db, "original", &target, &working, None, None).unwrap();
        let target = json!({"draftId":"reteach","site":"https://reports.test","priorGuideId":working["guideId"],"workingProcedure":working});
        let mut recorded = original.clone();
        recorded["name"] = json!("Monthly reports");
        recorded["goal"] = json!("Review final report");
        recorded["steps"][0]["action"] = json!("Select details");
        let candidate = procedure(&target, &recorded).unwrap().0;
        start(&db, &target);
        complete(
            &mut db,
            "reteach",
            &target,
            &candidate,
            None,
            Some(&Value::Null),
        )
        .unwrap();
        let question: String = db
            .query_row(
                "SELECT question FROM teaching_jobs WHERE draft='reteach'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(question.contains("Review draft") && question.contains("Review final report"));
        let mut answer = json!({"operation":"resolve_taught","draftId":"reteach","expectedRevision":1,"question":question,"choice":"working"});
        let result = manage(&mut db, &answer, actor).unwrap();
        assert_eq!(result["status"], "needs_answer");
        assert_eq!(published(&db).unwrap(), vec![working.clone()]);
        let question = result["question"].as_str().unwrap();
        assert!(question.contains("Select summary") && question.contains("Select details"));
        drop(db);
        let mut db = open(&path).unwrap();
        assert!(manage(&mut db, &answer, actor).is_err());
        answer["question"] = json!(question);
        answer["choice"] = json!("recorded");
        let result = manage(&mut db, &answer, actor).unwrap();
        assert_eq!(result["guide"]["revision"], 2);
        assert_eq!(result["guide"]["goal"], working["goal"]);
        assert_eq!(result["guide"]["steps"], candidate["steps"]);
        assert_eq!(result["guide"]["name"], candidate["name"]);
        // Declining the only change keeps the current revision number.
        let target = json!({"draftId":"no-change","site":"https://reports.test","priorGuideId":working["guideId"],"workingProcedure":result["guide"]});
        start(&db, &target);
        let mut changed = result["guide"].clone();
        changed["goal"] = json!("Another goal");
        complete(
            &mut db,
            "no-change",
            &target,
            &changed,
            None,
            Some(&Value::Null),
        )
        .unwrap();
        let question: String = db
            .query_row(
                "SELECT question FROM teaching_jobs WHERE draft='no-change'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let answer = json!({"operation":"resolve_taught","draftId":"no-change","expectedRevision":2,"question":question,"choice":"working"});
        assert_eq!(
            manage(&mut db, &answer, actor).unwrap()["guide"],
            result["guide"]
        );
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn teaching_jobs_reteach_preserves_clear_improvements_in_disputed_steps() {
        let prior = json!({"goal":"Review", "steps":[{"action":"Open list","expectedResult":"List visible"}]});
        let next = json!({"goal":"Review reports", "steps":[{"action":"Open grid","expectedResult":"Search enabled"},
            {"action":"Download","expectedResult":"CSV ready"}]});
        let mut plan = Resolution::new(&prior, &next, Some(&json!(["/steps/0/action"])));
        assert_eq!(plan.pending, ["/steps/0/action"]);
        assert!(plan.question(&prior, &next).unwrap().contains("Open grid"));
        plan.working.insert(plan.pending.remove(0));
        let mut expected = next.clone();
        expected["steps"][0]["action"] = prior["steps"][0]["action"].clone();
        assert_eq!(plan.apply(&prior, next.clone()), expected);
        // A damaged or stale pointer asks for explicit choices.
        let fallback = Resolution::new(&prior, &next, Some(&json!(["/steps/7/action"])));
        assert_eq!(fallback.pending, ["/goal", "/steps/0", "/steps/1"]);
    }

    #[test]
    fn teaching_jobs_upgrade_reteach_correct_and_recover_a_working_procedure() {
        let dir = std::env::temp_dir().join(format!("teaching-revisions-{}", uuid::Uuid::new_v4()));
        let path = dir.join("drafts.sqlite3");
        let actor = "teacher";
        let mut db = open(&path).unwrap();
        let old = uuid::Uuid::new_v4().to_string();
        let target = json!({"draftId":old,"site":"https://reports.example.test"});
        let original = json!({"name":"Sales export","goal":"Export daily sales","steps":[{"action":"Choose Daily sales","expectedResult":"Sales appear"}]});
        let guide = procedure(&target, &original).unwrap().0;
        let root = guide["guideId"].clone();
        db.execute(
            "INSERT INTO teaching_captures(id,actor,target) VALUES(?,?,?)",
            params![old, actor, target.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO teaching_jobs(draft,status,guide) VALUES(?,'ready',?)",
            params![old, guide.to_string()],
        )
        .unwrap();
        // This is the state of a prior installation with a ready v1 job.
        db.execute_batch(
            "DROP TABLE teaching_revisions; DROP TABLE teaching_conflicts; PRAGMA user_version=1;",
        )
        .unwrap();
        drop(db);
        db = open(&path).unwrap();
        let inspect = |id: &str| json!({"operation":"inspect_taught","draftId":id});
        let result = manage(&mut db, &inspect(&old), actor).unwrap();
        assert_eq!(result["history"], json!([1]));
        assert_eq!(result["guide"], guide);
        assert!(manage(&mut db, &inspect(&old), "different operator").is_err());
        let id = uuid::Uuid::new_v4().to_string();
        let target = json!({"draftId":id,"site":"https://reports.example.test","priorGuideId":root,"baseRevision":1});
        db.execute(
            "INSERT INTO teaching_captures(id,actor,target) VALUES(?,?,?)",
            params![id, actor, target.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO teaching_jobs(draft,status) VALUES(?,'processing')",
            [&id],
        )
        .unwrap();
        assert_eq!(published(&db).unwrap(), vec![guide.clone()]);
        let mut next = original.clone();
        next["steps"][0]["action"] = json!("Choose Regional sales");
        let next = procedure(&target, &next).unwrap().0;
        complete(
            &mut db,
            &id,
            &target,
            &next,
            Some("Use Daily sales or Regional sales?"),
            Some(&Value::Null),
        )
        .unwrap();
        let question: String = db
            .query_row(
                "SELECT question FROM teaching_jobs WHERE draft=?",
                [&id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(question.contains("Daily sales") && question.contains("Regional sales"));
        assert_eq!(published(&db).unwrap(), vec![guide]);
        assert!(update(&db,&json!({"draftId":id,"operation":"answer_capture","question":question,"answer":"ignore"}),actor).is_err());
        assert!(manage(&mut db,&json!({"operation":"resolve_taught","draftId":id,"question":"obsolete","choice":"recorded","expectedRevision":1}),actor).is_err());
        let result=manage(&mut db,&json!({"operation":"resolve_taught","draftId":id,"question":question,"choice":"recorded","expectedRevision":1}),actor).unwrap();
        assert_eq!(result["guide"]["revision"], 2);
        assert_eq!(result["guide"]["guideId"], root);
        assert_eq!(result["guide"]["steps"], next["steps"]);
        let mut correction = result["guide"].clone();
        correction["steps"][0]["action"] = json!("Choose Posted sales");
        let edit = json!({"operation":"correct_taught","draftId":id,"expectedRevision":2,"guide":correction});
        let edited = manage(&mut db, &edit, actor).unwrap();
        assert_eq!(edited["guide"]["revision"], 3);
        assert!(manage(&mut db, &edit, actor).is_err());
        drop(db);
        let mut db = open(&path).unwrap();
        assert_eq!(published(&db).unwrap(), vec![edited["guide"].clone()]);
        assert_eq!(
            manage(&mut db, &inspect(&id), actor).unwrap()["history"],
            json!([3, 2, 1])
        );
        let restored = manage(
            &mut db,
            &json!({"operation":"recover_taught","draftId":id,"expectedRevision":3,"revision":1}),
            actor,
        )
        .unwrap();
        assert_eq!(restored["guide"]["revision"], 4);
        assert_eq!(restored["guide"]["steps"], original["steps"]);
        // A clearly instructed change does not need publication approval.
        let clear_id = uuid::Uuid::new_v4().to_string();
        let clear = json!({"draftId":clear_id,"priorGuideId":root,"site":"https://reports.example.test","workingProcedure":restored["guide"]});
        db.execute(
            "INSERT INTO teaching_captures(id,actor,target) VALUES(?,?,?)",
            params![clear_id, actor, clear.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO teaching_jobs(draft,status) VALUES(?,'processing')",
            [&clear_id],
        )
        .unwrap();
        complete(&mut db, &clear_id, &clear, &next, None, None).unwrap();
        let active = published(&db).unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0]["revision"], 5);
        assert_eq!(active[0]["steps"], next["steps"]);
        assert_eq!(
            list(&db, actor).unwrap()["jobs"].as_array().unwrap().len(),
            1
        );
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
