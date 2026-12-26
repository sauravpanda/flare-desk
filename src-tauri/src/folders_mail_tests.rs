//! Phones that ask about a folder, and the user's mail, in one conversation.
use super::*;
use crate::{
    gmail::tests::{letter, Desk},
    host::mail::Mailbox,
    remote::RemoteDeny,
    store::MAIL_FORGOTTEN,
};

const ABOUT_MAIL: &str = "What did Alex say about the invoice?";
/// In the text of a mail, and nowhere else.
const BODY: &str = "The amount is 420 euros, wombat.";
const STOPPED: &str = "This answer was stopped";

impl Laptop {
    async fn gets_mail(&self) -> Desk {
        let desk = Desk::connected().await;
        let mail = letter("a1", "Alex Kim <alex@example.com>", "Invoice 88", BODY);
        *desk.google.mail.lock().unwrap() = vec![mail];
        let agree = |_| Box::pin(async { true }) as _;
        self.host
            .connect_mail(Mailbox::new(desk.gmail.clone(), agree));
        desk
    }
    fn conversation_of(&self, task: &str) -> Conversation {
        let store = self.store();
        let task = store.task(task).unwrap();
        store.conversation(&task.conversation_id).unwrap()
    }
    /// What the page sends for the user's own question on the laptop.
    fn typed(&self, mut conversation: Conversation, text: &str) -> Submit {
        let question = Message::new("user", text.into());
        conversation.messages.push(question);
        Submit {
            idempotency_key: id(),
            retry_of: None,
            grant_id: None,
            settings: defaults(),
            conversation,
        }
    }
    async fn asks_about_mail(&self, conversation: Conversation) -> Task {
        let task = self.typed(conversation, ABOUT_MAIL);
        let task = self.host.submit_about_mail(task).unwrap();
        self.ended().await;
        assert!(task.mail);
        task
    }
    /// The phone's question, the file that is read for it, and the answer.
    async fn answers_from_folder(&self, phone: &Phone, folder: &Grant) -> RemoteTask {
        self.says(&["call read_file notes.md", END, "Alex leads.", END]);
        let task = self.asks(phone, "Who leads?", folder).await;
        self.ended().await;
        self.on_phone(phone, &task.summary.id).await
    }
}

