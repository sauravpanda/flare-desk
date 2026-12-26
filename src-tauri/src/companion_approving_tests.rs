//! Setting up the approval key and deciding about notes, from the phone.
use super::*;
use tokio::sync::oneshot;

const NOTE: &str = "approval-1";
const APPROVE: &str = "POST /v1/approvals/approval-1/approve";
const DENY: &str = "POST /v1/approvals/approval-1/deny";
const KEY: &str = "/v1/device/approval-key";

fn offers() -> String {
    format!("POST {KEY}")
}
fn asks() -> String {
    format!("GET {KEY}")
}
/// A task whose note waits, on the laptop and on the phone's screen.
async fn waits(laptop: &Laptop, phone: &Phone) -> Companion {
    let mut waiting = task(TASK, RemoteState::WaitingForApproval, "");
    waiting.summary.folder = Some("Project (in Work)".into());
    let note = serde_json::json!({
        "id": NOTE, "kind": "write-note", "state": "pending", "target": "lead.md",
        "content": "Robin leads.", "replacesFile": false, "withoutReading": false,
        "binding": "binding-1", "createdAt": 5, "laptopOnly": null,
    });
    waiting.approvals = vec![serde_json::from_value(note).unwrap()];
    laptop.lock().tasks = vec![waiting];
    let companion = phone.open(&laptop.host_id).await;
    companion.watch(TASK).unwrap();
    until(&companion, "live", |v| v.live).await;
    companion
}
/// The laptop's user compared the digits and said yes, or no.
fn answers_offer(laptop: &Laptop, yes: bool) {
    let mut state = laptop.lock();
    let (key, _) = state.offered.take().unwrap();
    if yes {
        state.approval_key = Some(key);
    } else {
        state.offered = Some((key, ApprovalKeyState::Refused));
    }
}
async fn allowed_to_approve(laptop: &Laptop, companion: &Companion) {
    companion.set_up_approving().await.unwrap();
    answers_offer(laptop, true);
    companion.approving().await.unwrap();
    assert_eq!(said(companion), Some(Approving::Allowed));
}
fn said(companion: &Companion) -> Option<Approving> {
    companion.view().borrow().approving.clone()
}
fn approval_keys(phone: &Phone) -> usize {
    let stored = phone.keys.list(KeyRole::Approval).unwrap().len();
    let records = phone.records();
    let named = records.first().map_or(0, |l| l.approval_key_names.len());
    assert_eq!(
        stored, named,
        "a key without a name, or a name without a key"
    );
    stored
}
fn bodies(laptop: &Laptop, line: &str) -> Vec<Vec<u8>> {
    let state = laptop.lock();
    let sent = state.seen.iter().filter(|s| s.line() == line);
    sent.map(|s| s.body.clone()).collect()
}
fn questions(phone: &Phone) -> Vec<String> {
    std::mem::take(&mut phone.keys.keys.asked.lock().unwrap())
}

/// The answer to the dialog before Face ID.
fn says(yes: bool) -> oneshot::Receiver<bool> {
    let (tell, told) = oneshot::channel();
    tell.send(yes).unwrap();
    told
}

