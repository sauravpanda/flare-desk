use crate::fake::{node, FakeAction};
use crate::*;

fn bounds(left: i32, top: i32, right: i32, bottom: i32) -> Bounds {
    Bounds {
        left,
        top,
        right,
        bottom,
    }
}
fn back(generation: u64) -> Press {
    Press {
        key: Key::Back,
        generation: Some(generation),
    }
}
/// Reads the screen and returns the generation an action needs.
fn read(phone: &FakePhone) -> u64 {
    phone.tree(&TreeOptions::default()).unwrap().generation
}
/// A settings-like screen: a title, a search field and two buttons.
fn settings_phone() -> FakePhone {
    FakePhone::new()
        .with_installed(&["com.android.settings", "com.flarellm.desk"])
        .with_screen(
            "com.android.settings",
            vec![
                node("FrameLayout", None, bounds(0, 0, 1080, 2400)),
                Node {
                    depth: 1,
                    parent: Some(0),
                    ..node("TextView", Some("Settings"), bounds(40, 100, 600, 180))
                },
                Node {
                    depth: 1,
                    parent: Some(0),
                    editable: true,
                    focusable: true,
                    focused: true,
                    resource_id: Some("com.android.settings:id/search".into()),
                    ..node("EditText", Some(""), bounds(40, 200, 1040, 300))
                },
                Node {
                    depth: 1,
                    parent: Some(0),
                    clickable: true,
                    ..node(
                        "Button",
                        Some("Network & internet"),
                        bounds(40, 400, 1040, 520),
                    )
                },
                Node {
                    depth: 2,
                    parent: Some(3),
                    ..node(
                        "TextView",
                        Some("Wi‑Fi, mobile, data usage, and hotspot"),
                        bounds(40, 460, 1040, 520),
                    )
                },
                Node {
                    depth: 1,
                    parent: Some(0),
                    password: true,
                    editable: true,
                    description: Some("hunter2".into()),
                    hint: Some("hunter2".into()),
                    ..node("EditText", Some("hunter2"), bounds(40, 600, 1040, 700))
                },
            ],
        )
}

#[test]
fn status_reports_the_service_and_foreground_app() {
    let phone = settings_phone();
    let status = phone.status().unwrap();
    assert!(status.supported && status.service_enabled);
    assert_eq!(
        status.foreground_package.as_deref(),
        Some("com.android.settings")
    );
    phone.set_enabled(false);
    assert!(!phone.status().unwrap().service_enabled);
}

#[test]
fn a_disabled_service_blocks_everything_but_status_and_the_permission_prompt() {
    let phone = FakePhone::disabled();
    assert!(matches!(
        phone.tree(&TreeOptions::default()),
        Err(Error::ServiceNotEnabled)
    ));
    assert!(matches!(
        phone.tap(&Tap {
            target: Target::Point { x: 1, y: 1 },
            generation: 1,
            long_press: false
        }),
        Err(Error::ServiceNotEnabled)
    ));
    assert!(matches!(
        phone.press(&back(1)),
        Err(Error::ServiceNotEnabled)
    ));
    assert!(phone.status().is_ok());
    assert!(phone.request_permission().is_ok());
    assert_eq!(phone.actions(), vec![FakeAction::RequestPermission]);
}

#[test]
fn tree_is_bounded_and_hides_passwords() {
    let phone = settings_phone();
    let tree = phone.tree(&TreeOptions::default()).unwrap();
    assert_eq!(tree.generation, 1);
    assert_eq!(tree.nodes.len(), 6);
    assert!(!tree.truncated);
    let password = tree.nodes.iter().find(|n| n.password).unwrap();
    assert_eq!(
        (&password.text, &password.description, &password.hint),
        (&None, &None, &None),
        "password text never leaves the phone"
    );

    let short = phone
        .tree(&TreeOptions {
            max_depth: 2,
            max_nodes: 3,
            max_text_chars: 7,
            ..TreeOptions::default()
        })
        .unwrap();
    assert_eq!(short.generation, 2);
    assert_eq!(short.nodes.len(), 3);
    assert!(short.truncated);
    assert_eq!(short.nodes[1].text.as_deref(), Some("Setting"));
    assert!(short.nodes.iter().all(|n| n.depth < 2));
}

#[test]
fn tree_options_are_range_checked() {
    let phone = settings_phone();
    for options in [
        TreeOptions {
            max_depth: 0,
            ..Default::default()
        },
        TreeOptions {
            max_nodes: MAX_TREE_NODES + 1,
            ..Default::default()
        },
        TreeOptions {
            max_text_chars: 0,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            phone.tree(&options),
            Err(Error::InvalidArgument(_))
        ));
    }
}

