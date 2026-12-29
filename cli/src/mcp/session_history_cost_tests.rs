//! Client-side ceiling on whole-session work for one page action (#1062).
use super::*;
use crate::native::browser_session_store::{
    session_snapshot_read_count, session_snapshot_write_count, BrowserSessionSqliteStore,
};
use agent_browser_service_model::BrowserSessionState;

// A page action reads and writes only its own rows. Never raise these.
const CLIENT_READS_PER_CLICK: usize = 0;
const CLIENT_WRITES_PER_CLICK: usize = 0;

struct OwnedProcess(std::process::Child);
impl Drop for OwnedProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn click_does_not_add_whole_session_reads_or_writes_in_the_client() {
    let root = std::env::temp_dir().join(format!("client-click-cost-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let env = crate::test_utils::EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_HOME",
        "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
    ]);
    env.set("HOME", root.to_str().unwrap());
    env.set("AGENT_BROWSER_HOME", root.to_str().unwrap());
    env.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
    let executable = root.join("chrome");
    std::fs::copy("/bin/sleep", &executable).unwrap();
    let child = OwnedProcess(
        std::process::Command::new(&executable)
            .arg("60")
            .spawn()
            .unwrap(),
    );
    let crate::process_identity::ProcessObservation::Observed(process) =
        crate::process_identity::observe_process(child.0.id())
    else {
        panic!("fixture process missing")
    };
    let mut state = serde_json::to_value(BrowserSessionState::default()).unwrap();
    state["sessions"] = json!({"task":{"id":"task","name":"cost","profileId":"p","browserId":"b","createdAtMs":1,"lastActivityAtMs":1,"expiresAtMs":0,"currentTabId":"tab"}});
    state["browsers"] = json!({"b":{"id":"b","profileId":"p","pid":child.0.id(),"cdpEndpoint":"","desktop":null,"activeSessionIds":["task"]}});
    state["tabs"] = json!({"tab":{"id":"tab","targetId":"target","browserId":"b","sessionId":"task","createdAtMs":1,"lastActivityAtMs":1}});
    state["sharedBrowserIds"] = json!(["b"]);
    state["adoptedBrowserProcessIdentities"] = json!({"b":{"profileId":"p","cdpEndpoint":"","process":{"pid":process.pid,"startToken":process.start_token,"executablePath":process.executable_path,"browserFamily":process.browser_family}}});
    let store = BrowserSessionSqliteStore::default_sqlite().unwrap();
    store
        .save_session_state(&serde_json::from_value(state).unwrap())
        .unwrap();
    let args = json!({"name":"browser_click","arguments":{"taskId":"task","selector":"#go"}});
    let click = || {
        let before = (
            session_snapshot_read_count(),
            session_snapshot_write_count(),
        );
        task_operations::with_context(Some(&args), || {
            // The tool call resolves its task before the action is sent.
            assert_eq!(workflow::task_session("task").unwrap(), "cost");
            let mut command = json!({"action":"click","selector":"#go"});
            workflow::address_task_command(&mut command, "task").unwrap();
            let response = task_operations::transport(
                command,
                task_operations_tests::owned(|sent| {
                    assert_eq!(sent["action"], "click");
                    Ok(crate::connection::Response {
                        success: true,
                        ..Default::default()
                    })
                }),
            )
            .unwrap();
            assert_eq!(response.data.unwrap()["dispatchAttempted"], true);
            Ok(Value::Null)
        })
        .unwrap();
        (
            session_snapshot_read_count() - before.0,
            session_snapshot_write_count() - before.1,
        )
    };
    assert!(!store.has_task_operations().unwrap());
    click(); // The first action also creates the operation key.
    assert!(
        store.has_task_operations().unwrap(),
        "any task's original must stop a missing key from being replaced"
    );
    let (peer, original) = store.task_operation_snapshot("peer", "absent").unwrap();
    assert!(original.is_none() && peer.view().task_operations.is_empty());
    assert!(peer.view().sessions.contains_key("task"));
    assert_eq!(
        click(),
        (CLIENT_READS_PER_CLICK, CLIENT_WRITES_PER_CLICK),
        "(whole-session reads, writes) for one click"
    );
    drop((store, child, env));
    crate::test_utils::remove_owned_fixture_dir(&root).unwrap();
}
