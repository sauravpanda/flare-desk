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
const APP: &str = "com.example.messages";
const READ: &str = "phone_read_screen";

/// A session that has just read `nodes` in its app, and its phone.
fn screen(nodes: Vec<Node>) -> (PhoneSession, FakePhone) {
    let phone = FakePhone::new().with_screen(APP, nodes);
    (read_session(&phone), phone)
}
fn read_session(phone: &FakePhone) -> PhoneSession {
    let mut session = PhoneSession::new(APP);
    read(&mut session, phone);
    session
}
fn read(session: &mut PhoneSession, phone: &FakePhone) -> Value {
    session
        .execute(phone, &parse(&call(READ, json!({}))).unwrap(), None)
        .unwrap()
}
fn check(session: &PhoneSession, name: &str, arguments: Value) -> Option<String> {
    session
        .check(&parse(&call(name, arguments)).unwrap())
        .unwrap()
}
fn button(label: Option<&str>) -> Node {
    Node {
        clickable: true,
        ..node("Button", label, bounds(0, 200, 500, 300))
    }
}
fn child(parent: u32, node: Node) -> Node {
    Node {
        parent: Some(parent),
        depth: 1,
        ..node
    }
}
/// Whether tapping node 0 of this screen asks first, by id and by point.
fn asks(nodes: Vec<Node>) -> bool {
    let (session, _) = screen(nodes);
    let by_node = check(&session, "phone_tap", json!({"node": 0, "generation": 1}));
    let by_point = check(
        &session,
        "phone_tap",
        json!({"x": 10, "y": 210, "generation": 1}),
    );
    assert_eq!(
        by_node.is_some(),
        by_point.is_some(),
        "{by_node:?} {by_point:?}"
    );
    by_node.is_some()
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
        prompt.contains("- phone_type(text, node, generation, append?):"),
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
    assert!(parse(&call(
        "phone_tap",
        json!({"x": -5, "y": 3, "generation": 1})
    ))
    .unwrap_err()
    .contains("Coordinates"));
    assert!(parse(&call("phone_tap", json!({"node": "3"}))).is_err());
    assert!(parse(&call("phone_type", json!({"generation": 1})))
        .unwrap_err()
        .contains("\"text\""));
    assert!(parse(&call(
        "phone_type",
        json!({"text": "a".repeat(3000), "node": 1, "generation": 1})
    ))
    .unwrap_err()
    .contains("longer"));
    assert!(parse(&call(
        "phone_swipe",
        json!({"from": {"x": 0, "y": 0}, "generation": 1})
    ))
    .is_err());
    // Every action on the screen says which read it was decided from.
    for (name, arguments) in [
        ("phone_tap", json!({"node": 1})),
        ("phone_tap", json!({"x": 1, "y": 1})),
        ("phone_tap", json!({"node": 1, "generation": -1})),
        ("phone_type", json!({"text": "a", "node": 1})),
        (
            "phone_swipe",
            json!({"from": {"x": 0, "y": 0}, "to": {"x": 0, "y": 900}}),
        ),
        ("phone_press", json!({"key": "back"})),
    ] {
        let error = parse(&call(name, arguments)).unwrap_err();
        assert!(error.contains("generation"), "{name}: {error}");
    }
    let no_field = parse(&call("phone_type", json!({"text": "a", "generation": 1}))).unwrap_err();
    assert!(no_field.contains("\"node\""), "{no_field}");
    // A swipe that would act as a tap.
    assert!(parse(&call(
        "phone_swipe",
        json!({"from": {"x": 5, "y": 5}, "to": {"x": 6, "y": 5}, "generation": 1})
    ))
    .unwrap_err()
    .contains("acts as a tap"));
    assert!(parse(&call(
        "phone_swipe",
        json!({"from": {"x": 0, "y": 0}, "to": {"x": 0, "y": 0}, "generation": 1})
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
            target: Target::Node { id: 2 },
            generation: 1,
            long_press: false
        })
    );
    assert_eq!(
        parse(&call(
            "phone_tap",
            json!({"x": 10, "y": 20, "generation": 1, "longPress": true})
        ))
        .unwrap(),
        PhoneAction::Tap(Tap {
            target: Target::Point { x: 10, y: 20 },
            generation: 1,
            long_press: true
        })
    );
    // The other limits are not the model's: a text limit of 1 would hide the
    // labels the approval rule reads.
    let read = json!({"maxNodes": 40, "maxTextChars": 1, "maxDepth": 1});
    match parse(&call(READ, read)).unwrap() {
        PhoneAction::ReadScreen(options) => assert_eq!(
            options,
            TreeOptions {
                max_nodes: 40,
                ..TreeOptions::default()
            }
        ),
        other => panic!("{other:?}"),
    }
    match parse(&call(
        "phone_swipe",
        json!({"from": {"x": 500, "y": 1800}, "to": {"x": 500, "y": 400}, "generation": 1}),
    ))
    .unwrap()
    {
        PhoneAction::Swipe(swipe) => assert_eq!(swipe.duration_ms, 300),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        parse(&call(
            "phone_press",
            json!({"key": "back", "generation": 3})
        ))
        .unwrap(),
        PhoneAction::Press(Press {
            key: Key::Back,
            generation: Some(3)
        })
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
    let mut phone_nodes = vec![Node {
        scrollable: true,
        ..node("RecyclerView", None, bounds(0, 0, 1080, 2400))
    }];
    phone_nodes.push(child(0, button(Some("Attach"))));
    phone_nodes.push(child(
        0,
        Node {
            editable: true,
            hint: Some("Message".into()),
            // What was typed is not a label.
            text: Some("please call me, señor".into()),
            ..node("EditText", None, bounds(0, 400, 500, 500))
        },
    ));
    let (session, _) = screen(phone_nodes);
    for (name, arguments) in [
        (READ, json!({})),
        ("phone_screenshot", json!({})),
        ("phone_tap", json!({"node": 1, "generation": 1})),
        ("phone_tap", json!({"x": 10, "y": 250, "generation": 1})),
        (
            "phone_type",
            json!({"text": "hello", "node": 2, "generation": 1}),
        ),
        (
            "phone_swipe",
            json!({"from": {"x": 500, "y": 1800}, "to": {"x": 500, "y": 600}, "generation": 1}),
        ),
        ("phone_press", json!({"key": "back", "generation": 1})),
        ("phone_launch", json!({"package": APP})),
    ] {
        assert_eq!(check(&session, name, arguments), None, "{name}");
    }
}

#[test]
fn leaving_the_app_needs_approval() {
    let session = PhoneSession::new(APP);
    for (name, arguments, words) in [
        (
            "phone_launch",
            json!({"package": "com.android.settings"}),
            "another app",
        ),
        ("phone_press", json!({"key": "home"}), "home"),
        ("phone_press", json!({"key": "recents"}), "switcher"),
    ] {
        let reason = check(&session, name, arguments).unwrap();
        assert!(reason.contains(words), "{reason}");
    }
}

#[test]
fn sensitive_labels_need_approval_however_they_are_reached() {
    let phone = messaging_phone();
    let session = read_session(&phone);
    // "Send" by node id, by the center of its bounds, and by long press.
    for arguments in [
        json!({"node": 2, "generation": 1}),
        json!({"x": 980, "y": 2250, "generation": 1}),
        json!({"node": 2, "generation": 1, "longPress": true}),
    ] {
        let reason = check(&session, "phone_tap", arguments).unwrap();
        assert!(reason.contains("\"Send\"") && reason.contains("send a message"));
    }

    // The label sits on a child, or the button around the tapped child.
    let label = |text| child(0, node("TextView", Some(text), bounds(0, 200, 500, 300)));
    assert!(asks(vec![button(None), label("Send")]));
    let (session, _) = screen(vec![
        button(Some("Pay now")),
        child(0, node("ImageView", None, bounds(0, 200, 500, 300))),
    ]);
    let reason = check(&session, "phone_tap", json!({"node": 1, "generation": 1})).unwrap();
    assert!(reason.contains("pay or order"), "{reason}");
    assert!(!asks(vec![button(None), label("Alice")]));

    for text in [
        "SEND",
        "Check out",
        "OK",
        "Enviar",
        "Senden",
        "送信",
        "Отправить",
        "Señor",
        // Clipped: the rest may say anything.
        "Read more…",
        // Not words at all.
        "➤",
        "",
        "\u{e163}",
    ] {
        assert!(asks(vec![button(Some(text))]), "{text:?}");
    }
    assert!(asks(vec![button(None)]));
    // A word inside another word is not a match: "sender" is not "send".
    for text in ["Sender name", "Network & internet", "Chat 3"] {
        assert!(!asks(vec![button(Some(text))]), "{text:?}");
    }
}

#[test]
fn ids_that_name_a_sensitive_action_need_approval() {
    let with_id = |id: &str| {
        asks(vec![Node {
            resource_id: Some(id.into()),
            ..button(Some("Go"))
        }])
    };
    for id in [
        "a.b:id/btnSend",
        "a.b:id/btnsend",
        "a.b:id/sendbtn",
        "a.b:id/send_button",
        "a.b:id/btnok",
        "a.b:id/paynow",
        "a.b:id/placeorderview",
        "submit-order",
    ] {
        assert!(with_id(id), "{id}");
    }
    // The app's own package name says nothing about the button.
    for id in ["com.sendit.pay:id/avatar", "a.b:id/token", "a.b:id/parent"] {
        assert!(!with_id(id), "{id}");
    }
}

#[test]
fn a_tap_whose_target_is_unclear_needs_approval() {
    // Nothing clickable there, by point or by a plain label.
    let text = node("TextView", Some("Total"), bounds(0, 200, 500, 300));
    assert!(asks(vec![text.clone()]));
    // Two overlapping buttons: either may get the touch.
    let (session, _) = screen(vec![button(Some("Alice")), button(Some("Delete"))]);
    let point = json!({"x": 10, "y": 210, "generation": 1});
    assert!(check(&session, "phone_tap", point.clone()).is_some());
    // A text nobody made clickable, drawn over a harmless button.
    let over = Node {
        text: Some("Buy".into()),
        ..text
    };
    let (session, _) = screen(vec![button(Some("Alice")), over]);
    assert!(check(&session, "phone_tap", point.clone()).is_some());

    // A read cut short may have missed what is really there.
    let phone = FakePhone::new().with_screen(APP, vec![button(Some("Alice")), button(None)]);
    let sending = FakePhone::new().with_screen(APP, vec![button(Some("Send")), button(None)]);
    let mut session = PhoneSession::new(APP);
    let short = parse(&call(READ, json!({"maxNodes": 1}))).unwrap();
    session.execute(&phone, &short, None).unwrap();
    let reason = check(&session, "phone_tap", point.clone()).unwrap();
    assert!(reason.contains("Only part"), "{reason}");
    // What it did find is still named.
    session.execute(&sending, &short, None).unwrap();
    let reason = check(&session, "phone_tap", point).unwrap();
    assert!(
        reason.contains("\"Send\"") && reason.contains("Only part"),
        "{reason}"
    );
}

#[test]
fn only_plain_scrolling_swipes_run_at_once() {
    let list = |scrollable| Node {
        scrollable,
        ..node("RecyclerView", None, bounds(0, 0, 1080, 2400))
    };
    let swipe = |nodes, from: (i32, i32), to: (i32, i32)| {
        let (session, _) = screen(nodes);
        check(
            &session,
            "phone_swipe",
            json!({"from": {"x": from.0, "y": from.1}, "to": {"x": to.0, "y": to.1}, "generation": 1}),
        )
    };
    let up = ((250, 1800), (250, 600));
    assert_eq!(swipe(vec![list(true)], up.0, up.1), None);
    for (nodes, from, to, words) in [
        (vec![list(false)], up.0, up.1, "does not scroll"),
        (vec![list(true)], (100, 900), (900, 900), "sideways"),
        (vec![list(true)], (500, 2390), (500, 900), "edge"),
        (vec![list(true)], (500, 5), (500, 900), "edge"),
        (
            vec![list(true), child(0, button(Some("Delete")))],
            (250, 250),
            (250, 900),
            "may send",
        ),
    ] {
        let reason = swipe(nodes, from, to).unwrap();
        assert!(reason.contains(words), "{reason}");
    }
}

#[test]
fn typing_needs_approval_unless_the_field_is_known() {
    let field = |hint: Option<&str>| Node {
        editable: true,
        hint: hint.map(Into::into),
        ..node("EditText", Some("typed before"), bounds(0, 200, 500, 300))
    };
    let typing = |field: Node| {
        let (session, _) = screen(vec![field]);
        let input = json!({"text": "x", "node": 0, "generation": 1});
        check(&session, "phone_type", input)
    };
    assert_eq!(typing(field(Some("Search"))), None);
    let password = Node {
        password: true,
        ..field(Some("Search"))
    };
    assert!(typing(password).unwrap().contains("password"));
    assert!(typing(field(None)).unwrap().contains("without a label"));
    assert!(typing(field(Some("Transfer amount"))).is_some());
    assert!(typing(field(Some("金額"))).is_some());
}

#[test]
fn an_action_needs_a_fresh_read_of_the_sessions_app() {
    let phone = messaging_phone();
    let tap = |generation: u64| {
        parse(&call(
            "phone_tap",
            json!({"node": 3, "generation": generation}),
        ))
        .unwrap()
    };
    let mut session = PhoneSession::new(APP);
    assert!(session
        .check(&tap(0))
        .unwrap_err()
        .contains("Read the screen"));
    assert_eq!(read(&mut session, &phone)["generation"], 1);
    assert!(session.check(&tap(0)).is_err(), "not the latest read");
    session.execute(&phone, &tap(1), None).unwrap();
    assert!(session.check(&tap(1)).is_err(), "used up by the first tap");

    // Another app in front: its content is not read, and nothing can be done
    // there until the session's app is back.
    phone.show("com.example.bank", vec![button(Some("Alice"))]);
    let other = read(&mut session, &phone);
    assert_eq!(other["package"], "com.example.bank");
    assert_eq!(other["nodes"], json!([]));
    for generation in 0..4 {
        assert!(session.check(&tap(generation)).is_err());
    }
    let back = parse(&call(
        "phone_press",
        json!({"key": "back", "generation": 2}),
    ))
    .unwrap();
    assert!(session.check(&back).is_err());
    assert_eq!(phone.actions().len(), 1);

    // It came to the front after the read: the phone refuses.
    let phone = messaging_phone();
    let mut session = read_session(&phone);
    phone.show("com.example.bank", vec![button(Some("Alice"))]);
    let error = session.execute(&phone, &tap(1), None).unwrap_err();
    assert!(error.contains("came to the front"), "{error}");
    assert!(phone.actions().is_empty());
}

#[test]
fn execute_refuses_what_was_not_approved() {
    let phone = messaging_phone();
    let mut session = read_session(&phone);
    let send = parse(&call("phone_tap", json!({"node": 2, "generation": 1}))).unwrap();
    let reason = session.check(&send).unwrap().unwrap();
    for approved in [None, Some("Opens another app.")] {
        let error = session.execute(&phone, &send, approved).unwrap_err();
        assert!(error.contains("approval"), "{error}");
    }
    assert!(phone.actions().is_empty());
    session.execute(&phone, &send, Some(&reason)).unwrap();
    assert_eq!(phone.actions().len(), 1);
}

#[test]
fn execute_runs_the_action_and_reports_the_result() {
    let phone = messaging_phone();
    let mut session = read_session(&phone);
    let mut run = |name: &str, arguments: Value| {
        let action = parse(&call(name, arguments)).unwrap();
        let reason = session.check(&action).unwrap();
        session.execute(&phone, &action, reason.as_deref()).unwrap()
    };
    let screen = run(READ, json!({"maxNodes": 2}));
    assert_eq!(screen["nodes"].as_array().unwrap().len(), 2);
    assert_eq!(screen["truncated"], true);
    assert_eq!(screen["package"], APP);

    let shot = run("phone_screenshot", json!({}));
    assert_eq!(shot["shownToUser"], true);
    assert!(
        shot.get("base64").is_none(),
        "image bytes never reach the model"
    );

    // A screenshot does not use the read up.
    let input = json!({"text": "on my way", "node": 1, "generation": screen["generation"]});
    assert_eq!(run("phone_type", input)["performed"], true);
    assert_eq!(phone.node_text(1).as_deref(), Some("on my way"));

    let generation = run(READ, json!({}))["generation"].clone();
    let tapped = run("phone_tap", json!({"node": 3, "generation": generation}));
    assert_eq!(tapped["detail"], "click action");
    run("phone_launch", json!({"package": "com.android.settings"}));
    assert!(matches!(
        phone.actions()[..],
        [
            FakeAction::TypeText(_),
            FakeAction::Tap(_),
            FakeAction::Launch(_)
        ]
    ));
}

#[test]
fn execute_explains_failures_in_words_for_the_model() {
    let off = FakePhone::disabled();
    let mut session = PhoneSession::new(APP);
    let error = session
        .execute(&off, &parse(&call(READ, json!({}))).unwrap(), None)
        .unwrap_err();
    assert!(error.contains("accessibility service is off"));
    let absent = parse(&call(
        "phone_launch",
        json!({"package": "com.example.absent"}),
    ))
    .unwrap();
    let reason = session.check(&absent).unwrap();
    let missing = session
        .execute(&messaging_phone(), &absent, reason.as_deref())
        .unwrap_err();
    assert!(missing.contains("No launchable app"));
    // The folder tools' renderer bounds every result the same way.
    let (text, is_error) = crate::tools::render(&Err(missing));
    assert!(is_error && text.contains("No launchable app"));
}