#[tokio::test]
async fn a_folder_does_not_tell_a_phone_that_a_conversation_used_mail() {
    // It sends more at once than a phone may.
    let limits = Limits {
        burst: 100.0,
        ..Limits::default()
    };
    let (garden, laptop) = (Garden::new(), Laptop::with(limits).await);
    let _desk = laptop.gets_mail().await;
    let phone = laptop.phone();
    let shared = laptop.shares(&garden, "Garden");
    let kitchen = laptop.shares(&garden, "Kitchen");
    laptop.allows_folder(&phone, &shared).await;
    let first = RemoteSubmit {
        folder_id: Some(shared.id.clone()),
        ..submission("Who leads?", None)
    };
    laptop.says(&["Alex leads.", END]);
    let shown: RemoteTask = laptop.submits(&phone, &first).await.read();
    laptop.ended().await;
    let shown = laptop.on_phone(&phone, &shown.summary.id).await;
    laptop.says(&["420 euros.", END]);
    let task = &shown.summary.id;
    laptop.asks_about_mail(laptop.conversation_of(task)).await;

    let deleted = laptop.submit("Hi").id;
    laptop.stop(&deleted).await;
    let deleted = laptop.conversation_of(&deleted).id;
    laptop.store().delete(&deleted).unwrap();

    let last = laptop.said_in(task).pop().unwrap().id;
    let earlier = shown.messages.last().unwrap().id.clone();
    // Allowed, not allowed, unknown and none.
    let folders = [Some(shared.id), Some(kitchen.id), Some(id()), None];
    for busy in [true, false] {
        let running = busy.then(|| laptop.submit("Something long").id);
        if let Some(running) = &running {
            eventually("it runs", || laptop.state(running) == Status::Running).await;
        }
        let before = laptop.history();
        for folder_id in &folders {
            for after in [&last, &earlier] {
                let mut answers = Vec::new();
                for conversation in [&shown.summary.conversation_id, &deleted] {
                    let next = RemoteSubmit {
                        folder_id: folder_id.clone(),
                        conversation_id: Some(conversation.clone()),
                        after: Some(after.clone()),
                        ..submission("And who else?", None)
                    };
                    let answer = laptop.submits(&phone, &next).await;
                    assert_eq!(answer.error(), ErrorCode::Deleted, "{busy} {folder_id:?}");
                    answers.push((answer.status, answer.body));
                }
                assert_eq!(answers[0], answers[1]);
            }
        }
        assert_eq!(laptop.history(), before);
        if let Some(running) = running {
            laptop.stop(&running).await;
        }
    }
    let before = laptop.history();
    let steps = laptop.seen.lock().unwrap().len();
    // Its own message from before did arrive, so it looks deleted, whether it is
    // sent again, with other words too, or asked about.
    let other = RemoteSubmit {
        text: "Something else".into(),
        ..first.clone()
    };
    let asked = format!("/v1/operations/{}", first.operation_id);
    let hidden = [
        laptop.submits(&phone, &first).await,
        laptop.submits(&phone, &other).await,
        laptop.ask(&phone, "GET", &asked).await,
    ];
    assert_eq!(laptop.history(), before);
    assert_eq!(laptop.seen.lock().unwrap().len(), steps);
    let id = laptop.conversation_of(task).id;
    laptop.store().delete(&id).unwrap();
    let deleted = [
        laptop.submits(&phone, &first).await,
        laptop.submits(&phone, &other).await,
        laptop.ask(&phone, "GET", &asked).await,
    ];
    for (hidden, deleted) in hidden.iter().zip(&deleted) {
        assert_eq!(hidden.error(), ErrorCode::Deleted);
        assert_eq!(
            (hidden.status, &hidden.body),
            (deleted.status, &deleted.body)
        );
    }
}
/// Neither shorter pages, nor whether there are more, nor the place where a page
/// begins say that something is hidden.
#[tokio::test]
async fn a_list_does_not_show_that_tasks_are_left_out() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let first = laptop.submit("first").id;
    laptop.stop(&first).await;
    let like = laptop.store().task(&first).unwrap();
    let c = laptop.conversation_of(&first);
    let add = |name: &str, count: usize, mail: bool| {
        let mut store = laptop.store();
        let c = Conversation {
            id: format!("about-{name}"),
            ..c.clone()
        };
        let ids: Vec<_> = (0..count).map(|n| format!("{name}-{n}")).collect();
        for (n, id) in ids.iter().enumerate() {
            let mut task = Task {
                id: id.clone(),
                idempotency_key: id.clone(),
                conversation_id: c.id.clone(),
                sequence: 0,
                // Later questions there aren't about mail.
                mail: mail && n == 0,
                ..like.clone()
            };
            store.save(&mut task, Some(&c), "test").unwrap();
        }
        ids
    };
    let list = |before: Option<String>| {
        let target = before.map_or("/v1/tasks".into(), |id| format!("/v1/tasks?before={id}"));
        let (laptop, phone) = (&laptop, &phone);
        async move { laptop.ask(phone, "GET", &target).await }
    };
    let ids = |page: &RemoteTasks| -> Vec<_> { page.tasks.iter().map(|t| t.id.clone()).collect() };

    let hidden = add("hidden", PAGE + 10, true);
    let page: RemoteTasks = list(None).await.read();
    assert_eq!((ids(&page), page.more), (vec![first.clone()], false));

    // Among others: whole pages, and the rest of them.
    let mut shown = add("shown", PAGE, false);
    add("later", PAGE + 10, true);
    shown.push(add("last", 1, false).remove(0));
    shown.insert(0, first);
    shown.reverse();
    let page: RemoteTasks = list(None).await.read();
    assert_eq!((ids(&page), page.more), (shown[..PAGE].to_vec(), true));
    let page: RemoteTasks = list(page.tasks.last().map(|t| t.id.clone())).await.read();
    assert_eq!((ids(&page), page.more), (shown[PAGE..].to_vec(), false));

    let unknown = list(Some("task-999".into())).await;
    assert_eq!(unknown.error(), ErrorCode::NotFound);
    for id in [&hidden[0], &hidden[PAGE]] {
        let reply = list(Some(id.clone())).await;
        assert_eq!((reply.status, &reply.body), (404, &unknown.body));
    }
}

