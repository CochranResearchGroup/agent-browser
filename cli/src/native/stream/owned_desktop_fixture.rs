//! Published desktop custody and the Remote View reads that qualify it.
use crate::native::browser_session_store::BrowserSessionSqliteStore;
use agent_browser_service_model::{
    BrowserLaunch, BrowserLaunchCustodyStore, BrowserLaunchIntent, BrowserSessionState,
};
use serde_json::{json, Value};

pub(super) const VIEWING_GENERATION: u64 = 4;

fn contract() -> Value {
    serde_json::from_str(include_str!(
        "../../../../docs/dev/contracts/remote-view-application-r3.v1.fixture.json"
    ))
    .unwrap()
}

/// Publish `state` through the real launch custody path, so its browser owns
/// the contract fixture's assignment instead of only naming that desktop.
pub(super) fn publish(
    store: &mut BrowserSessionSqliteStore,
    expected: &BrowserSessionState,
    state: &BrowserSessionState,
    browser_id: &str,
) {
    let browser = &state.browsers[browser_id];
    let intent = BrowserLaunchIntent {
        intent_id: uuid::Uuid::new_v4().to_string(),
        profile_id: browser.profile_id.clone(),
        assignment: serde_json::from_value(contract()["assignment"].clone()).unwrap(),
    };
    store.admit_launch_intent(&intent, expected).unwrap();
    store
        .observe_launch_intent(
            &intent,
            &BrowserLaunch {
                process_identity: None,
                browser_id: browser.id.clone(),
                pid: browser.pid,
                cdp_endpoint: browser.cdp_endpoint.clone(),
                desktop: browser.desktop.clone(),
            },
        )
        .unwrap();
    store
        .publish_launch_intent(&intent, expected, state)
        .unwrap();
}

/// Answer only the two read-only requests that qualify a handoff's desktop.
pub(super) fn reply(path: &str, body: &str) -> Value {
    let body: Value = serde_json::from_str(body).unwrap();
    let mut observation = contract()["assignmentObservation"].clone();
    observation["target"]["viewingGeneration"] = VIEWING_GENERATION.into();
    let target = &observation["target"];
    let desktop = target["desktopId"].as_str().unwrap();
    if path == format!("/v1/desktops/{desktop}/join") {
        assert_eq!(body["expectedGeneration"], target["lifecycleGeneration"]);
        return json!({
            "schemaVersion":1,"operation":"desktop.join","desktopId":desktop,
            "generation":target["lifecycleGeneration"],
            "viewingDesktopId":target["viewingDesktopId"],
            "viewingGeneration":VIEWING_GENERATION,"publicRoute":"/1"
        });
    }
    assert_eq!(path, "/v1/consumer");
    assert_eq!(body["request"]["operation"], "observe_assignment");
    observation
}
