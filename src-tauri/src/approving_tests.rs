//! Approving and denying from a phone, through the gateway. Every note here is
//! proposed and written by the real host, in a folder of the test's own.
use super::*;
use crate::remote::{
    ApprovalKeyState, ApprovalKeyStatus, LaptopOnly, RemoteApproval, RemoteApprovalKind,
    RemoteApprovalState, RemoteApprove, RemoteDeny,
};
use std::path::Path;

struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("desk-approving-{}", id()));
        std::fs::create_dir_all(folder.join("Project")).unwrap();
        Self(folder)
    }
    fn path(&self) -> PathBuf {
        self.0.join("Project")
    }
    fn files(&self) -> usize {
        std::fs::read_dir(self.path()).unwrap().count()
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
const TEXT: &str = "Alex leads the team.";
impl Laptop {
    /// A note that waits for the user, as if a model had proposed it.
    fn proposes(&self, folder: &Path, path: &str) -> Approval {
        let answer = Message::new("assistant", "Alex does.".into());
        let conversation = Conversation {
            id: id(),
            title: "Team".into(),
            messages: vec![Message::new("user", "Who leads?".into()), answer.clone()],
            updated_at: 1,
        };
        let data = serde_json::to_string(&conversation).unwrap();
        let sql = "INSERT INTO conversations VALUES(?1,?2)";
        let row = params![conversation.id, data];
        self.store().db.execute(sql, row).unwrap();
        let grant = self.host.grant_folder(folder.to_str().unwrap()).unwrap();
        let note = SaveNote {
            idempotency_key: id(),
            conversation_id: conversation.id,
            message_id: answer.id,
            grant_id: grant.id,
            path: path.into(),
            content: TEXT.into(),
        };
        let task = self.host.save_note(note).unwrap();
        self.force_task(&task.id, |task| task.direct = false);
        self.store().approvals_for(&task.id).unwrap().remove(0)
    }
    /// A phone that may approve, with a key whose digits the user compared.
    async fn approver(&self) -> Phone {
        let phone = self.phone();
        phone.keys.create(&approval_key()).unwrap();
        self.allows(&phone).await;
        phone
    }
    /// The phone offers its key and the user says yes on the laptop.
    async fn allows(&self, phone: &Phone) {
        self.offered(phone).await;
        let asked = self.access.approving_question(&phone.id).await.unwrap();
        self.access.answer_approving(&asked, ALLOW).await.unwrap();
    }
    async fn offered(&self, phone: &Phone) -> ApprovalKeyStatus {
        let call = phone.offering(self);
        self.key_status(phone, call).await
    }
    async fn asked_about(&self, phone: &Phone) -> ApprovalKeyStatus {
        let call = phone.call(self, "GET", "/v1/device/approval-key");
        self.key_status(phone, call).await
    }
    /// The answer to `call`, checked as the phone does.
    async fn key_status(&self, phone: &Phone, call: Call) -> ApprovalKeyStatus {
        let nonce = call.nonce();
        let status: ApprovalKeyStatus = self.send(call).await.read();
        let (host, key) = (self.host_id(), self.host_key());
        status.verify(&host, &phone.id, &nonce, &key).unwrap();
        let mut forged = status.clone();
        forged.allowed_key = Some(hex(&key));
        assert!(forged.verify(&host, &phone.id, &nonce, &key).is_err());
        // It answers no other request.
        assert!(status.verify(&host, &phone.id, &[0; 16], &key).is_err());
        status
    }
    /// What the phone shows for the user to compare.
    fn digits_on(&self, phone: &Phone, status: &ApprovalKeyStatus) -> String {
        let own = phone.offer(self).public_key;
        let host_key = hex(&self.host_key());
        let digits = status.digits(&self.host_id(), &phone.id, &own, &host_key);
        digits.unwrap()
    }
    async fn shown(&self, phone: &Phone, approval: &Approval) -> RemoteTask {
        let target = format!("/v1/tasks/{}", approval.task_id);
        self.ask(phone, "GET", &target).await.read()
    }
    fn stored(&self, approval: &Approval) -> Approval {
        self.store().approval(&approval.id).unwrap()
    }
    fn device(&self, phone: &Phone) -> Device {
        self.store().device_record(&phone.id).unwrap().unwrap()
    }
    /// Changes a phone's record in a way that no command offers.
    fn force(&self, phone: &Phone, change: impl FnOnce(&mut Device)) {
        let mut device = self.device(phone);
        change(&mut device);
        let data = serde_json::to_string(&device).unwrap();
        let sql = "UPDATE devices SET data=?2 WHERE id=?1";
        let row = params![device.id, data];
        self.store().db.execute(sql, row).unwrap();
    }
    fn force_approval(&self, approval: &Approval) {
        let data = serde_json::to_string(approval).unwrap();
        let sql = "UPDATE approvals SET data=?2, state=?3 WHERE id=?1";
        let row = params![approval.id, data, approval.state];
        self.store().db.execute(sql, row).unwrap();
    }
    fn force_task(&self, id: &str, change: impl FnOnce(&mut Task)) {
        let mut task = self.store().task(id).unwrap();
        change(&mut task);
        let data = serde_json::to_string(&task).unwrap();
        let sql = "UPDATE tasks SET data=?2 WHERE id=?1";
        self.store().db.execute(sql, params![id, data]).unwrap();
    }
    /// How often a decision was stored for this task.
    fn decisions(&self, task: &str) -> usize {
        let store = self.store();
        let sql = "SELECT data FROM events WHERE task_id=?1";
        let events = texts(&store, sql, [task]).unwrap();
        let events = events.iter().map(|e| parse::<crate::contract::Event>(e));
        events
            .filter(|e| matches!(&*e.as_ref().unwrap().kind, "approved" | "denied"))
            .count()
    }
    /// Waits until the decision was carried out, and ends the model's next step,
    /// which would wait for words.
    async fn finished(&self, approval: &Approval) {
        eventually("the note is settled", || {
            !matches!(&*self.stored(approval).state, "pending" | "approved")
        })
        .await;
        let _ = self.host.cancel(&approval.task_id);
        eventually("the worker ends", || !self.host.busy()).await;
    }
}
fn approval_key() -> KeyId {
    KeyId::new(KeyRole::Approval, "laptop").unwrap()
}
fn post(phone: &Phone, laptop: &Laptop, target: &str, body: &impl serde::Serialize) -> Call {
    phone.call_with(laptop, "POST", target, serde_json::to_vec(body).unwrap())
}
impl Phone {
    fn present(&self, text: &[u8]) -> Result<Vec<u8>, KeyError> {
        self.keys
            .sign(&approval_key(), text, Consent::Ask("Create"))
    }
    fn offer(&self, laptop: &Laptop) -> ApprovalKey {
        let key = self.keys.public_key(&approval_key()).unwrap();
        let sign = |text: &[u8]| self.present(text);
        ApprovalKey::new(&laptop.host_id(), &self.id, &key, sign).unwrap()
    }
    fn offering(&self, laptop: &Laptop) -> Call {
        post(self, laptop, "/v1/device/approval-key", &self.offer(laptop))
    }
    /// Another approval key in place of the one it had.
    fn new_approval_key(&self) {
        self.keys.delete(&approval_key()).unwrap();
        self.keys.create(&approval_key()).unwrap();
    }
    /// What the user agrees to when this is on the screen.
    fn agrees(&self, laptop: &Laptop, shown: &RemoteTask) -> RemoteApprove {
        let folder = shown.summary.folder.as_deref().unwrap();
        let sign = |text: &[u8]| self.present(text);
        let (host, approval) = (laptop.host_id(), &shown.approvals[0]);
        RemoteApprove::sign(&host, &self.id, &id(), laptop.now(), folder, approval, sign).unwrap()
    }
    async fn approves(
        &self,
        laptop: &Laptop,
        approval: &Approval,
        request: &RemoteApprove,
    ) -> Reply {
        let target = format!("/v1/approvals/{}/approve", approval.id);
        laptop.send(post(self, laptop, &target, request)).await
    }
    async fn denies(&self, laptop: &Laptop, approval: &Approval, request: &RemoteDeny) -> Reply {
        let target = format!("/v1/approvals/{}/deny", approval.id);
        laptop.send(post(self, laptop, &target, request)).await
    }
}
fn denial(approval: &Approval) -> RemoteDeny {
    RemoteDeny {
        operation_id: id(),
        binding: approval.binding.clone(),
    }
}

// ----------------------------------------------------------------- The key

#[tokio::test]
async fn an_approval_key_counts_only_after_the_digits_were_compared() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    phone.keys.create(&approval_key()).unwrap();
    let none = laptop.asked_about(&phone).await;
    assert_eq!(
        (none.state, none.public_key),
        (ApprovalKeyState::None, None)
    );
    assert!(laptop.access.approving_question(&phone.id).await.is_err());

    // Sending the key gives no rights, and the laptop only says that it waits.
    let waiting = laptop.offered(&phone).await;
    assert_eq!(waiting.state, ApprovalKeyState::Waiting);
    let own = phone.offer(&laptop).public_key;
    assert_eq!(waiting.public_key.as_ref(), Some(&own));
    let nothing = |device: Device| {
        assert_eq!(device.approval_key, None);
        assert!(!device.may(Capability::Approve));
    };
    nothing(laptop.device(&phone));
    let shown = laptop.access.status().await.unwrap().phones.remove(0);
    assert!(shown.asks_to_approve && !shown.may_approve);

    // Both show the same six digits, also after a lost answer.
    let asked = laptop.access.approving_question(&phone.id).await.unwrap();
    assert_eq!(asked.digits.len(), 6);
    assert_eq!(asked.digits, laptop.digits_on(&phone, &waiting));
    for again in [
        laptop.offered(&phone).await,
        laptop.asked_about(&phone).await,
    ] {
        assert_eq!(laptop.digits_on(&phone, &again), asked.digits);
    }
    assert_eq!((&*asked.name, &*asked.login), ("Alex's iPhone", LOGIN_NAME));
    assert!(!asked.replaces);

    laptop.access.answer_approving(&asked, ALLOW).await.unwrap();
    let device = laptop.device(&phone);
    assert_eq!(device.approval_key, Some(own.clone()));
    assert!(device.may(Capability::Approve));
    for allowed in [
        laptop.asked_about(&phone).await,
        laptop.offered(&phone).await,
    ] {
        assert_eq!(allowed.state, ApprovalKeyState::Allowed);
        assert_eq!(allowed.public_key.as_ref(), Some(&own));
        assert_eq!(allowed.challenge, None);
    }
    let shown = laptop.access.status().await.unwrap().phones.remove(0);
    assert!(shown.may_approve && !shown.asks_to_approve);
    // One answer to one question.
    assert!(laptop.access.answer_approving(&asked, ALLOW).await.is_err());

    // Taking the right away takes the key too.
    laptop.access.stop_approving(&phone.id).await.unwrap();
    nothing(laptop.device(&phone));
    let gone = laptop.asked_about(&phone).await;
    assert_eq!(gone.state, ApprovalKeyState::None);
}
/// Whoever has the phone's device key can offer a key too, before or after the
/// phone does.
#[tokio::test]
async fn whoever_offers_a_key_first_gains_nothing() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    phone.keys.create(&approval_key()).unwrap();
    let theirs = laptop.offered(&phone).await;
    let their_key = theirs.public_key.clone();

    // The real phone hears that another key waits, and shows no digits for it.
    phone.new_approval_key();
    let refused = laptop.send(phone.offering(&laptop)).await;
    assert_eq!(refused.error(), ErrorCode::KeyWaiting);
    let other = laptop.asked_about(&phone).await;
    let own = phone.offer(&laptop).public_key;
    let host_key = hex(&laptop.host_key());
    let digits = other.digits(&laptop.host_id(), &phone.id, &own, &host_key);
    assert!(digits.is_err());

    // So the user says no, and it is the phone's turn, with other digits.
    let asked = laptop.access.approving_question(&phone.id).await.unwrap();
    let no = laptop.access.answer_approving(&asked, Answer::Refuse);
    no.await.unwrap();
    let refused = laptop.asked_about(&phone).await;
    assert_eq!(refused.state, ApprovalKeyState::Refused);
    assert_eq!(refused.public_key, their_key);
    assert_eq!(laptop.device(&phone).approval_key, None);
    laptop.allows(&phone).await;
    assert_eq!(laptop.device(&phone).approval_key, Some(own));
}
/// Whoever has the device key could otherwise go back and forth between two of
/// them, and get new digits each time until they are the ones on the real phone.
#[tokio::test]
async fn no_change_of_the_device_key_frees_the_place_of_a_waiting_key() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    phone.keys.create(&approval_key()).unwrap();
    let waiting = laptop.offered(&phone).await;
    let asked = laptop.access.approving_question(&phone.id).await.unwrap();
    let challenge = || {
        let server = laptop.server();
        let offers = server.offers.lock().unwrap();
        offers[&phone.id].challenge.clone()
    };
    assert_eq!(waiting.challenge, Some(challenge()));

    let (mut now, mut next) = (phone.renewed(), phone.renewed());
    let change = now.proof(&laptop.host_id());
    let changed = laptop.send(phone.changing(&laptop, &change)).await;
    changed.read::<KeyChanged>();
    for device_key in [&now, &next] {
        device_key.keys.create(&approval_key()).unwrap();
    }
    let the_same_key = phone.offer(&laptop);
    let row = || async { laptop.access.status().await.unwrap().phones.remove(0) };
    for round in 0..4 {
        // Neither another key nor the one that waits, by any device key.
        for offer in [&now.offer(&laptop), &the_same_key] {
            let call = post(&now, &laptop, "/v1/device/approval-key", offer);
            let refused = laptop.send(call).await;
            assert_eq!(refused.error(), ErrorCode::KeyWaiting, "{round}");
        }
        assert_eq!(waiting.challenge, Some(challenge()));
        // No digits to compare, and nothing to allow.
        let none = laptop.asked_about(&now).await;
        assert_eq!((none.state, none.challenge), (ApprovalKeyState::None, None));
        let question = laptop.access.approving_question(&phone.id).await;
        assert_eq!(question.unwrap_err(), ENDED);
        let shown = row().await;
        assert!(shown.request_ended && !shown.asks_to_approve);
        if round == 1 {
            // A yes to a dialog that was open doesn't free the place either.
            let yes = laptop.access.answer_approving(&asked, ALLOW).await;
            assert_eq!(yes.unwrap_err(), ENDED);
        }
        let change = next.proof(&laptop.host_id());
        let changed = laptop.send(now.changing(&laptop, &change)).await;
        changed.read::<KeyChanged>();
        std::mem::swap(&mut now, &mut next);
    }
    assert_eq!(laptop.device(&phone).approval_key, None);
    // Only time, or the user.
    laptop.pass(OFFER_MS + 1);
    let later = laptop.offered(&now).await;
    assert_eq!(later.state, ApprovalKeyState::Waiting);
    assert_ne!(later.challenge, waiting.challenge);
    let shown = row().await;
    assert!(!shown.request_ended && shown.asks_to_approve);
}
/// The user renewed the phone's key while it waited, and doesn't want to wait.
#[tokio::test]
async fn dismissing_frees_the_place_of_an_ended_request_and_of_no_other() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let access = &laptop.access;
    // Nothing to dismiss is no error: it may have run out just now.
    access.dismiss_request(&phone.id).await.unwrap();
    access.dismiss_request("nobody").await.unwrap();
    phone.keys.create(&approval_key()).unwrap();
    let waiting = laptop.offered(&phone).await;
    assert!(access.dismiss_request(&phone.id).await.is_err());
    let still = laptop.asked_about(&phone).await;
    assert_eq!(still.challenge, waiting.challenge);

    let renewed = phone.renewed();
    let change = renewed.proof(&laptop.host_id());
    let changed = laptop.send(phone.changing(&laptop, &change)).await;
    changed.read::<KeyChanged>();
    renewed.keys.create(&approval_key()).unwrap();
    let refused = laptop.send(renewed.offering(&laptop)).await;
    assert_eq!(refused.error(), ErrorCode::KeyWaiting);
    access.dismiss_request(&phone.id).await.unwrap();
    let shown = access.status().await.unwrap().phones.remove(0);
    assert!(!shown.request_ended && !shown.asks_to_approve);
    laptop.allows(&renewed).await;
}
/// The old device key comes back, and with it who offered the key.
#[tokio::test]
async fn an_offer_that_ended_with_the_device_key_stays_ended() {
    let laptop = Laptop::on().await;
    let (phone, second) = (laptop.phone(), laptop.phone());
    let second = Phone {
        id: phone.id.clone(),
        ..second.renewed()
    };
    phone.keys.create(&approval_key()).unwrap();
    laptop.offered(&phone).await;
    let asked = laptop.access.approving_question(&phone.id).await.unwrap();
    for (from, to) in [(&phone, &second), (&second, &phone)] {
        let change = to.proof(&laptop.host_id());
        let changed = laptop.send(from.changing(&laptop, &change)).await;
        changed.read::<KeyChanged>();
    }
    assert_eq!(laptop.device(&phone).public_key, phone.public_key());
    let refused = laptop.send(phone.offering(&laptop)).await;
    assert_eq!(refused.error(), ErrorCode::KeyWaiting);
    let yes = laptop.access.answer_approving(&asked, ALLOW).await;
    assert!(yes.is_err());
    assert_eq!(laptop.device(&phone).approval_key, None);
    // "Don't Allow" in a dialog that was open does free the place.
    let no = laptop.access.answer_approving(&asked, Answer::Refuse);
    no.await.unwrap();
    laptop.allows(&phone).await;
}
/// Signing can wait for the system's keychain. Until then the desktop window
/// must be able to read the store, and other phones to be answered.
#[tokio::test]
async fn the_laptop_signs_about_approval_keys_without_holding_a_lock() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    phone.keys.create(&approval_key()).unwrap();
    let (server, held) = (laptop.server(), Arc::new(AtomicBool::new(false)));
    let seen = held.clone();
    let signing = move || {
        // Another thread lets go soon. This one can't until it has signed.
        let free = || server.offers.try_lock().is_ok() && server.host.store.try_lock().is_ok();
        let began = Instant::now();
        while !free() {
            if began.elapsed() > Duration::from_secs(3) {
                return seen.store(true, Ordering::SeqCst);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    *laptop.keys.signing.lock().unwrap() = Some(Box::new(signing));
    laptop.asked_about(&phone).await;
    laptop.offered(&phone).await;
    laptop.asked_about(&phone).await;
    assert!(!held.load(Ordering::SeqCst), "waiting");
    laptop.allows(&phone).await;
    laptop.offered(&phone).await;
    laptop.asked_about(&phone).await;
    assert!(!held.load(Ordering::SeqCst), "allowed");
    *laptop.keys.signing.lock().unwrap() = None;
}
/// The dialog is open, and something else takes the place of what it asks about.
#[tokio::test]
async fn a_yes_counts_only_for_the_key_that_was_asked_about() {
    for meanwhile in [
        "another key",
        "expired",
        "removed",
        "new device key",
        "off",
        "stopped",
    ] {
        let laptop = Laptop::on().await;
        let (phone, _other) = (laptop.phone(), laptop.phone());
        phone.keys.create(&approval_key()).unwrap();
        laptop.offered(&phone).await;
        let asked = laptop.access.approving_question(&phone.id).await.unwrap();
        let later = || laptop.pass(OFFER_MS + 1);
        match meanwhile {
            "another key" => {
                later();
                phone.new_approval_key();
                let status = laptop.offered(&phone).await;
                assert_eq!(status.state, ApprovalKeyState::Waiting);
            }
            "expired" => {
                later();
            }
            "removed" => laptop.access.remove_phone(&phone.id).await.unwrap(),
            "new device key" => {
                let key = Phone::new().public_key();
                laptop.force(&phone, |d| d.public_key = key);
            }
            "off" => turn_off(&mut laptop.store()).unwrap(),
            _ => laptop.access.stop_approving(&phone.id).await.unwrap(),
        }
        let answered = laptop.access.answer_approving(&asked, ALLOW).await;
        assert!(answered.is_err(), "{meanwhile}");
        let device = laptop.device(&phone);
        assert_eq!(device.approval_key, None, "{meanwhile}");
        assert!(!device.may(Capability::Approve), "{meanwhile}");
    }
}
/// The digits are different each time, so a key that would give certain digits
/// can't be looked for in advance.
#[tokio::test]
async fn the_same_key_gets_new_digits_after_a_refusal() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    phone.keys.create(&approval_key()).unwrap();
    let mut seen = HashSet::new();
    for _ in 0..3 {
        let status = laptop.offered(&phone).await;
        seen.insert(status.challenge.clone().unwrap());
        let asked = laptop.access.approving_question(&phone.id).await.unwrap();
        assert_eq!(asked.digits, laptop.digits_on(&phone, &status));
        let no = laptop.access.answer_approving(&asked, Answer::Refuse);
        no.await.unwrap();
    }
    assert_eq!(seen.len(), 3);
}
/// The old key counts until the user has said yes to the new one.
#[tokio::test]
async fn a_new_approval_key_replaces_the_old_one_only_by_the_dialog() {
    let laptop = Laptop::on().await;
    let phone = laptop.approver().await;
    let old = laptop.device(&phone).approval_key;
    phone.new_approval_key();
    let new = Some(phone.offer(&laptop).public_key);
    // Whatever becomes of the new one, the phone learns that the old one counts.
    let told = |status: ApprovalKeyStatus| (status.state, status.public_key, status.allowed_key);
    use ApprovalKeyState::*;
    let waiting = laptop.offered(&phone).await;
    assert_eq!(told(waiting), (Waiting, new.clone(), old.clone()));
    assert_eq!(laptop.device(&phone).approval_key, old);
    let asked = laptop.access.approving_question(&phone.id).await.unwrap();
    assert!(asked.replaces);
    let no = laptop.access.answer_approving(&asked, Answer::Refuse);
    no.await.unwrap();
    let refused = laptop.asked_about(&phone).await;
    assert_eq!(told(refused), (Refused, new.clone(), old.clone()));
    assert_eq!(laptop.device(&phone).approval_key, old);
    laptop.pass(OFFER_MS + 1);
    let over = laptop.asked_about(&phone).await;
    assert_eq!(told(over), (Allowed, old.clone(), old.clone()));
    laptop.allows(&phone).await;
    assert_eq!(laptop.device(&phone).approval_key, new);
    let changed = laptop.asked_about(&phone).await;
    assert_eq!(told(changed), (Allowed, new.clone(), new.clone()));
    assert_ne!(new, old);
    // "Stop approving" is told apart from all of these.
    laptop.access.stop_approving(&phone.id).await.unwrap();
    let stopped = laptop.asked_about(&phone).await;
    assert_eq!(
        told(stopped),
        (ApprovalKeyState::None, Option::None, Option::None)
    );
}
#[tokio::test]
async fn an_approval_key_needs_its_own_proof_and_no_other_use() {
    let laptop = Laptop::on().await;
    let (phone, other) = (laptop.phone(), laptop.approver().await);
    phone.keys.create(&approval_key()).unwrap();
    let good = phone.offer(&laptop);
    let host = laptop.host_id();
    let with_device_key = |text: &[u8]| phone.keys.sign(&Phone::key(), text, Consent::NotNeeded);

    let device_key = unhex(&phone.public_key()).unwrap();
    let as_approver = ApprovalKey::new(&host, &phone.id, &device_key, with_device_key).unwrap();
    let approval_public = unhex(&good.public_key).unwrap();
    let wrong_signer =
        ApprovalKey::new(&host, &phone.id, &approval_public, with_device_key).unwrap();
    let present = |text: &[u8]| phone.present(text);
    let for_rotation = KeyChange::new(&host, &phone.id, &approval_public, present).unwrap();
    let elsewhere = ApprovalKey::new("other", &phone.id, &approval_public, present).unwrap();
    let theirs = ApprovalKey::new(
        &host,
        &phone.id,
        &unhex(&other.offer(&laptop).public_key).unwrap(),
        |text: &[u8]| other.present(text),
    )
    .unwrap();
    for (what, offer) in [
        ("the device key", as_approver),
        ("signed with the device key", wrong_signer),
        (
            "a proof for another purpose",
            ApprovalKey {
                proof: for_rotation.proof,
                ..good.clone()
            },
        ),
        ("for another laptop", elsewhere),
        ("another phone's key", theirs),
    ] {
        let call = post(&phone, &laptop, "/v1/device/approval-key", &offer);
        assert_eq!(
            laptop.send(call).await.error(),
            ErrorCode::Invalid,
            "{what}"
        );
        let status = laptop.asked_about(&phone).await;
        assert_eq!(status.state, ApprovalKeyState::None, "{what}");
    }
    laptop.allows(&phone).await;
    // Nor can the approval key become the device key.
    let change = KeyChange::new(&host, &phone.id, &approval_public, present).unwrap();
    let changed = laptop.send(phone.changing(&laptop, &change)).await;
    assert_eq!(changed.error(), ErrorCode::Invalid);
}

// --------------------------------------------------------------- Approving

#[tokio::test]
async fn a_phone_approves_a_new_note_once() {
    let (laptop, folder) = (Laptop::on().await, Folder::new());
    let phone = laptop.phone();
    let approval = laptop.proposes(&folder.path(), "lead.md");
    let why = |task: RemoteTask| task.approvals[0].laptop_only;
    let shown = laptop.shown(&phone, &approval).await;
    assert_eq!(why(shown), Some(LaptopOnly::NotAllowed));
    // An offered key changes nothing about that.
    phone.keys.create(&approval_key()).unwrap();
    laptop.offered(&phone).await;
    let shown = laptop.shown(&phone, &approval).await;
    assert_eq!(why(shown), Some(LaptopOnly::NotAllowed));
    laptop.allows(&phone).await;

    let shown = laptop.shown(&phone, &approval).await;
    assert_eq!(shown.actions().approve, [approval.id.clone()]);
    assert_eq!(shown.approvals[0].content, TEXT);
    let request = phone.agrees(&laptop, &shown);
    let reply = phone.approves(&laptop, &approval, &request).await;
    assert_eq!(reply.read::<RemoteTask>().summary.id, approval.task_id);
    laptop.finished(&approval).await;
    assert_eq!(
        std::fs::read_to_string(folder.path().join("lead.md")).unwrap(),
        TEXT
    );
    let stored = laptop.stored(&approval);
    assert_eq!(stored.state, "applied");
    let by = DecidedBy {
        device: phone.id.clone(),
        operation: request.operation_id.clone(),
        request: Some(request.hash()),
    };
    assert_eq!(stored.decided_by, Some(by));

    // The answer was lost, and the file is gone since: a repeat writes nothing.
    std::fs::remove_file(folder.path().join("lead.md")).unwrap();
    laptop.pass(10 * WINDOW_MS);
    let again = phone.approves(&laptop, &approval, &request).await;
    let again: RemoteTask = again.read();
    assert_eq!(again.approvals[0].state, RemoteApprovalState::Applied);
    // Anything else with the same operation isn't that request.
    let host = laptop.host_id();
    let signed = |shown: &RemoteApproval| {
        let (operation, time) = (&request.operation_id, request.time);
        let sign = |text: &[u8]| phone.present(text);
        RemoteApprove::sign(&host, &phone.id, operation, time, "Project", shown, sign).unwrap()
    };
    let mut other = shown.approvals[0].clone();
    other.content = "Sam leads the team.".into();
    let rebound = RemoteApprove {
        binding: "0".repeat(64),
        ..request.clone()
    };
    let later = RemoteApprove {
        time: laptop.now(),
        ..request.clone()
    };
    // Also when Face ID was asked again: the signature is another one.
    for other in [signed(&shown.approvals[0]), signed(&other), rebound, later] {
        assert_ne!(other, request);
        let reply = phone.approves(&laptop, &approval, &other).await;
        assert_eq!(reply.error(), ErrorCode::AlreadyDecided);
    }
    let new = phone.agrees(&laptop, &shown);
    let new = phone.approves(&laptop, &approval, &new).await;
    assert_eq!(new.error(), ErrorCode::AlreadyDecided);
    // The same operation can't say something else either.
    let denial = RemoteDeny {
        operation_id: request.operation_id.clone(),
        ..denial(&approval)
    };
    let denied = phone.denies(&laptop, &approval, &denial).await;
    assert_eq!(denied.error(), ErrorCode::AlreadyDecided);
    // Another phone's repeat isn't one.
    let other = laptop.approver().await;
    let theirs = other.approves(&laptop, &approval, &request).await;
    assert_eq!(theirs.error(), ErrorCode::AlreadyDecided);
    assert_eq!(folder.files(), 0);
    assert_eq!(laptop.decisions(&approval.task_id), 1);

    // The laptop's own page can say who decided, by the name it has now and also
    // after it was removed. It learns of no other phone.
    let names = || {
        laptop
            .host
            .snapshot()
            .unwrap()
            .phones
            .into_iter()
            .collect::<Vec<_>>()
    };
    assert_eq!(names(), [(phone.id.clone(), "Alex's iPhone".to_string())]);
    laptop.access.rename_phone(&phone.id, "Work").await.unwrap();
    laptop.access.remove_phone(&phone.id).await.unwrap();
    assert_eq!(names(), [(phone.id.clone(), "Work".to_string())]);
}
/// The note was written and the answer was lost. Whatever the user changed since,
/// the phone must not hear that it was refused.
#[tokio::test]
async fn an_exact_repeat_gets_its_answer_whatever_changed_since() {
    let (laptop, folder) = (Laptop::on().await, Folder::new());
    let (phone, _other) = (laptop.approver().await, laptop.phone());
    let approval = laptop.proposes(&folder.path(), "lead.md");
    let shown = laptop.shown(&phone, &approval).await;
    let request = phone.agrees(&laptop, &shown);
    let reply = phone.approves(&laptop, &approval, &request).await;
    reply.read::<RemoteTask>();
    laptop.finished(&approval).await;

    for change in ["another label", "another key", "stopped", "not shared"] {
        match change {
            "another label" => {
                let other = folder.0.join("Other/Project");
                std::fs::create_dir_all(&other).unwrap();
                laptop.host.grant_folder(other.to_str().unwrap()).unwrap();
                let now = laptop.shown(&phone, &approval).await.summary.folder;
                assert_ne!(now, shown.summary.folder);
            }
            "another key" => {
                phone.new_approval_key();
                laptop.allows(&phone).await;
            }
            "stopped" => laptop.access.stop_approving(&phone.id).await.unwrap(),
            _ => {
                let grant = laptop.store().task(&approval.task_id).unwrap().grant_id;
                laptop.host.revoke_grant(&grant.unwrap()).unwrap();
            }
        }
        let again = phone.approves(&laptop, &approval, &request).await;
        assert_eq!(again.status, 200, "{change}: {again:?}");
        let again: RemoteTask = again.read();
        assert_eq!(again.approvals[0].state, RemoteApprovalState::Applied);
    }
    assert_eq!(laptop.decisions(&approval.task_id), 1);
    // The phone must still be paired, and may still view.
    laptop.force(&phone, |d| d.capabilities = vec![Capability::Cancel]);
    let blind = phone.approves(&laptop, &approval, &request).await;
    assert_eq!(blind.error(), ErrorCode::Forbidden);
    laptop.force(&phone, |d| d.capabilities = vec![Capability::View]);
    laptop.access.remove_phone(&phone.id).await.unwrap();
    let removed = phone.approves(&laptop, &approval, &request).await;
    // A request with a body hears nothing more than this.
    assert_eq!(removed.error(), ErrorCode::Unauthorized);
}

/// One case for each rule. Everything else about the request is as in the first
/// case, which is approved.
#[tokio::test]
async fn breaking_any_one_rule_keeps_the_note_from_being_written() {
    use ErrorCode::*;
    let cases = [
        ("none", None),
        // The laptop's rules.
        ("the phone may not approve", Some(Forbidden)),
        ("the phone may not view", Some(Forbidden)),
        ("the phone has no approval key", Some(Forbidden)),
        ("another tool", Some(Forbidden)),
        ("it was asked for on the laptop", Some(Forbidden)),
        ("the file exists", Some(Forbidden)),
        ("the folder is not shared any more", Some(Forbidden)),
        ("the task has no folder", Some(Forbidden)),
        ("the outcome is unknown", Some(Forbidden)),
        ("the task does not wait", Some(Forbidden)),
        ("another device proposed it", Some(Forbidden)),
        ("the approval expired", Some(AlreadyDecided)),
        ("no such approval", Some(NotFound)),
        ("another binding", Some(ApprovalChanged)),
        // What the approval key signed.
        ("signed with the device key", Some(Invalid)),
        ("signed with a replaced key", Some(Invalid)),
        ("no signature", Some(Invalid)),
        ("signed too long ago", Some(SignatureExpired)),
        ("signed in the future", Some(SignatureExpired)),
        ("made to look recent", Some(Invalid)),
        ("signed for another operation", Some(Invalid)),
        ("signed for another approval", Some(Invalid)),
        ("signed for another phone", Some(Invalid)),
        ("signed for another laptop", Some(Invalid)),
        // What a forged view could show.
        ("another text was shown", Some(Invalid)),
        ("another file name was shown", Some(Invalid)),
        ("another folder was shown", Some(Invalid)),
        ("a warning was left out", Some(Invalid)),
        ("other files were named as read", Some(Invalid)),
    ];
    for (case, expected) in cases {
        let (laptop, folder) = (Laptop::on().await, Folder::new());
        let phone = laptop.approver().await;
        let mut approval = laptop.proposes(&folder.path(), "lead.md");
        // As if the model had proposed it without being asked.
        approval.unrequested = true;
        approval.read_files = vec!["team.md".into()];
        let rebind = |approval: &mut Approval| {
            approval.binding = crate::tools::binding(
                &approval.device,
                &approval.tool,
                &approval.arguments,
                approval.expected_version.as_deref(),
            );
        };
        match case {
            "another tool" => approval.tool = "append_note".into(),
            "the file exists" => approval.expected_version = Some("0".repeat(64)),
            "another device proposed it" => approval.device = "other".into(),
            "the approval expired" => approval.state = "expired".into(),
            _ => {}
        }
        rebind(&mut approval);
        laptop.force_approval(&approval);

        let host = laptop.host_id();
        let task = laptop.shown(&phone, &approval).await;
        let mut on_screen: RemoteApproval = task.approvals[0].clone();
        // An unknown kind can't be signed at all, so claim to have shown it.
        on_screen.kind = RemoteApprovalKind::WriteNote;
        let mut on_folder = task.summary.folder.clone().unwrap();
        let (mut for_host, mut for_phone) = (host.clone(), phone.id.clone());
        let mut time = laptop.now();
        match case {
            "signed too long ago" | "made to look recent" => time -= WINDOW_MS + 1,
            "signed in the future" => time += 2 * WINDOW_MS,
            "signed for another approval" => on_screen.id = id(),
            "signed for another phone" => for_phone = id(),
            "signed for another laptop" => for_host = id(),
            "another text was shown" => on_screen.content = "Sam leads the team.".into(),
            "another file name was shown" => on_screen.target = "other.md".into(),
            "another folder was shown" => on_folder = "Notes".into(),
            "a warning was left out" => on_screen.unrequested = false,
            "other files were named as read" => on_screen.read_files.clear(),
            _ => {}
        }
        let sign = |text: &[u8]| match case {
            "signed with the device key" => {
                phone.keys.sign(&Phone::key(), text, Consent::NotNeeded)
            }
            _ => phone.present(text),
        };
        let request = RemoteApprove::sign(
            &for_host,
            &for_phone,
            &id(),
            time,
            &on_folder,
            &on_screen,
            sign,
        );
        let mut request = request.unwrap();
        let mut target = approval.clone();
        match case {
            "the phone may not approve" => laptop.force(&phone, |d| {
                d.capabilities.retain(|c| *c != Capability::Approve);
                assert!(d.approval_key.is_some());
            }),
            "the phone may not view" => laptop.force(&phone, |d| {
                d.capabilities.retain(|c| *c != Capability::View);
            }),
            "the phone has no approval key" => laptop.force(&phone, |d| {
                d.approval_key = None;
                assert!(d.may(Capability::Approve));
            }),
            "the folder is not shared any more" => {
                let grant = laptop.store().task(&approval.task_id).unwrap().grant_id;
                laptop.host.revoke_grant(&grant.unwrap()).unwrap();
            }
            "the task has no folder" => {
                laptop.force_task(&approval.task_id, |t| t.grant_id = None);
            }
            "the outcome is unknown" => {
                laptop.force_task(&approval.task_id, |t| t.needs_review = true);
            }
            "the task does not wait" => {
                laptop.force_task(&approval.task_id, |t| t.state = Status::Interrupted);
            }
            "it was asked for on the laptop" => {
                laptop.force_task(&approval.task_id, |t| t.direct = true);
            }
            "made to look recent" => request.time = laptop.now(),
            "no such approval" => target.id = id(),
            "another binding" => request.binding = "0".repeat(64),
            "signed with a replaced key" => {
                let key = Phone::new().public_key();
                laptop.force(&phone, |d| d.approval_key = Some(key));
            }
            "no signature" => request.signature = String::new(),
            "signed for another operation" => request.operation_id = id(),
            _ => {}
        }
        let before = laptop.stored(&approval);
        let reply = phone.approves(&laptop, &target, &request).await;
        match expected {
            None => {
                reply.read::<RemoteTask>();
                laptop.finished(&approval).await;
                assert_eq!(folder.files(), 1);
                assert_eq!(laptop.stored(&approval).state, "applied");
            }
            Some(code) => {
                assert_eq!(reply.error(), code, "{case}");
                assert_eq!(folder.files(), 0, "{case}");
                let after = laptop.stored(&approval);
                assert_eq!(after.state, before.state, "{case}");
                assert_eq!(after.decided_by, None, "{case}");
                assert_eq!(laptop.decisions(&approval.task_id), 0, "{case}");
                assert!(!laptop.host.busy(), "{case}");
            }
        }
    }
}
/// The key that approves is never the one that signs requests, even if a phone
/// has the right and says so.
#[tokio::test]
async fn a_phone_without_an_approval_key_can_not_approve_with_its_device_key() {
    let (laptop, folder) = (Laptop::on().await, Folder::new());
    let phone = laptop.phone();
    laptop.force(&phone, |d| d.capabilities.push(Capability::Approve));
    let approval = laptop.proposes(&folder.path(), "lead.md");
    let shown = laptop.shown(&phone, &approval).await;
    assert_eq!(shown.approvals[0].laptop_only, Some(LaptopOnly::NotAllowed));
    let sign = |text: &[u8]| phone.keys.sign(&Phone::key(), text, Consent::NotNeeded);
    let request = RemoteApprove::sign(
        &laptop.host_id(),
        &phone.id,
        &id(),
        laptop.now(),
        "Project",
        &shown.approvals[0],
        sign,
    );
    let reply = phone.approves(&laptop, &approval, &request.unwrap()).await;
    assert_eq!(reply.error(), ErrorCode::Forbidden);
    assert_eq!(laptop.stored(&approval).state, "pending");
    assert_eq!(folder.files(), 0);
}
/// The file came to be after the note was proposed and shown.
#[tokio::test]
async fn an_approved_note_never_replaces_a_file_that_appeared_meanwhile() {
    let (laptop, folder) = (Laptop::on().await, Folder::new());
    let phone = laptop.approver().await;
    let approval = laptop.proposes(&folder.path(), "lead.md");
    let shown = laptop.shown(&phone, &approval).await;
    std::fs::write(folder.path().join("lead.md"), "Mine").unwrap();
    let request = phone.agrees(&laptop, &shown);
    let reply = phone.approves(&laptop, &approval, &request).await;
    reply.read::<RemoteTask>();
    laptop.finished(&approval).await;
    assert_eq!(laptop.stored(&approval).state, "failed");
    let kept = std::fs::read_to_string(folder.path().join("lead.md")).unwrap();
    assert_eq!(kept, "Mine");
}
#[tokio::test]
async fn a_busy_laptop_decides_nothing_and_the_same_approval_works_later() {
    let (laptop, folder) = (Laptop::on().await, Folder::new());
    let phone = laptop.approver().await;
    let approval = laptop.proposes(&folder.path(), "lead.md");
    let shown = laptop.shown(&phone, &approval).await;
    let request = phone.agrees(&laptop, &shown);
    let other = laptop.submit("numbers").id;
    let busy = phone.approves(&laptop, &approval, &request).await;
    assert_eq!(busy.error(), ErrorCode::Busy);
    assert_eq!(laptop.stored(&approval).state, "pending");
    laptop.host.cancel(&other).unwrap();
    eventually("the worker ends", || !laptop.host.busy()).await;
    let reply = phone.approves(&laptop, &approval, &request).await;
    reply.read::<RemoteTask>();
    laptop.finished(&approval).await;
    assert_eq!(folder.files(), 1);
}

// ----------------------------------------------------------------- Denying

#[tokio::test]
async fn a_phone_denies_without_an_approval_key() {
    let (laptop, folder) = (Laptop::on().await, Folder::new());
    let phone = laptop.phone();
    std::fs::write(folder.path().join("lead.md"), "Mine").unwrap();
    // Replacing a file can't be approved there, but it can be refused.
    let approval = laptop.proposes(&folder.path(), "lead.md");
    let shown = laptop.shown(&phone, &approval).await;
    assert_eq!(
        shown.approvals[0].laptop_only,
        Some(LaptopOnly::ReplacesFile)
    );
    let other = RemoteDeny {
        binding: "0".repeat(64),
        ..denial(&approval)
    };
    let other = phone.denies(&laptop, &approval, &other).await;
    assert_eq!(other.error(), ErrorCode::ApprovalChanged);
    let unnamed = RemoteDeny {
        operation_id: "../x".into(),
        ..denial(&approval)
    };
    let unnamed = phone.denies(&laptop, &approval, &unnamed).await;
    assert_eq!(unnamed.error(), ErrorCode::Invalid);
    laptop.force(&phone, |d| {
        d.capabilities.retain(|c| *c != Capability::Cancel)
    });
    let request = denial(&approval);
    let may_not = phone.denies(&laptop, &approval, &request).await;
    assert_eq!(may_not.error(), ErrorCode::Forbidden);
    assert_eq!(laptop.stored(&approval).state, "pending");
    laptop.force(&phone, |d| d.capabilities.push(Capability::Cancel));

    for _ in 0..2 {
        let denied = phone.denies(&laptop, &approval, &request).await;
        let denied: RemoteTask = denied.read();
        assert_eq!(denied.approvals[0].state, RemoteApprovalState::Denied);
    }
    let rebound = RemoteDeny {
        binding: "0".repeat(64),
        ..request.clone()
    };
    let rebound = phone.denies(&laptop, &approval, &rebound).await;
    assert_eq!(rebound.error(), ErrorCode::ApprovalChanged);
    let new = phone.denies(&laptop, &approval, &denial(&approval)).await;
    assert_eq!(new.error(), ErrorCode::AlreadyDecided);
    let by = laptop.stored(&approval).decided_by.unwrap();
    assert_eq!((by.device, by.operation), (phone.id, request.operation_id));
    assert_eq!(laptop.state(&approval.task_id), Status::Cancelled);
    assert_eq!(laptop.decisions(&approval.task_id), 1);
    let kept = std::fs::read_to_string(folder.path().join("lead.md")).unwrap();
    assert_eq!(kept, "Mine");
}

// ------------------------------------------------------------ At the same time

/// The laptop and a phone decide at once, in every combination, many times.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_decisions_at_once_give_one_and_at_most_one_write() {
    let (laptop, folder) = (Laptop::with(quick()).await, Folder::new());
    let (phone, other) = (laptop.approver().await, laptop.approver().await);
    let mut winners = HashSet::new();
    // Until each side has won at least once: otherwise they were never at once.
    for round in 0.. {
        if round >= 24 && winners.len() == 2 {
            break;
        }
        assert!(round < 500, "the same side always won");
        let approval = laptop.proposes(&folder.path(), &format!("note-{round}.md"));
        let shown = laptop.shown(&phone, &approval).await;
        let theirs = laptop.shown(&other, &approval).await;
        let (phone_approves, rival_approves) = (round % 2 == 0, round % 4 < 2);
        let by_phone = async {
            let reply = if phone_approves {
                let request = phone.agrees(&laptop, &shown);
                phone.approves(&laptop, &approval, &request).await
            } else {
                phone.denies(&laptop, &approval, &denial(&approval)).await
            };
            reply.status == 200
        };
        let by_rival = async {
            if round % 3 == 0 {
                let reply = if rival_approves {
                    let request = other.agrees(&laptop, &theirs);
                    other.approves(&laptop, &approval, &request).await
                } else {
                    other.denies(&laptop, &approval, &denial(&approval)).await
                };
                return reply.status == 200;
            }
            // Roughly as long as a request takes to get there.
            tokio::time::sleep(Duration::from_millis(round % 11)).await;
            let (host, id) = (laptop.host.clone(), approval.id.clone());
            let decide = move || {
                if rival_approves {
                    host.approve(&id)
                } else {
                    host.deny(&id)
                }
            };
            blocking(decide).await.unwrap().is_ok()
        };
        let (first, second) = tokio::join!(by_phone, by_rival);
        assert!(first != second, "round {round}: {first} and {second}");
        winners.insert(first);
        laptop.finished(&approval).await;
        let approved = if first {
            phone_approves
        } else {
            rival_approves
        };
        let stored = laptop.stored(&approval);
        assert_eq!(stored.state, if approved { "applied" } else { "denied" });
        assert_eq!(laptop.decisions(&approval.task_id), 1, "round {round}");
        let written = folder.path().join(format!("note-{round}.md")).exists();
        assert_eq!(written, approved, "round {round}");
        let by = stored.decided_by.map(|by| by.device);
        let expected = match (first, round % 3 == 0) {
            (true, _) => Some(phone.id.clone()),
            (false, true) => Some(other.id.clone()),
            (false, false) => None,
        };
        assert_eq!(by, expected, "round {round}");
    }
}
/// Copies of one request, sent together: the write happens once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn copies_of_an_approval_that_arrive_together_write_once() {
    let (laptop, folder) = (Laptop::with(quick()).await, Folder::new());
    let phone = laptop.approver().await;
    let approval = laptop.proposes(&folder.path(), "lead.md");
    let shown = laptop.shown(&phone, &approval).await;
    let request = phone.agrees(&laptop, &shown);
    let copies = (0..SUBMISSIONS).map(|_| phone.approves(&laptop, &approval, &request));
    for reply in futures_util::future::join_all(copies).await {
        reply.read::<RemoteTask>();
    }
    laptop.finished(&approval).await;
    assert_eq!(laptop.decisions(&approval.task_id), 1);
    assert_eq!(laptop.stored(&approval).state, "applied");
    assert_eq!(folder.files(), 1);
}
fn quick() -> Limits {
    Limits {
        burst: 1000.0,
        per_second: 1000.0,
        ..Limits::default()
    }
}
/// The request passed every check, and then the user changed something, or it
/// waited too long.
#[tokio::test]
async fn a_decision_that_was_let_in_is_checked_again_before_it_is_stored() {
    for ending in ["removed", "new key", "may not", "off", "late"] {
        let (laptop, folder) = (Laptop::on().await, Folder::new());
        let (phone, _other) = (laptop.approver().await, laptop.phone());
        let approval = laptop.proposes(&folder.path(), "lead.md");
        let shown = laptop.shown(&phone, &approval).await;
        let approve = serde_json::to_vec(&phone.agrees(&laptop, &shown)).unwrap();
        let deny = serde_json::to_vec(&denial(&approval)).unwrap();
        let (server, asked) = (laptop.server(), phone.verified());
        let mut until = u64::MAX;
        let expected = match ending {
            "removed" => {
                laptop.access.remove_phone(&phone.id).await.unwrap();
                ErrorCode::Revoked
            }
            "new key" => {
                let key = Phone::new().public_key();
                laptop.force(&phone, |d| d.public_key = key);
                ErrorCode::Unauthorized
            }
            "may not" => {
                laptop.force(&phone, |d| d.capabilities = vec![Capability::View]);
                ErrorCode::Forbidden
            }
            "off" => {
                turn_off(&mut laptop.store()).unwrap();
                ErrorCode::Unavailable
            }
            _ => {
                until = laptop.now() - 1;
                ErrorCode::ClockSkew
            }
        };
        let id = &approval.id;
        for (route, body) in [
            (Route::Approve(id.clone()), approve),
            (Route::Deny(id.clone()), deny),
        ] {
            let connection = Arc::new(Connection::default());
            let acted = server.act(route, asked.clone(), body, until, &connection);
            assert_eq!(acted.await.err(), Some(expected), "{ending}");
        }
        assert_eq!(laptop.stored(&approval).state, "pending", "{ending}");
        assert_eq!(folder.files(), 0, "{ending}");
    }
}
/// The phone sees at once that it was given or lost the right.
#[tokio::test]
async fn an_open_stream_shows_when_approving_is_allowed_and_stopped() {
    let (laptop, folder) = (Laptop::on().await, Folder::new());
    let phone = laptop.approver().await;
    let approval = laptop.proposes(&folder.path(), "lead.md");
    let mut watching = laptop.watch(&phone, &approval.task_id).await;
    let mut shown = watching.first().await;
    assert_eq!(shown.approvals[0].laptop_only, None);
    laptop.access.stop_approving(&phone.id).await.unwrap();
    let stopped = |t: &RemoteTask| t.approvals[0].laptop_only == Some(LaptopOnly::NotAllowed);
    watching.until(&mut shown, stopped).await;
    laptop.allows(&phone).await;
    let allowed = |t: &RemoteTask| t.approvals[0].laptop_only.is_none();
    watching.until(&mut shown, allowed).await;
}
/// Two shared folders have the same name. The phone shows which is which, and what
/// was signed for one doesn't fit the other.
#[tokio::test]
async fn folders_with_the_same_name_look_different_on_the_phone() {
    let (laptop, folder) = (Laptop::on().await, Folder::new());
    let phone = laptop.approver().await;
    let (work, home) = (folder.0.join("Work/Project"), folder.0.join("Home/Project"));
    for path in [&work, &home] {
        std::fs::create_dir_all(path).unwrap();
    }
    let at_work = laptop.proposes(&work, "lead.md");
    let alone = laptop.shown(&phone, &at_work).await;
    assert_eq!(alone.summary.folder.as_deref(), Some("Project"));
    let early = phone.agrees(&laptop, &alone);
    let at_home = laptop.proposes(&home, "lead.md");
    let mut names = Vec::new();
    for approval in [&at_work, &at_home] {
        let shown = laptop.shown(&phone, approval).await;
        names.push(shown.summary.folder.unwrap());
    }
    assert_eq!(names, ["Project (in Work)", "Project (in Home)"]);
    let list: RemoteTasks = laptop.ask(&phone, "GET", "/v1/tasks").await.read();
    let listed: Vec<_> = list
        .tasks
        .iter()
        .filter_map(|t| t.folder.as_ref())
        .collect();
    assert_eq!(listed, [&names[1], &names[0]]);
    // Signed when only "Project" was on the screen, which is no longer clear.
    let unclear = phone.approves(&laptop, &at_work, &early).await;
    assert_eq!(unclear.error(), ErrorCode::Invalid);
    let mut shown = laptop.shown(&phone, &at_work).await;
    shown.summary.folder = Some(names[1].clone());
    let other = phone.agrees(&laptop, &shown);
    let other = phone.approves(&laptop, &at_work, &other).await;
    assert_eq!(other.error(), ErrorCode::Invalid);
    let shown = laptop.shown(&phone, &at_work).await;
    let right = phone.agrees(&laptop, &shown);
    phone
        .approves(&laptop, &at_work, &right)
        .await
        .read::<RemoteTask>();
    laptop.finished(&at_work).await;
    assert!(work.join("lead.md").exists() && !home.join("lead.md").exists());
}