#[tokio::test]
async fn a_question_about_mail_takes_the_conversation_from_the_phone_and_the_files_from_the_model()
{
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let desk = laptop.gets_mail().await;
    let (phone, other) = (laptop.phone(), laptop.phone());
    let shared = laptop.shares(&garden, "Garden");
    laptop.allows_folder(&phone, &shared).await;
    let shown = laptop.answers_from_folder(&phone, &shared).await;
    // One that the app opened too.
    laptop.says(&["On Friday.", END]);
    let next = RemoteSubmit {
        folder_id: Some(shared.id.clone()),
        ..submission("When does Alex plant, says plan.md?", Some(&shown))
    };
    let second: RemoteTask = laptop.submits(&phone, &next).await.read();
    laptop.ended().await;
    let tasks = [shown.summary.id, second.summary.id];
    let mut watching = Vec::new();
    for (phone, task) in [(&phone, &tasks[0]), (&other, &tasks[1])] {
        let mut stream = laptop.watch(phone, task).await;
        stream.first().await;
        watching.push(stream);
    }

    // It is gone while the answer is still being written.
    laptop.seen.lock().unwrap().clear();
    laptop.says(&["420 euros"]);
    let asked = laptop.typed(laptop.conversation_of(&tasks[0]), ABOUT_MAIL);
    // Not with the folder, which has to be turned off first.
    let with_folder = Submit {
        grant_id: Some(shared.id.clone()),
        ..asked.clone()
    };
    assert!(laptop.host.submit_about_mail(with_folder).is_err());
    let asked = laptop.host.submit_about_mail(asked).unwrap();
    eventually("it speaks", || {
        laptop.said_in(&asked.id).pop().unwrap().content == "420 euros"
    })
    .await;
    for stream in &mut watching {
        while let Some(update) = stream.next().await {
            let text = text_of(&update);
            assert!(!text.contains("euros") && !text.contains("invoice"));
        }
    }
    for phone in [&phone, &other] {
        for task in tasks.iter().chain([&asked.id]) {
            let task = format!("/v1/tasks/{task}");
            assert_eq!(laptop.ask(phone, "GET", &task).await.status, 404);
        }
        let list: RemoteTasks = laptop.ask(phone, "GET", "/v1/tasks").await.read();
        assert!(list.tasks.is_empty());
    }
    laptop.says(&[END]);
    laptop.ended().await;
    assert_eq!(laptop.state(&asked.id), Status::Completed);
    assert_eq!(desk.google.count("list"), 1);
    {
        let seen = laptop.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let (messages, tools) = &seen[0];
        let text = text_of(messages);
        assert!(tools.is_empty() && text.contains(BODY));
        assert!(text.contains("Alex leads.") && text.contains("Who leads?"));
        for file in [NOTES, "Alex plants on Friday."] {
            assert!(!text.contains(file), "{file}");
        }
        assert!(messages.iter().all(|m| m.tool_calls.is_none()));
    }
    // The laptop still has them.
    assert!(text_of(&laptop.said_in(&asked.id)).contains(NOTES));
}