fn tap_node(id: u32, generation: u64) -> Tap {
    Tap {
        target: Target::Node { id },
        generation,
        long_press: false,
    }
}
fn failed_with(result: Result<ActionResult>, words: &str) {
    match result {
        Err(Error::Failed(m)) => assert!(m.contains(words), "{m}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn tap_prefers_the_click_action_and_checks_node_ids() {
    let phone = settings_phone();
    let result = phone.tap(&tap_node(3, read(&phone))).unwrap();
    assert_eq!(result.detail.as_deref(), Some("click action"));
    // A plain text view is tapped at its center with a gesture.
    let label = phone.tap(&tap_node(1, read(&phone))).unwrap();
    assert_eq!(label.detail.as_deref(), Some("gesture"));
    failed_with(phone.tap(&tap_node(99, read(&phone))), "Node 99");
    assert_eq!(phone.actions().len(), 2);
}

#[test]
fn an_action_needs_the_latest_read_and_uses_it_up() {
    let phone = settings_phone();
    failed_with(phone.tap(&tap_node(3, 0)), "out of date");
    let old = read(&phone);
    let latest = read(&phone);
    failed_with(phone.tap(&tap_node(3, old)), "out of date");
    phone.tap(&tap_node(3, latest)).unwrap();
    failed_with(phone.tap(&tap_node(3, latest)), "out of date");
    failed_with(phone.press(&back(latest)), "out of date");
    assert_eq!(phone.actions().len(), 1);
}

#[test]
fn an_action_fails_when_the_screen_is_not_what_was_read() {
    let rows = |label: &str| {
        vec![Node {
            clickable: true,
            ..node("Button", Some(label), bounds(0, 0, 500, 100))
        }]
    };
    let phone = FakePhone::new().with_screen("com.example.list", rows("Alice"));
    // The same slot now shows another row.
    let generation = read(&phone);
    phone.show("com.example.list", rows("Bob"));
    failed_with(phone.tap(&tap_node(0, generation)), "changed");
    let generation = read(&phone);
    phone.show("com.example.list", rows("Carol"));
    let point = Tap {
        target: Target::Point { x: 5, y: 5 },
        ..tap_node(0, generation)
    };
    failed_with(phone.tap(&point), "changed");
    // Another app with an identical screen.
    let generation = read(&phone);
    phone.show("com.example.other", rows("Carol"));
    failed_with(phone.tap(&tap_node(0, generation)), "came to the front");
    assert!(phone.actions().is_empty());
}

#[test]
fn a_point_is_checked_against_the_whole_row_around_it() {
    // The label covers only the left end of a row that is touched at its
    // right end.
    let row = |label: &str| {
        vec![
            Node {
                clickable: true,
                ..node("ViewGroup", None, bounds(0, 200, 1080, 400))
            },
            Node {
                parent: Some(0),
                depth: 1,
                ..node("TextView", Some(label), bounds(0, 200, 300, 400))
            },
            // Not clickable itself, so a tap on it is a gesture on the row.
            node("ImageView", None, bounds(900, 200, 1000, 400)),
        ]
    };
    let phone = FakePhone::new().with_screen("com.example.list", row("Alice"));
    let reuse = |label: &str| {
        let generation = read(&phone);
        phone.show("com.example.list", row(label));
        generation
    };
    let point = |generation| Tap {
        target: Target::Point { x: 950, y: 300 },
        ..tap_node(0, generation)
    };
    let swipe = |generation| Swipe {
        from: Point { x: 950, y: 300 },
        to: Point { x: 950, y: 900 },
        generation,
        duration_ms: 300,
    };
    failed_with(phone.tap(&point(reuse("Delete account"))), "changed");
    failed_with(phone.tap(&tap_node(0, reuse("Alice"))), "changed");
    failed_with(phone.tap(&tap_node(2, reuse("Delete account"))), "changed");
    failed_with(phone.swipe(&swipe(reuse("Alice"))), "changed");
    assert!(phone.actions().is_empty());
    phone.tap(&point(read(&phone))).unwrap();
    phone.swipe(&swipe(read(&phone))).unwrap();
}

#[test]
fn tap_at_a_point_must_be_on_screen() {
    let phone = settings_phone();
    let at = |x, y| Tap {
        target: Target::Point { x, y },
        generation: read(&phone),
        long_press: true,
    };
    assert!(phone.tap(&at(540, 460)).unwrap().performed);
    assert!(matches!(
        phone.tap(&at(-1, 10)),
        Err(Error::InvalidArgument(_))
    ));
    failed_with(phone.tap(&at(2000, 10)), "off the");
}

#[test]
fn type_text_writes_into_the_field_that_was_read() {
    let phone = settings_phone();
    let input = |text: &str, node, append| TypeText {
        text: text.into(),
        node,
        generation: read(&phone),
        append,
    };
    phone.type_text(&input("wifi", 2, false)).unwrap();
    assert_eq!(phone.node_text(2).as_deref(), Some("wifi"));
    phone.type_text(&input(" hotspot", 2, true)).unwrap();
    assert_eq!(phone.node_text(2).as_deref(), Some("wifi hotspot"));
    failed_with(
        phone.type_text(&input("x", 3, false)),
        "not an editable field",
    );
    let stale = input("x", 2, false);
    read(&phone);
    failed_with(phone.type_text(&stale), "out of date");

    for bad in ["a".repeat(MAX_TYPE_CHARS + 1), "a\u{1b}b".into()] {
        assert!(matches!(
            phone.type_text(&input(&bad, 2, false)),
            Err(Error::InvalidArgument(_))
        ));
    }
    assert!(phone.type_text(&input("line\nnext\ttab", 2, false)).is_ok());
}

#[test]
fn swipe_is_validated() {
    let phone = settings_phone();
    let ok = Swipe {
        from: Point { x: 540, y: 1800 },
        to: Point { x: 540, y: 600 },
        generation: read(&phone),
        duration_ms: 300,
    };
    assert!(phone.swipe(&ok).unwrap().performed);
    assert!(matches!(
        phone.swipe(&Swipe {
            duration_ms: 10,
            ..ok
        }),
        Err(Error::InvalidArgument(_))
    ));
    // Nowhere, one pixel, or so slow that Android sees a long press.
    for bad in [
        Swipe { to: ok.from, ..ok },
        Swipe {
            to: Point { x: 541, y: 1800 },
            ..ok
        },
        Swipe {
            to: Point { x: 540, y: 1600 },
            duration_ms: 5000,
            ..ok
        },
    ] {
        assert!(
            matches!(phone.swipe(&bad), Err(Error::InvalidArgument(_))),
            "{bad:?}"
        );
    }
    assert!(matches!(
        phone.swipe(&Swipe {
            from: Point {
                x: 0,
                y: MAX_COORDINATE + 1
            },
            ..ok
        }),
        Err(Error::InvalidArgument(_))
    ));
}

#[test]
fn launch_needs_a_real_package_name_and_an_installed_app() {
    let phone = settings_phone();
    for bad in [
        "",
        "settings",
        "com..settings",
        "com.1bad.pkg",
        "com.android.settings; rm",
        "ĉom.x.y",
    ] {
        assert!(
            matches!(phone.launch(bad), Err(Error::InvalidArgument(_))),
            "{bad:?}"
        );
    }
    assert!(matches!(
        phone.launch("com.example.missing"),
        Err(Error::Failed(_))
    ));
    phone.launch("com.flarellm.desk").unwrap();
    assert_eq!(
        phone.status().unwrap().foreground_package.as_deref(),
        Some("com.flarellm.desk")
    );
    assert!(phone
        .actions()
        .contains(&FakeAction::Launch("com.flarellm.desk".into())));
}

#[test]
fn press_home_leaves_the_app() {
    let phone = settings_phone();
    assert!(matches!(
        phone.press(&Press {
            key: Key::Back,
            generation: None
        }),
        Err(Error::InvalidArgument(_))
    ));
    let back = back(read(&phone));
    phone.press(&back).unwrap();
    assert_eq!(
        phone.status().unwrap().foreground_package.as_deref(),
        Some("com.android.settings")
    );
    let home = Press {
        key: Key::Home,
        generation: None,
    };
    phone.press(&home).unwrap();
    assert_eq!(
        phone.status().unwrap().foreground_package.as_deref(),
        Some("com.android.launcher")
    );
    assert_eq!(
        phone.actions(),
        vec![FakeAction::Press(back), FakeAction::Press(home)]
    );
}

#[test]
fn screenshot_is_scaled_to_the_requested_size() {
    let phone = settings_phone();
    let shot = phone.screenshot(&ScreenshotOptions::default()).unwrap();
    assert_eq!((shot.width, shot.height), (324, 720));
    assert_eq!(shot.mime, "image/jpeg");
    let full = phone
        .screenshot(&ScreenshotOptions {
            max_dimension: 2048,
            quality: 90,
        })
        .unwrap();
    // The ceiling still scales a 2400px tall screen down.
    assert_eq!((full.width, full.height), (922, 2048));
    assert!(matches!(
        phone.screenshot(&ScreenshotOptions {
            max_dimension: 10,
            quality: 70
        }),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(
        phone.screenshot(&ScreenshotOptions {
            max_dimension: 720,
            quality: 5
        }),
        Err(Error::InvalidArgument(_))
    ));
    assert_eq!(phone.screenshot_calls(), 2);
}

#[test]
fn operations_split_into_reads_and_writes() {
    let reads: Vec<_> = Operation::ALL
        .iter()
        .filter(|o| o.access() == Access::Read)
        .map(|o| o.name())
        .collect();
    let writes: Vec<_> = Operation::ALL
        .iter()
        .filter(|o| o.access() == Access::Write)
        .map(|o| o.name())
        .collect();
    assert_eq!(reads, ["status", "tree", "screenshot"]);
    assert_eq!(writes, ["tap", "type_text", "swipe", "press", "launch"]);
}

#[test]
fn json_shapes_match_the_kotlin_side() {
    let tap = Tap {
        target: Target::Node { id: 4 },
        generation: 2,
        long_press: false,
    };
    assert_eq!(
        serde_json::to_value(tap).unwrap(),
        serde_json::json!({"target": {"kind": "node", "id": 4}, "generation": 2, "longPress": false})
    );
    let point: Tap = serde_json::from_value(
        serde_json::json!({"target": {"kind": "point", "x": 1, "y": 2}, "generation": 1}),
    )
    .unwrap();
    assert_eq!(point.target, Target::Point { x: 1, y: 2 });
    let swipe: Swipe = serde_json::from_value(
        serde_json::json!({"from": {"x": 0, "y": 0}, "to": {"x": 0, "y": 9}, "generation": 1}),
    )
    .unwrap();
    assert_eq!(swipe.duration_ms, 300);
    assert_eq!(serde_json::to_value(Key::Recents).unwrap(), "recents");
    // An action that does not say which read it came from is not a valid call.
    for missing in [
        serde_json::from_value::<Tap>(serde_json::json!({"target": {"kind": "node", "id": 1}}))
            .is_err(),
        serde_json::from_value::<TypeText>(serde_json::json!({"text": "a", "node": 1})).is_err(),
        serde_json::from_value::<Swipe>(
            serde_json::json!({"from": {"x": 0, "y": 0}, "to": {"x": 0, "y": 900}}),
        )
        .is_err(),
    ] {
        assert!(missing);
    }
    let timed = serde_json::to_value(timing::Timed::new(tap)).unwrap();
    assert_eq!(timed["generation"], 2);
    assert_eq!(timed["target"]["id"], 4);
    assert!(timed["startByMs"].as_u64().unwrap() > 1_600_000_000_000);
    let options: TreeOptions = serde_json::from_value(serde_json::json!({"maxNodes": 50})).unwrap();
    assert_eq!((options.max_nodes, options.max_depth), (50, 24));
    let status: Status = serde_json::from_value(serde_json::json!({
        "supported": true, "serviceEnabled": false, "apiLevel": 35, "canScreenshot": true
    }))
    .unwrap();
    assert_eq!(status.foreground_package, None);
}

#[test]
fn errors_serialize_as_their_message_and_carry_codes() {
    assert_eq!(Error::ServiceNotEnabled.code(), "serviceNotEnabled");
    assert_eq!(Error::Unsupported.code(), "unsupported");
    let text = serde_json::to_value(Error::InvalidArgument("bad".into())).unwrap();
    assert_eq!(text, "bad");
}

#[test]
fn a_silent_phone_times_out() {
    use std::{sync::mpsc, time::Duration};
    let (tx, rx) = mpsc::sync_channel(1);
    assert!(matches!(
        timing::wait(&rx, Duration::from_millis(10)),
        Err(Error::TimedOut)
    ));
    tx.send(7).unwrap();
    assert_eq!(timing::wait(&rx, Duration::from_millis(10)).unwrap(), 7);
    drop(tx);
    assert!(matches!(
        timing::wait(&rx, Duration::from_millis(10)),
        Err(Error::Failed(_))
    ));
}
