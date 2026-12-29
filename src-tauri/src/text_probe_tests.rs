//! Live probe of the text actions: every made-up text of
//! `tests/fixtures/text-actions-v1.json` with every action, through the real
//! host with a real model. It writes the answers for a person to read. Ignored
//! by default. See "Text actions" in docs/quality-gates.md for how to run it.
use super::*;
use crate::runtime::{ContextRule, FlareNative};

#[tokio::test]
#[ignore = "needs a real model"]
async fn live_text_probe() {
    let env = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is needed"));
    let context = env("FLARE_PROBE_CONTEXT").parse().unwrap();
    let database = Database::new();
    let runtime = FlareNative::new(ContextRule::Always(context), None);
    let host = Host::new(database.open(), Arc::new(runtime)).unwrap();
    let settings = Settings {
        runtime: RuntimeKind::Native,
        model_path: Some(env("FLARE_PROBE_MODEL")),
        tokenizer_path: Some(env("FLARE_PROBE_TOKENIZER")),
        ..defaults()
    };
    let texts = std::env::var("FLARE_PROBE_TEXTS").unwrap_or("text-actions-v1".into());
    let fixture = format!(
        "{}/../tests/fixtures/{texts}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let fixture: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture).unwrap()).unwrap();
    let actions = std::env::var("FLARE_PROBE_ACTIONS").unwrap_or("summary,explain,reply".into());
    let mut report = String::new();
    for action in actions.split(',') {
        for case in fixture["texts"].as_array().unwrap() {
            let mut submit = with_text(case["text"].as_str().unwrap(), Some(action));
            submit.settings = settings.clone();
            submit.conversation.messages[0].context.as_mut().unwrap()["say"] = case["say"].clone();
            let task = host.submit(submit).unwrap();
            // Longer than the few seconds of the other tests.
            let task = loop {
                let task = host.store.lock().unwrap().task(&task.id).unwrap();
                if !task.state.active() && !host.busy() {
                    break task;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            };
            let messages = messages(&host, &task.conversation_id);
            let answer = messages.last().unwrap();
            let parts = answer.parts.as_ref().map_or(1, |parts| parts.of);
            let cut = answer.partly_read.is_some();
            report += &format!(
                "### {action}, {}\n\n{:?}, {parts} part(s){}{}\n\n{}\n\n",
                case["id"].as_str().unwrap(),
                task.state,
                if cut {
                    ", only the first part read"
                } else {
                    ""
                },
                if answer.cut_off {
                    ", reply cut off"
                } else {
                    ""
                },
                task.error.as_ref().unwrap_or(&answer.content)
            );
            // What the page shows beside it.
            let check = answer.text_check.as_ref().unwrap();
            for (note, applies) in [
                ("Word for word from the text", check.exact),
                ("A paragraph for an AI was left out", check.left_out),
                ("Warned about orders to an AI", check.suspicious),
            ] {
                if applies {
                    report += &format!("> {note}\n");
                }
            }
            for fact in &check.facts {
                let lines = fact.lines().filter(|line| !answer.content.contains(line));
                for line in lines {
                    report += &format!("> - {line}\n");
                }
            }
            report += "\n";
            std::fs::write(env("FLARE_PROBE_REPORT"), &report).unwrap();
        }
    }
}

/// Passes everything on to the engine, and keeps what the model was given.
struct Listening(FlareNative, Mutex<Vec<String>>);
impl Runtime for Listening {
    fn capabilities(&self) -> Capabilities {
        self.0.capabilities()
    }
    fn capabilities_for(&self, settings: &Settings) -> Capabilities {
        self.0.capabilities_for(settings)
    }
    fn generate(
        &self,
        settings: Settings,
        messages: Vec<Message>,
        tools: Option<ToolContext>,
        tx: mpsc::Sender<GenerationEvent>,
    ) -> RuntimeFuture {
        let last = messages.last().unwrap().content.clone();
        self.1.lock().unwrap().push(last);
        self.0.generate(settings, messages, tools, tx)
    }
}

/// The longest text there may be, in parts, with a real tokenizer: the engine
/// refuses a part that doesn't fit, so if every part is answered and together
/// they are the text, then nothing was left out.
#[tokio::test]
#[ignore = "needs a real model"]
async fn live_longest_text_is_read_whole() {
    let env = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is needed"));
    let context = env("FLARE_PROBE_CONTEXT").parse().unwrap();
    let database = Database::new();
    let engine = FlareNative::new(ContextRule::Always(context), None);
    let runtime = Arc::new(Listening(engine, Mutex::default()));
    let host = Host::new(database.open(), runtime.clone()).unwrap();
    let mut text = String::new();
    for day in 1.. {
        let next = format!(
            "On day {day}, group {} meets at {}:{:02} in room {}. Please bring {} euros and the form for trip {}.\n\n",
            day % 7 + 1, 8 + day % 9, day * 7 % 60, 100 + day * 3, day * 5 % 40, 2000 + day
        );
        if text.len() + next.len() > 12_000 {
            break;
        }
        text += &next;
    }
    let mut submit = with_text(&text, Some("summary"));
    submit.settings = Settings {
        runtime: RuntimeKind::Native,
        model_path: Some(env("FLARE_PROBE_MODEL")),
        tokenizer_path: Some(env("FLARE_PROBE_TOKENIZER")),
        ..defaults()
    };
    let task = host.submit(submit).unwrap();
    let task = loop {
        let task = host.store.lock().unwrap().task(&task.id).unwrap();
        if !task.state.active() && !host.busy() {
            break task;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(task.error, None);
    let given = runtime.1.lock().unwrap();
    let answer = messages(&host, &task.conversation_id).pop().unwrap();
    assert_eq!(answer.parts.unwrap().of as usize, given.len());
    let read: Vec<&str> = given
        .iter()
        .flat_map(|part| part.split("\"\"\"").nth(1).unwrap().split_whitespace())
        .collect();
    assert_eq!(read, text.split_whitespace().collect::<Vec<_>>());
    println!("{} characters in {} parts", text.len(), given.len());
}
