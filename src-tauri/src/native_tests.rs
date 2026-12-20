//! In-process adapter tests against flarellm's tiny Qwen3 fixture (a
//! byte-level, 128-token vocabulary; see tests/fixtures/flare-native).
use super::*;
use crate::{contract::id, store::defaults};
use tokio::sync::mpsc;

fn fixture(name: &str) -> String {
    format!(
        "{}/tests/fixtures/flare-native/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}
fn settings() -> Settings {
    Settings {
        runtime: RuntimeKind::Native,
        model_path: Some(fixture("tiny.gguf")),
        tokenizer_path: Some(fixture("tokenizer.json")),
        ..defaults()
    }
}
fn user(content: &str) -> Message {
    Message {
        id: id(),
        role: "user".into(),
        content: content.into(),
        interrupted: false,
        context: None,
    }
}
fn engine() -> FlareNative {
    FlareNative::new(NonZeroUsize::new(2))
}
/// Runs one generation to the end and returns its text.
async fn complete(
    native: &FlareNative,
    settings: Settings,
    messages: Vec<Message>,
) -> Result<String, String> {
    let (tx, mut rx) = mpsc::channel(8);
    let future = native.generate(settings, messages, tx);
    let reader = async {
        let mut text = String::new();
        while let Some(event) = rx.recv().await {
            match event {
                GenerationEvent::Text(chunk) => text.push_str(&chunk),
                GenerationEvent::ToolRequest(_) => panic!("native runtime has no tools"),
            }
        }
        text
    };
    let (result, text) = tokio::join!(future, reader);
    result.map(|()| text)
}

#[tokio::test]
async fn completed_run_streams_text_and_reuses_the_loaded_engine() {
    let native = engine();
    let first = complete(&native, settings(), vec![user("ace")])
        .await
        .unwrap();
    // The fixture greedily repeats one byte-level token until max_tokens
    // (the chat template leaves room for a 128-token reply).
    assert_eq!(first.len(), NATIVE_REPLY_TOKENS[1]);
    let second = complete(&native, settings(), vec![user("ace")])
        .await
        .unwrap();
    assert_eq!(second, first, "reset keeps weights and clears state");
    assert_eq!(native.loads(), 1, "the engine is loaded once and reused");
    // Clones share the engine (Settings checks and the host use one model).
    native
        .clone()
        .prepare(ModelFiles::from_settings(&settings()).unwrap())
        .await
        .unwrap();
    assert_eq!(native.loads(), 1);
}

#[tokio::test]
async fn prepare_reports_the_model_and_warms_the_engine() {
    let native = engine();
    let info = native
        .prepare(ModelFiles::from_settings(&settings()).unwrap())
        .await
        .unwrap();
    assert_eq!(info.name, "tiny");
    assert_eq!(info.context_tokens, 512);
    assert_eq!(info.threads, Some(2));
    assert!(info.bytes > 0);
    complete(&native, settings(), vec![user("ace")])
        .await
        .unwrap();
    assert_eq!(native.loads(), 1);
}

#[tokio::test]
async fn dropping_the_future_cancels_between_tokens_and_frees_the_engine() {
    let native = engine();
    // A one-slot channel keeps the engine at most a token or two ahead.
    let (tx, mut rx) = mpsc::channel(1);
    let mut future = native.generate(settings(), vec![user("ace")], tx);
    tokio::select! {
        _ = &mut future => panic!("generation should still be running"),
        first = rx.recv() => assert!(matches!(first, Some(GenerationEvent::Text(_)))),
    }
    // The host drops the generation future on cancel, interrupt or deadline.
    drop(future);
    let mut extra = 0;
    while rx.recv().await.is_some() {
        extra += 1;
    }
    assert!(
        extra < 4,
        "decoding stopped soon after cancellation ({extra} more chunks)"
    );
    // The engine was reset, not left busy, and is reused.
    let text = complete(&native, settings(), vec![user("ace")])
        .await
        .unwrap();
    assert_eq!(text.len(), NATIVE_REPLY_TOKENS[1]);
    assert_eq!(native.loads(), 1);
}

#[tokio::test]
async fn long_conversations_drop_old_turns_to_fit_the_context() {
    let native = engine();
    let mut history = Vec::new();
    for turn in 0..12 {
        history.push(user(&format!("turn {turn}: {}", "a".repeat(60))));
        history.push(Message {
            role: "assistant".into(),
            ..user(&"e".repeat(60))
        });
    }
    history.push(user("ace"));
    let text = complete(&native, settings(), history).await.unwrap();
    assert!(!text.is_empty());
    // A single message that cannot fit even a short reply is a clear error.
    let error = complete(&native, settings(), vec![user(&"a".repeat(600))])
        .await
        .unwrap_err();
    assert!(error.contains("512-token context"), "{error}");
}

#[tokio::test]
async fn load_and_selection_errors_are_reported_for_people() {
    let native = engine();
    let missing = Settings {
        model_path: None,
        ..settings()
    };
    let error = complete(&native, missing, vec![user("ace")])
        .await
        .unwrap_err();
    assert!(error.contains("Choose a model"), "{error}");

    let gone = Settings {
        model_path: Some(fixture("missing.gguf")),
        ..settings()
    };
    let error = complete(&native, gone, vec![user("ace")])
        .await
        .unwrap_err();
    assert_eq!(
        error,
        "Flare can't open the model file. Choose it again in Settings."
    );

    // A tokenizer.json passed as the model is not a GGUF file.
    let not_gguf = Settings {
        model_path: Some(fixture("tokenizer.json")),
        ..settings()
    };
    let error = complete(&native, not_gguf, vec![user("ace")])
        .await
        .unwrap_err();
    assert!(
        error.starts_with("Flare can't read this model file"),
        "{error}"
    );

    let bad_tokenizer = Settings {
        tokenizer_path: Some(fixture("expected.json")),
        ..settings()
    };
    let error = complete(&native, bad_tokenizer, vec![user("ace")])
        .await
        .unwrap_err();
    assert!(
        error.starts_with("Flare can't use this tokenizer"),
        "{error}"
    );
    // Failed loads leave nothing half-loaded; a good choice still works.
    complete(&native, settings(), vec![user("ace")])
        .await
        .unwrap();
}

#[test]
fn engine_errors_map_to_host_failures_and_reload_only_when_poisoned() {
    let (unsupported, reload) = describe(&EngineError::UnsupportedModel);
    assert!(unsupported.contains("Qwen3") && unsupported.contains("Q8_0"));
    assert!(!reload);
    for poisoned in [EngineError::Panicked, EngineError::Poisoned] {
        let (message, reload) = describe(&poisoned);
        assert!(message.contains("reload"), "{message}");
        assert!(reload, "a panicked engine must be replaced");
    }
    assert!(!describe(&EngineError::Busy).1);
}

#[test]
fn runtime_selection_follows_settings() {
    let runtimes = Runtimes {
        http: FlareHttp,
        native: engine(),
    };
    let native = runtimes.capabilities_for(&settings());
    assert_eq!(native.provider, "flare-native");
    assert_eq!(native.cancellation, "confirmed");
    assert_eq!(native.context_tokens, Some(512));
    let http = runtimes.capabilities_for(&Settings {
        runtime: RuntimeKind::Http,
        ..settings()
    });
    assert_eq!(http.provider, "flare-http");
    // Settings saved before the runtime field existed get the platform default.
    let legacy: Settings = serde_json::from_value(serde_json::json!({
        "endpoint": "http://127.0.0.1:8080", "model": "m", "systemPrompt": "s"
    }))
    .unwrap();
    assert_eq!(legacy.runtime, RuntimeKind::Http);
    assert_eq!(legacy.model_path, None);
    assert_eq!(legacy.appearance, Appearance::System);
    let dark: Settings = serde_json::from_value(serde_json::json!({
        "endpoint": "http://127.0.0.1:8080", "model": "m", "systemPrompt": "s",
        "appearance": "dark"
    }))
    .unwrap();
    assert_eq!(dark.appearance, Appearance::Dark);
    assert_eq!(serde_json::to_value(dark).unwrap()["appearance"], "dark");
}
