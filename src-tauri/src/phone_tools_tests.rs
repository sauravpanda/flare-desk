use super::*;
use serde_json::json;
use tauri_plugin_phone::{
    fake::{node, FakeAction},
    Bounds, FakePhone, Node,
};

fn call(name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: "c1".into(),
        name: name.into(),
        arguments,
    }
}
fn bounds(left: i32, top: i32, right: i32, bottom: i32) -> Bounds {
    Bounds {
        left,
        top,
        right,
        bottom,
    }
}
fn messaging_phone() -> FakePhone {
    FakePhone::new()
        .with_installed(&["com.example.messages", "com.android.settings"])
        .with_screen(
            "com.example.messages",
            vec![
                node("FrameLayout", None, bounds(0, 0, 1080, 2400)),
                Node {
                    editable: true,
                    focusable: true,
                    focused: true,
                    ..node("EditText", Some(""), bounds(40, 2200, 900, 2300))
                },
                Node {
                    clickable: true,
                    description: Some("Send".into()),
                    ..node("ImageButton", None, bounds(920, 2200, 1040, 2300))
                },
                Node {
                    clickable: true,
                    ..node("Button", Some("Attach"), bounds(40, 2100, 300, 2180))
                },
            ],
        )
}
fn session() -> PhoneSession {
    PhoneSession {
        package: "com.example.messages".into(),
    }
}

#[test]
fn registry_splits_reads_from_writes() {
    let specs = registry();
    let reads: Vec<_> = specs
        .iter()
        .filter(|s| s.scope == ToolScope::Read)
        .map(|s| s.name.as_str())
        .collect();
    let writes: Vec<_> = specs
        .iter()
        .filter(|s| s.scope == ToolScope::Write)
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(reads, ["phone_read_screen", "phone_screenshot"]);
    assert_eq!(
        writes,
        [
            "phone_tap",
            "phone_type",
            "phone_swipe",
            "phone_press",
            "phone_launch"
        ]
    );
    for spec in &specs {
        assert!(spec.parameters["type"] == "object", "{}", spec.name);
        assert!(spec.name.starts_with("phone_"));
    }
    // The shared prompt builder renders these with the phone's own introduction.
    let prompt = super::prompt(&specs);
    assert!(prompt.contains("phone_read_screen") && prompt.contains("<tool_call>"));
    assert!(prompt.contains("Android phone") && !prompt.contains("shared folder"));
    assert!(prompt.contains("{\"name\": \"phone_read_screen\", \"arguments\": {}}"));
    // Optional arguments are listed too, so the model knows they exist.
    assert!(
        prompt.contains("- phone_type(text, append?, node?):"),
        "{prompt}"
    );
}

#[test]
fn parse_rejects_what_the_model_got_wrong() {
    let unknown = parse(&call("phone_shell", json!({}))).unwrap_err();
    assert!(unknown.contains("Unknown tool") && unknown.contains("phone_read_screen"));
    assert!(parse(&call("", json!({}))).is_err());
    assert!(parse(&call("phone_tap", json!([]))).is_err());
    let neither = parse(&call("phone_tap", json!({}))).unwrap_err();
    assert!(neither.contains("either \"node\""));
    let both = parse(&call("phone_tap", json!({"node": 1, "x": 2, "y": 3}))).unwrap_err();
    assert!(both.contains("either"));
    assert!(parse(&call("phone_tap", json!({"x": -5, "y": 3})))
        .unwrap_err()
        .contains("Coordinates"));
    assert!(parse(&call("phone_tap", json!({"node": "3"}))).is_err());
    assert!(parse(&call("phone_type", json!({})))
        .unwrap_err()
        .contains("\"text\""));
    assert!(
        parse(&call("phone_type", json!({"text": "a".repeat(3000)})))
            .unwrap_err()
            .contains("longer")
    );
    assert!(parse(&call("phone_swipe", json!({"from": {"x": 0, "y": 0}}))).is_err());
    assert!(parse(&call(
        "phone_swipe",
        json!({"from": {"x": 0, "y": 0}, "to": {"x": 0, "y": 0}})
    ))
    .is_err());
    assert!(parse(&call("phone_press", json!({"key": "power"})))
        .unwrap_err()
        .contains("back, home or recents"));
    assert!(parse(&call("phone_launch", json!({"package": "settings"})))
        .unwrap_err()
        .contains("package name"));
    assert!(parse(&call(
        "phone_launch",
        json!({"package": "com.android.settings && rm -rf /"})
    ))
    .is_err());
    assert!(parse(&call("phone_read_screen", json!({"maxNodes": 0})))
        .unwrap_err()
        .contains("maxNodes"));
}

#[test]
fn parse_accepts_well_formed_calls() {
    assert_eq!(
        parse(&call("phone_tap", json!({"node": 2, "generation": 1}))).unwrap(),
        PhoneAction::Tap(Tap {
            target: Target::Node {
                id: 2,
                generation: Some(1)
            },
            long_press: false
        })
    );
    assert_eq!(
        parse(&call(
            "phone_tap",
            json!({"x": 10, "y": 20, "longPress": true})
        ))
        .unwrap(),
        PhoneAction::Tap(Tap {
            target: Target::Point { x: 10, y: 20 },
            long_press: true
        })
    );
    match parse(&call("phone_read_screen", json!({"maxNodes": 40}))).unwrap() {
        PhoneAction::ReadScreen(options) => {
            assert_eq!((options.max_nodes, options.max_depth), (40, 24))
        }
        other => panic!("{other:?}"),
    }
    match parse(&call(
        "phone_swipe",
        json!({"from": {"x": 500, "y": 1800}, "to": {"x": 500, "y": 400}}),
    ))
    .unwrap()
    {
        PhoneAction::Swipe(swipe) => assert_eq!(swipe.duration_ms, 300),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        parse(&call("phone_press", json!({"key": "back"}))).unwrap(),
        PhoneAction::Press(Key::Back)
    );
    assert_eq!(
        parse(&call(
            "phone_launch",
            json!({"package": "com.android.settings"})
        ))
        .unwrap(),
        PhoneAction::Launch("com.android.settings".into())
    );
    assert_eq!(
        parse(&call("phone_screenshot", json!({}))).unwrap().scope(),
        ToolScope::Read
    );
}

