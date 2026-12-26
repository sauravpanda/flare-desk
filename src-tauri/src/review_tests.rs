use super::*;
use crate::{
    companion::Connection,
    keys::{InMemory, KeyRole},
    remote::{LaptopOnly, RemoteTask},
};
use serde_json::json;
use std::sync::Arc;

const DEVICE: &str = "phone-1";
const HOST: &str = "laptop-1";

fn task() -> RemoteTask {
    let task = json!({
        "id": "task-1", "conversationId": "c", "title": "Title", "state": "waiting-for-approval",
        "sequence": 3, "error": null, "cancellation": "none", "needsReview": false, "model": "m",
        "folder": "Project (in Work)", "requestedBy": null, "messages": [],
        "approvals": [{
            "id": "approval-1", "kind": "write-note", "state": "pending", "target": "lead.md",
            "content": "Robin leads.\n", "replacesFile": false, "withoutReading": true,
            "readFiles": ["team.md"], "unrequested": true, "binding": "binding-1",
            "createdAt": 5, "laptopOnly": null,
        }],
    });
    serde_json::from_value(task).unwrap()
}
fn view(task: RemoteTask) -> View {
    View {
        laptop: HOST.into(),
        name: "studio".into(),
        connection: Connection::Connected,
        tasks: Vec::new(),
        more: false,
        busy: false,
        folders: None,
        task: Some(Arc::new(task)),
        live: true,
        not_shown: None,
        updated_at: None,
        unanswered: None,
        renewing: false,
        approving: None,
    }
}
fn changed(change: impl FnOnce(&mut RemoteTask)) -> View {
    let mut task = task();
    change(&mut task);
    view(task)
}
fn review() -> Review {
    Review::of(&view(task()), "approval-1").unwrap()
}
fn refused<T>(code: ErrorCode) -> Result<T, Problem> {
    Err(Problem::Refused(code))
}