#[tokio::test]
async fn a_phones_question_never_becomes_one_about_mail() {
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let desk = laptop.gets_mail().await;
    let phone = laptop.phone();
    let shared = laptop.shares(&garden, "Garden");
    laptop.allows_folder(&phone, &shared).await;
    laptop.says(&["Hm"]);
    let task = laptop.asks(&phone, ABOUT_MAIL, &shared).await.summary.id;
    laptop.stop(&task).await;
    let offered = |laptop: &Laptop| laptop.seen.lock().unwrap().pop().unwrap().1;
    assert_eq!(offered(&laptop).len(), 3);
    let first = laptop.store().task(&task).unwrap();
    assert!(!first.mail && first.limited && first.grant_id.is_some());

    // The user retries it on the laptop, with Gmail on. The page may even say
    // that the user wrote it, and send the folder along.
    let mut last = task.clone();
    for grant_id in [None, Some(shared.id.clone())] {
        let mut conversation = laptop.conversation_of(&task);
        conversation.messages.truncate(1);
        conversation.messages[0].phone = None;
        let retry = Submit {
            idempotency_key: id(),
            retry_of: Some(last),
            grant_id,
            settings: defaults(),
            conversation,
        };
        laptop.says(&["Hm"]);
        let retried = laptop.host.submit_about_mail(retry).unwrap();
        laptop.stop(&retried.id).await;
        assert!(retried.limited && !retried.mail && retried.grant_id.is_none());
        assert!(offered(&laptop).is_empty());
        last = retried.id;
    }
    assert_eq!(desk.google.count("list"), 0);

    // It is still an ordinary conversation, where the phone has its folder.
    let shown = laptop.on_phone(&phone, &last).await;
    laptop.seen.lock().unwrap().clear();
    laptop.says(&["call read_file notes.md", END, "Alex leads.", END]);
    let next = RemoteSubmit {
        folder_id: Some(shared.id.clone()),
        ..submission("Who leads?", Some(&shown))
    };
    laptop.submits(&phone, &next).await.read::<RemoteTask>();
    laptop.ended().await;
    assert_eq!(offered(&laptop).len(), 3);
}

