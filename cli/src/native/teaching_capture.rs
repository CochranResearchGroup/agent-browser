//! Durable teaching drafts and the Remote View owner readback for attached media.
use super::browser_session_store::BrowserSessionSqliteStore;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn store_path() -> Result<PathBuf, String> {
    Ok(super::service_store::default_service_state_path()?
        .with_file_name("teaching-captures")
        .join("drafts.sqlite3"))
}

fn open(path: &Path) -> Result<Connection, String> {
    let dir = path.parent().ok_or("Missing teaching directory")?;
    let mut dirs = std::fs::DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dirs.mode(0o700);
    }
    dirs.create(dir).map_err(|e| e.to_string())?;
    let conn = Connection::open(path).map_err(|e| e.to_string())?;
    conn.busy_timeout(Duration::from_secs(3))
        .map_err(|e| e.to_string())?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS teaching_captures (
        id TEXT PRIMARY KEY, actor TEXT NOT NULL, target TEXT NOT NULL, media TEXT, read_grant TEXT
    );",
    )
    .map_err(|e| e.to_string())?;
    Ok(conn)
}

fn text<'a>(input: &'a Value, key: &str) -> Result<&'a str, String> {
    input[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        .ok_or_else(|| format!("Missing or invalid {key} for the selected desktop"))
}

fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn draft(conn: &Connection, actor: &str, id: &str) -> Result<Value, String> {
    let (target, media): (String, Option<String>) = conn
        .query_row(
            "SELECT target, media FROM teaching_captures WHERE id=?1 AND actor=?2",
            params![id, actor],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or("Teaching draft could not be found for this operator")?;
    let mut value: Value = serde_json::from_str(&target).map_err(|e| e.to_string())?;
    if let Some(data) = media {
        value["media"] = serde_json::from_str(&data).map_err(|e| e.to_string())?;
    }
    Ok(value)
}

fn start(conn: &Connection, actor: &str, id: &str, input: &Value) -> Result<Value, String> {
    let slot = input["slot"]
        .as_u64()
        .filter(|v| *v > 0)
        .ok_or("Select a connected desktop")?;
    let generation = input["generation"]
        .as_u64()
        .filter(|v| *v > 0)
        .ok_or("Desktop generation unavailable")?;
    let desktop_id = text(input, "desktopId")?;
    let tab_id = text(input, "tabId")?;
    let mut task_id = None;
    let mut profile_id = None;
    // The current selection is enough to attach a managed task. An observed
    // native window can start its own teaching task without a historical scan.
    let runtime = BrowserSessionSqliteStore::default_sqlite_path()?;
    if runtime.try_exists().map_err(|e| e.to_string())? {
        let state = BrowserSessionSqliteStore::open_read_only(&runtime)?.load_focus_ownership()?;
        if let Some(tab) = state.tabs.get(tab_id) {
            let browser = state
                .browsers
                .get(&tab.browser_id)
                .ok_or("The selected browser has closed")?;
            if browser
                .desktop
                .as_ref()
                .is_some_and(|d| d.desktop_id != desktop_id)
            {
                return Err("The selected tab moved to another desktop. Select it again.".into());
            }
            task_id = Some(tab.session_id.clone());
            profile_id = Some(browser.profile_id.clone());
        }
    }
    let site = input["site"]
        .as_str()
        .and_then(|s| url::Url::parse(s).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(|u| u.origin().ascii_serialization());
    let target = json!({"draftId":id,"taskId":task_id.as_deref().unwrap_or(id),"profileId":profile_id,"tabId":tab_id,"site":site,"desktopId":desktop_id,"slot":slot,"generation":generation});
    conn.execute("INSERT INTO teaching_captures(id,actor,target) VALUES(?1,?2,?3) ON CONFLICT(id) DO NOTHING",params![id,actor,target.to_string()]).map_err(|e|e.to_string())?;
    let existing = draft(conn, actor, id)?;
    if ["desktopId", "generation", "slot", "tabId"]
        .iter()
        .any(|key| existing[*key] != target[*key])
    {
        return Err("This teaching draft belongs to a different selection".into());
    }
    Ok(existing)
}

fn media_from_owner(
    manifest: &Value,
    actor: &str,
    target: &Value,
    id: &str,
    narrated: bool,
) -> Result<Value, String> {
    if manifest["owner"] != actor
        || manifest["recordingId"] != id
        // The rail uses a lifecycle allocation ID. The recorder reports the
        // distinct viewing desktop ID, bound to the selected slot/generation.
        || !manifest["desktopId"].as_str().is_some_and(|id| !id.is_empty())
        || manifest["start"]["slot"] != target["slot"]
        || manifest["start"]["generation"] != target["generation"]
        || manifest["start"]["context"]["application"] != "agent-browser"
        || manifest["start"]["context"]["taskId"] != target["taskId"]
        || manifest["start"]["context"]["sessionId"] != target["draftId"]
    {
        return Err("The recording does not belong to this teaching draft".into());
    }
    if manifest["state"] != "complete"
        || manifest["finalizedAtUnixMs"].as_u64().is_none()
        || !manifest["videoSha256"].as_str().is_some_and(|s| hex(s, 64))
        || manifest["audioRecorded"].as_bool() != Some(narrated)
        || (narrated && !manifest["audioSha256"].as_str().is_some_and(|s| hex(s, 64)))
    {
        return Err(
            "Remote View has not finalized the teaching media. Retry saving the recording.".into(),
        );
    }
    Ok(
        json!({"recordingId":id,"viewingDesktopId":manifest["desktopId"],"videoSha256":manifest["videoSha256"],"audioSha256":manifest["audioSha256"],"durationMs":manifest["durationMs"],"narrated":narrated}),
    )
}

fn recording_endpoint() -> Result<url::Url, String> {
    let origin = std::env::var("AGENT_BROWSER_REMOTE_VIEW_ORIGIN")
        .map_err(|_| "Configure the Remote View owner to attach teaching media")?;
    let mut url = url::Url::parse(&origin).map_err(|_| "Invalid Remote View origin")?;
    if url.scheme() != "http"
        || !url.host_str().is_some_and(|s| {
            s.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        })
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Configure a loopback Remote View control origin".into());
    }
    url.set_path("/v1/recording-access");
    Ok(url)
}

pub(super) async fn handle(input: &Value, actor: &str) -> Result<Value, String> {
    let id = text(input, "draftId")?;
    uuid::Uuid::parse_str(id).map_err(|_| "Invalid teaching draft ID")?;
    let path = store_path()?;
    if input["operation"] == "begin_capture" {
        return start(&open(&path)?, actor, id, input);
    }
    let target = draft(&open(&path)?, actor, id)?;
    if input["operation"] == "capture_status" {
        return Ok(target);
    }
    let recording = text(input, "recordingId")?;
    if let Some(media) = target.get("media") {
        return if media["recordingId"] == recording {
            Ok(target)
        } else {
            Err("This teaching draft already has a different recording".into())
        };
    }
    let token = text(input, "accessToken")?;
    if !hex(token, 64) || !hex(recording, 32) {
        return Err("Invalid recording read grant".into());
    }
    let narrated = input["narrated"]
        .as_bool()
        .ok_or("Missing recording mode")?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .post(recording_endpoint()?)
        .bearer_auth(token)
        .json(&json!({"recordingId":recording}))
        .send()
        .await
        .map_err(|_| "Remote View could not confirm the recording. Retry saving it.")?;
    if !response.status().is_success() {
        return Err("Recording access expired or was declined. Retry saving it.".into());
    }
    let result: Value = response
        .json()
        .await
        .map_err(|_| "Remote View returned an unreadable manifest")?;
    let row = result["recordings"]
        .as_array()
        .and_then(|rows| rows.first())
        .ok_or("Remote View could not find the finalized recording")?;
    let media = media_from_owner(row, actor, &target, recording, narrated)?;
    let conn = open(&path)?;
    conn.execute("UPDATE teaching_captures SET media=?1, read_grant=?2 WHERE id=?3 AND actor=?4 AND media IS NULL",params![media.to_string(),token,id,actor]).map_err(|e|e.to_string())?;
    let result = draft(&conn, actor, id)?;
    if result["media"] != media {
        return Err("This teaching draft already has a different recording".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teaching_capture_survives_restart_and_requires_matching_finalized_owner_media() {
        let root = std::env::temp_dir().join(format!("p314-capture-{}", uuid::Uuid::new_v4()));
        let path = root.join("private/db");
        let id = uuid::Uuid::new_v4().to_string();
        let actor = "teacher";
        let selected = json!({"desktopId":"desktop-a","tabId":"observed-tab","site":"https://example.test/path?private=hidden","slot":2,"generation":7});
        let first = start(&open(&path).unwrap(), actor, &id, &selected).unwrap();
        let conn = open(&path).unwrap();
        assert_eq!(first, draft(&conn, actor, &id).unwrap());
        assert!(draft(&conn, "another operator", &id).is_err());
        assert_eq!(first["site"], "https://example.test");
        assert_eq!(first["taskId"], id);
        let recording = "a".repeat(32);
        let mut manifest = json!({"owner":actor,"recordingId":recording,"desktopId":"viewing-a","start":{"slot":2,"generation":7,"context":{"application":"agent-browser","taskId":id,"sessionId":id}},"videoSha256":"b".repeat(64),"audioSha256":"c".repeat(64),"audioRecorded":true,"durationMs":6000,"finalizedAtUnixMs":1234,"state":"complete"});
        assert!(media_from_owner(&manifest, actor, &first, &recording, true).is_ok());
        assert!(media_from_owner(&manifest, actor, &first, &recording, false).is_err());
        manifest["state"] = json!("open");
        assert!(media_from_owner(&manifest, actor, &first, &recording, true).is_err());
        manifest["state"] = json!("interrupted");
        assert!(media_from_owner(&manifest, actor, &first, &recording, true).is_err());
        manifest["state"] = json!("complete");
        manifest["audioSha256"] = Value::Null;
        assert!(media_from_owner(&manifest, actor, &first, &recording, true).is_err());
        manifest["audioRecorded"] = json!(false);
        assert!(media_from_owner(&manifest, actor, &first, &recording, false).is_ok());
        manifest["start"]["generation"] = json!(8);
        assert!(media_from_owner(&manifest, actor, &first, &recording, false).is_err());
        drop(conn);
        std::fs::remove_dir_all(root).unwrap();
    }
}
