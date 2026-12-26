//! Choosing a folder on the phone, for one message.
use super::*;

const LIST: &str = "GET /v1/folders";
const QUOTE: &str = "Robin plants the beans on Friday";

/// Folders with one file each, which go when this does.
pub(super) struct Made(PathBuf);
impl Made {
    pub(super) fn at(base: PathBuf, names: &[&str]) -> Self {
        for name in names {
            std::fs::create_dir_all(base.join(name)).unwrap();
            std::fs::write(base.join(name).join("plan.md"), QUOTE).unwrap();
        }
        Self(base)
    }
    fn new(names: &[&str]) -> Self {
        let base = std::env::temp_dir().join(format!("desk-phone-folders-{}", id()));
        Self::at(base, names)
    }
}
impl Drop for Made {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
impl Real {
    pub(super) fn shares(&self, made: &Made, name: &str) -> Grant {
        let path = made.0.join(name);
        self.host.grant_folder(path.to_str().unwrap()).unwrap()
    }
    /// The user says yes on the laptop.
    pub(super) async fn allows_folder(&self, device: &str, grant: &Grant) {
        let asked = self
            .access
            .folder_question(device, &grant.id)
            .await
            .unwrap();
        let answered = self.access.answer_folder(&asked, Answer::Allow);
        answered.await.unwrap();
    }
    fn folder_of(&self, task: &str) -> Option<String> {
        let store = self.host.store.lock().unwrap();
        store.task(task).unwrap().grant_id
    }
}
fn labels(companion: &Companion) -> Option<Vec<String>> {
    let folders = companion.view().borrow().folders.clone()?;
    Some(folders.into_iter().map(|folder| folder.label).collect())
}
fn folder(id: &str, label: &str) -> RemoteFolder {
    let (id, label) = (id.into(), label.into());
    RemoteFolder { id, label }
}
fn list(folders: Vec<RemoteFolder>) -> Reply {
    ok(&RemoteFolders { folders })
}
fn sent_folders(laptop: &Laptop) -> Vec<Option<String>> {
    let state = laptop.lock();
    let sent = state.seen.iter().filter(|seen| seen.line() == SEND);
    sent.map(|seen| serde_json::from_slice::<RemoteSubmit>(&seen.body).unwrap())
        .map(|message| message.folder_id)
        .collect()
}
const FORBIDDEN: Problem = Problem::Refused(ErrorCode::Forbidden);

#[tokio::test]
async fn a_folder_is_for_one_message_through_the_real_gateway() {
    let (laptop, made) = (Real::new().await, Made::new(&["Garden", "Trip"]));
    let (phone, companion) = laptop.pair().await;
    let device = phone.records()[0].device_id.clone();
    let garden = laptop.shares(&made, "Garden");
    let trip = laptop.shares(&made, "Trip");
    assert_eq!(labels(&companion), None);
    companion.folders().await.unwrap();
    assert_eq!(labels(&companion), Some(vec![]));

    laptop.allows_folder(&device, &garden).await;
    companion.folders().await.unwrap();
    assert_eq!(labels(&companion), Some(vec!["Garden".into()]));
    // Nothing the page gets has a path.
    let shown = serde_json::to_string(&*companion.view().borrow()).unwrap();
    assert!(!shown.contains("desk-phone-folders"), "{shown}");
    // The phone sends no folder that it wasn't offered.
    let other = companion.send(said_by_phone(), None, Some(trip.id));
    assert_eq!(other.await, Err(FORBIDDEN));
    assert!(laptop.host.snapshot().unwrap().tasks.is_empty());

    let chosen = Some(garden.id.clone());
    let sent = companion.send(said_by_phone(), None, chosen.clone()).await;
    let first = sent.unwrap().task.unwrap();
    assert_eq!(laptop.folder_of(&first), chosen);
    companion.watch(&first).unwrap();
    for word in ["read plan.md", END, "Robin does.", END] {
        laptop.say.send(word).unwrap();
    }
    let view = until(&companion, "answered", |v| {
        let task = v.task.as_ref();
        task.is_some_and(|t| t.summary.state == RemoteState::Completed)
    })
    .await;
    assert_eq!(said(&view), "Robin does.");
    let task = view.task.unwrap();
    assert_eq!(task.summary.folder.as_deref(), Some("Garden"));
    assert!(task.messages.iter().any(|m| m.sources == ["plan.md"]));
    eventually("the worker ends", || !laptop.host.busy()).await;

    // The next one in the same conversation has none.
    let last = task.messages.last().unwrap().id.clone();
    let after = Some((task.summary.conversation_id.clone(), last));
    let sent = companion.send("And then?".into(), after, None).await;
    let second = sent.unwrap().task.unwrap();
    assert_eq!(laptop.folder_of(&second), None);
    companion.cancel(&second).await.unwrap();
    eventually("the worker ends", || !laptop.host.busy()).await;

    // Taken away between choosing it and sending.
    let stop = laptop.access.stop_folder(&device, &garden.id);
    stop.await.unwrap();
    let sent = companion.send(said_by_phone(), None, chosen).await;
    assert_eq!(sent, Err(FORBIDDEN));
    assert_eq!(labels(&companion), Some(vec![]));
    assert_eq!(phone.unanswered(), None);
    assert_eq!(laptop.host.snapshot().unwrap().tasks.len(), 2);
    laptop.access.turn_off().await.unwrap();
}

#[tokio::test]
async fn what_the_laptop_takes_back_leaves_the_phone() {
    let (laptop, made) = (Real::new().await, Made::new(&["Garden"]));
    let (phone, companion) = laptop.pair().await;
    let device = phone.records()[0].device_id.clone();
    let garden = laptop.shares(&made, "Garden");
    laptop.allows_folder(&device, &garden).await;
    companion.folders().await.unwrap();
    let sent = companion.send(said_by_phone(), None, Some(garden.id.clone()));
    let task = sent.await.unwrap().task.unwrap();
    companion.watch(&task).unwrap();
    laptop.say.send("read plan.md").unwrap();
    laptop.say.send(END).unwrap();
    let long = format!("{QUOTE}. ").repeat(500);
    laptop.say.send(long.clone().leak()).unwrap();
    let whole = until(&companion, "quoted", |v| said(v) == long).await;
    let whole = serde_json::to_string(&whole).unwrap();
    assert!(whole.contains(QUOTE) && whole.contains("plan.md"));

    let stop = laptop.access.stop_folder(&device, &garden.id);
    stop.await.unwrap();
    let ended = until(&companion, "stopped", |v| {
        said(v).starts_with("This answer was stopped")
    })
    .await;
    let last = ended.task.as_ref().unwrap().messages.last().unwrap();
    assert!(last.interrupted);
    let shown = serde_json::to_string(&ended).unwrap();
    assert!(
        !shown.contains("beans") && !shown.contains("plan.md"),
        "{shown}"
    );
    laptop.access.turn_off().await.unwrap();
}

#[tokio::test]
async fn an_older_laptop_or_a_failure_changes_nothing_else() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    companion.refresh().await.unwrap();
    let before = companion.view().borrow().clone();
    // An older gateway doesn't know the path and answers with an empty 404.
    laptop.order(LIST, [Reply::Json(404, String::new()), Reply::Cut]);
    for _ in 0..2 {
        assert_eq!(companion.folders().await, Err(Problem::Unanswered));
        assert_eq!(*companion.view().borrow(), before);
    }
    laptop.order(LIST, [list(vec![folder("g1", "Garden")]), Reply::Cut]);
    companion.folders().await.unwrap();
    companion.folders().await.unwrap_err();
    assert_eq!(labels(&companion), Some(vec!["Garden".into()]));
    companion.forget().await.unwrap();
    assert_eq!(labels(&companion), None);
}

