//! A phone's task that reads a folder, through the gateway and the real host.
use super::*;
use crate::remote::{RemoteFolders, RemoteRole};

const NOTES: &str = "Alex leads the garden team.";
struct Garden(PathBuf);
impl Garden {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!("desk-folders-{}", id()));
        let garden = Self(base);
        for (path, text) in [
            ("Garden/notes.md", NOTES),
            ("Garden/plan.md", "Alex plants on Friday."),
            ("Garden/.env", "TOKEN=alpha"),
            ("Kitchen/menu.md", "Soup."),
        ] {
            let file = garden.0.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        garden
    }
}
impl Drop for Garden {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
impl Laptop {
    fn shares(&self, garden: &Garden, name: &str) -> Grant {
        let folder = garden.0.join(name);
        self.host.grant_folder(folder.to_str().unwrap()).unwrap()
    }
    /// The user says yes on the laptop.
    async fn allows_folder(&self, phone: &Phone, grant: &Grant) {
        let asked = self.access.folder_question(&phone.id, &grant.id);
        let asked = asked.await.unwrap();
        let answered = self.access.answer_folder(&asked, Answer::Allow);
        answered.await.unwrap();
    }
    async fn folders_on(&self, phone: &Phone) -> Vec<RemoteFolder> {
        let reply = self.ask(phone, "GET", "/v1/folders").await;
        reply.read::<RemoteFolders>().folders
    }
    fn says(&self, words: &[&'static str]) {
        for word in words {
            self.say.as_ref().unwrap().send(word).unwrap();
        }
    }
    async fn asks(&self, phone: &Phone, text: &str, folder: &Grant) -> RemoteTask {
        self.submits(phone, &about(text, folder)).await.read()
    }
    async fn ended(&self) {
        eventually("the worker ends", || !self.host.busy()).await;
    }
    async fn on_phone(&self, phone: &Phone, task: &str) -> RemoteTask {
        self.ask(phone, "GET", &format!("/v1/tasks/{task}"))
            .await
            .read()
    }
    fn said_in(&self, task: &str) -> Vec<Message> {
        let store = self.store();
        let task = store.task(task).unwrap();
        store.conversation(&task.conversation_id).unwrap().messages
    }
}
fn about(text: &str, folder: &Grant) -> RemoteSubmit {
    RemoteSubmit {
        folder_id: Some(folder.id.clone()),
        ..submission(text, None)
    }
}
fn text_of(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).unwrap()
}

#[tokio::test]
async fn a_folder_is_allowed_for_one_phone_and_only_by_the_dialog() {
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let (phone, other) = (laptop.phone(), laptop.phone());
    let shared = laptop.shares(&garden, "Garden");
    let kitchen = laptop.shares(&garden, "Kitchen");
    assert!(laptop.folders_on(&phone).await.is_empty());
    let asked = laptop.access.folder_question(&phone.id, &shared.id).await;
    let asked = asked.unwrap();
    assert_eq!((&*asked.folder, &asked.path), ("Garden", &shared.root));
    assert_eq!((&*asked.name, &*asked.login), ("Alex's iPhone", LOGIN_NAME));
    let refused = laptop.access.answer_folder(&asked, Answer::Refuse);
    refused.await.unwrap();
    assert!(laptop.folders_on(&phone).await.is_empty());

    laptop.allows_folder(&phone, &shared).await;
    laptop.allows_folder(&phone, &shared).await;
    let reply = laptop.ask(&phone, "GET", "/v1/folders").await;
    let list: RemoteFolders = reply.read();
    // Its ID and a name. No path.
    let only = RemoteFolder {
        id: shared.id.clone(),
        label: "Garden".into(),
    };
    assert_eq!(list.folders, [only]);
    assert!(laptop.folders_on(&other).await.is_empty());
    let status = laptop.access.status().await.unwrap();
    assert_eq!(status.folders.len(), 2);
    let had: Vec<_> = status.phones.iter().map(|p| p.folders.len()).collect();
    assert_eq!(had, [1, 0]);

    // Shared again, it is another folder to the phone.
    laptop.host.revoke_grant(&shared.id).unwrap();
    assert!(laptop.folders_on(&phone).await.is_empty());
    let again = laptop.shares(&garden, "Garden");
    assert!(laptop.folders_on(&phone).await.is_empty());
    let gone = laptop.access.answer_folder(&asked, Answer::Allow).await;
    assert!(gone.is_err());
    laptop.allows_folder(&phone, &kitchen).await;
    laptop.allows_folder(&phone, &again).await;
    assert_eq!(laptop.folders_on(&phone).await.len(), 2);
    let stop = laptop.access.stop_folder(&phone.id, &again.id);
    stop.await.unwrap();
    let left = laptop.folders_on(&phone).await;
    assert_eq!(left[0].id, kitchen.id);
    assert_eq!(left.len(), 1);

    // The question was open while phone access or the phone went away.
    let asked = laptop.access.folder_question(&phone.id, &again.id).await;
    let asked = asked.unwrap();
    laptop.access.turn_off().await.unwrap();
    assert!(laptop
        .access
        .answer_folder(&asked, Answer::Allow)
        .await
        .is_err());
    laptop.store().revoke_device(&phone.id, 5).unwrap();
    laptop.turn_on().await;
    assert!(laptop
        .access
        .answer_folder(&asked, Answer::Allow)
        .await
        .is_err());
}

#[tokio::test]
async fn every_folder_a_phone_may_not_use_gets_the_same_answer() {
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let (phone, other) = (laptop.phone(), laptop.phone());
    let shared = laptop.shares(&garden, "Garden");
    let not_allowed = laptop.shares(&garden, "Kitchen");
    laptop.allows_folder(&phone, &shared).await;
    let unknown = Grant {
        id: id(),
        ..shared.clone()
    };
    let mut answers = Vec::new();
    for (phone, folder) in [
        (&phone, &unknown),
        (&phone, &not_allowed),
        (&other, &shared),
    ] {
        answers.push(laptop.submits(phone, &about("Who leads?", folder)).await);
    }
    std::fs::rename(garden.0.join("Garden"), garden.0.join("Moved")).unwrap();
    answers.push(laptop.submits(&phone, &about("Who leads?", &shared)).await);
    laptop.host.revoke_grant(&shared.id).unwrap();
    answers.push(laptop.submits(&phone, &about("Who leads?", &shared)).await);
    for answer in answers {
        assert_eq!(answer.status, 403);
        assert_eq!(answer.error(), ErrorCode::Forbidden);
    }
    assert!(laptop.tasks().is_empty());
}

#[tokio::test]
async fn a_model_without_tools_is_not_described() {
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let phone = laptop.phone();
    let shared = laptop.shares(&garden, "Garden");
    laptop.allows_folder(&phone, &shared).await;
    laptop.tools.store(false, Ordering::SeqCst);
    let refused = laptop.submits(&phone, &about("Who leads?", &shared)).await;
    assert_eq!(refused.error(), ErrorCode::FoldersUnavailable);
    let (_, message) = explain(ErrorCode::FoldersUnavailable);
    assert!(refused.body.contains(message) && !refused.body.contains("PRIVATE"));
    assert!(laptop.tasks().is_empty());
}

#[tokio::test]
async fn a_phones_task_reads_its_folder_and_the_phone_gets_only_the_answer() {
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let phone = laptop.phone();
    let shared = laptop.shares(&garden, "Garden");
    laptop.allows_folder(&phone, &shared).await;
    laptop.says(&[
        "call read_file notes.md",
        "call read_file .env",
        "call read_file ../Kitchen/menu.md",
        "call search_files .",
        "call write_note new.md",
        END,
        "Alex does.",
        END,
    ]);
    let task = laptop.asks(&phone, "Who leads the team, and is it in .env?", &shared);
    let task = task.await.summary.id;
    laptop.ended().await;
    assert_eq!(laptop.state(&task), Status::Completed);
    let stored = laptop.said_in(&task);
    let results: Vec<_> = stored.iter().filter(|m| m.role == "tool").collect();
    let failed: Vec<_> = results.iter().map(|m| m.is_error).collect();
    assert_eq!(failed, [false, true, true, false, true]);
    assert!(results[0].content.contains(NOTES));
    assert!(results[1].content.contains("was not found"));
    // Refused because a phone asked, not because nothing was read before.
    assert!(results[4].content.starts_with("Notes can't be proposed"));
    assert!(laptop.host.snapshot().unwrap().approvals.is_empty());
    assert!(!garden.0.join("Garden/new.md").exists());
    {
        let seen = laptop.seen.lock().unwrap();
        for (_, tools) in seen.iter() {
            assert_eq!(tools[..], ["list_files", "search_files", "read_file"]);
        }
        // It gets what it read, or it couldn't answer.
        assert!(text_of(&seen[1].0).contains(NOTES));
    }
    let shown = laptop.on_phone(&phone, &task).await;
    assert_eq!(reply_in(&shown), "Alex does.");
    assert_eq!(shown.summary.folder.as_deref(), Some("Garden"));
    let text = text_of(&shown);
    for private in [NOTES, "TOKEN", "Friday", shared.root.as_str()] {
        assert!(!text.contains(private), "{private}");
    }
    let sources: Vec<_> = shown.messages.iter().flat_map(|m| &m.sources).collect();
    assert_eq!(sources, ["notes.md", "notes.md", "plan.md"]);

    // The next message starts without the text, with the folder or without it.
    for folder in [None, Some(shared.id.clone())] {
        laptop.seen.lock().unwrap().clear();
        laptop.says(&["Hm.", END]);
        let now = laptop.on_phone(&phone, &task).await;
        let next = RemoteSubmit {
            folder_id: folder.clone(),
            ..submission("And who else?", Some(&now))
        };
        laptop.submits(&phone, &next).await.read::<RemoteTask>();
        laptop.ended().await;
        let seen = laptop.seen.lock().unwrap();
        assert!(!text_of(&seen[0].0).contains(NOTES), "{folder:?}");
        assert_eq!(seen[0].1.is_empty(), folder.is_none());
    }
}

/// With the text of the file, the model has no tools. Afterwards it has neither.
#[tokio::test]
async fn a_file_that_a_phone_names_is_opened_for_it() {
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let phone = laptop.phone();
    let shared = laptop.shares(&garden, "Garden");
    std::fs::write(garden.0.join("Garden/.secret.md"), "TOKEN").unwrap();
    laptop.allows_folder(&phone, &shared).await;
    laptop.says(&["Alex.", END]);
    let task = laptop
        .asks(&phone, "Who leads, says notes.md?", &shared)
        .await;
    laptop.ended().await;
    {
        let mut seen = laptop.seen.lock().unwrap();
        let (messages, tools) = seen.remove(0);
        assert!(text_of(&messages).contains(NOTES) && tools.is_empty());
    }
    let shown = laptop.on_phone(&phone, &task.summary.id).await;
    assert!(!text_of(&shown).contains(NOTES));
    let note = shown
        .messages
        .iter()
        .find(|m| m.role == RemoteRole::HostNote);
    assert!(note.unwrap().text.contains("notes.md"));
    laptop.says(&["Hm.", END]);
    let next = RemoteSubmit {
        folder_id: Some(shared.id.clone()),
        ..submission("OK, go on", Some(&shown))
    };
    laptop.submits(&phone, &next).await.read::<RemoteTask>();
    laptop.ended().await;
    {
        let mut seen = laptop.seen.lock().unwrap();
        let (messages, tools) = seen.remove(0);
        assert!(!text_of(&messages).contains(NOTES) && !tools.is_empty());
    }
    // Also not when the user's question on the laptop opened it, in the same
    // folder. There, the next question would keep it.
    let mut conversation = {
        let store = laptop.store();
        let task = store.task(&task.summary.id).unwrap();
        store.conversation(&task.conversation_id).unwrap()
    };
    let question = "Who leads, says notes.md?".into();
    conversation.messages.push(Message::new("user", question));
    laptop.says(&["Alex.", END]);
    let typed = Submit {
        idempotency_key: id(),
        retry_of: None,
        grant_id: Some(shared.id.clone()),
        settings: defaults(),
        conversation,
    };
    let typed = laptop.host.submit(typed).unwrap();
    laptop.ended().await;
    let opened = laptop.seen.lock().unwrap().remove(0);
    assert!(text_of(&opened.0).contains(NOTES));
    laptop.says(&["Hm.", END]);
    let shown = laptop.on_phone(&phone, &typed.id).await;
    let next = RemoteSubmit {
        folder_id: Some(shared.id.clone()),
        ..submission("OK, go on", Some(&shown))
    };
    let next: RemoteTask = laptop.submits(&phone, &next).await.read();
    laptop.ended().await;
    {
        let mut seen = laptop.seen.lock().unwrap();
        let (messages, tools) = seen.remove(0);
        assert!(!text_of(&messages).contains(NOTES) && !tools.is_empty());
    }
    let shown = laptop.on_phone(&phone, &next.summary.id).await;
    assert!(!text_of(&shown).contains("still has the text"));
    // Not a hidden one.
    laptop.says(&["Hm.", END]);
    laptop
        .asks(&phone, "What does .secret.md say?", &shared)
        .await;
    laptop.ended().await;
    assert!(!text_of(&laptop.seen.lock().unwrap()[0].0).contains("TOKEN"));
}

#[tokio::test]
async fn retrying_on_the_laptop_uses_no_folder() {
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let phone = laptop.phone();
    let shared = laptop.shares(&garden, "Garden");
    laptop.allows_folder(&phone, &shared).await;
    let task = laptop.asks(&phone, "Who leads?", &shared).await.summary.id;
    laptop.stop(&task).await;
    let mut conversation = {
        let store = laptop.store();
        let task = store.task(&task).unwrap();
        store.conversation(&task.conversation_id).unwrap()
    };
    conversation.messages.truncate(1);
    laptop.says(&["Hm.", END]);
    let retry = Submit {
        idempotency_key: id(),
        retry_of: Some(task),
        grant_id: Some(shared.id.clone()),
        settings: defaults(),
        conversation,
    };
    let retried = laptop.host.submit(retry).unwrap();
    laptop.ended().await;
    assert!(retried.limited && retried.grant_id.is_none());
}

/// Each way in which a phone loses its folder.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Loses {
    TheFolder,
    TheSharing,
    ThePhone,
    ByLeaving,
    ByReset,
}
const WAYS: [Loses; 5] = [
    Loses::TheFolder,
    Loses::TheSharing,
    Loses::ThePhone,
    Loses::ByLeaving,
    Loses::ByReset,
];
impl Laptop {
    /// Without telling the host that anything changed. A running task has to wait
    /// for the model first: it still looks at the last change after storing it.
    async fn quietly_takes_folders(&self, phone: &Phone) {
        eventually("the host waits for the model", || {
            !self.host.busy() || self.waits.load(Ordering::SeqCst)
        })
        .await;
        let store = self.store();
        let mut device = store.device_record(&phone.id).unwrap().unwrap();
        device.folders.clear();
        let sql = "UPDATE devices SET data=?2 WHERE id=?1";
        let row = params![device.id, text_of(&device)];
        store.db.execute(sql, row).unwrap();
    }
    async fn takes_away(&self, how: Loses, phone: &Phone, folder: &Grant) {
        match how {
            Loses::TheFolder => {
                let stop = self.access.stop_folder(&phone.id, &folder.id);
                stop.await.unwrap();
            }
            Loses::TheSharing => self.host.revoke_grant(&folder.id).unwrap(),
            Loses::ThePhone => self.access.remove_phone(&phone.id).await.unwrap(),
            Loses::ByLeaving => {
                self.ask(phone, "DELETE", "/v1/device").await;
            }
            Loses::ByReset => self.access.reset().await.unwrap(),
        }
    }
}
#[tokio::test]
async fn losing_the_folder_ends_the_last_answer_and_nobody_gets_more_of_it() {
    for how in WAYS {
        let (garden, laptop) = (Garden::new(), Laptop::on().await);
        let (phone, other) = (laptop.phone(), laptop.phone());
        let shared = laptop.shares(&garden, "Garden");
        laptop.allows_folder(&phone, &shared).await;
        laptop.says(&["call read_file notes.md", END, "Alex leads"]);
        let task = laptop.asks(&phone, "Who leads?", &shared).await.summary.id;
        let mut watching = laptop.watch(&other, &task).await;
        let mut shown = watching.first().await;
        let begun = |t: &RemoteTask| reply_in(t) == "Alex leads";
        watching.until(&mut shown, begun).await;

        // The model says nothing more, and it is stopped all the same.
        laptop.takes_away(how, &phone, &shared).await;
        laptop.ended().await;
        assert!(!laptop.state(&task).active(), "{how:?}");
        let last = laptop.said_in(&task).pop().unwrap();
        assert!(last.interrupted, "{how:?}");
        assert!(
            last.content.starts_with("This answer was stopped"),
            "{how:?}"
        );
        // Words that were on their way come too late.
        laptop.says(&[" the garden team."]);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(laptop.said_in(&task).pop().unwrap().content, last.content);
        if how != Loses::ByReset {
            let now = laptop.on_phone(&other, &task).await;
            assert!(!text_of(&now).contains("Alex leads"), "{how:?}");
            assert_eq!(reply_in(&now), last.content);
        }
    }
}
/// Before the host has noticed. It holds the store, so this is the moment
/// between the user's change and the end of the task.
#[tokio::test]
async fn what_was_said_already_is_hidden_from_the_moment_of_the_change() {
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let (phone, other) = (laptop.phone(), laptop.phone());
    let shared = laptop.shares(&garden, "Garden");
    laptop.allows_folder(&phone, &shared).await;
    laptop.says(&["Alex leads"]);
    let task = laptop.asks(&phone, "Who leads?", &shared).await.summary.id;
    eventually("it speaks", || {
        laptop.said_in(&task).last().unwrap().content == "Alex leads"
    })
    .await;
    let server = laptop.server();
    assert_eq!(Server::cut_reply(&laptop.store(), &task), Ok(false));
    laptop.quietly_takes_folders(&phone).await;
    assert_eq!(laptop.state(&task), Status::Running);
    for phone in [&phone, &other] {
        let shown = server.view(&task, &phone.verified()).unwrap();
        assert_eq!(reply_in(&shown), "");
    }
    // The next word ends it. It isn't stored.
    laptop.says(&[" the garden team."]);
    laptop.ended().await;
    let store = laptop.store();
    let sql = "SELECT data FROM events WHERE task_id=?1";
    let events = texts(&store, sql, [&task]).unwrap();
    let words = events.iter().filter(|e| e.contains("\"output\""));
    assert_eq!(words.count(), 1);
    drop(store);
    let last = laptop.said_in(&task).pop().unwrap();
    assert!(last.content.starts_with("This answer was stopped"));
}
/// Also the words before a call, and also while a file is being read.
#[tokio::test]
async fn earlier_steps_are_hidden_too() {
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let phone = laptop.phone();
    let shared = laptop.shares(&garden, "Garden");
    laptop.allows_folder(&phone, &shared).await;
    laptop.says(&["Alex leads", "call read_file plan.md", END]);
    let task = laptop.asks(&phone, "Who leads?", &shared).await.summary.id;
    eventually("the second step begins", || {
        laptop.said_in(&task).len() == 4
    })
    .await;
    let server = laptop.server();
    let shown = |text| {
        let task = server.view(&task, &phone.verified()).unwrap();
        text_of(&task).contains(text)
    };
    assert!(shown("Alex leads") && shown("plan.md"));
    laptop.quietly_takes_folders(&phone).await;
    assert!(!shown("Alex leads") && !shown("plan.md"));
    assert!(shown("Who leads?"));
    laptop.says(&["So"]);
    laptop.ended().await;
    assert!(!shown("Alex leads") && !shown("plan.md"));
    assert!(shown("This answer was stopped"));
}
/// "There is no file" is the answer for a hidden one too, and for a link to one.
#[tokio::test]
async fn a_phone_is_never_told_that_a_hidden_file_exists() {
    let garden = Garden::new();
    let inside = garden.0.join("Garden");
    std::fs::create_dir(inside.join(".secret")).unwrap();
    std::fs::write(inside.join(".secret/in.md"), "TOKEN").unwrap();
    std::fs::write(inside.join(".secret.md"), "TOKEN").unwrap();
    std::fs::write(garden.0.join("Kitchen/.key.md"), "TOKEN").unwrap();
    #[cfg(unix)]
    for (to, link) in [
        ("plan.md", ".link.md"),
        ("../plan.md", ".secret/link.md"),
        ("../Kitchen/menu.md", ".outside.md"),
        ("../Kitchen", "kitchen"),
        ("..", "up"),
    ] {
        std::os::unix::fs::symlink(to, inside.join(link)).unwrap();
    }
    // Each is asked about like one that isn't there. The model looks too.
    for (there, absent) in [
        (".secret.md", ".absent.md"),
        (".secret/in.md", ".absent/in.md"),
        (".link.md", ".absent.md"),
        (".secret/link.md", ".secret/absent.md"),
        (".outside.md", ".absent.md"),
        ("kitchen/.key.md", "kitchen/.nokey.md"),
        ("kitchen/menu.md", "kitchen/nomenu.md"),
        ("up/Kitchen/menu.md", "up/Attic/menu.md"),
        ("up/Garden/.link.md", "up/Attic/.link.md"),
    ] {
        // One laptop would get more questions than it takes at once.
        let laptop = Laptop::on().await;
        let phone = laptop.phone();
        let shared = laptop.shares(&garden, "Garden");
        laptop.allows_folder(&phone, &shared).await;
        let mut seen = Vec::new();
        for name in [there, absent] {
            laptop.says(&[format!("call read_file {name}").leak(), END, "Hm.", END]);
            let text = format!("What does {name} say?");
            let task = laptop.asks(&phone, &text, &shared).await.summary.id;
            laptop.ended().await;
            let shown = laptop.on_phone(&phone, &task).await;
            let shown = shown.messages.iter().map(|m| {
                let text = m.text.replace(name, "X");
                (
                    m.role,
                    text,
                    m.unread_file.clone(),
                    m.sources.clone(),
                    m.failed,
                )
            });
            let stored = laptop.said_in(&task);
            let given = stored.iter().map(|m| m.content.replace(name, "X"));
            seen.push((shown.collect::<Vec<_>>(), given.collect::<Vec<_>>()));
        }
        assert!(
            text_of(&seen[0].0).contains("There is no file called"),
            "{there}"
        );
        assert_eq!(seen[0], seen[1], "{there}");
    }
}
/// The line about a file that the app opened, and the names of what was read.
#[tokio::test]
async fn a_stopped_answer_does_not_say_what_was_read() {
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let phone = laptop.phone();
    let shared = laptop.shares(&garden, "Garden");
    laptop.allows_folder(&phone, &shared).await;
    laptop.says(&["Alex leads"]);
    let asked = laptop.asks(&phone, "Who leads, says notes.md?", &shared);
    let task = asked.await.summary.id;
    eventually("it speaks", || {
        laptop.said_in(&task).last().unwrap().content == "Alex leads"
    })
    .await;
    let server = laptop.server();
    let shown = || text_of(&server.view(&task, &phone.verified()).unwrap().messages);
    let named = |text: String| text.matches("notes.md").count();
    // In the question, in the app's own line and in the sources.
    assert_eq!(named(shown()), 3);
    laptop.quietly_takes_folders(&phone).await;
    assert_eq!(named(shown()), 1);
    laptop.says(&["."]);
    laptop.ended().await;
    assert_eq!(named(shown()), 1);
    assert!(shown().contains("This answer was stopped"));
}
/// The last look before a file is opened, when nothing else has noticed.
#[tokio::test]
async fn no_file_is_opened_after_the_folder_was_taken_away() {
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let phone = laptop.phone();
    let shared = laptop.shares(&garden, "Garden");
    laptop.allows_folder(&phone, &shared).await;
    laptop.says(&["call read_file plan.md"]);
    let task = laptop.asks(&phone, "Who plants?", &shared).await.summary.id;
    eventually("the call is made", || {
        laptop.said_in(&task).pop().unwrap().tool_calls.is_some()
    })
    .await;
    laptop.quietly_takes_folders(&phone).await;
    laptop.says(&[END]);
    laptop.ended().await;
    let stored = laptop.said_in(&task);
    assert!(stored.iter().all(|m| m.role != "tool"));
    assert!(!laptop.state(&task).active());
}
#[tokio::test]
async fn losing_the_folder_between_two_calls_ends_the_reading() {
    for how in WAYS {
        let (garden, laptop) = (Garden::new(), Laptop::on().await);
        let (phone, _other) = (laptop.phone(), laptop.phone());
        let shared = laptop.shares(&garden, "Garden");
        laptop.allows_folder(&phone, &shared).await;
        laptop.says(&["call read_file notes.md", END, "call read_file plan.md"]);
        let task = laptop.asks(&phone, "Who leads?", &shared).await.summary.id;
        eventually("the second call is made", || {
            let last = laptop.said_in(&task).pop().unwrap();
            laptop.said_in(&task).len() > 3 && last.tool_calls.is_some()
        })
        .await;
        laptop.takes_away(how, &phone, &shared).await;
        laptop.says(&[END]);
        laptop.ended().await;
        let stored = laptop.said_in(&task);
        assert_eq!(
            stored.iter().filter(|m| m.role == "tool").count(),
            1,
            "{how:?}"
        );
        assert!(!text_of(&stored).contains("Friday"));
        assert!(!laptop.state(&task).active());
        // The laptop goes on working.
        laptop.submit("Hello");
    }
}
#[cfg(target_os = "macos")]
#[path = "folders_mail_tests.rs"]
mod with_mail;