#[tokio::test]
async fn an_answer_that_lost_its_folder_and_one_from_mail_both_stay_removed() {
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let _desk = laptop.gets_mail().await;
    let phone = laptop.phone();
    let shared = laptop.shares(&garden, "Garden");
    laptop.allows_folder(&phone, &shared).await;
    laptop.says(&["Alex, maybe", "call read_file notes.md", END, "Alex, yes"]);
    let task = laptop.asks(&phone, "Who leads?", &shared).await.summary.id;
    eventually("the second step speaks", || {
        laptop.said_in(&task).pop().unwrap().content == "Alex, yes"
    })
    .await;
    // What a page that missed all that follows still has.
    let stale = laptop.conversation_of(&task);
    laptop.takes_away(Loses::TheFolder, &phone, &shared).await;
    laptop.ended().await;
    // Its words don't come back with the user's next question.
    laptop.says(&["420 euros, wallaby.", END]);
    let mail = laptop.asks_about_mail(stale.clone()).await;
    let said = text_of(&laptop.said_in(&task));
    assert!(!said.contains("Alex, maybe") && !said.contains("Alex, yes"));
    assert!(said.contains(STOPPED) && said.contains("wallaby"));
    let with_mail = laptop.conversation_of(&task);

    assert!(laptop.host.disconnect_mail().await.unwrap().cleared);
    let after = laptop.conversation_of(&task);
    let said = text_of(&after);
    for gone in ["Alex, maybe", "Alex, yes", "wallaby", "Invoice 88"] {
        assert!(!said.contains(gone), "{gone}");
    }
    assert!(said.contains(STOPPED) && said.contains(MAIL_FORGOTTEN));
    // Nor from a page that is behind both.
    let mut behind = with_mail.clone();
    for (m, old) in behind.messages.iter_mut().zip(&stale.messages) {
        *m = old.clone();
    }
    laptop.says(&["Fine.", END]);
    let next = laptop.typed(behind, "Go on");
    laptop.host.submit(next).unwrap();
    laptop.ended().await;
    let said = text_of(&laptop.said_in(&mail.id));
    for gone in ["Alex, maybe", "Alex, yes", "wallaby", "Invoice 88"] {
        assert!(!said.contains(gone), "{gone}");
    }
    assert!(said.contains(STOPPED) && said.contains(MAIL_FORGOTTEN));

    // A page from before all of it drops the lines that say so. A copy that
    // comes after that and still has the answers doesn't bring them back.
    let mut oldest = stale.clone();
    oldest.messages.truncate(1);
    for copy in [oldest, stale, with_mail] {
        laptop.says(&["Fine.", END]);
        let next = laptop.typed(copy, "Go on");
        let next = laptop.host.submit(next).unwrap();
        laptop.ended().await;
        assert_eq!(laptop.state(&next.id), Status::Completed);
        let said = text_of(&laptop.said_in(&mail.id));
        for gone in ["Alex, maybe", "Alex, yes", "wallaby", "Invoice 88"] {
            assert!(!said.contains(gone), "{gone}");
        }
        assert!(!said.contains(STOPPED) && !said.contains(MAIL_FORGOTTEN));
        assert!(said.contains("Who leads?"));
    }
}
/// The answer wasn't there when mail was cleared, but another page has it.
#[tokio::test]
async fn an_answer_that_a_page_had_dropped_is_cleared_too() {
    let laptop = Laptop::on().await;
    let _desk = laptop.gets_mail().await;
    laptop.says(&["Hello.", END]);
    let first = laptop.submit("Hi").id;
    laptop.ended().await;
    let before = laptop.conversation_of(&first);
    laptop.says(&["420 euros, wallaby.", END]);
    laptop.asks_about_mail(before.clone()).await;
    let with_mail = laptop.conversation_of(&first);
    // It dropped the answer before that too, which didn't come from mail.
    let mut oldest = before;
    oldest.messages.truncate(1);
    for (copy, last) in [(oldest, true), (with_mail, false)] {
        laptop.says(&["Fine.", END]);
        let next = laptop.typed(copy, "Go on");
        laptop.host.submit(next).unwrap();
        laptop.ended().await;
        assert!(!text_of(&laptop.said_in(&first)).contains("wallaby"));
        if last {
            assert!(laptop.host.disconnect_mail().await.unwrap().cleared);
        }
    }
    assert!(text_of(&laptop.said_in(&first)).contains("Hello."));
}
/// A decision that the phone repeats, about a note in a conversation that has
/// used mail since.
#[tokio::test]
async fn an_approval_is_not_there_once_its_conversation_used_mail() {
    let laptop = Laptop::on().await;
    let task = laptop.submit("Hi").id;
    laptop.stop(&task).await;
    let approval = Approval {
        id: "approval".into(),
        task_id: task.clone(),
        tool_call_id: "call".into(),
        device: laptop.host_id(),
        tool: "write_note".into(),
        arguments: serde_json::json!({}),
        target: "note.md".into(),
        expected_version: None,
        binding: String::new(),
        state: "denied".into(),
        created_at: 1,
        decided_at: Some(2),
        decided_by: None,
        without_reading: false,
        read_files: Vec::new(),
        unrequested: false,
        cut_off: false,
    };
    let mut store = laptop.store();
    let mut task = store.task(&task).unwrap();
    store
        .save_with_approval(&mut task, None, "test", None, &approval)
        .unwrap();
    drop(store);
    let request = RemoteDeny {
        operation_id: id(),
        binding: String::new(),
    };
    let deny = |id| laptop.host.deny_remote("phone", id, &request, |_| Ok(()));
    assert_eq!(deny("approval"), Err(ErrorCode::AlreadyDecided));
    task.mail = true;
    laptop.store().save(&mut task, None, "test").unwrap();
    assert_eq!(deny("approval"), Err(ErrorCode::NotFound));
    assert_eq!(deny("unknown"), Err(ErrorCode::NotFound));
}