#[tokio::test]
async fn a_key_counts_only_once_the_laptops_user_allowed_it() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    companion.approving().await.unwrap();
    assert_eq!(said(&companion), Some(Approving::Off));
    companion.set_up_approving().await.unwrap();
    assert_eq!(
        questions(&phone),
        ["Let this phone approve notes on “studio”"]
    );
    let Some(Approving::Waiting { digits }) = said(&companion) else {
        panic!("{:?}", said(&companion));
    };
    let digits = digits.unwrap();
    assert_eq!(digits.len(), 6);
    // Asking again, also after a restart, neither makes a key nor asks the user.
    let companion = phone.open(&laptop.host_id).await;
    companion.set_up_approving().await.unwrap();
    assert_eq!(
        said(&companion),
        Some(Approving::Waiting {
            digits: Some(digits)
        })
    );
    assert_eq!((laptop.seen(&offers()), approval_keys(&phone)), (1, 1));
    assert!(questions(&phone).is_empty());

    answers_offer(&laptop, false);
    companion.approving().await.unwrap();
    assert_eq!(said(&companion), Some(Approving::Refused));
    assert_eq!(approval_keys(&phone), 0);
    allowed_to_approve(&laptop, &companion).await;
    assert_eq!(approval_keys(&phone), 1);
    // Allowed already, so there is nothing to set up.
    companion.set_up_approving().await.unwrap();
    assert_eq!(laptop.seen(&offers()), 2);

    // "Stop approving" on the laptop.
    laptop.lock().approval_key = None;
    companion.approving().await.unwrap();
    assert_eq!(said(&companion), Some(Approving::Off));
    assert_eq!(approval_keys(&phone), 0);
}
#[tokio::test]
async fn digits_are_shown_only_while_the_laptop_confirms_them() {
    let laptop = Laptop::new().await;
    let mut phone = Phone::paired(&laptop);
    phone.options.limits.digits = Duration::from_millis(300);
    let companion = phone.open(&laptop.host_id).await;
    let shows = |v: &View| matches!(v.approving, Some(Approving::Waiting { digits: Some(_) }));
    let hides = |v: &View| v.approving == Some(Approving::Waiting { digits: None });
    companion.set_up_approving().await.unwrap();
    until(&companion, "shown", shows).await;
    // An answer that isn't the laptop's doesn't count.
    laptop.order(&asks(), [Reply::ForgedKeyStatus]);
    assert!(companion.approving().await.is_err());
    until(&companion, "hidden", hides).await;
    companion.approving().await.unwrap();
    until(&companion, "shown again", shows).await;
    companion.suspend();
    assert!(hides(&companion.view().borrow()));
}
#[tokio::test]
async fn the_phones_key_is_not_changed_while_an_approval_key_waits() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    companion.set_up_approving().await.unwrap();
    // After a restart the laptop is asked first.
    for companion in [&companion, &phone.open(&laptop.host_id).await] {
        assert_eq!(companion.renew().await, Err(Problem::ApprovalWaiting));
    }
    assert_eq!(laptop.seen("POST /v1/device/keys"), 0);
    answers_offer(&laptop, true);
    companion.approving().await.unwrap();
    companion.renew().await.unwrap();
}
#[tokio::test]
async fn a_refused_offer_keeps_no_key() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    laptop.order(&offers(), [refuse(429, ErrorCode::TooManyRequests)]);
    let result = companion.set_up_approving().await;
    assert_eq!(result, Err(Problem::Refused(ErrorCode::TooManyRequests)));
    assert_eq!(approval_keys(&phone), 0);
    // It arrived, so the digits are there although the answer was lost.
    laptop.order(&offers(), [Reply::DoneThenCut]);
    companion.set_up_approving().await.unwrap();
    assert!(matches!(said(&companion), Some(Approving::Waiting { .. })));
    assert_eq!(approval_keys(&phone), 1);
    assert_eq!(phone.records()[0].approval_key_offer, None);
}
#[tokio::test]
async fn an_offered_key_is_kept_for_as_long_as_the_offer_can_arrive() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let offered = |i: usize| -> ApprovalKey {
        serde_json::from_slice(&bodies(&laptop, &offers())[i]).unwrap()
    };
    laptop.order(
        &offers(),
        [Reply::Cut, refuse(429, ErrorCode::TooManyRequests)],
    );
    let result = companion.set_up_approving().await;
    assert_eq!(result, Err(Problem::Unanswered));
    assert_eq!(said(&companion), Some(Approving::Off));
    assert_eq!(approval_keys(&phone), 1);
    // Trying again offers the same key. Its refusal says nothing about the first.
    let result = companion.set_up_approving().await;
    assert_eq!(result, Err(Problem::Refused(ErrorCode::TooManyRequests)));
    assert_eq!(offered(0).public_key, offered(1).public_key);
    assert_eq!(approval_keys(&phone), 1);

    // After a restart, the first one arrives: it is this phone's own.
    crate::devices::delete_unused_keys(&phone.host.store, &*phone.keys).unwrap();
    let companion = phone.open(&laptop.host_id).await;
    companion.approving().await.unwrap();
    assert_eq!(approval_keys(&phone), 1);
    laptop.lock().offered = Some((offered(0).public_key, ApprovalKeyState::Waiting));
    companion.approving().await.unwrap();
    let own = |v: &Option<Approving>| matches!(v, Some(Approving::Waiting { digits: Some(_) }));
    assert!(own(&said(&companion)));
    // Now it is known to have arrived, so a no ends it at once.
    answers_offer(&laptop, false);
    companion.approving().await.unwrap();
    assert_eq!(approval_keys(&phone), 0);

    // One that never arrives goes when it can't any more.
    laptop.order(&offers(), [Reply::Cut]);
    assert!(companion.set_up_approving().await.is_err());
    assert_eq!(approval_keys(&phone), 1);
    laptop.clock.store(LATER, Ordering::SeqCst);
    companion.approving().await.unwrap();
    assert_eq!(approval_keys(&phone), 0);
    assert_eq!(phone.records()[0].approval_key_offer, None);
}
#[tokio::test]
async fn no_approval_key_is_offered_while_the_phones_key_changes() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let busy = || refuse(429, ErrorCode::TooManyRequests);
    laptop.order("POST /v1/device/keys", [busy(), busy(), busy()]);
    assert!(companion.renew().await.is_err());
    assert!(companion.view().borrow().renewing);
    let result = companion.set_up_approving().await;
    assert_eq!(result, Err(Problem::Renewing));
    assert_eq!((laptop.seen(&offers()), approval_keys(&phone)), (0, 0));
    assert!(questions(&phone).is_empty());
}
#[tokio::test]
async fn a_question_nobody_answers_ends_and_signs_nothing() {
    let laptop = Laptop::new().await;
    let mut phone = Phone::paired(&laptop);
    phone.options.limits.question = Duration::from_millis(100);
    let companion = waits(&laptop, &phone).await;
    allowed_to_approve(&laptop, &companion).await;
    questions(&phone);
    let review = companion.review(NOTE).unwrap();
    let (tell, told) = oneshot::channel();
    let approve = companion.approve(&review.id, |_| told);
    let result = timeout(Duration::from_secs(20), approve).await;
    let cancelled = Err(Problem::ApprovalKey(KeyError::Cancelled));
    assert_eq!(result.expect("it ends"), cancelled);
    // Too late.
    assert!(tell.send(true).is_err());
    // iOS dropped the dialog.
    let dropped = |_: &str| oneshot::channel().1;
    assert_eq!(companion.approve(&review.id, dropped).await, cancelled);
    assert!(questions(&phone).is_empty());
    assert_eq!((laptop.seen(APPROVE), phone.unanswered()), (0, None));
    companion.approve(&review.id, |_| says(true)).await.unwrap();
}
#[tokio::test]
async fn an_answer_that_does_not_show_the_decision_does_not_count() {
    let laptop = Laptop::new().await;
    let mut phone = Phone::paired(&laptop);
    phone.options.limits.repeat = Duration::from_secs(600);
    let companion = waits(&laptop, &phone).await;
    allowed_to_approve(&laptop, &companion).await;
    let review = companion.review(NOTE).unwrap();
    // The task as it is without this note, and with the note still waiting.
    let waiting = laptop.lock().tasks[0].clone();
    let mut without = waiting.clone();
    without.approvals.clear();
    let reply = |task: &RemoteTask| Reply::Json(200, serde_json::to_string(task).unwrap());
    laptop.order(APPROVE, [reply(&without), reply(&waiting)]);
    let result = companion.approve(&review.id, |_| says(true)).await;
    assert_eq!(result, Err(Problem::Unanswered));
    assert_eq!(delivery(&companion), Some(Delivery::Checking));
    companion.refresh().await.unwrap();
    assert_eq!((laptop.seen(APPROVE), phone.unanswered()), (3, None));
}
#[tokio::test]
async fn the_key_is_kept_while_nobody_can_say_whether_it_counts() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    allowed_to_approve(&laptop, &companion).await;
    let newer =
        r#"{"state":"later","publicKey":null,"challenge":null,"allowedKey":null,"signature":""}"#;
    for reply in [
        Reply::ForgedKeyStatus,
        Reply::Json(200, newer.into()),
        refuse(403, ErrorCode::Forbidden),
        Reply::Cut,
    ] {
        laptop.order(&asks(), [reply]);
        assert!(companion.approving().await.is_err());
        assert_eq!(approval_keys(&phone), 1);
    }
    companion.approving().await.unwrap();
    assert_eq!(said(&companion), Some(Approving::Allowed));
}
#[tokio::test]
async fn another_key_under_this_phones_name_is_reported_without_digits() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let other = laptop.public_key();
    laptop.lock().offered = Some((other, ApprovalKeyState::Waiting));
    companion.set_up_approving().await.unwrap();
    assert_eq!(said(&companion), Some(Approving::Other));
    assert_eq!((laptop.seen(&offers()), approval_keys(&phone)), (0, 0));
}
#[tokio::test]
async fn a_key_the_user_did_not_confirm_is_never_offered() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    *phone.keys.keys.refuse.lock().unwrap() = Some(KeyError::Cancelled);
    let result = companion.set_up_approving().await;
    assert_eq!(result, Err(Problem::ApprovalKey(KeyError::Cancelled)));
    assert_eq!((laptop.seen(&offers()), approval_keys(&phone)), (0, 0));
}
#[tokio::test]
async fn a_note_is_approved_as_it_was_shown() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = waits(&laptop, &phone).await;
    allowed_to_approve(&laptop, &companion).await;
    questions(&phone);
    let review = companion.review(NOTE).unwrap();
    let question = "Create “lead.md” in “Project (in Work)” on “studio”";
    // No to the dialog: no Face ID, and nothing is sent.
    let result = companion.approve(&review.id, |_| says(false)).await;
    assert_eq!(result, Err(Problem::ApprovalKey(KeyError::Cancelled)));
    assert!(questions(&phone).is_empty());
    // The laptop checks the signature over what it holds.
    let asked = move |text: &str| says(text == question);
    companion.approve(&review.id, asked).await.unwrap();
    assert_eq!(questions(&phone), [question]);
    assert_eq!((laptop.seen(APPROVE), phone.unanswered()), (1, None));
    let state = laptop.lock().tasks[0].approvals[0].state;
    assert_eq!(state, RemoteApprovalState::Approved);
}
#[tokio::test]
async fn nothing_is_sent_for_a_review_that_ended_or_without_a_key_that_counts() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = Arc::new(waits(&laptop, &phone).await);
    let review = companion.review(NOTE).unwrap().id.clone();
    let approve = |id: String| {
        let companion = companion.clone();
        async move { companion.approve(&id, |_| says(true)).await }
    };
    let forbidden = Err(Problem::Refused(ErrorCode::Forbidden));
    assert_eq!(approve(review.clone()).await, forbidden);
    allowed_to_approve(&laptop, &companion).await;
    // Turning the passcode off deleted it, and the laptop doesn't know.
    let key = phone.keys.list(KeyRole::Approval).unwrap().remove(0);
    phone.keys.delete(&key).unwrap();
    let gone = Err(Problem::ApprovalKey(KeyError::Missing));
    assert_eq!(approve(review.clone()).await, gone);
    assert_eq!(said(&companion), Some(Approving::KeyGone));
    allowed_to_approve(&laptop, &companion).await;

    let changed = Err(Problem::Refused(ErrorCode::ApprovalChanged));
    assert_eq!(approve("another".into()).await, changed);
    // It ends while the user is asked.
    let leaves = companion.clone();
    let ends = move |_: &str| {
        leaves.end_review();
        says(true)
    };
    questions(&phone);
    assert_eq!(companion.approve(&review, ends).await, changed);
    assert!(questions(&phone).is_empty());
    assert_eq!((laptop.seen(APPROVE), phone.unanswered()), (0, None));
}
#[tokio::test]
async fn a_decision_without_an_answer_is_repeated_exactly_while_it_can_count() {
    for approves in [true, false] {
        let laptop = Laptop::new().await;
        let mut phone = Phone::paired(&laptop);
        // Only a refresh repeats it here.
        phone.options.limits.repeat = Duration::from_secs(600);
        let companion = waits(&laptop, &phone).await;
        allowed_to_approve(&laptop, &companion).await;
        questions(&phone);
        let review = companion.review(NOTE).unwrap();
        let line = if approves { APPROVE } else { DENY };
        let decide = || async {
            if approves {
                companion.approve(&review.id, |_| says(true)).await
            } else {
                companion.deny(NOTE, "binding-1").await
            }
        };
        laptop.order(line, [Reply::Cut, Reply::Cut]);
        assert_eq!(decide().await, Err(Problem::Unanswered));
        assert_eq!(delivery(&companion), Some(Delivery::Checking));
        let kept = phone.unanswered().unwrap();
        assert!(!kept.body.contains("signature") && !kept.body.contains("Robin"));
        // Only one thing at a time.
        assert_eq!(decide().await, Err(Problem::Unsettled));
        // It gets through at last, with the same signature, and nobody is asked
        // again.
        companion.refresh().await.unwrap();
        assert_eq!(phone.unanswered(), None);
        let sent = bodies(&laptop, line);
        assert_eq!(sent.len(), 3);
        assert!(sent.iter().all(|body| *body == sent[0]));
        assert_eq!(questions(&phone).len(), usize::from(approves));
        assert!(companion.link.deciding.lock().unwrap().is_none());
    }
}
#[tokio::test]
async fn a_repeated_decision_goes_out_without_anyone_asking() {
    let laptop = Laptop::new().await;
    let mut phone = Phone::paired(&laptop);
    phone.options.limits.repeat = Duration::from_millis(20);
    let companion = waits(&laptop, &phone).await;
    laptop.order(DENY, [(); 4].map(|()| Reply::Cut));
    let result = companion.deny(NOTE, "binding-1").await;
    assert_eq!(result, Err(Problem::Unanswered));
    eventually("answered", || phone.unanswered().is_none()).await;
    assert_eq!(laptop.seen(DENY), 5);
}
#[tokio::test]
async fn a_refused_repeat_never_hides_that_the_note_was_approved() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = waits(&laptop, &phone).await;
    allowed_to_approve(&laptop, &companion).await;
    let review = companion.review(NOTE).unwrap();
    // The first one is carried out, and only its answer is lost.
    let refused = refuse(409, ErrorCode::SignatureExpired);
    laptop.order(APPROVE, [Reply::DoneThenCut, refused]);
    companion.approve(&review.id, |_| says(true)).await.unwrap();
    assert_eq!((laptop.seen(APPROVE), phone.unanswered()), (2, None));
}
#[tokio::test]
async fn a_decision_that_cannot_count_any_more_is_not_sent_again() {
    for restarted in [true, false] {
        let laptop = Laptop::new().await;
        let mut phone = Phone::paired(&laptop);
        phone.options.limits.repeat = Duration::from_secs(600);
        let mut companion = waits(&laptop, &phone).await;
        allowed_to_approve(&laptop, &companion).await;
        let review = companion.review(NOTE).unwrap();
        laptop.order(APPROVE, [Reply::Cut, Reply::Cut]);
        let result = companion.approve(&review.id, |_| says(true)).await;
        assert_eq!(result, Err(Problem::Unanswered));
        if restarted {
            // The signature is gone, and the phone only asks.
            companion = phone.open(&laptop.host_id).await;
            let shown = companion.view().borrow().unanswered.clone().unwrap();
            assert_eq!(shown.decision, Some(Decision::Approve));
            assert_eq!(shown.task.as_deref(), Some(TASK));
            companion.refresh().await.unwrap();
            assert_eq!(delivery(&companion), Some(Delivery::Checking));
        }
        laptop.clock.store(LATER, Ordering::SeqCst);
        companion.refresh().await.unwrap();
        assert_eq!(delivery(&companion), Some(Delivery::NotSent));
        assert_eq!(laptop.seen(APPROVE), 2);
        // The user can't send the old one, but can decide again.
        let id = phone.unanswered().unwrap().id;
        let again = companion.send_again(&id).await;
        assert_eq!(again, Err(Problem::Unsettled));
        companion.dismiss(&id).await.unwrap();
        assert_eq!(phone.unanswered(), None);
    }
}
#[tokio::test]
async fn a_refused_decision_leaves_nothing_to_settle() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = waits(&laptop, &phone).await;
    allowed_to_approve(&laptop, &companion).await;
    let review = companion.review(NOTE).unwrap();
    use ErrorCode::*;
    for code in [
        SignatureExpired,
        ApprovalChanged,
        AlreadyDecided,
        Busy,
        Invalid,
        Forbidden,
    ] {
        laptop.order(APPROVE, [refuse(409, code)]);
        let result = companion.approve(&review.id, |_| says(true)).await;
        assert_eq!(result, Err(Problem::Refused(code)));
        assert_eq!(phone.unanswered(), None);
    }
    // A note is denied by what was on the screen.
    let changed = companion.deny(NOTE, "binding-2").await;
    assert_eq!(changed, Err(Problem::Refused(ApprovalChanged)));
    assert_eq!(laptop.seen(DENY), 0);
}
#[tokio::test]
async fn no_approval_key_outlives_its_pairing() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    allowed_to_approve(&laptop, &companion).await;
    // One that no record names goes at the start, and the other stays.
    let left = KeyId::new(KeyRole::Approval, "left").unwrap();
    phone.keys.create(&left).unwrap();
    crate::devices::delete_unused_keys(&phone.host.store, &*phone.keys).unwrap();
    assert_eq!(approval_keys(&phone), 1);
    companion.forget().await.unwrap();
    assert_eq!(phone.keys.list(KeyRole::Approval), Ok(vec![]));
    assert_eq!(phone.records(), []);
}