#[test]
fn only_what_this_phone_may_approve_can_be_reviewed() {
    let of = |view: View| Review::of(&view, "approval-1").map(|_| ());
    assert_eq!(of(view(task())), Ok(()));
    let missing = Review::of(&view(task()), "approval-2").map(|_| ());
    assert_eq!(missing, refused(ErrorCode::Forbidden));
    let not_allowed = changed(|t| t.approvals[0].laptop_only = Some(LaptopOnly::NotAllowed));
    let unknown = changed(|t| t.approvals[0].state = RemoteApprovalState::Unknown);
    let unclear = changed(|t| t.summary.needs_review = true);
    // The question names the folder, so there has to be one.
    let no_folder = changed(|t| t.summary.folder = None);
    for view in [not_allowed, unknown, unclear, no_folder] {
        assert_eq!(of(view), refused(ErrorCode::Forbidden));
    }
    let mut lost = view(task());
    lost.live = false;
    assert_eq!(of(lost), Err(Problem::Unreachable));
}
#[test]
fn every_change_on_the_laptop_ends_the_review() {
    let review = review();
    assert_eq!(review.still_waits(&view(task())), Ok(()));
    // More of the conversation is no change to the note.
    let later = changed(|t| t.summary.sequence = 9);
    assert_eq!(review.still_waits(&later), Ok(()));
    type Change = fn(&mut RemoteTask);
    let changes: [Change; 9] = [
        |t| t.summary.folder = Some("Project (in Home)".into()),
        |t| t.approvals[0].target = "other.md".into(),
        |t| t.approvals[0].content += " ",
        |t| t.approvals[0].binding = "binding-2".into(),
        |t| t.approvals[0].replaces_file = true,
        |t| t.approvals[0].without_reading = false,
        |t| t.approvals[0].unrequested = false,
        |t| t.approvals[0].read_files.clear(),
        |t| t.approvals.clear(),
    ];
    for (i, change) in changes.into_iter().enumerate() {
        let result = review.still_waits(&changed(change));
        assert_eq!(result, refused(ErrorCode::ApprovalChanged), "{i}");
    }
    let decided = changed(|t| t.approvals[0].state = RemoteApprovalState::Denied);
    let result = review.still_waits(&decided);
    assert_eq!(result, refused(ErrorCode::AlreadyDecided));
    let mut lost = view(task());
    lost.live = false;
    assert_eq!(review.still_waits(&lost), Err(Problem::Unreachable));
}
#[test]
fn the_user_is_asked_for_what_is_signed() {
    let keys = InMemory::default();
    let key = KeyId::new(KeyRole::Approval, "key-1").unwrap();
    let public = keys.create(&key).unwrap();
    let review = review();
    let signed = review
        .sign(7, &keys, &key, HOST, DEVICE, "operation-1")
        .unwrap();
    assert_eq!(
        *keys.asked.lock().unwrap(),
        ["Create “lead.md” in “Project (in Work)” on “studio”"]
    );
    let fits = |folder: &str, held: &RemoteApproval| {
        signed.verify(HOST, DEVICE, folder, held, &public).is_ok()
    };
    assert!(fits(&review.folder, &review.approval));
    // The laptop holds something else than the screen showed.
    let mut held = review.approval.clone();
    held.content.push('.');
    assert!(!fits(&review.folder, &held));
    assert!(!fits("Project", &review.approval));
}
#[test]
fn nothing_is_signed_without_the_user() {
    let keys = InMemory::default();
    let key = KeyId::new(KeyRole::Approval, "key-1").unwrap();
    let sign = || review().sign(7, &keys, &key, HOST, DEVICE, "operation-1");
    // Turning the passcode off deletes the key. Nobody is asked then.
    assert_eq!(sign(), Err(Problem::ApprovalKey(KeyError::Missing)));
    assert!(keys.asked.lock().unwrap().is_empty());
    keys.create(&key).unwrap();
    for refused in [KeyError::Cancelled, KeyError::LockedOut, KeyError::Refused] {
        *keys.refuse.lock().unwrap() = Some(refused);
        assert_eq!(sign(), Err(Problem::ApprovalKey(refused)));
    }
    // The phone's own key can't approve.
    let device = KeyId::new(KeyRole::Device, "key-1").unwrap();
    keys.create(&device).unwrap();
    let result = review().sign(7, &keys, &device, HOST, DEVICE, "operation-1");
    assert_eq!(result, Err(Problem::ApprovalKey(KeyError::WrongUse)));
}
#[test]
fn a_name_cant_rewrite_the_question() {
    assert_eq!(plain("lead.md"), "“lead.md”");
    assert_eq!(plain("a\n\u{202e}b”.md"), "“a\u{fffd}\u{fffd}b\".md”");
    let long = plain(&format!("{}/notes.md", "é".repeat(200)));
    assert_eq!(long.chars().count(), NAME + 2);
    assert!(long.contains('…') && long.ends_with("/notes.md”"));
}
#[test]
fn characters_that_cant_be_seen_are_reported() {
    let hidden = |change: fn(&mut RemoteTask)| {
        let review = Review::of(&changed(change), "approval-1").unwrap();
        review.hidden_characters
    };
    assert!(!review().hidden_characters);
    assert!(hidden(|t| t.approvals[0].content = "a\u{202e}b".into()));
    assert!(hidden(|t| t.approvals[0].content = "a\u{200b}b".into()));
    assert!(hidden(|t| t.approvals[0].target = "a\u{200f}.md".into()));
    assert!(hidden(|t| t.summary.folder = Some("a\tb".into())));
    assert!(hidden(|t| t.approvals[0]
        .read_files
        .push("a\u{200b}.md".into())));
    let text = |text: String| {
        let mut view = view(task());
        Arc::make_mut(view.task.as_mut().unwrap()).approvals[0].content = text;
        Review::of(&view, "approval-1").unwrap().hidden_characters
    };
    for c in "\u{ad}\u{34f}\u{115f}\u{1160}\u{180e}\u{2800}\u{3164}\u{ffa0}".chars() {
        assert!(text(format!("a{c}b")), "{c:?}");
        // The laptop refuses it in a name.
        assert!(!crate::devices::shows_as_it_is(&format!("a{c}b")), "{c:?}");
    }
    // Persian with a joiner, and an emoji with a variation selector.
    assert!(!text("می\u{200c}خواهم ❤\u{fe0f}".into()));
    // Lines, joined emoji, and Hebrew with a direction mark.
    assert!(!hidden(
        |t| t.approvals[0].content = "a\r\n\t👩\u{200d}💻 ש\u{200f}".into()
    ));
}
/// The page has a sentence for each of these words.
#[test]
fn each_failure_of_the_approval_key_has_its_own_word() {
    use KeyError::*;
    for (error, word) in [
        (Cancelled, "cancelled"),
        (Refused, "not-recognized"),
        (LockedOut, "locked-out"),
        (NoPasscode, "no-passcode"),
        (Missing, "approval-key-gone"),
        (Damaged, "approval-key-gone"),
        (Unavailable(-1), "approval-key"),
    ] {
        let reason = crate::laptop::Reason::from(Problem::ApprovalKey(error));
        assert_eq!(serde_json::to_value(reason).unwrap(), word);
    }
}
