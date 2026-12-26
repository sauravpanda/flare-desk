//! The phone's screens' side of pairing and watching, with the same stand-ins
//! as the client's own tests.
use super::*;
use crate::laptop::{Laptops, NoticeKind, Reason, Stage, Status};

/// The app on a phone, and how often it told the page that something changed.
fn app(phone: &Phone) -> (Arc<Laptops>, Arc<AtomicU64>) {
    let told = Arc::new(AtomicU64::new(0));
    let count = told.clone();
    let (host, keys) = (phone.host.clone(), phone.keys.clone());
    let laptops = Laptops::new(host, keys, phone.options.clone(), move || {
        count.fetch_add(1, Ordering::SeqCst);
    });
    (laptops, told)
}
async fn shows(laptops: &Laptops, what: &str, test: impl Fn(&Status) -> bool) -> Status {
    let wait = async {
        loop {
            let status = laptops.status().await.unwrap();
            if test(&status) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let found = timeout(Duration::from_secs(30), wait).await;
    match found {
        Ok(status) => status,
        Err(_) => panic!("never {what}: {:?}", laptops.status().await),
    }
}
fn connected(status: &Status) -> bool {
    let laptop = status.laptop.as_ref();
    laptop.is_some_and(|l| l.view.connection == Connection::Connected)
}
fn code(laptop: &Laptop) -> String {
    serde_json::to_string(&laptop.code()).unwrap()
}
fn reason(word: &str) -> serde_json::Value {
    word.into()
}
fn word(result: Result<(), Reason>) -> serde_json::Value {
    serde_json::to_value(result.unwrap_err()).unwrap()
}

#[tokio::test]
async fn pairing_opens_the_laptop_and_pairing_again_opens_it_anew() {
    let laptop = Laptop::new().await;
    let phone = Phone::new(&laptop);
    let (laptops, told) = app(&phone);
    let status = laptops.status().await.unwrap();
    assert!(status.laptop.is_none() && status.pairing.is_none() && status.can_pair);
    let mut devices = Vec::new();
    for (left, notice) in [
        (None, None),
        (None, None),
        (Some(Reply::Cut), Some(NoticeKind::ListedTwice)),
    ] {
        laptop.order("DELETE /v1/device", left);
        laptops.pair(code(&laptop), PHONE.into()).await.unwrap();
        let status = shows(&laptops, "asked", |s| {
            matches!(s.pairing, Some(Stage::Confirm { .. }))
        });
        let Some(Stage::Confirm { digits }) = status.await.pairing else {
            unreachable!()
        };
        assert_eq!(Some(&digits), laptop.lock().digits.as_ref());
        laptop.lock().pairing = Some(PairingState::Allowed);
        let status = shows(&laptops, "paired", |s| s.pairing.is_none() && connected(s)).await;
        assert_eq!(status.notice.map(|notice| notice.kind), notice);
        assert_eq!(status.laptop.unwrap().view.tasks.len(), 1);
        devices.push(phone.records()[0].device_id.clone());
        // The one from before is closed, and the new one can watch.
        laptops.watch(TASK).await.unwrap();
        shows(&laptops, "watched", |s| {
            s.laptop.as_ref().is_some_and(|l| l.view.live && l.can_stop)
        })
        .await;
    }
    devices.dedup();
    assert_eq!(devices.len(), 3);
    assert!(told.load(Ordering::SeqCst) > 0);
    laptops.dismiss_notice();
    assert_eq!(laptops.status().await.unwrap().notice, None);
}
#[tokio::test]
async fn a_pairing_that_ends_badly_says_how() {
    let laptop = Laptop::new().await;
    let phone = Phone::new(&laptop);
    let (laptops, _) = app(&phone);
    for (state, stage) in [
        (PairingState::Refused, Stage::Refused),
        (PairingState::Expired, Stage::Expired),
    ] {
        let code = code(&laptop);
        laptop.lock().pairing = Some(state);
        laptops.pair(code, PHONE.into()).await.unwrap();
        shows(&laptops, "ended", |s| s.pairing.as_ref() == Some(&stage)).await;
    }
    laptop.order("POST /v1/pairings", [refuse(409, ErrorCode::PairingUsed)]);
    laptops.pair(code(&laptop), PHONE.into()).await.unwrap();
    let failed = |s: &Status| matches!(s.pairing, Some(Stage::Failed { .. }));
    let status = shows(&laptops, "failed", failed).await;
    assert_eq!(
        serde_json::to_value(status.pairing).unwrap(),
        serde_json::json!({ "stage": "failed", "reason": "pairing-used" })
    );
    assert_eq!(
        word(laptops.pair("no code".into(), PHONE.into()).await),
        reason("bad-code")
    );
    laptops.end_pairing();
    assert_eq!(laptops.status().await.unwrap().pairing, None);
    assert_eq!(phone.records().len(), 0);
}
#[tokio::test]
async fn a_pairing_without_an_answer_can_be_asked_about_again_or_given_up() {
    let laptop = Laptop::new().await;
    let mut phone = Phone::new(&laptop);
    phone.options.limits.ask_for = Duration::ZERO;
    let (laptops, _) = app(&phone);
    laptop.lock().pairing = Some(PairingState::Waiting);
    let silent = |s: &Status| matches!(s.pairing, Some(Stage::NoAnswer { .. }));
    laptops.pair(code(&laptop), PHONE.into()).await.unwrap();
    shows(&laptops, "silent", silent).await;
    assert_eq!(phone.keys(), (1, 1));
    // Giving up deletes the key that nobody uses.
    laptops.end_pairing();
    eventually("deleted", || phone.keys() == (1, 0)).await;

    laptops.pair(code(&laptop), PHONE.into()).await.unwrap();
    shows(&laptops, "silent", silent).await;
    laptop.lock().pairing = Some(PairingState::Allowed);
    laptops.ask_again();
    shows(&laptops, "paired", |s| s.pairing.is_none() && connected(s)).await;
}
#[tokio::test]
async fn a_code_from_another_laptop_is_refused() {
    let (laptop, other) = (Laptop::new().await, Laptop::new().await);
    let phone = Phone::paired(&laptop);
    let (laptops, _) = app(&phone);
    let refused = laptops.pair(code(&other), PHONE.into()).await;
    assert_eq!(word(refused), reason("other-laptop"));
    assert!(other.lines().is_empty());
    assert_eq!(phone.records().len(), 1);
}
#[tokio::test]
async fn forgetting_says_when_the_laptop_may_still_list_the_phone() {
    for (replies, kind) in [
        (vec![], None),
        (
            vec![refuse(403, ErrorCode::Forbidden)],
            Some(NoticeKind::StillListed),
        ),
        (vec![Reply::Cut], Some(NoticeKind::MaybeListed)),
    ] {
        let laptop = Laptop::new().await;
        let phone = Phone::paired(&laptop);
        let (laptops, _) = app(&phone);
        shows(&laptops, "connected", connected).await;
        laptop.order("DELETE /v1/device", replies);
        laptops.forget().await.unwrap();
        let status = laptops.status().await.unwrap();
        assert_eq!(status.laptop, None);
        let notice = status.notice;
        assert_eq!(notice.as_ref().map(|notice| notice.kind), kind);
        assert!(notice.is_none_or(|notice| notice.laptop == "studio"));
        assert_eq!((phone.records().len(), phone.has_key("key-1")), (0, false));
    }
}
#[tokio::test]
async fn a_removal_on_the_laptop_stays_on_the_screen() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let (laptops, _) = app(&phone);
    shows(&laptops, "connected", connected).await;
    laptop.lock().problem = Some(ErrorCode::Revoked);
    let _ = laptops.refresh().await;
    eventually("deleted", || phone.records().is_empty()).await;
    let laptop = laptops.status().await.unwrap().laptop.unwrap();
    assert_eq!(laptop.view.connection, Connection::Removed);
    assert!(laptop.view.tasks.is_empty() && !laptop.can_stop);
}
#[tokio::test]
async fn the_app_lets_go_in_the_background_and_picks_up_in_front() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let (laptops, _) = app(&phone);
    laptops.watch(TASK).await.unwrap();
    let live = |s: &Status| s.laptop.as_ref().is_some_and(|l| l.view.live);
    shows(&laptops, "live", live).await;
    laptops.background();
    let status = laptops.status().await.unwrap();
    assert!(!live(&status) && !status.laptop.unwrap().can_stop);
    laptops.foreground().await.unwrap();
    shows(&laptops, "live again", live).await;
    // The app may be stopped before it says that it is leaving.
    let streams = laptop.seen(STREAM);
    laptops.foreground().await.unwrap();
    shows(&laptops, "live once more", live).await;
    assert!(laptop.seen(STREAM) > streams);
}
/// The page gets names and text. Keys and addresses stay in the host.
#[tokio::test]
async fn the_status_holds_no_address_and_no_key() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let (laptops, _) = app(&phone);
    let status = shows(&laptops, "connected", connected).await;
    let text = serde_json::to_string(&status).unwrap();
    assert!(text.contains(r#""name":"studio""#) && text.contains(r#""canStop":false"#));
    for private in [NAME, &laptop.public_key(), "phone-1", "key-1"] {
        assert!(!text.contains(private), "{text}");
    }
}
/// What the Simulator does: past Serve, to the real gateway, which checks the
/// address, the login header and every signature as always.
#[tokio::test]
async fn the_simulator_reaches_the_real_gateway_without_serve() {
    let real = Real::new().await;
    let mut phone = Phone::with(&real.certificate);
    phone.options.stand_in = None;
    phone.options.loopback = Some(real.port);
    let mut pairing = real.allowed(&phone).await;
    assert!(matches!(pairing.wait().await, Ok(Paired::Allowed { .. })));
    let (laptops, _) = app(&phone);
    shows(&laptops, "connected", connected).await;
    // Another program on that port isn't the laptop.
    let impostor = TcpListener::bind("127.0.0.1:0").await.unwrap();
    phone.options.loopback = Some(impostor.local_addr().unwrap().port());
    drop(impostor);
    let (laptops, _) = app(&phone);
    assert_eq!(word(laptops.refresh().await), reason("unreachable"));
}
/// A laptop to try the Simulator with, when nobody is there to answer the
/// desktop app's dialog. It is the real host and gateway with a pretend model,
/// and it lets in whoever uses its code. docs/device-pairing.md says how to use
/// it. The folder holds what the phone needs, and files that ask for something:
/// `code` missing makes a new code, `task` missing starts a task, `approval`
/// missing makes one that waits for the laptop's user, `off` turns phone access
/// off while it is there, and `end` ends it all. Only one task runs at a time.
#[tokio::test]
#[ignore = "waits for a phone; see docs/device-pairing.md"]
async fn a_laptop_for_the_simulator() {
    let folder = PathBuf::from(std::env::var("FLARE_DESK_STAND_IN").expect("a folder"));
    let real = Arc::new(Real::new().await);
    let write = |name: &str, text: &str| std::fs::write(folder.join(name), text).unwrap();
    let there = |name: &str| folder.join(name).exists();
    write("port", &real.port.to_string());
    let (mut on, mut words) = (true, 0);
    while !there("end") {
        if there("off") == on {
            on = !on;
            if on {
                real.turn_on().await;
            } else {
                real.access.turn_off().await.unwrap();
            }
        }
        if on && !there("code") {
            let (laptop, digits) = (real.clone(), folder.join("digits"));
            let runtime = tokio::runtime::Handle::current();
            let code = real.access.begin_pairing(move |question| {
                std::fs::write(digits, &question.digits).unwrap();
                // Long enough to see the digits on the phone.
                std::thread::sleep(Duration::from_secs(8));
                let allow = Answer::Allow;
                let answered = laptop.access.answer_pairing(&question.pairing, allow);
                let _ = runtime.block_on(answered);
            });
            // It is off after the last phone has left.
            match code.await {
                Ok(code) => write("code", &serde_json::to_string(&code).unwrap()),
                Err(_) => on = false,
            }
        }
        if !there("approval") && !real.host.busy() {
            write("approval", &waits_for_approval(&real).await);
        }
        if !there("task") && !real.host.busy() {
            write("task", &real.submit("Count to a thousand"));
        }
        words += 1;
        real.say.send(format!("{words} ").leak()).unwrap();
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    real.access.turn_off().await.unwrap();
}
/// A task as it is while a note waits for the laptop's user.
async fn waits_for_approval(real: &Real) -> String {
    let task = real.submit("Note down who leads the project");
    real.host.cancel(&task).unwrap();
    while real.host.busy() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let mut store = real.host.store.lock().unwrap();
    let grant = Grant {
        id: id(),
        device: store.device.clone(),
        root: "/nowhere".into(),
        label: "Project".into(),
        created_at: 1,
        revoked_at: None,
    };
    store.save_grant(&grant).unwrap();
    let mut waiting = store.task(&task).unwrap();
    waiting.state = crate::contract::Status::WaitingForApproval;
    waiting.grant_id = Some(grant.id);
    let conversation = store.conversation(&waiting.conversation_id).unwrap();
    let approval = Approval {
        id: id(),
        task_id: task.clone(),
        tool_call_id: id(),
        device: store.device.clone(),
        tool: "write_note".into(),
        arguments: serde_json::json!({"path": "lead.md", "content": "Robin leads the project."}),
        target: "lead.md".into(),
        expected_version: None,
        binding: id(),
        state: "pending".into(),
        created_at: 5,
        decided_at: None,
        decided_by: None,
        without_reading: false,
        read_files: vec!["team.md".into()],
        unrequested: true,
    };
    store
        .save_with_approval(&mut waiting, Some(&conversation), "test", None, &approval)
        .unwrap();
    task
}
#[tokio::test]
async fn keys_that_no_record_names_are_deleted_at_start() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let mut record = phone.records().remove(0);
    record.next_key_name = Some("key-2".into());
    phone
        .host
        .store
        .lock()
        .unwrap()
        .save_laptop(&record)
        .unwrap();
    // An app killed while pairing leaves a key behind.
    for name in ["key-2", "left"] {
        phone.keys.create(&key_named(name).unwrap()).unwrap();
    }
    let (laptops, _) = app(&phone);
    let kept = ["key-1", "key-2", "left"].map(|name| phone.has_key(name));
    assert_eq!(kept, [true, true, false]);
    shows(&laptops, "connected", connected).await;
}
