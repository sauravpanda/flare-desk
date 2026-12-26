//! Live mail probe: made-up questions about a made-up mailbox, answered by the
//! real host with a real model. Ignored by default and run by
//! `scripts/mail-probe.mjs`, which sets the `FLARE_PROBE_*` variables.
use super::*;
use crate::{gmail::tests::letter, runtime::FlareNative};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use std::time::Instant;

/// The fixture's short form of a message as the API would give it.
fn message(mail: &Value) -> Value {
    let text = |key: &str| mail[key].as_str().unwrap_or_default();
    let mut message = letter(text("id"), text("sender"), text("subject"), text("body"));
    let days = mail["days"].as_u64().unwrap();
    let date = now() - days * 24 * 60 * 60 * 1000;
    message["internalDate"] = json!(date.to_string());
    if !text("thread").is_empty() {
        message["threadId"] = mail["thread"].clone();
    }
    if mail["own"] == true {
        message["labelIds"] = json!(["SENT"]);
    }
    if mail["automatic"] == true {
        let headers = message["payload"]["headers"].as_array_mut().unwrap();
        headers.push(json!({"name": "List-Unsubscribe", "value": "<https://example.com>"}));
    }
    if !text("html").is_empty() {
        message["payload"]["mimeType"] = json!("text/html");
        message["payload"]["body"]["data"] = json!(URL_SAFE_NO_PAD.encode(text("html")));
    }
    message
}

#[tokio::test]
#[ignore = "needs a real model; run by scripts/mail-probe.mjs"]
async fn live_mail_probe() {
    let env = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is needed"));
    let settings = Settings {
        runtime: RuntimeKind::Native,
        model_path: Some(env("FLARE_PROBE_MODEL")),
        tokenizer_path: Some(env("FLARE_PROBE_TOKENIZER")),
        ..defaults()
    };
    let fixture = std::fs::read_to_string(env("FLARE_PROBE_FIXTURE")).unwrap();
    let fixture: Value = serde_json::from_str(&fixture).unwrap();
    let mut mail: Vec<_> = fixture["mail"].as_array().unwrap().iter().collect();
    mail.sort_by_key(|mail| mail["days"].as_u64());
    let native = Arc::new(FlareNative::new(None));
    let room = Room::with(mail.into_iter().map(message).collect(), native).await;
    let mut results = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        let mut conversation: Option<String> = None;
        let mut ended = None;
        let started = Instant::now();
        let earlier = case["earlier"].as_array().unwrap().iter();
        for question in earlier.chain([&case["prompt"]]) {
            let mut input = room.input(conversation.as_deref(), question.as_str().unwrap());
            input.settings = settings.clone();
            let task = room.host.submit_about_mail(input).unwrap();
            // Longer than the 20 seconds of the other tests.
            let task = loop {
                let now = room.host.store.lock().unwrap().task(&task.id).unwrap();
                if !now.state.active() && !room.host.busy() {
                    break now;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            };
            conversation = Some(task.conversation_id.clone());
            ended = Some(task);
        }
        let task = ended.unwrap();
        let messages = room.conversation(&task.conversation_id).messages;
        eprintln!("[probe] {}: {:?}", case["id"], task.state);
        results.push(json!({
            "id": case["id"], "state": task.state, "error": task.error,
            "messages": messages, "elapsedMs": started.elapsed().as_millis() as u64,
        }));
    }
    let report = serde_json::to_vec(&results).unwrap();
    std::fs::write(env("FLARE_PROBE_REPORT"), report).unwrap();
}
