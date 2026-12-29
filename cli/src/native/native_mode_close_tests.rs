use super::*;

struct CloseOwner {
    active: bool,
    owner: &'static str,
    epoch: u64,
    requests: Vec<(String, Value)>,
}
impl NativeOwner for CloseOwner {
    fn request(&mut self, operation: &str, body: &Value) -> Result<Value, String> {
        self.requests.push((operation.into(), body.clone()));
        match operation {
            "observe" => Ok(
                json!({"desktopId":"viewer","generation":7,"geometry":{"current":{"width":800,"height":600}},"windows":{"windows":[{"id":11,"pid":123,"active":self.active,"x":0,"y":0,"width":800,"height":600,"processIdentity":{"pid":123,"executable":"/fixture/chrome","boot_id":"boot","start_token":"123"}}]}}),
            ),
            "control" => Ok(
                json!({"desktopId":"viewer","generation":7,"owner":self.owner,"epoch":self.epoch}),
            ),
            "window" | "input" => {
                if body["controlEpoch"] != self.epoch || self.owner != "agent" {
                    return Err("input_control_conflict".into());
                }
                if operation == "window" {
                    return Ok(json!({"operation":"window.close","generation":7,"windowId":11}));
                }
                Ok(json!({"delivery":"dispatched"}))
            }
            _ => panic!("unexpected owner operation {operation}"),
        }
    }
}
fn run(owner: &mut impl NativeOwner, command: Value) -> Result<Value, String> {
    execute(
        &RecordedProcessIdentity {
            pid: 123,
            start_token: "linux:boot:123".into(),
            executable_path: Some("/fixture/chrome".into()),
            browser_family: Some("chrome".into()),
        },
        &RemoteViewApplicationTarget {
            assignment_id: "assignment".into(),
            registration_id: "registration".into(),
            desktop_id: "lifecycle".into(),
            lifecycle_generation: 1,
            viewing_desktop_id: "viewer".into(),
            viewing_generation: 7,
        },
        &command,
        owner,
    )
}
#[test]
fn native_mode_close_fences_active_and_inactive_window_with_current_agent_epoch() {
    for active in [true, false] {
        let mut owner = CloseOwner {
            active,
            owner: "agent",
            epoch: 9,
            requests: vec![],
        };
        assert_eq!(
            run(&mut owner, json!({"action":"native_close"})).unwrap()["delivery"],
            "dispatched"
        );
        let effects: Vec<_> = owner
            .requests
            .iter()
            .filter(|(op, _)| matches!(op.as_str(), "window" | "input"))
            .collect();
        assert_eq!(effects.len(), 1);
        assert!(effects.iter().all(|(_, body)| body["controlEpoch"] == 9));
        assert_eq!(effects[0].0, "window");
        assert_eq!(effects[0].1["windowId"], 11);
        assert_eq!(
            effects[0].1["expectedProcessIdentity"]["start_token"],
            "123"
        );
        assert_eq!(effects[0].1["action"], "close");
    }
}
#[test]
fn native_mode_close_never_acquires_an_operator_lease_or_autofills_generic_input() {
    let mut owner = CloseOwner {
        active: true,
        owner: "operator",
        epoch: 9,
        requests: vec![],
    };
    assert!(run(&mut owner, json!({"action":"native_close"})).is_err());
    assert!(!owner
        .requests
        .iter()
        .any(|(op, _)| matches!(op.as_str(), "window" | "input")));
    let mut owner = CloseOwner {
        active: true,
        owner: "agent",
        epoch: 9,
        requests: vec![],
    };
    assert_eq!(
        run(
            &mut owner,
            json!({"action":"native_input","actions":[{"kind":"key","chord":"alt+F4"}]})
        )
        .unwrap_err(),
        "input_control_conflict"
    );
    assert!(!owner.requests.iter().any(|(op, _)| op == "control"));
    owner.requests.clear();
    assert!(run(
        &mut owner,
        json!({"action":"native_close","controlEpoch":8})
    )
    .is_err());
    assert!(!owner
        .requests
        .iter()
        .any(|(op, _)| matches!(op.as_str(), "window" | "input")));
}

struct ClickOwner {
    inner: CloseOwner,
    changed_before_submission: bool,
    submissions: usize,
}

impl NativeOwner for ClickOwner {
    fn request(&mut self, operation: &str, body: &Value) -> Result<Value, String> {
        self.inner.request(operation, body)
    }

    fn dispatch_input(&mut self, _: &Value, attempt: &mut InputAttempt) -> Result<Value, String> {
        let changed = "browser_native_target_changed:refresh task";
        if self.changed_before_submission {
            return Err(changed.into());
        }
        attempt.submit(|| {
            self.submissions += 1;
            Err(changed.into())
        })
    }
}

fn click_fixture() -> (ClickOwner, Value) {
    let inner = CloseOwner {
        active: true,
        owner: "agent",
        epoch: 9,
        requests: vec![],
    };
    let owner = ClickOwner {
        inner,
        changed_before_submission: false,
        submissions: 0,
    };
    let command = json!({"action":"native_input","controlEpoch":9,"actions":[{"kind":"click","x":20,"y":30,"button":1,"count":1}]});
    (owner, command)
}

#[test]
fn native_click_delivery_changed_target() {
    for (before, expected) in [(false, "unknown"), (true, "not_started")] {
        let (mut owner, command) = click_fixture();
        owner.changed_before_submission = before;
        assert_eq!(
            run(&mut owner, command).unwrap_err(),
            format!("browser_native_target_changed:refresh task;delivery={expected}")
        );
        assert_eq!(owner.submissions, usize::from(!before));
    }
}

#[test]
fn native_click_delivery_incomplete_batch() {
    for (key, value) in [
        ("count", json!(3)),
        ("button", json!(0)),
        ("x", json!(-1)),
        ("y", json!(65536)),
        ("x", json!(1.5)),
        ("extra", json!(true)),
        ("count", Value::Null),
    ] {
        let (mut owner, mut command) = click_fixture();
        let mut invalid = command["actions"][0].clone();
        if value.is_null() {
            invalid.as_object_mut().unwrap().remove(key);
        } else {
            invalid[key] = value;
        }
        command["actions"].as_array_mut().unwrap().push(invalid);
        assert!(run(&mut owner, command)
            .unwrap_err()
            .starts_with("browser_native_click_invalid"));
        assert_eq!(owner.submissions, 0);
    }
}
