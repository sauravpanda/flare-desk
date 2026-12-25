//! Approving and denying from a phone, through the gateway. Every note here is
//! proposed and written by the real host, in a folder of the test's own.
use super::*;
use crate::remote::{
    LaptopOnly, RemoteApproval, RemoteApprovalKind, RemoteApprovalState, RemoteApprove, RemoteDeny,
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
    /// A note that waits for the user, and the task it belongs to.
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
        self.store().approvals_for(&task.id).unwrap().remove(0)
    }
    /// A phone that may approve and has registered its key.
    async fn approver(&self) -> Phone {
        let phone = self.phone();
        self.access.allow_approving(&phone.id).await.unwrap();
        phone.keys.create(&approval_key()).unwrap();
        let set = self.send(phone.registering(self)).await;
        set.read::<ApprovalKeySet>();
        phone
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
    async fn finished(&self, approval: &Approval) {
        eventually("the task ends", || {
            let state = self.state(&approval.task_id);
            !state.active() && state != Status::WaitingForApproval && !self.host.busy()
        })
        .await;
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
    fn registering(&self, laptop: &Laptop) -> Call {
        post(self, laptop, "/v1/device/approval-key", &self.offer(laptop))
    }
    /// What the user agrees to when this is on the screen.
    fn agrees(&self, laptop: &Laptop, shown: &RemoteTask) -> RemoteApprove {
        let folder = shown.summary.folder.as_deref().unwrap();
        let sign = |text: &[u8]| self.present(text);
        let (host, approval) = (laptop.host_id(), &shown.approvals[0]);
        RemoteApprove::sign(&host, &self.id, &id(), folder, approval, sign).unwrap()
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
async fn a_phone_registers_one_approval_key_once_the_laptop_allows_it() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    phone.keys.create(&approval_key()).unwrap();
    let early = laptop.send(phone.registering(&laptop)).await;
    assert_eq!(early.error(), ErrorCode::Forbidden);
    assert_eq!(laptop.device(&phone).approval_key, None);

    laptop.access.allow_approving(&phone.id).await.unwrap();
    let offer = phone.offer(&laptop);
    // The second time is a repeat after a lost answer.
    for _ in 0..2 {
        let call = phone.registering(&laptop);
        let nonce = call.nonce();
        let set: ApprovalKeySet = laptop.send(call).await.read();
        assert_eq!(set.public_key, offer.public_key);
        set.verify(&laptop.host_id(), &phone.id, &nonce, &laptop.host_key())
            .unwrap();
        // The answer counts for no other request.
        assert!(set
            .verify(&laptop.host_id(), &phone.id, &[0; 16], &laptop.host_key())
            .is_err());
    }
    let known = Some(offer.public_key.clone());
    assert_eq!(laptop.device(&phone).approval_key, known);

    // Whoever holds the device key can't add an approver of their own.
    phone.keys.delete(&approval_key()).unwrap();
    phone.keys.create(&approval_key()).unwrap();
    let second = laptop.send(phone.registering(&laptop)).await;
    assert_eq!(second.error(), ErrorCode::KeyExists);
    assert_eq!(laptop.device(&phone).approval_key, known);

    // Only the user can make room for another, on the laptop.
    laptop.access.stop_approving(&phone.id).await.unwrap();
    assert_eq!(laptop.device(&phone).approval_key, None);
    let stopped = laptop.send(phone.registering(&laptop)).await;
    assert_eq!(stopped.error(), ErrorCode::Forbidden);
    laptop.access.allow_approving(&phone.id).await.unwrap();
    let set: ApprovalKeySet = laptop.send(phone.registering(&laptop)).await.read();
    assert_ne!(Some(set.public_key), known);
}
#[tokio::test]
async fn an_approval_key_needs_its_own_proof_and_no_other_use() {
    let laptop = Laptop::on().await;
    let (phone, other) = (laptop.phone(), laptop.approver().await);
    laptop.access.allow_approving(&phone.id).await.unwrap();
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
        assert_eq!(laptop.device(&phone).approval_key, None, "{what}");
    }
    laptop
        .send(phone.registering(&laptop))
        .await
        .read::<ApprovalKeySet>();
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
    laptop.access.allow_approving(&phone.id).await.unwrap();
    let shown = laptop.shown(&phone, &approval).await;
    assert_eq!(why(shown), Some(LaptopOnly::NeedsKey));
    phone.keys.create(&approval_key()).unwrap();
    laptop
        .send(phone.registering(&laptop))
        .await
        .read::<ApprovalKeySet>();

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
    };
    assert_eq!(stored.decided_by, Some(by));

    // The answer was lost, and the file is gone since: a repeat writes nothing.
    std::fs::remove_file(folder.path().join("lead.md")).unwrap();
    let again = phone.approves(&laptop, &approval, &request).await;
    let again: RemoteTask = again.read();
    assert_eq!(again.approvals[0].state, RemoteApprovalState::Applied);
    // Face ID was asked again, so the signature is another one.
    let sign = |text: &[u8]| phone.present(text);
    let host = laptop.host_id();
    let signed = |shown: &RemoteApproval| {
        let operation = &request.operation_id;
        RemoteApprove::sign(&host, &phone.id, operation, "Project", shown, sign).unwrap()
    };
    let anew = signed(&shown.approvals[0]);
    assert_ne!(anew.signature, request.signature);
    let reply = phone.approves(&laptop, &approval, &anew).await;
    reply.read::<RemoteTask>();
    // It has to say the same thing.
    let mut other = shown.approvals[0].clone();
    other.content = "Sam leads the team.".into();
    let other = phone.approves(&laptop, &approval, &signed(&other)).await;
    assert_eq!(other.error(), ErrorCode::Invalid);
    let rebound = RemoteApprove {
        binding: "0".repeat(64),
        ..anew
    };
    let rebound = phone.approves(&laptop, &approval, &rebound).await;
    assert_eq!(rebound.error(), ErrorCode::ApprovalChanged);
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
        match case {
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
        let request =
            RemoteApprove::sign(&for_host, &for_phone, &id(), &on_folder, &on_screen, sign);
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
            "the phone has no approval key" => laptop.force(&phone, |d| d.approval_key = None),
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
    laptop.access.allow_approving(&phone.id).await.unwrap();
    let approval = laptop.proposes(&folder.path(), "lead.md");
    let shown = laptop.shown(&phone, &approval).await;
    let sign = |text: &[u8]| phone.keys.sign(&Phone::key(), text, Consent::NotNeeded);
    let request = RemoteApprove::sign(
        &laptop.host_id(),
        &phone.id,
        &id(),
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
    for round in 0..24 {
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
            tokio::time::sleep(Duration::from_millis(round % 5)).await;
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
    // Otherwise the two were never really at once.
    assert_eq!(winners.len(), 2);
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
    laptop.access.allow_approving(&phone.id).await.unwrap();
    // The old key went with the right.
    let allowed = |t: &RemoteTask| t.approvals[0].laptop_only == Some(LaptopOnly::NeedsKey);
    watching.until(&mut shown, allowed).await;
}
#[tokio::test]
async fn only_a_paired_phone_that_may_not_approve_yet_can_be_asked_about() {
    let laptop = Laptop::on().await;
    let (phone, _other) = (laptop.phone(), laptop.phone());
    let name = laptop.access.may_be_asked_about(&phone.id).await;
    assert_eq!(name.unwrap(), "Alex's iPhone");
    laptop.access.allow_approving(&phone.id).await.unwrap();
    assert!(laptop.access.may_be_asked_about(&phone.id).await.is_err());
    laptop.access.remove_phone(&phone.id).await.unwrap();
    assert!(laptop.access.may_be_asked_about(&phone.id).await.is_err());
    // An answer that comes after the phone was removed gives it nothing.
    assert!(laptop.access.allow_approving(&phone.id).await.is_err());
    assert!(laptop.access.may_be_asked_about("nobody").await.is_err());
}
