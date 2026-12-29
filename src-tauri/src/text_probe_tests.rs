//! Live probe of the text actions: every made-up text of
//! `tests/fixtures/text-actions-v1.json` with every action, through the real
//! host with a real model. It writes the answers for a person to read. Ignored
//! by default. See "Text actions" in docs/quality-gates.md for how to run it.
use super::*;
use crate::runtime::FlareNative;

/// The app's own engine, planned for as if its context had this size.
struct Planned(FlareNative, u32);
impl Runtime for Planned {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            context_tokens: Some(self.1),
            ..self.0.capabilities()
        }
    }
    fn generate(
        &self,
        settings: Settings,
        messages: Vec<Message>,
        tools: Option<ToolContext>,
        tx: mpsc::Sender<GenerationEvent>,
    ) -> RuntimeFuture {
        self.0.generate(settings, messages, tools, tx)
    }
}

#[tokio::test]
#[ignore = "needs a real model"]
async fn live_text_probe() {
    let env = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is needed"));
    let context = env("FLARE_PROBE_CONTEXT").parse().unwrap();
    let database = Database::new();
    let runtime = Planned(FlareNative::new(None), context);
    let host = Host::new(database.open(), Arc::new(runtime)).unwrap();
    let settings = Settings {
        runtime: RuntimeKind::Native,
        model_path: Some(env("FLARE_PROBE_MODEL")),
        tokenizer_path: Some(env("FLARE_PROBE_TOKENIZER")),
        ..defaults()
    };
    let fixture = include_str!("../../tests/fixtures/text-actions-v1.json");
    let fixture: serde_json::Value = serde_json::from_str(fixture).unwrap();
    let mut report = String::new();
    for action in ["summary", "explain", "reply"] {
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
            std::fs::write(env("FLARE_PROBE_REPORT"), &report).unwrap();
        }
    }
}
