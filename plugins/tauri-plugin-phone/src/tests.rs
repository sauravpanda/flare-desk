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
            long_press: false
        }),
        Err(Error::ServiceNotEnabled)
    ));
    assert!(matches!(
        phone.press(Key::Back),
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
    assert_eq!(password.text, None, "password text never leaves the phone");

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

#[test]
fn tap_prefers_the_click_action_and_checks_node_ids() {
    let phone = settings_phone();
    let tree = phone.tree(&TreeOptions::default()).unwrap();
    let button = tree.nodes.iter().find(|n| n.clickable).unwrap();
    let result = phone
        .tap(&Tap {
            target: Target::Node {
                id: button.id,
                generation: Some(tree.generation),
            },
            long_press: false,
        })
        .unwrap();
    assert_eq!(result.detail.as_deref(), Some("click action"));

    // A plain text view is tapped at its center with a gesture.
    let label = phone
        .tap(&Tap {
            target: Target::Node {
                id: 1,
                generation: None,
            },
            long_press: false,
        })
        .unwrap();
    assert_eq!(label.detail.as_deref(), Some("gesture"));

    let missing = phone.tap(&Tap {
        target: Target::Node {
            id: 99,
            generation: None,
        },
        long_press: false,
    });
    assert!(matches!(missing, Err(Error::Failed(m)) if m.contains("Node 99")));

    // Node ids from an older read are refused once the screen is read again.
    phone.tree(&TreeOptions::default()).unwrap();
    let stale = phone.tap(&Tap {
        target: Target::Node {
            id: button.id,
            generation: Some(tree.generation),
        },
        long_press: false,
    });
    assert!(matches!(stale, Err(Error::Failed(m)) if m.contains("read again")));
    assert_eq!(phone.actions().len(), 2);
}

#[test]
fn tap_at_a_point_must_be_on_screen() {
    let phone = settings_phone();
    assert!(
        phone
            .tap(&Tap {
                target: Target::Point { x: 540, y: 460 },
                long_press: true
            })
            .unwrap()
            .performed
    );
    assert!(matches!(
        phone.tap(&Tap {
            target: Target::Point { x: -1, y: 10 },
            long_press: false
        }),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(
        phone.tap(&Tap {
            target: Target::Point { x: 2000, y: 10 },
            long_press: false
        }),
        Err(Error::Failed(_))
    ));
}

#[test]
fn type_text_uses_the_focused_field_or_a_named_node() {
    let phone = settings_phone();
    phone.tree(&TreeOptions::default()).unwrap();
    phone
        .type_text(&TypeText {
            text: "wifi".into(),
            node: None,
            append: false,
        })
        .unwrap();
    assert_eq!(phone.node_text(2).as_deref(), Some("wifi"));
    phone
        .type_text(&TypeText {
            text: " hotspot".into(),
            node: Some(2),
            append: true,
        })
        .unwrap();
    assert_eq!(phone.node_text(2).as_deref(), Some("wifi hotspot"));

    let not_a_field = phone.type_text(&TypeText {
        text: "x".into(),
        node: Some(3),
        append: false,
    });
    assert!(matches!(not_a_field, Err(Error::Failed(m)) if m.contains("not an editable field")));

    let too_long = TypeText {
        text: "a".repeat(MAX_TYPE_CHARS + 1),
        node: None,
        append: false,
    };
    assert!(matches!(
        phone.type_text(&too_long),
        Err(Error::InvalidArgument(_))
    ));
    let control = TypeText {
        text: "a\u{1b}b".into(),
        node: None,
        append: false,
    };
    assert!(matches!(
        phone.type_text(&control),
        Err(Error::InvalidArgument(_))
    ));
    assert!(phone
        .type_text(&TypeText {
            text: "line\nnext\ttab".into(),
            node: None,
            append: false
        })
        .is_ok());
}

#[test]
fn type_text_without_focus_explains_what_to_do() {
    let phone = FakePhone::new().with_screen(
        "com.example",
        vec![node(
            "TextView",
            Some("Nothing to type into"),
            bounds(0, 0, 10, 10),
        )],
    );
    let result = phone.type_text(&TypeText {
        text: "hi".into(),
        node: None,
        append: false,
    });
    assert!(matches!(result, Err(Error::Failed(m)) if m.contains("Tap a field first")));
}

#[test]
fn swipe_is_validated() {
    let phone = settings_phone();
    let ok = Swipe {
        from: Point { x: 540, y: 1800 },
        to: Point { x: 540, y: 600 },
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
    assert!(matches!(
        phone.swipe(&Swipe { to: ok.from, ..ok }),
        Err(Error::InvalidArgument(_))
    ));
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
    phone.press(Key::Back).unwrap();
    assert_eq!(
        phone.status().unwrap().foreground_package.as_deref(),
        Some("com.android.settings")
    );
    phone.press(Key::Home).unwrap();
    assert_eq!(
        phone.status().unwrap().foreground_package.as_deref(),
        Some("com.android.launcher")
    );
    assert_eq!(
        phone.actions(),
        vec![FakeAction::Press(Key::Back), FakeAction::Press(Key::Home)]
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
        target: Target::Node {
            id: 4,
            generation: Some(2),
        },
        long_press: false,
    };
    assert_eq!(
        serde_json::to_value(tap).unwrap(),
        serde_json::json!({"target": {"kind": "node", "id": 4, "generation": 2}, "longPress": false})
    );
    let point: Tap =
        serde_json::from_value(serde_json::json!({"target": {"kind": "point", "x": 1, "y": 2}}))
            .unwrap();
    assert_eq!(point.target, Target::Point { x: 1, y: 2 });
    let swipe: Swipe = serde_json::from_value(
        serde_json::json!({"from": {"x": 0, "y": 0}, "to": {"x": 0, "y": 9}}),
    )
    .unwrap();
    assert_eq!(swipe.duration_ms, 300);
    assert_eq!(serde_json::to_value(Key::Recents).unwrap(), "recents");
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