#[test]
fn reads_and_plain_screen_actions_need_no_approval() {
    let phone = messaging_phone();
    let tree = phone.tree(&TreeOptions::default()).unwrap();
    let attach = tree
        .nodes
        .iter()
        .find(|n| n.text.as_deref() == Some("Attach"))
        .unwrap();
    for (action, target) in [
        (parse(&call("phone_read_screen", json!({}))).unwrap(), None),
        (
            parse(&call("phone_tap", json!({"node": attach.id}))).unwrap(),
            Some(attach),
        ),
        (
            parse(&call("phone_type", json!({"text": "hello"}))).unwrap(),
            None,
        ),
        (
            parse(&call("phone_press", json!({"key": "back"}))).unwrap(),
            None,
        ),
        (
            parse(&call(
                "phone_launch",
                json!({"package": "com.example.messages"}),
            ))
            .unwrap(),
            None,
        ),
    ] {
        assert_eq!(
            action.approval_reason(&session(), target),
            None,
            "{action:?}"
        );
    }
}

#[test]
fn leaving_the_app_or_tapping_send_needs_approval() {
    let phone = messaging_phone();
    let tree = phone.tree(&TreeOptions::default()).unwrap();
    let send = tree
        .nodes
        .iter()
        .find(|n| n.description.as_deref() == Some("Send"))
        .unwrap();
    let tap = parse(&call(
        "phone_tap",
        json!({"node": send.id, "generation": tree.generation}),
    ))
    .unwrap();
    let reason = tap.approval_reason(&session(), Some(send)).unwrap();
    assert!(reason.contains("send a message"), "{reason}");

    let launch = parse(&call(
        "phone_launch",
        json!({"package": "com.android.settings"}),
    ))
    .unwrap();
    assert!(launch
        .approval_reason(&session(), None)
        .unwrap()
        .contains("another app"));
    let home = parse(&call("phone_press", json!({"key": "home"}))).unwrap();
    assert!(home
        .approval_reason(&session(), None)
        .unwrap()
        .contains("home"));
    let recents = parse(&call("phone_press", json!({"key": "recents"}))).unwrap();
    assert!(recents.approval_reason(&session(), None).is_some());

    // A word inside another word is not a match: "sender" is not "send".
    let sender = Node {
        text: Some("Sender name".into()),
        ..Node::default()
    };
    assert_eq!(tap.approval_reason(&session(), Some(&sender)), None);
}

#[test]
fn execute_runs_the_action_and_reports_the_result() {
    let phone = messaging_phone();
    let read = execute(
        &phone,
        &parse(&call("phone_read_screen", json!({"maxNodes": 2}))).unwrap(),
    )
    .unwrap();
    assert_eq!(read["nodes"].as_array().unwrap().len(), 2);
    assert_eq!(read["truncated"], true);
    assert_eq!(read["package"], "com.example.messages");

    let typed = execute(
        &phone,
        &parse(&call("phone_type", json!({"text": "on my way"}))).unwrap(),
    )
    .unwrap();
    assert_eq!(typed["performed"], true);
    assert_eq!(phone.node_text(1).as_deref(), Some("on my way"));

    let tapped = execute(
        &phone,
        &parse(&call("phone_tap", json!({"node": 2}))).unwrap(),
    )
    .unwrap();
    assert_eq!(tapped["detail"], "click action");

    let shot = execute(
        &phone,
        &parse(&call("phone_screenshot", json!({}))).unwrap(),
    )
    .unwrap();
    assert_eq!(shot["shownToUser"], true);
    assert!(
        shot.get("base64").is_none(),
        "image bytes never reach the model"
    );

    execute(
        &phone,
        &parse(&call(
            "phone_launch",
            json!({"package": "com.android.settings"}),
        ))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        phone.actions(),
        vec![
            FakeAction::TypeText(TypeText {
                text: "on my way".into(),
                node: None,
                append: false
            }),
            FakeAction::Tap(Tap {
                target: Target::Node {
                    id: 2,
                    generation: None
                },
                long_press: false
            }),
            FakeAction::Launch("com.android.settings".into()),
        ]
    );
}

#[test]
fn execute_explains_failures_in_words_for_the_model() {
    let off = FakePhone::disabled();
    let error = execute(&off, &parse(&call("phone_read_screen", json!({}))).unwrap()).unwrap_err();
    assert!(error.contains("accessibility service is off"));
    let phone = messaging_phone();
    let missing = execute(
        &phone,
        &parse(&call(
            "phone_launch",
            json!({"package": "com.example.absent"}),
        ))
        .unwrap(),
    )
    .unwrap_err();
    assert!(missing.contains("not installed") || missing.contains("No launchable app"));
    let stale = execute(
        &phone,
        &parse(&call("phone_tap", json!({"node": 2, "generation": 7}))).unwrap(),
    )
    .unwrap_err();
    assert!(stale.contains("read again"));
    // The folder tools' renderer bounds every result the same way.
    let (text, is_error) = crate::tools::render(&Err(stale));
    assert!(is_error && text.contains("read again"));
}
