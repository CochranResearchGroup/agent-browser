//! Durable teaching drafts and the Remote View owner readback for attached media.
use super::browser_session_store::BrowserSessionSqliteStore;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) fn store_path() -> Result<PathBuf, String> {
    Ok(super::service_store::default_service_state_path()?
        .with_file_name("teaching-captures")
        .join("drafts.sqlite3"))
}

pub(super) fn open(path: &Path) -> Result<Connection, String> {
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
    super::teaching_jobs::initialize(&conn)?;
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
    // Missing or stale task labels never prevent teaching a connected desktop.
    // If the native rail selected a window, match its process and lifecycle allocation
    // before carrying the only associated task into the draft.
    let ownership = BrowserSessionSqliteStore::default_sqlite_path()
        .ok()
        .and_then(|path| BrowserSessionSqliteStore::open_read_only(&path).ok())
        .and_then(|store| store.load_focus_ownership().ok());
    let mut task_id = None;
    let mut profile_id = None;
    if let Some(state) = ownership.as_ref() {
        let same_desktop = |browser: &agent_browser_service_model::ManagedBrowserInstance| {
            browser
                .desktop
                .as_ref()
                .is_some_and(|desktop| desktop.desktop_id == desktop_id)
        };
        let tab = state.tabs.get(tab_id);
        let managed = tab
            .and_then(|tab| state.browsers.get(&tab.browser_id))
            .filter(|browser| same_desktop(browser));
        if let (Some(tab), Some(browser)) = (tab, managed) {
            task_id = Some(tab.session_id.as_str());
            profile_id = Some(browser.profile_id.as_str());
        } else if let Some(pid) = input["windowPid"].as_u64() {
            if let Some(browser) = state
                .browsers
                .values()
                .find(|b| same_desktop(b) && u64::from(b.pid) == pid)
            {
                profile_id = Some(browser.profile_id.as_str());
                if let [session] = browser.active_session_ids.as_slice() {
                    task_id = Some(session.as_str());
                }
            }
        }
    }
    let site = input["site"]
        .as_str()
        .and_then(|s| url::Url::parse(s).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(|u| u.origin().ascii_serialization());
    let mut target = json!({"draftId":id,"taskId":task_id.unwrap_or(id),"profileId":profile_id,"tabId":tab_id,"site":site,"desktopId":desktop_id,"slot":slot,"generation":generation});
    if let Some(root) = input["priorGuideId"].as_str() {
        let prior = super::teaching_jobs::revisions::current(conn, root, actor)?;
        if site.as_ref().is_some_and(|s| {
            !prior["allowedOrigins"]
                .as_array()
                .is_some_and(|a| a.contains(&json!(s)))
        }) {
            return Err("Choose a guide for this site".into());
        }
        target["priorGuideId"] = json!(root);
        target["baseRevision"] = prior["revision"].clone();
        if target["site"].is_null() {
            target["site"] = prior["allowedOrigins"][0].clone();
        }
    }
    conn.execute("INSERT INTO teaching_captures(id,actor,target) VALUES(?1,?2,?3) ON CONFLICT(id) DO NOTHING",params![id,actor,target.to_string()]).map_err(|e|e.to_string())?;
    let existing = draft(conn, actor, id)?;
    if ["desktopId", "generation", "slot", "tabId", "priorGuideId"]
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
        || manifest["desktopId"].as_str().is_none_or(str::is_empty)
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

pub(super) fn recording_endpoint() -> Result<url::Url, String> {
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
        if media["recordingId"] != recording {
            return Err("This teaching draft already has a different recording".into());
        }
        let dir = path.with_file_name(id);
        // Verified artifacts are atomically renamed. A lost reply can be
        // recovered even if the original recording grant has since expired.
        if dir.join("video.webm").is_file()
            && (media["narrated"] != true || dir.join("audio.webm").is_file())
        {
            return Ok(target);
        }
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
    let result = {
        let mut conn = open(&path)?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        // A renewed grant may rescue the exact same recording after a failed
        // transfer. It cannot replace an attachment or reopen a published guide.
        tx.execute("UPDATE teaching_captures SET media=?1,read_grant=?2 WHERE id=?3 AND actor=?4 AND (media IS NULL OR media=?1)",params![media.to_string(),token,id,actor]).map_err(|e|e.to_string())?;
        tx.execute("UPDATE teaching_jobs SET status='processing',failure=NULL WHERE draft=?1 AND status='failed' AND EXISTS(SELECT 1 FROM teaching_captures WHERE id=?1 AND actor=?2 AND media=?3)",params![id,actor,media.to_string()]).map_err(|e|e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        draft(&conn, actor, id)?
    };
    if result["media"] != media {
        return Err("This teaching draft already has a different recording".into());
    }
    super::teaching_jobs::retain_and_start(&path, id, &media, token).await?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Replays a task-owned native recording against the installed Remote View
    /// owner. The input contains an expiring scoped grant and stays outside Git.
    #[tokio::test]
    #[ignore = "requires a private recording acceptance fixture and its live Remote View control origin"]
    async fn teaching_capture_live_finalized_recording() {
        assert_ne!(
            std::env::var("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME").as_deref(),
            Ok("1"),
            "This qualification requires an isolated test store"
        );
        let path = std::env::var_os("AGENT_BROWSER_TEST_CAPTURE_RECEIPT")
            .expect("Set AGENT_BROWSER_TEST_CAPTURE_RECEIPT to the private receipt");
        let receipt: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let runtime = BrowserSessionSqliteStore::default_sqlite().unwrap();
        runtime
            .save_session_state(&serde_json::from_value(receipt["selected"].clone()).unwrap())
            .unwrap();
        let actor = receipt["owner"]["owner"].as_str().unwrap();
        let dispatch = super::super::workspace_siteguides::handle_workspace_siteguides;
        let draft = dispatch(&receipt["draft"], actor, None).await.unwrap();
        assert_eq!(
            draft["taskId"],
            receipt["owner"]["start"]["context"]["taskId"]
        );
        assert!(draft["profileId"].is_string());
        assert!(draft["media"].is_null());
        let mut window = receipt["draft"].clone();
        window["draftId"] = json!(uuid::Uuid::new_v4().to_string());
        window["tabId"] = json!("observed-window");
        window["windowPid"] = receipt["selected"]["browsers"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()["pid"]
            .clone();
        let observed = dispatch(&window, actor, None).await.unwrap();
        assert_eq!(observed["taskId"], draft["taskId"]);
        assert_eq!(observed["profileId"], draft["profileId"]);
        let saved = dispatch(&receipt["attached"], actor, None).await.unwrap();
        assert_eq!(
            saved["media"]["videoSha256"],
            receipt["owner"]["videoSha256"]
        );
        assert_eq!(
            saved["media"]["audioSha256"],
            receipt["owner"]["audioSha256"]
        );
        assert_eq!(saved["media"]["durationMs"], receipt["owner"]["durationMs"]);
        let status = json!({"operation":"capture_status","draftId":draft["draftId"]});
        let reopened = dispatch(&status, actor, None).await.unwrap();
        assert_eq!(reopened, saved);
        assert!(reopened.get("accessToken").is_none());
        let other = super::super::workspace_siteguides::handle_workspace_siteguides(
            &status,
            "different-fixture-operator",
            None,
        )
        .await;
        assert!(other.is_err());
    }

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