// ---------------------------------------------------------- The real gateway

pub(super) struct Folder(pub(super) PathBuf);
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
impl Real {
    /// A note that waits, as if a model had proposed it. Written by the real host.
    pub(super) fn proposes(&self, folder: &Folder, path: &str) -> String {
        let answer = Message::new("assistant", "Robin does.".into());
        let conversation = Conversation {
            id: id(),
            title: "Team".into(),
            messages: vec![Message::new("user", "Who leads?".into()), answer.clone()],
            updated_at: 1,
        };
        let data = serde_json::to_string(&conversation).unwrap();
        let sql = "INSERT INTO conversations VALUES(?1,?2)";
        let store = || self.host.store.lock().unwrap();
        store().db.execute(sql, [&conversation.id, &data]).unwrap();
        let grant = self.host.grant_folder(folder.0.to_str().unwrap()).unwrap();
        let note = crate::contract::SaveNote {
            idempotency_key: id(),
            conversation_id: conversation.id,
            message_id: answer.id,
            grant_id: grant.id,
            path: path.into(),
            content: "Robin leads.".into(),
        };
        let mut task = self.host.save_note(note).unwrap();
        task.direct = false;
        let data = serde_json::to_string(&task).unwrap();
        let sql = "UPDATE tasks SET data=?2 WHERE id=?1";
        store().db.execute(sql, [&task.id, &data]).unwrap();
        task.id
    }
}
#[tokio::test]
async fn a_phone_sets_up_approving_and_decides_through_the_real_gateway() {
    let laptop = Real::new().await;
    let (phone, companion) = laptop.pair().await;
    let folder = Folder(std::env::temp_dir().join(format!("desk-phone-approves-{}", id())));
    std::fs::create_dir_all(&folder.0).unwrap();
    let device = phone.records()[0].device_id.clone();
    companion.set_up_approving().await.unwrap();
    let question = laptop.access.approving_question(&device).await.unwrap();
    let digits = Some(question.digits.clone());
    assert_eq!(said(&companion), Some(Approving::Waiting { digits }));
    let answered = laptop.access.answer_approving(&question, Answer::Allow);
    answered.await.unwrap();
    companion.approving().await.unwrap();
    assert_eq!(said(&companion), Some(Approving::Allowed));

    let offered = |v: &View| v.live && !v.actions().approve.is_empty();
    let note = |v: &View| v.task.as_ref().unwrap().approvals[0].clone();
    let first = laptop.proposes(&folder, "lead.md");
    companion.watch(&first).unwrap();
    let view = until(&companion, "offered", offered).await;
    let review = companion.review(&note(&view).id).unwrap();
    companion.approve(&review.id, |_| says(true)).await.unwrap();
    let file = folder.0.join("lead.md");
    eventually("the note is written", || file.exists()).await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "Robin leads.");
    let _ = laptop.host.cancel(&first);
    eventually("the worker ends", || !laptop.host.busy()).await;

    let second = laptop.proposes(&folder, "other.md");
    companion.watch(&second).unwrap();
    let shown = |v: &View| offered(v) && v.task.as_ref().unwrap().summary.id == second;
    let shown = note(&until(&companion, "offered", shown).await);
    companion.deny(&shown.id, &shown.binding).await.unwrap();
    let stored = laptop.host.store.lock().unwrap().approval(&shown.id);
    assert_eq!(stored.unwrap().state, "denied");
    assert!(!folder.0.join("other.md").exists());
    let _ = laptop.host.cancel(&second);

    laptop.access.stop_approving(&device).await.unwrap();
    companion.approving().await.unwrap();
    assert_eq!(said(&companion), Some(Approving::Off));
    assert_eq!(approval_keys(&phone), 0);
}
