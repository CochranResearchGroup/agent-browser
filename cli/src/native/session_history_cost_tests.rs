//! Runtime-host ceiling on whole-session work for one page action (#1062).
use super::super::browser_session_store::{
    session_snapshot_read_count, session_snapshot_write_count,
};
use super::*;

// Current cost, not a target. Lower these with each P320 cutover; the last
// ticket sets both to zero. Never raise them.
//
// Reads: four refreshes before the action, then one before and one after saving
// the new activity time.
const HOST_READS_PER_CLICK: usize = 6;
const HOST_WRITES_PER_CLICK: usize = 1;

#[test]
fn click_does_not_add_whole_session_reads_or_writes_in_the_host() {
    let fixture = Fixture::new();
    let mut host = fixture.host(Mode::Success, Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    host.open(OpenBrowserSession::exact_profile("Alice", "profile-a", 100))
        .unwrap();
    let mut click = |at: u64| {
        let before = (
            session_snapshot_read_count(),
            session_snapshot_write_count(),
        );
        let reply = host
            .execute_managed_command(
                "Alice",
                &serde_json::json!({"action":"click", "selector":"#go", "activityAtMs":at}),
            )
            .unwrap()
            .unwrap();
        assert_eq!(reply["success"], true, "{reply}");
        (
            session_snapshot_read_count() - before.0,
            session_snapshot_write_count() - before.1,
        )
    };
    click(101); // The first action also attaches the tab.
    assert_eq!(
        click(102),
        (HOST_READS_PER_CLICK, HOST_WRITES_PER_CLICK),
        "(whole-session reads, writes) for one click; lower the ceiling if this fell"
    );
}
