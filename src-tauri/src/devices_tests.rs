use super::*;
use crate::{
    contract::*,
    store::{defaults, SCHEMA},
};
use rusqlite::Connection;
use std::path::PathBuf;

struct Database(PathBuf);
impl Database {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("desk-devices-{}.sqlite", id())))
    }
    fn open(&self) -> Store {
        Store::open(&self.0).unwrap()
    }
}
impl Drop for Database {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.with_extension("host-lock"));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
        }
    }
}
/// A well-formed key. Whether it is on the curve is checked when it is used.
fn key(n: u8) -> String {
    format!("04{}", format!("{n:02x}").repeat(64))
}
fn device(n: u8) -> Device {
    Device {
        id: format!("device-{n}"),
        name: "Alex's iPhone".into(),
        public_key: key(n),
        approval_key: None,
        capabilities: Capability::DEFAULT.to_vec(),
        folders: Vec::new(),
        login: "alex@example.com".into(),
        paired_at: 100,
        last_seen: None,
        revoked_at: None,
    }
}
fn laptop() -> Laptop {
    Laptop {
        id: "host-1".into(),
        public_key: key(9),
        name: "Studio".into(),
        address: "https://laptop.example-name.ts.net:7443".into(),
        device_id: "device-1".into(),
        key_name: "first".into(),
        next_key_name: None,
        approval_key_names: Vec::new(),
        approval_key_offer: None,
        unanswered: None,
    }
}
fn conversation() -> Conversation {
    Conversation {
        id: "conversation-1".into(),
        title: "Kept".into(),
        messages: vec![Message::new("user", "Hello".into())],
        updated_at: 1,
    }
}
fn task() -> Task {
    Task {
        version: VERSION,
        id: "task-1".into(),
        owner_device: "owner".into(),
        conversation_id: "conversation-1".into(),
        assistant_id: "assistant-1".into(),
        idempotency_key: "key-1".into(),
        retry_of: None,
        attempt: 1,
        state: Status::Queued,
        step_id: "step-1".into(),
        sequence: 0,
        budget: Budget::default(),
        cancellation: "none".into(),
        needs_review: false,
        error: None,
        settings: defaults(),
        grant_id: None,
        model_steps_used: 0,
        tool_calls_used: 0,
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

/// The tables exactly as the released schemas made them.
fn older(path: &std::path::Path, version: u32) {
    let db = Connection::open(path).unwrap();
    let approvals = match version {
        1 => "CREATE TABLE approvals(id TEXT PRIMARY KEY, task_id TEXT NOT NULL, state TEXT NOT NULL);
              INSERT INTO approvals VALUES('approval-1','task-1','pending');",
        _ => "CREATE TABLE approvals(id TEXT PRIMARY KEY, task_id TEXT NOT NULL, state TEXT NOT NULL, data TEXT NOT NULL DEFAULT '{}');
              CREATE TABLE grants(id TEXT PRIMARY KEY, data TEXT NOT NULL);
              INSERT INTO approvals(id,task_id,state) VALUES('approval-1','task-1','pending');
              INSERT INTO grants VALUES('grant-1','{\"id\":\"grant-1\",\"device\":\"owner\",\"root\":\"/shared\",\"label\":\"shared\",\"createdAt\":1,\"revokedAt\":null}');",
    };
    db.execute_batch(&format!("PRAGMA journal_mode=WAL;
        CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE conversations(id TEXT PRIMARY KEY, data TEXT NOT NULL);
        CREATE TABLE tasks(id TEXT PRIMARY KEY, idempotency_key TEXT NOT NULL UNIQUE, data TEXT NOT NULL);
        CREATE TABLE steps(id TEXT PRIMARY KEY, task_id TEXT NOT NULL, kind TEXT NOT NULL, outcome TEXT NOT NULL);
        CREATE TABLE events(id TEXT PRIMARY KEY, task_id TEXT NOT NULL, sequence INTEGER NOT NULL, data TEXT NOT NULL, UNIQUE(task_id,sequence));
        CREATE TABLE tombstones(id TEXT PRIMARY KEY, deleted_at INTEGER NOT NULL);
        {approvals}
        INSERT INTO meta VALUES('device','owner');
        INSERT INTO tombstones VALUES('conversation-0',7);
        PRAGMA user_version={version};")).unwrap();
    let mut done = task();
    done.state = Status::Completed;
    db.execute(
        "INSERT INTO conversations VALUES('conversation-1',?1)",
        [serde_json::to_string(&conversation()).unwrap()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO tasks VALUES('task-1','key-1',?1)",
        [serde_json::to_string(&done).unwrap()],
    )
    .unwrap();
}
fn count(db: &Connection, sql: &str) -> u32 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn older_databases_open_with_their_data_and_gain_the_new_tables() {
    for version in [1, 2] {
        let database = Database::new();
        older(&database.0, version);
        for _ in 0..2 {
            let mut store = database.open();
            let snapshot = store.snapshot().unwrap();
            assert_eq!(snapshot.device_id, "owner");
            assert_eq!(snapshot.conversations[0].messages[0].content, "Hello");
            assert_eq!(snapshot.tasks[0].state, Status::Completed);
            assert_eq!(snapshot.grants.len(), version as usize - 1);
            assert_eq!(count(&store.db, "SELECT count(*) FROM approvals"), 1);
            assert_eq!(count(&store.db, "SELECT count(*) FROM tombstones"), 1);
            assert_eq!(count(&store.db, "PRAGMA user_version"), SCHEMA);
            // Phone access starts off, with nothing paired.
            if store.devices().unwrap().is_empty() {
                assert_eq!(store.gateway().unwrap(), Gateway::default());
                assert!(!store.gateway().unwrap().enabled);
                store.add_device(&device(1)).unwrap();
                store.save_laptop(&laptop()).unwrap();
            }
            assert_eq!(store.devices().unwrap(), [device(1)]);
            assert_eq!(store.laptops().unwrap(), [laptop()]);
        }
    }
}
/// Answers about uncertain writes, and what the host knows it wrote, were
/// recorded by schema 2. The upgrade must not touch a byte of them.
#[test]
fn answers_and_write_results_recorded_by_schema_2_are_kept() {
    let database = Database::new();
    older(&database.0, 2);
    let call = ToolCall {
        id: "call-1".into(),
        name: "write_note".into(),
        arguments: serde_json::json!({"path": "a.md", "content": "Note"}),
    };
    let mut c = conversation();
    c.id = "conversation-2".into();
    let mut asking = Message::new("assistant", String::new());
    asking.tool_calls = Some(vec![call.clone()]);
    c.messages.push(asking);
    c.messages
        .push(Message::write_result(&call, "Wrote a.md".into(), true));
    c.messages
        .push(Message::write_result(&call, "Not written".into(), false));
    let answered = |n: u32, outcome, state| Task {
        id: format!("task-{n}"),
        idempotency_key: format!("key-{n}"),
        conversation_id: c.id.clone(),
        state,
        review: Some(Review {
            outcome,
            decided_at: 42,
        }),
        ..task()
    };
    let tasks = [
        answered(2, ReviewOutcome::Saved, Status::Completed),
        answered(3, ReviewOutcome::NotSaved, Status::Interrupted),
        // Still waiting for the user's answer.
        Task {
            state: Status::WaitingForApproval,
            needs_review: true,
            review: None,
            error: Some(crate::store::OUTCOME_UNKNOWN.into()),
            ..answered(4, ReviewOutcome::Saved, Status::Queued)
        },
    ];
    let rows = |db: &Connection| -> Vec<String> {
        let sql = "SELECT data FROM conversations UNION ALL SELECT data FROM tasks";
        let mut stmt = db.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let before = {
        let db = Connection::open(&database.0).unwrap();
        db.execute(
            "INSERT INTO conversations VALUES(?1,?2)",
            [&c.id, &serde_json::to_string(&c).unwrap()],
        )
        .unwrap();
        for task in &tasks {
            db.execute(
                "INSERT INTO tasks VALUES(?1,?2,?3)",
                [
                    &task.id,
                    &task.idempotency_key,
                    &serde_json::to_string(task).unwrap(),
                ],
            )
            .unwrap();
        }
        assert_eq!(count(&db, "PRAGMA user_version"), 2);
        rows(&db)
    };
    assert_eq!(before.len(), 6);
    assert!(before.iter().any(|row| row.contains("\"review\"")));
    assert!(before.iter().any(|row| row.contains("\"written\":true")));

    let mut store = database.open();
    // What the app does at each start, after opening.
    store.recover().unwrap();
    assert_eq!(rows(&store.db), before);
    let read = store.snapshot().unwrap();
    let reviews: Vec<_> = read.tasks.iter().map(|t| t.review).collect();
    assert_eq!(reviews, [None, tasks[0].review, tasks[1].review, None]);
    assert!(read.tasks[3].needs_review);
    let kept = store.conversation("conversation-2").unwrap();
    let written: Vec<_> = kept.messages.iter().map(|m| m.written).collect();
    assert_eq!(written, [None, None, Some(true), Some(false)]);
}
#[test]
fn an_older_app_refuses_a_newer_database_and_leaves_it_alone() {
    // The check every released version makes, seen from one version back.
    let database = Database::new();
    database.open().add_device(&device(1)).unwrap();
    let db = Connection::open(&database.0).unwrap();
    db.pragma_update(None, "user_version", SCHEMA + 1).unwrap();
    let error = Store::open(&database.0).err().unwrap();
    assert!(error.contains("newer Flare Desk"), "{error}");
    assert_eq!(count(&db, "PRAGMA user_version"), SCHEMA + 1);
    assert_eq!(count(&db, "SELECT count(*) FROM devices"), 1);
}
#[test]
fn a_phone_is_added_changed_and_removed() {
    let database = Database::new();
    let mut store = database.open();
    store.add_device(&device(1)).unwrap();
    store.touch_device("device-1", 300).unwrap();
    let changed = store
        .change_device("device-1", |d| {
            d.name = "Work phone".into();
            d.capabilities.push(Capability::Approve);
            d.approval_key = Some(key(11));
            // None of these can be changed this way.
            d.id = "device-7".into();
            d.login = "sam@example.com".into();
            d.paired_at = 0;
            d.last_seen = Some(1);
            d.revoked_at = Some(1);
        })
        .unwrap();
    assert_eq!(changed.id, "device-1");
    assert_eq!(changed.login, "alex@example.com");
    assert_eq!(changed.paired_at, 100);
    assert_eq!(changed.last_seen, Some(300));
    assert_eq!(changed.revoked_at, None);
    assert!(changed.may(Capability::Approve) && changed.folders.is_empty());
    assert!(changed.approval_key.is_some());

    drop(store);
    let mut store = database.open();
    assert_eq!(store.device_record("device-1").unwrap(), Some(changed));
    assert_eq!(store.device_record("device-7").unwrap(), None);

    store.revoke_device("device-1", 500).unwrap();
    store.revoke_device("device-1", 900).unwrap();
    let removed = store.device_record("device-1").unwrap().unwrap();
    assert_eq!(removed.revoked_at, Some(500));
    for capability in [Capability::View, Capability::Cancel, Capability::Approve] {
        assert!(!removed.may(capability));
    }
    // Nothing brings it back.
    assert!(store
        .change_device("device-1", |d| d.name = "x".into())
        .is_err());
    assert!(store.touch_device("device-1", 1_000_000).is_err());
    assert!(store.add_device(&device(1)).is_err());
    assert_eq!(store.device_record("device-1").unwrap(), Some(removed));
    assert!(store.revoke_device("device-2", 1).is_err());
}
#[test]
fn a_key_belongs_to_one_phone_and_one_purpose() {
    let database = Database::new();
    let mut store = database.open();
    store.add_device(&device(1)).unwrap();
    store
        .change_device("device-1", |d| {
            d.capabilities.push(Capability::Approve);
            d.approval_key = Some(key(11));
        })
        .unwrap();
    store.add_device(&device(2)).unwrap();
    store.revoke_device("device-1", 1).unwrap();
    let with = |public: u8, approval: Option<u8>| Device {
        public_key: key(public),
        approval_key: approval.map(key),
        ..device(3)
    };
    for bad in [
        with(1, None),
        with(11, None),
        with(2, None),
        with(3, Some(2)),
        with(3, Some(11)),
        with(3, Some(3)),
    ] {
        assert!(store.add_device(&bad).is_err(), "{bad:?}");
    }
    assert!(store
        .change_device("device-2", |d| d.public_key = key(1))
        .is_err());
    assert_eq!(store.device_record("device-2").unwrap(), Some(device(2)));
    store.add_device(&with(3, Some(4))).unwrap();
}
#[test]
fn bad_details_and_too_many_phones_are_refused() {
    let database = Database::new();
    let mut store = database.open();
    let named = |name: &str| Device {
        name: name.into(),
        ..device(1)
    };
    let keyed = |key: &str| Device {
        public_key: key.into(),
        ..device(1)
    };
    let upper = key(0xab).to_uppercase();
    for bad in [
        named(""),
        named("  "),
        named("two\nlines"),
        named("bell\u{7}"),
        named("Phone\u{202e}enohP"),
        named("Phone\u{2028}Allow"),
        named(&"a".repeat(65)),
        keyed(""),
        keyed("04"),
        keyed(&key(1)[2..]),
        keyed(&format!("02{}", &key(1)[2..])),
        keyed(&upper),
        Device {
            id: String::new(),
            ..device(1)
        },
        Device {
            revoked_at: Some(1),
            ..device(1)
        },
        Device {
            approval_key: Some("junk".into()),
            ..device(1)
        },
    ] {
        assert!(store.add_device(&bad).is_err(), "{bad:?}");
    }
    for n in 1..=MAX_DEVICES as u8 {
        store.add_device(&device(n)).unwrap();
    }
    let error = store.add_device(&device(20)).unwrap_err();
    assert!(error.contains("Remove one first"), "{error}");
    store.revoke_device("device-1", 1).unwrap();
    store.add_device(&device(20)).unwrap();
}
#[test]
fn an_unknown_capability_is_an_error_not_a_permission() {
    let database = Database::new();
    let mut store = database.open();
    store.add_device(&device(1)).unwrap();
    store
        .db
        .execute(
            "UPDATE devices SET data=json_set(data,'$.capabilities[0]','everything')",
            [],
        )
        .unwrap();
    assert!(store.device_record("device-1").is_err());
}
#[test]
fn a_laptop_and_its_unanswered_request_are_kept_until_forgotten() {
    let database = Database::new();
    let mut store = database.open();
    let mut saved = laptop();
    store.save_laptop(&saved).unwrap();
    saved.address = "https://renamed.example-name.ts.net:7443".into();
    saved.unanswered = Some(Operation {
        id: "operation-1".into(),
        target: "/v1/tasks".into(),
        body: "{}".into(),
        created_at: 5,
    });
    store.save_laptop(&saved).unwrap();
    drop(store);
    let mut store = database.open();
    assert_eq!(store.laptops().unwrap(), [saved.clone()]);
    let bad = Laptop {
        public_key: "junk".into(),
        ..saved
    };
    assert!(store.save_laptop(&bad).is_err());
    store.forget_laptop("host-1").unwrap();
    store.forget_laptop("host-1").unwrap();
    assert_eq!(store.laptop("host-1").unwrap(), None);
}
#[test]
fn gateway_settings_are_kept_and_a_reset_removes_every_phone() {
    let database = Database::new();
    let mut store = database.open();
    let on = Gateway {
        enabled: true,
        address: Some("https://laptop.example-name.ts.net:7443".into()),
        public_key: Some(key(30)),
        ..Gateway::default()
    };
    store.save_gateway(&on).unwrap();
    for bad in [
        Gateway {
            port: 0,
            ..on.clone()
        },
        Gateway {
            port: 443,
            ..on.clone()
        },
        Gateway {
            public_key: Some("junk".into()),
            ..on.clone()
        },
    ] {
        assert!(store.save_gateway(&bad).is_err());
    }
    drop(store);
    let mut store = database.open();
    assert_eq!(store.gateway().unwrap(), on);

    store.add_device(&device(1)).unwrap();
    store.add_device(&device(2)).unwrap();
    store.revoke_device("device-1", 5).unwrap();
    // A reset that fails changes nothing.
    assert!(store.reset_phone_access("junk", "second", 9).is_err());
    store.db.execute_batch("PRAGMA query_only=ON").unwrap();
    assert!(store.reset_phone_access(&key(31), "second", 9).is_err());
    store.db.execute_batch("PRAGMA query_only=OFF").unwrap();
    assert_eq!(store.gateway().unwrap(), on);
    assert_eq!(store.device_record("device-2").unwrap(), Some(device(2)));

    store.reset_phone_access(&key(31), "second", 9).unwrap();
    let removed: Vec<_> = store
        .devices()
        .unwrap()
        .iter()
        .map(|d| d.revoked_at)
        .collect();
    assert_eq!(removed, [Some(5), Some(9)]);
    let after = Gateway {
        enabled: false,
        public_key: Some(key(31)),
        key_name: Some("second".into()),
        ..on
    };
    assert_eq!(store.gateway().unwrap(), after);
}
#[test]
fn the_change_counter_moves_after_each_commit_and_only_then() {
    let database = Database::new();
    let mut store = database.open();
    let seen = store.changes();
    let now = || *seen.borrow();
    assert_eq!(now(), 0);
    let mut expected = 0;
    let mut moved = |what: &str| {
        expected += 1;
        assert_eq!(now(), expected, "{what}");
    };
    let mut running = task();
    store
        .save(&mut running, Some(&conversation()), "submitted")
        .unwrap();
    moved("a task checkpoint");
    store.settings(defaults()).unwrap();
    moved("settings");
    store.migrate(None).unwrap();
    moved("the import of old history");
    store.migrate(None).unwrap(); // Already done: nothing is written.
    store.add_device(&device(1)).unwrap();
    moved("a new phone");
    store
        .change_device("device-1", |d| d.name = "Phone".into())
        .unwrap();
    moved("a changed phone");
    store.touch_device("device-1", 1_000).unwrap();
    store.revoke_device("device-1", 5).unwrap();
    moved("a removed phone, but not a last-seen time");
    store.revoke_device("device-1", 6).unwrap(); // Already removed.
    store.save_laptop(&laptop()).unwrap();
    moved("a laptop");
    store.forget_laptop("host-1").unwrap();
    moved("a forgotten laptop");
    store.save_gateway(&Gateway::default()).unwrap();
    moved("gateway settings");
    store.reset_phone_access(&key(30), "second", 1).unwrap();
    moved("a reset");
    let grant = Grant {
        id: "grant-1".into(),
        device: store.device.clone(),
        root: "/shared".into(),
        label: "shared".into(),
        created_at: 1,
        revoked_at: None,
    };
    store.save_grant(&grant).unwrap();
    moved("a shared folder");
    let file = crate::export::export(&store).unwrap();
    crate::export::import(&mut store, file).unwrap();
    moved("an import");

    // A write that fails moves nothing, wherever it fails.
    let before = now();
    store.db.execute_batch("PRAGMA query_only=ON").unwrap();
    assert!(store.save(&mut running, None, "output").is_err());
    assert!(store.settings(defaults()).is_err());
    assert!(store.add_device(&device(2)).is_err());
    assert!(store.save_grant(&grant).is_err());
    assert!(store.save_gateway(&Gateway::default()).is_err());
    assert!(store.forget_laptop("host-1").is_err());
    store.db.execute_batch("PRAGMA query_only=OFF").unwrap();
    assert!(store.delete("conversation-1").is_err()); // Its task is active.
    assert_eq!(now(), before);

    running.state = Status::Interrupted;
    store.save(&mut running, None, "cancel-finished").unwrap();
    store.delete("conversation-1").unwrap();
    assert_eq!(now(), before + 2);
}
#[test]
fn last_seen_is_written_once_a_minute() {
    let database = Database::new();
    let mut store = database.open();
    store.add_device(&device(1)).unwrap();
    let mut seen = |now| {
        store.touch_device("device-1", now).unwrap();
        store.device_record("device-1").unwrap().unwrap().last_seen
    };
    assert_eq!(seen(1_000_000), Some(1_000_000));
    assert_eq!(seen(1_059_999), Some(1_000_000));
    assert_eq!(seen(1_060_000), Some(1_060_000));
    // A clock set back is believed too.
    assert_eq!(seen(500_000), Some(500_000));
}
#[test]
fn paired_devices_stay_out_of_the_page_the_export_and_the_report() {
    let database = Database::new();
    let mut store = database.open();
    store.add_device(&device(1)).unwrap();
    store.save_laptop(&laptop()).unwrap();
    let gateway = Gateway {
        address: Some(laptop().address),
        public_key: Some(key(30)),
        ..Gateway::default()
    };
    store.save_gateway(&gateway).unwrap();
    let snapshot = store.snapshot().unwrap();
    let texts = [
        serde_json::to_string(&snapshot).unwrap(),
        serde_json::to_string(&crate::export::export(&store).unwrap()).unwrap(),
        serde_json::to_string(&crate::diagnostics::report(Ok(&snapshot), None)).unwrap(),
    ];
    for text in texts {
        for private in [
            &key(1)[..],
            &key(9),
            &key(30),
            "alex@example.com",
            "Alex's iPhone",
            "example-name.ts.net",
            "Studio",
        ] {
            assert!(!text.contains(private), "{private}");
        }
    }
}
#[test]
fn the_records_have_no_place_for_a_secret() {
    let fields = |value: serde_json::Value| {
        let mut names: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        names.sort();
        names.join(" ")
    };
    assert_eq!(
        fields(serde_json::to_value(device(1)).unwrap()),
        "approvalKey capabilities folders id lastSeen login name pairedAt publicKey revokedAt"
    );
    assert_eq!(
        fields(serde_json::to_value(laptop()).unwrap()),
        "address approvalKeyNames approvalKeyOffer deviceId id keyName name nextKeyName publicKey unanswered"
    );
    assert_eq!(
        fields(serde_json::to_value(Gateway::default()).unwrap()),
        "address enabled keyName port publicKey reserved"
    );
}

#[test]
fn only_a_phones_own_keys_that_no_laptop_uses_are_deleted() {
    use crate::keys::InMemory;
    let database = Database::new();
    let store = Mutex::new(database.open());
    let mut record = laptop();
    record.next_key_name = Some("next".into());
    store.lock().unwrap().save_laptop(&record).unwrap();
    let keys = InMemory::default();
    let id = |role, name| KeyId::new(role, name).unwrap();
    for name in ["first", "next", "left", "left-2"] {
        keys.create(&id(KeyRole::Device, name)).unwrap();
    }
    // This device's own identity isn't a pairing's.
    keys.create(&id(KeyRole::Host, "main")).unwrap();
    let names = |role| {
        let found = keys.list(role).unwrap();
        let mut names: Vec<_> = found.iter().map(|key| key.name().to_string()).collect();
        names.sort();
        names
    };

    // Records that can't be read could name any of them.
    let damage = |sql| store.lock().unwrap().db.execute_batch(sql).unwrap();
    damage("INSERT INTO laptops VALUES('host-2','junk')");
    assert!(delete_unused_keys(&store, &keys).is_err());
    assert_eq!(names(KeyRole::Device).len(), 4);
    damage("DELETE FROM laptops WHERE id='host-2'");

    delete_unused_keys(&store, &keys).unwrap();
    assert_eq!(names(KeyRole::Device), ["first", "next"]);
    assert_eq!(names(KeyRole::Host), ["main"]);
    // A phone app that was deleted and installed again has no records.
    store.lock().unwrap().forget_laptop("host-1").unwrap();
    delete_unused_keys(&store, &keys).unwrap();
    assert!(names(KeyRole::Device).is_empty());
}
/// A phone has records from before its key could be replaced.
#[test]
fn a_laptops_record_without_a_next_key_still_loads() {
    let mut old = serde_json::to_value(laptop()).unwrap();
    old.as_object_mut().unwrap().remove("nextKeyName").unwrap();
    assert_eq!(serde_json::from_value::<Laptop>(old).unwrap(), laptop());
}
/// Otherwise the key would count again as soon as the right is given back.
#[test]
fn an_approval_key_goes_with_the_right_to_approve() {
    let database = Database::new();
    let mut store = database.open();
    store.add_device(&device(1)).unwrap();
    let alone = store.change_device("device-1", |d| d.approval_key = Some(key(11)));
    assert_eq!(alone.unwrap().approval_key, None);
    let both = store.change_device("device-1", |d| {
        d.capabilities.push(Capability::Approve);
        d.approval_key = Some(key(11));
    });
    assert_eq!(both.unwrap().approval_key, Some(key(11)));
    let taken = store.change_device("device-1", |d| {
        d.capabilities.retain(|c| *c != Capability::Approve)
    });
    assert_eq!(taken.unwrap().approval_key, None);
    let again = store.change_device("device-1", |d| d.capabilities.push(Capability::Approve));
    assert_eq!(again.unwrap().approval_key, None);
}