/// The clearing of mail is due at the same start, or was done just before.
#[tokio::test]
async fn after_a_crash_both_removals_work_in_either_order() {
    for mail_later in [true, false] {
        let (garden, laptop) = (Garden::new(), Laptop::on().await);
        let _desk = laptop.gets_mail().await;
        let phone = laptop.phone();
        let shared = laptop.shares(&garden, "Garden");
        laptop.allows_folder(&phone, &shared).await;
        let id = laptop.answers_from_folder(&phone, &shared).await.summary.id;
        laptop.says(&["420 euros, wallaby.", END]);
        laptop.asks_about_mail(laptop.conversation_of(&id)).await;
        laptop.quietly_takes_folders(&phone).await;

        // As if the phone had asked last, and the app was quit while it
        // answered. No phone can do that. The file could still say so.
        let mut c = laptop.conversation_of(&id);
        let mail = c.messages.iter().position(|m| m.content == ABOUT_MAIL);
        c.messages.rotate_left(mail.unwrap());
        let mut store = laptop.store();
        let mut task = store.task(&id).unwrap();
        task.state = Status::Running;
        task.error = Some("wallaby".into());
        store.save(&mut task, Some(&c), "test").unwrap();
        if mail_later {
            store.forget_mail_later().unwrap();
        } else {
            store.forget_mail().unwrap();
        }
        for _ in 0..2 {
            store.recover().unwrap();
            let after = text_of(&store.conversation(&c.id).unwrap());
            for gone in ["wallaby", "Invoice 88", "Alex leads"] {
                assert!(!after.contains(gone), "{mail_later}: {after}");
            }
            assert!(after.contains(MAIL_FORGOTTEN));
            assert_eq!(after.contains(STOPPED), !mail_later);
            assert!(after.contains("Who leads?") && after.contains(ABOUT_MAIL));
            let task = store.task(&id).unwrap();
            assert!(!task.state.active());
            assert!(!task.error.unwrap().contains("wallaby"));
        }
    }
}

#[tokio::test]
async fn an_error_is_kept_from_the_phone_and_never_repeats_mail() {
    let (garden, laptop) = (Garden::new(), Laptop::on().await);
    let _desk = laptop.gets_mail().await;
    let phone = laptop.phone();
    let shared = laptop.shares(&garden, "Garden");
    laptop.allows_folder(&phone, &shared).await;
    let error = |task: &str| laptop.store().task(task).unwrap().error;
    // Without mail, the laptop has the whole of it and the phone doesn't.
    laptop.says(&["fail http://localhost:1/x said wallaby"]);
    let task = laptop.asks(&phone, "Who leads?", &shared).await.summary.id;
    laptop.ended().await;
    assert!(error(&task).unwrap().contains("wallaby"));
    let shown = laptop.on_phone(&phone, &task).await;
    let told = "The task failed. The details are on your laptop.";
    assert_eq!(shown.summary.error.as_deref(), Some(told));

    // With mail in the conversation, nobody gets it: not for the mail itself,
    // and not for the phone's question again.
    laptop.says(&["fail http://localhost:1/x said wombat"]);
    let conversation = laptop.conversation_of(&task);
    let mail = laptop.asks_about_mail(conversation.clone()).await;
    let fixed = error(&mail.id).unwrap();
    assert!(fixed.contains("because it may repeat your mail"));
    let mut again = laptop.conversation_of(&task);
    again.messages.truncate(1);
    let retry = Submit {
        idempotency_key: id(),
        retry_of: Some(task.clone()),
        grant_id: Some(shared.id.clone()),
        settings: defaults(),
        conversation: again,
    };
    laptop.says(&["fail http://localhost:1/x said wombat"]);
    let retried = laptop.host.submit(retry).unwrap();
    laptop.ended().await;
    assert!(retried.limited);
    assert_eq!(error(&retried.id), Some(fixed));
    let asked = format!("/v1/tasks/{task}");
    assert_eq!(laptop.ask(&phone, "GET", &asked).await.status, 404);

    // Clearing takes the first one too, and the phone still gets nothing.
    assert!(laptop.host.disconnect_mail().await.unwrap().cleared);
    for id in [&task, &mail.id, &retried.id] {
        let error = error(id).unwrap();
        assert!(!error.contains("wallaby") && !error.contains("wombat"));
    }
    let asked = format!("/v1/tasks/{task}");
    assert_eq!(laptop.ask(&phone, "GET", &asked).await.status, 404);

    // An error that comes after the folder was taken away isn't kept either.
    laptop.says(&["Alex leads"]);
    let task = laptop.asks(&phone, "Who leads?", &shared).await.summary.id;
    eventually("it speaks", || {
        laptop.said_in(&task).pop().unwrap().content == "Alex leads"
    })
    .await;
    laptop.quietly_takes_folders(&phone).await;
    laptop.says(&["fail http://localhost:1/x said wombat"]);
    laptop.ended().await;
    assert_eq!(error(&task), None);
    assert!(laptop
        .said_in(&task)
        .pop()
        .unwrap()
        .content
        .starts_with(STOPPED));
}
