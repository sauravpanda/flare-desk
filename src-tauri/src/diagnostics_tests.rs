use super::*;
use crate::store::{defaults, Store};

const SECRET: &str = "CANARY";
fn secret(what: &str) -> String {
    format!("{SECRET} {what}")
}

/// A database where every field that can hold free text holds private text.
fn planted() -> (Store, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("desk-diagnostics-{}", id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = Store::open(&dir.join("desk.sqlite")).unwrap();
    let settings = Settings {
        endpoint: "http://127.0.0.1:43217".into(),
        model: secret("model"),
        system_prompt: secret("prompt"),
        runtime: RuntimeKind::Native,
        model_path: Some(secret("/Users/me/model.gguf")),
        tokenizer_path: Some(secret("/Users/me/tokenizer.json")),
        ..defaults()
    };
    store.settings(settings.clone()).unwrap();
    store
        .save_grant(&Grant {
            id: secret("grant"),
            device: secret("device"),
            root: secret("/Users/me/Taxes"),
            label: secret("Taxes"),
            created_at: 1,
            revoked_at: None,
        })
        .unwrap();
    let call = ToolCall {
        id: secret("call"),
        name: secret("tool"),
        arguments: json!({ "path": secret("file") }),
    };
    let mut assistant = Message::new("assistant", secret("reply"));
    assistant.tool_calls = Some(vec![call.clone()]);
    let c = Conversation {
        id: secret("conversation"),
        title: secret("title"),
        updated_at: 1,
        messages: vec![
            Message {
                context: Some(
                    json!({"kind": "page", "title": secret("page"), "url": secret("url"), "text": secret("text")}),
                ),
                ..Message::new("user", secret("question"))
            },
            assistant,
            Message::tool_result(&call, secret("file contents"), true),
        ],
    };
    // Errors that start like known ones carry private details after that.
    let errors = [
        None,
        Some(secret("error")),
        Some(format!("Flare: {}", secret("server said"))),
        Some(format!(
            "Flare can't read this model file ({}).",
            secret("path")
        )),
    ];
    for (i, error) in errors.into_iter().enumerate() {
        let mut task = Task {
            version: VERSION,
            id: secret(&format!("task {i}")),
            owner_device: secret("owner"),
            conversation_id: c.id.clone(),
            assistant_id: secret("assistant"),
            idempotency_key: secret(&format!("key {i}")),
            retry_of: Some(secret("retry")),
            attempt: 1,
            state: if error.is_some() {
                Status::Failed
            } else {
                Status::Completed
            },
            step_id: secret(&format!("step {i}")),
            sequence: 0,
            budget: Budget::default(),
            cancellation: secret("cancellation"),
            needs_review: false,
            error,
            settings: settings.clone(),
            grant_id: Some(secret("grant")),
            model_steps_used: 2,
            tool_calls_used: 1,
            nudged: false,
            note_refused: false,
            direct: false,
            review: None,
            remote: None,
            limited: false,
            mail: false,
            cleared: Vec::new(),
        };
        let approval = Approval {
            id: secret(&format!("approval {i}")),
            task_id: task.id.clone(),
            tool_call_id: call.id.clone(),
            device: secret("device"),
            tool: secret("tool"),
            arguments: call.arguments.clone(),
            target: secret("note.md"),
            expected_version: Some(secret("version")),
            binding: secret("binding"),
            state: secret("state"),
            created_at: 1,
            decided_at: None,
            decided_by: None,
            without_reading: false,
            read_files: Vec::new(),
            unrequested: false,
            cut_off: false,
        };
        store
            .save_with_approval(&mut task, Some(&c), &secret("event"), None, &approval)
            .unwrap();
    }
    (store, dir)
}

#[test]
fn private_text_never_reaches_the_report() {
    let (store, dir) = planted();
    let snapshot = store.snapshot().unwrap();
    // The plant works: the text is there to leak.
    let stored = serde_json::to_string(&snapshot).unwrap();
    assert!(stored.matches(SECRET).count() > 60);
    let report = report(Ok(&snapshot), None);
    let text = serde_json::to_string_pretty(&report).unwrap();
    for private in [SECRET, "Users", "43217", "127.0.0.1", &store.device] {
        assert!(!text.contains(private), "{private} leaked:\n{text}");
    }
    assert_eq!(
        report["selected"],
        json!({"runtime": "native", "model": "own file"})
    );
    assert_eq!(report["counts"]["tasks"], 4);
    assert_eq!(report["counts"]["foldersShared"], 1);
    assert_eq!(
        report["counts"]["tasksByState"],
        json!({"completed": 1, "failed": 3})
    );
    assert_eq!(
        report["counts"]["errorsByCategory"],
        json!({"other": 1, "server-error": 1, "model-unreadable": 1})
    );
    assert_eq!(report["recentTasks"][0]["cancellation"], "other");
    // A start-up failure is reported by kind, not by its message.
    let broken = super::report(Err(&secret("disk")), None).to_string();
    assert!(!broken.contains(SECRET));
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn versions_and_catalog_models_are_named() {
    let revision = engine_revision();
    assert_eq!(revision.len(), 40, "{revision}");
    assert!(revision.bytes().all(|b| b.is_ascii_hexdigit()));
    let catalog = &models::catalog()[0];
    let settings = Settings {
        model: catalog.name.clone(),
        runtime: RuntimeKind::Native,
        ..defaults()
    };
    assert_eq!(model(&settings), catalog.id);
    let report = report(Err("This database requires a newer Flare Desk."), None);
    assert_eq!(report["storage"]["status"], "storage-newer");
    assert_eq!(report["app"]["version"], env!("CARGO_PKG_VERSION"));
}

/// The app's own messages must keep a category when their wording changes.
#[test]
fn the_apps_own_errors_have_a_category() {
    let sources = [
        include_str!("host.rs"),
        include_str!("runtime.rs"),
        include_str!("store.rs"),
        include_str!("lib.rs"),
        include_str!("export.rs"),
    ]
    .concat();
    for start in [
        "Could not reach Flare",
        "Flare returned HTTP",
        "Something other than a Flare server",
        "The server at this address points",
        "On-device generation failed",
        "Malformed response event",
        "Response connection interrupted",
        "The response ended unexpectedly",
        "Task deadline exceeded",
        "Output budget exceeded",
        "Step budget exhausted",
        "Tool budget exhausted",
        "Unknown or unauthorized tool",
        "Host restarted",
        "Flare Desk left the foreground",
        "External action outcome is unknown",
        "Imported",
        "Choose a model and its tokenizer",
        "Your message is too long",
        "The last tool result does not fit",
        "The conversation does not fit",
        "The on-device model stopped",
        "Another Flare Desk host owns",
        "Task storage is",
    ] {
        assert!(sources.contains(start), "no message starts with {start:?}");
        assert_ne!(error_category(start), "other", "{start}");
    }
}

#[test]
fn an_uncertain_action_is_reported_with_the_answer_and_nothing_else() {
    let (store, dir) = planted();
    let mut snapshot = store.snapshot().unwrap();
    let answer = |outcome| {
        Some(Review {
            outcome,
            decided_at: 987_654_321,
        })
    };
    snapshot.tasks[0].needs_review = true;
    snapshot.tasks[1].review = answer(ReviewOutcome::Saved);
    snapshot.tasks[2].review = answer(ReviewOutcome::NotSaved);
    let report = report(Ok(&snapshot), None);
    assert_eq!(
        report["counts"]["uncertainActions"],
        json!({"open": 1, "saved": 1, "not-saved": 1})
    );
    // The newest task comes first.
    let reviews: Vec<_> = (0..4)
        .map(|i| &report["recentTasks"][i]["review"])
        .collect();
    assert_eq!(json!(reviews), json!([null, "not-saved", "saved", "open"]));
    let text = report.to_string();
    assert!(!text.contains(SECRET) && !text.contains("987654321"));
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}
