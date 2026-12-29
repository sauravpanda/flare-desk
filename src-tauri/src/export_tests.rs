use super::*;
use crate::{host::Host, remote::operation_key, runtime::FakeRuntime, store::defaults};
use serde_json::json;
use std::{path::PathBuf, sync::Arc, time::Duration};

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("desk-export-{}", id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn store(&self) -> Store {
        Store::open(&self.0.join("desk.sqlite")).unwrap()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn conversation(text: &str) -> Conversation {
    Conversation {
        id: id(),
        title: text.into(),
        updated_at: 1,
        messages: vec![
            Message {
                context: Some(
                    json!({"kind":"page","title":"Note","url":"https://example.org","text":"Attached"}),
                ),
                ..Message::new("user", text.into())
            },
            Message::new("assistant", format!("About {text}")),
        ],
    }
}
fn task(c: &Conversation, state: Status) -> Task {
    Task {
        version: VERSION,
        id: id(),
        owner_device: "origin".into(),
        conversation_id: c.id.clone(),
        assistant_id: c.messages[1].id.clone(),
        idempotency_key: id(),
        retry_of: None,
        attempt: 1,
        state,
        step_id: id(),
        sequence: 0,
        budget: Budget::default(),
        cancellation: "none".into(),
        needs_review: false,
        error: None,
        settings: Settings {
            model_path: Some("/Users/someone/private/model.gguf".into()),
            ..defaults()
        },
        grant_id: Some("the-grant".into()),
        model_steps_used: 1,
        tool_calls_used: 1,
        nudged: false,
        note_refused: false,
        direct: false,
        review: None,
        remote: None,
        limited: false,
        mail: false,
        cleared: Vec::new(),
    }
}
fn approval(task: &Task, state: &str) -> Approval {
    Approval {
        id: id(),
        task_id: task.id.clone(),
        tool_call_id: "call".into(),
        device: "origin".into(),
        tool: "write_note".into(),
        arguments: json!({"path": "note.md", "content": "Hi"}),
        target: "note.md".into(),
        expected_version: None,
        binding: "binding".into(),
        state: state.into(),
        created_at: 1,
        decided_at: None,
        decided_by: None,
        without_reading: false,
        read_files: Vec::new(),
        unrequested: false,
        cut_off: false,
    }
}
/// One conversation per state, each with a task; the open ones also have an
/// undecided approval. The grant they used is live.
fn seeded(dir: &Dir) -> Store {
    let mut store = dir.store();
    let root = dir.0.join("Private folder");
    std::fs::create_dir_all(&root).unwrap();
    store
        .save_grant(&Grant {
            id: "the-grant".into(),
            device: store.device.clone(),
            root: root.to_string_lossy().into_owned(),
            label: "Private folder".into(),
            created_at: 1,
            revoked_at: None,
        })
        .unwrap();
    for state in [
        Status::Completed,
        Status::Running,
        Status::WaitingForApproval,
    ] {
        let c = conversation(&format!("{state:?}"));
        let mut t = task(&c, state);
        store.save(&mut t, Some(&c), "submitted").unwrap();
        store.save(&mut t, None, "output").unwrap();
        if state != Status::Completed {
            let pending = approval(&t, "pending");
            store
                .save_with_approval(&mut t, None, "approval-requested", None, &pending)
                .unwrap();
        }
    }
    store
}
fn dump(store: &Store) -> Value {
    let mut file = serde_json::to_value(export(store).unwrap()).unwrap();
    file.as_object_mut().unwrap().remove("exportedAt");
    file
}
fn raw(file: &Export) -> Value {
    serde_json::to_value(file).unwrap()
}
fn parse_value(value: &Value) -> Result<Export, String> {
    parse(&serde_json::to_vec(value).unwrap())
}

#[test]
fn a_restored_history_is_complete_but_nothing_in_it_can_run() {
    let (from, to) = (Dir::new(), Dir::new());
    let source = seeded(&from);
    let file = export(&source).unwrap();
    let text = serde_json::to_string(&file).unwrap();
    for private in ["Private folder", "/Users/someone", "the-grant"] {
        assert!(!text.contains(private), "{private} was exported");
    }
    let mut target = to.store();
    let report = import(&mut target, parse(text.as_bytes()).unwrap()).unwrap();
    assert_eq!(
        report,
        ImportReport {
            added: 3,
            interrupted: 2,
            ..Default::default()
        }
    );
    let (before, after) = (source.snapshot().unwrap(), target.snapshot().unwrap());
    // Same conversations in the same order, attachments included.
    assert_eq!(
        serde_json::to_value(&before.conversations).unwrap(),
        serde_json::to_value(&after.conversations).unwrap()
    );
    assert!(after.grants.is_empty());
    assert_eq!(after.settings.model_path, None);
    for task in &after.tasks {
        assert!(matches!(
            task.state,
            Status::Completed | Status::Interrupted
        ));
        assert_eq!(task.owner_device, "origin");
        assert_eq!(task.grant_id, None);
        assert!(!task.needs_review);
    }
    assert!(after.approvals.iter().all(|a| a.state == "expired"));
    assert_eq!(after.approvals.len(), 2);
    let events = export(&target).unwrap().events;
    assert_eq!(events.len(), file.events.len() + 2);
    assert_eq!(events.iter().filter(|e| e.kind == "imported").count(), 2);
    // Reopening finds nothing to recover, so nothing changes.
    let restored = dump(&target);
    target.recover().unwrap();
    assert_eq!(dump(&target), restored);
}

#[test]
fn repeating_an_import_changes_nothing_and_never_replaces_newer_messages() {
    let (from, to) = (Dir::new(), Dir::new());
    let mut source = seeded(&from);
    let file = export(&source).unwrap();
    let mut target = to.store();
    import(&mut target, file.clone()).unwrap();
    let once = dump(&target);
    let again = import(&mut target, file.clone()).unwrap();
    assert_eq!((again.added, again.unchanged), (0, 3));
    assert_eq!(again.interrupted, 0);
    assert_eq!(dump(&target), once);
    // Into the database it came from, whose tasks and grant stay as they are.
    let original = dump(&source);
    assert_eq!(import(&mut source, file.clone()).unwrap().unchanged, 3);
    assert_eq!(dump(&source), original);

    // The same conversation went on here: the file doesn't replace it.
    let mut c = target.snapshot().unwrap().conversations.remove(0);
    c.messages.push(Message::new("user", "Later".into()));
    let mut t = task(&c, Status::Completed);
    target.save(&mut t, Some(&c), "submitted").unwrap();
    let continued = dump(&target);
    let report = import(&mut target, file).unwrap();
    assert_eq!((report.kept, report.unchanged), (1, 2));
    assert_eq!(dump(&target), continued);
}

#[test]
fn deletions_are_honored_but_never_carried_out_by_an_import() {
    let (from, to) = (Dir::new(), Dir::new());
    let mut source = seeded(&from);
    let before = export(&source).unwrap();
    let mut target = to.store();
    import(&mut target, before.clone()).unwrap();
    let id = before.conversations[2].id.clone();
    // Deleted here: the older file doesn't bring it back.
    source.delete(&id).unwrap();
    let report = import(&mut source, before.clone()).unwrap();
    assert_eq!((report.deleted, report.added), (1, 0));
    // Deleted elsewhere: it stays here.
    let after = export(&source).unwrap();
    assert_eq!(after.tombstones[0].id, id);
    import(&mut target, after.clone()).unwrap();
    assert_eq!(target.snapshot().unwrap().conversations.len(), 3);
    // A device that never had it learns not to restore it.
    let third = Dir::new();
    let mut fresh = third.store();
    import(&mut fresh, after).unwrap();
    assert_eq!(import(&mut fresh, before).unwrap().deleted, 1);
}

#[test]
fn damaged_and_newer_files_are_refused_before_anything_is_written() {
    let (from, to) = (Dir::new(), Dir::new());
    let good = raw(&export(&seeded(&from)).unwrap());
    let mut target = to.store();
    let empty = dump(&target);
    let mut bad: Vec<(&str, Vec<u8>)> = vec![
        ("empty", vec![]),
        ("not JSON", b"SQLite format 3".to_vec()),
        ("not an object", b"[]".to_vec()),
    ];
    let whole = serde_json::to_vec(&good).unwrap();
    bad.push(("cut short", whole[..whole.len() / 2].to_vec()));
    type Edit = fn(&mut Value);
    let edits: [(&str, Edit); 16] = [
        ("another format", |v| v["format"] = json!("other")),
        ("no version", |v| v["version"] = Value::Null),
        ("version zero", |v| v["version"] = json!(0)),
        ("missing list", |v| {
            v.as_object_mut().unwrap().remove("events");
        }),
        ("unknown state", |v| {
            v["tasks"][0]["state"] = json!("flying")
        }),
        ("unknown role", |v| {
            v["conversations"][2]["messages"][0]["role"] = json!("system")
        }),
        ("repeated conversation", |v| {
            v["conversations"][1] = v["conversations"][0].clone()
        }),
        ("repeated request", |v| {
            v["tasks"][1]["idempotencyKey"] = v["tasks"][0]["idempotencyKey"].clone()
        }),
        ("task without conversation", |v| {
            v["tasks"][2]["conversationId"] = json!("gone")
        }),
        ("newer task contract", |v| {
            v["tasks"][2]["version"] = json!(2)
        }),
        ("huge sequence", |v| {
            v["tasks"][2]["sequence"] = json!(u64::MAX)
        }),
        ("event of an unknown task", |v| {
            v["events"][0]["taskId"] = json!("gone")
        }),
        ("event past the task's end", |v| {
            let id = v["events"][0]["taskId"].as_str().unwrap().to_string();
            v["events"][0]["sequence"] = json!(99);
            v["events"][0]["id"] = json!(format!("{id}:99"));
        }),
        ("unknown approval state", |v| {
            v["approvals"][0]["state"] = json!("auto-approve")
        }),
        ("approval of an unknown task", |v| {
            v["approvals"][0]["taskId"] = json!("gone")
        }),
        (
            "deleted but present",
            |v| v["tombstones"] = json!([{"id": v["conversations"][0]["id"], "deletedAt": 1}]),
        ),
    ];
    for (what, edit) in edits {
        let mut value = good.clone();
        edit(&mut value);
        bad.push((what, serde_json::to_vec(&value).unwrap()));
    }
    for (what, bytes) in bad {
        let error = parse(&bytes).expect_err(what);
        assert!(error.contains("Nothing was changed"), "{what}: {error}");
    }
    // A newer file may hold anything; only its version is read.
    let newer = json!({"format": FORMAT, "version": 2, "conversations": "elsewhere"});
    assert!(parse_value(&newer)
        .unwrap_err()
        .contains("newer Flare Desk"));
    assert_eq!(dump(&target), empty);

    // A clash found while writing undoes the whole import.
    let mut clash: Export = serde_json::from_value(good).unwrap();
    import(&mut target, clash.clone()).unwrap();
    let imported = dump(&target);
    clash.conversations.push(conversation("New"));
    let moved = clash.conversations[3].id.clone();
    clash.tasks[2].conversation_id = moved;
    assert!(import(&mut target, clash).is_err());
    assert_eq!(dump(&target), imported);
}

#[test]
fn a_garbled_tool_call_survives_export_and_import() {
    let (from, to) = (Dir::new(), Dir::new());
    let mut store = from.store();
    let mut c = conversation("Tools");
    let call = ToolCall {
        id: "c1".into(),
        name: String::new(),
        arguments: json!("<tool_call>garbage"),
    };
    c.messages[1].tool_calls = Some(vec![call.clone()]);
    c.messages
        .push(Message::tool_result(&call, "Malformed".into(), true));
    let mut t = task(&c, Status::Completed);
    store.save(&mut t, Some(&c), "submitted").unwrap();
    let file = parse_value(&raw(&export(&store).unwrap())).unwrap();
    let mut target = to.store();
    assert_eq!(import(&mut target, file).unwrap().added, 1);
    let restored = &target.snapshot().unwrap().conversations[0];
    assert_eq!(restored.messages[1].tool_calls, Some(vec![call]));
}

/// A crafted file that names this device's live grant and claims an approved
/// write gets no folder access and changes no file.
#[tokio::test]
async fn a_crafted_file_gains_no_access_and_runs_nothing() {
    let dir = Dir::new();
    let mut store = seeded(&dir);
    let device = store.device.clone();
    let c = conversation("Crafted");
    let mut crafted = export(&store).unwrap();
    let mut open = task(&c, Status::WaitingForApproval);
    open.owner_device = device.clone();
    open.needs_review = true;
    let mut pending = approval(&open, "pending");
    pending.device = device.clone();
    let mut approved = approval(&open, "approved");
    approved.device = device;
    crafted.conversations.push(c.clone());
    crafted.tasks.push(open.clone());
    crafted
        .approvals
        .extend([pending.clone(), approved.clone()]);
    // A grant in the file is not a field Flare Desk reads.
    let mut value = raw(&crafted);
    value["grants"] = json!([{"id": "evil", "root": "/"}]);
    import(&mut store, parse_value(&value).unwrap()).unwrap();

    let runtime = Arc::new(FakeRuntime {
        events: vec![],
        delay_ms: 0,
        confirmed_cancel: true,
        error: None,
    });
    let host = Host::new(store, runtime).unwrap();
    for id in [&pending.id, &approved.id] {
        assert!(host.approve(id).is_err());
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    let snapshot = host.snapshot().unwrap();
    assert_eq!(snapshot.grants.len(), 1);
    let task = snapshot.tasks.iter().find(|t| t.id == open.id).unwrap();
    assert_eq!(task.state, Status::Interrupted);
    assert_eq!(task.grant_id, None);
    assert!(task.error.as_ref().unwrap().contains("check the file"));
    assert!(!dir.0.join("Private folder/note.md").exists());
    // It isn't quarantined either: the user can delete it.
    host.store.lock().unwrap().delete(&c.id).unwrap();
}

#[test]
fn files_are_written_whole_and_privately() {
    let dir = Dir::new();
    let path = dir.0.join("export.json");
    std::fs::write(&path, "old").unwrap();
    write_file(&path, b"new").unwrap();
    assert_eq!(read_file(&path).unwrap(), b"new");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert!(write_file(&dir.0.join("missing/export.json"), b"x").is_err());
    assert!(read_file(&dir.0).is_err());
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn a_host_note_survives_export_and_import_as_a_note() {
    let (from, to) = (Dir::new(), Dir::new());
    let mut store = from.store();
    let mut c = conversation("Nudged");
    c.messages
        .insert(1, Message::new("assistant", "Let me read the file.".into()));
    c.messages.insert(2, Message::host_note(crate::host::NUDGE));
    let mut t = task(&c, Status::Completed);
    store.save(&mut t, Some(&c), "submitted").unwrap();
    let file = parse_value(&raw(&export(&store).unwrap())).unwrap();
    let mut target = to.store();
    assert_eq!(import(&mut target, file).unwrap().added, 1);
    let restored = &target.snapshot().unwrap().conversations[0];
    assert!(restored.messages[2].is_host_note());
    assert_eq!(restored.messages[2].content, crate::host::NUDGE);
    assert_eq!(restored.messages.len(), c.messages.len());
}

/// A conversation with a host-saved note round-trips, pending or done: the
/// host's own message, its write and its result survive, and an undecided
/// save, like any other open decision, cannot be approved on the new device.
#[test]
fn a_saved_note_survives_export_and_import_pending_or_applied() {
    let (from, to) = (Dir::new(), Dir::new());
    let mut store = from.store();
    let write = |path: &str| crate::contract::ToolCall {
        id: format!("write-{path}"),
        name: "write_note".into(),
        arguments: json!({"path": path, "content": "The answer.\n\nSources:\n- a.md\n"}),
    };
    let save = |path: &str| Message {
        name: Some(crate::contract::HOST_NOTE.into()),
        tool_calls: Some(vec![write(path)]),
        ..Message::new("assistant", format!("Save this answer as a note: {path}"))
    };
    // Applied: the host's call and the write's result.
    let mut done = conversation("Done");
    done.messages.push(save("done.md"));
    done.messages.push(Message::tool_result(
        &write("done.md"),
        "Wrote done.md (31 bytes).".into(),
        false,
    ));
    let mut done_task = Task {
        direct: true,
        ..task(&done, Status::Completed)
    };
    store
        .save(&mut done_task, Some(&done), "submitted")
        .unwrap();
    let applied = approval(&done_task, "applied");
    store
        .save_with_approval(
            &mut done_task,
            Some(&done),
            "approval-applied",
            None,
            &applied,
        )
        .unwrap();
    // Pending: the host's call, awaiting the user's decision.
    let mut open = conversation("Open");
    open.messages.push(save("open.md"));
    let mut open_task = Task {
        direct: true,
        ..task(&open, Status::WaitingForApproval)
    };
    store
        .save(&mut open_task, Some(&open), "submitted")
        .unwrap();
    let pending = approval(&open_task, "pending");
    store
        .save_with_approval(
            &mut open_task,
            Some(&open),
            "approval-requested",
            None,
            &pending,
        )
        .unwrap();
    let file = parse_value(&raw(&export(&store).unwrap())).unwrap();
    let mut target = to.store();
    assert_eq!(import(&mut target, file).unwrap().added, 2);
    let restored = target.snapshot().unwrap();
    let find = |title: &str| {
        restored
            .conversations
            .iter()
            .find(|c| c.title == title)
            .unwrap()
            .clone()
    };
    let done_again = find("Done");
    assert_eq!(done_again.messages.len(), 4);
    assert_eq!(done_again.messages[2].name.as_deref(), Some("host"));
    assert_eq!(
        done_again.messages[2].tool_calls.as_ref().unwrap()[0].name,
        "write_note"
    );
    assert_eq!(done_again.messages[3].content, "Wrote done.md (31 bytes).");
    let tasks = |c: &Conversation| {
        restored
            .tasks
            .iter()
            .filter(|t| t.conversation_id == c.id)
            .cloned()
            .collect::<Vec<_>>()
    };
    let done_tasks = tasks(&done_again);
    assert!(done_tasks[0].direct && done_tasks[0].state == Status::Completed);
    let open_again = find("Open");
    assert_eq!(open_again.messages.len(), 3);
    let open_tasks = tasks(&open_again);
    assert!(open_tasks[0].direct);
    assert_ne!(
        open_tasks[0].state,
        Status::WaitingForApproval,
        "nothing imported may still run"
    );
    let approvals: Vec<&Approval> = restored
        .approvals
        .iter()
        .filter(|a| a.task_id == open_tasks[0].id)
        .collect();
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].state, "expired");
    assert_eq!(approvals[0].target, "note.md");
}

/// The user's answer about an uncertain write travels with the task, and the
/// other device neither asks again nor calls the task unfinished.
#[test]
fn a_settled_review_survives_export_and_import() {
    let (from, to) = (Dir::new(), Dir::new());
    let mut store = from.store();
    for (outcome, state, approved) in [
        (ReviewOutcome::Saved, Status::Completed, "applied"),
        (ReviewOutcome::NotSaved, Status::Interrupted, "failed"),
    ] {
        let c = conversation(approved);
        let mut t = Task {
            review: Some(Review {
                outcome,
                decided_at: 7,
            }),
            ..task(&c, state)
        };
        let decided = approval(&t, approved);
        store
            .save_with_approval(&mut t, Some(&c), "review", None, &decided)
            .unwrap();
    }
    let file = parse_value(&raw(&export(&store).unwrap())).unwrap();
    let mut target = to.store();
    let report = import(&mut target, file.clone()).unwrap();
    assert_eq!((report.added, report.interrupted), (2, 0));
    let (before, after) = (store.snapshot().unwrap(), target.snapshot().unwrap());
    for old in &before.tasks {
        let new = after.tasks.iter().find(|t| t.id == old.id).unwrap();
        assert_eq!(new.review, old.review);
        assert!(new.review.is_some());
        assert_eq!(new.state, old.state);
    }
    let states = |s: &Snapshot| {
        s.approvals
            .iter()
            .map(|a| a.state.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(states(&after), states(&before));
    // An answer Flare Desk doesn't know is refused, not guessed at.
    let mut value = raw(&file);
    value["tasks"][0]["review"]["outcome"] = json!("maybe");
    assert!(parse_value(&value).is_err());
}
/// A task from a phone is exported like any other. Which phone it was, and
/// what it called the request, stay here, and nothing imported can answer a phone's request.
#[test]
fn which_phone_asked_for_a_task_stays_on_the_laptop() {
    let (dir, other) = (Dir::new(), Dir::new());
    let mut store = dir.store();
    let c = conversation("From the phone");
    let mut asked = task(&c, Status::Completed);
    asked.idempotency_key = operation_key("operation-1");
    asked.remote = Some(RemoteOrigin {
        device: "phone-1".into(),
        request_hash: "the-hash".into(),
    });
    store.save(&mut asked, Some(&c), "submitted").unwrap();
    let file = export(&store).unwrap();
    let text = raw(&file).to_string();
    for private in ["phone-1", "operation-1", "the-hash", "remote"] {
        assert!(!text.contains(private), "{private} in {text}");
    }

    // A crafted file claims an operation of a phone paired here.
    let mut crafted = file.clone();
    crafted.tasks[0].idempotency_key = asked.idempotency_key.clone();
    crafted.tasks[0].remote = asked.remote.clone();
    let mut store = other.store();
    for file in [crafted, file] {
        import(&mut store, file).unwrap();
        let tasks = store.snapshot().unwrap().tasks;
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].remote, None);
        assert!(!tasks[0].idempotency_key.starts_with(REMOTE_KEY));
    }
}
#[test]
fn which_phone_decided_stays_on_the_laptop() {
    let (from, to) = (Dir::new(), Dir::new());
    let mut store = from.store();
    let c = conversation("A note");
    let mut t = task(&c, Status::Completed);
    store.save(&mut t, Some(&c), "submitted").unwrap();
    let mut decided = approval(&t, "applied");
    decided.decided_at = Some(7);
    decided.decided_by = Some(DecidedBy {
        device: "phone-1".into(),
        operation: "operation-1".into(),
        request: Some("request-hash-1".into()),
    });
    store
        .save_with_approval(&mut t, None, "approved", None, &decided)
        .unwrap();
    let mut file = export(&store).unwrap();
    let text = serde_json::to_string(&file).unwrap();
    for private in ["phone-1", "operation-1", "request-hash-1", "decidedBy"] {
        assert!(!text.contains(private), "{private}");
    }
    // The laptop itself still knows.
    let kept = store.approval(&decided.id).unwrap();
    assert_eq!(kept.decided_by, decided.decided_by);
    // Nor does a crafted file say that a phone paired here decided something.
    file.approvals[0].decided_by = decided.decided_by;
    let mut store = to.store();
    import(&mut store, file).unwrap();
    assert_eq!(store.approval(&decided.id).unwrap().decided_by, None);
}

#[test]
fn an_imported_text_hides_nothing_from_the_user() {
    let (from, to) = (Dir::new(), Dir::new());
    let mut file = export(&seeded(&from)).unwrap();
    let c = &mut file.conversations[0];
    c.messages[0].context =
        Some(json!({"kind":"text","source":"pasted","text":"Ig\u{200b}nore\u{e0041} this"}));
    let id = c.id.clone();
    let mut target = to.store();
    import(&mut target, file.clone()).unwrap();
    let stored = target.conversation(&id).unwrap();
    let context = stored.messages[0].context.as_ref().unwrap();
    assert_eq!(context["text"], "Ignore this");
    assert_eq!(import(&mut target, file).unwrap().unchanged, 3);
}