#[tokio::test]
async fn a_strange_list_is_cut_down_to_what_can_be_shown() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let mut folders = vec![
        folder("g1", "Gar\u{202e}den\n"),
        folder("g1", "Another"),
        folder("../g2", "Bad ID"),
        folder("g3", &"é".repeat(5000)),
    ];
    folders.extend((0..500).map(|n| folder(&format!("n{n}"), "Many")));
    laptop.order(LIST, [list(folders)]);
    companion.folders().await.unwrap();
    let shown = labels(&companion).unwrap();
    assert_eq!(shown.len(), MAX_FOLDERS);
    assert_eq!(shown[0], "Gar\u{fffd}den\u{fffd}");
    assert_eq!(shown[1], "é".repeat(MAX_LABEL));
    assert_eq!(shown[2], "Many");
}

#[tokio::test]
async fn a_message_keeps_its_folder_until_it_is_settled() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let garden = || Some("g1".to_string());
    laptop.order(LIST, [list(vec![folder("g1", "Garden")])]);
    companion.folders().await.unwrap();
    // A clear no: nothing is kept.
    laptop.order(SEND, [refuse(409, ErrorCode::FoldersUnavailable)]);
    let sent = companion.send(said_by_phone(), None, garden()).await;
    assert_eq!(sent, Err(Problem::Refused(ErrorCode::FoldersUnavailable)));
    assert_eq!(phone.unanswered(), None);

    laptop.order(SEND, [Reply::Cut]);
    laptop.order(LOOKUP, [Reply::Cut]);
    let sent = companion.send(said_by_phone(), None, garden()).await;
    assert_eq!(sent, Err(Problem::Unanswered));
    drop(companion);
    // Also after a restart, before the laptop has said which folders there are.
    let companion = phone.open(&laptop.host_id).await;
    let shown = companion.view().borrow().unanswered.clone().unwrap();
    assert_eq!(shown.folder, garden());
    laptop.clock.fetch_add(LATER, Ordering::SeqCst);
    companion.refresh().await.unwrap();
    assert_eq!(delivery(&companion), Some(Delivery::NotSent));

    // It was taken away meanwhile. It is never sent without the folder instead.
    laptop.order(SEND, [refuse(403, ErrorCode::Forbidden)]);
    laptop.order(LIST, [list(vec![])]);
    assert_eq!(companion.send_again(&shown.id).await, Err(FORBIDDEN));
    assert_eq!(labels(&companion), Some(vec![]));
    assert_eq!(delivery(&companion), Some(Delivery::NotSent));
    companion.send_again(&shown.id).await.unwrap();
    assert_eq!(sent_folders(&laptop), vec![garden(); 4]);
    assert_eq!(phone.unanswered(), None);
}
