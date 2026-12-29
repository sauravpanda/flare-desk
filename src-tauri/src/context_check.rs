//! Measures the on-device model on a real iPhone at several context lengths:
//! memory, the wait before the first word, speed, and how long stopping takes. Only
//! debug builds for iOS have it, and only when they are started with
//! `FLARE_DESK_CONTEXT_CHECK` set, as scripts/phone-context.mjs does.
//!
//! All text is made up. The app doesn't open its conversations in such a run.
//! Everything is measured in one start, because a phone that nobody touches
//! locks as soon as the app has ended.
use crate::memory;
use flare_native::{
    ChatMessage, FinishReason, GenerationRequest, Input, LoadOptions, NativeEngine, Role,
};
use serde::Serialize;
use std::{
    ops::ControlFlow,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime},
};

/// Tokens written after each prompt; also what a full prompt leaves room for.
const REPLY: usize = 64;
/// How often each prompt is run, since the first run also reads the weights.
const ROUNDS: usize = 2;
const SAMPLE: Duration = Duration::from_millis(5);
const SHORT: &str = "Write a long story about a lighthouse keeper who finds a map in an old coat.";

/// A made-up email thread of `parts` messages, each a little different.
fn thread(parts: usize) -> String {
    const NAMES: [&str; 5] = ["Ada", "Bruno", "Chidi", "Dana", "Emil"];
    const THINGS: [&str; 7] = [
        "the chairs",
        "the projector",
        "the lunch order",
        "the name badges",
        "the train tickets",
        "the printed plans",
        "the room keys",
    ];
    let mut text =
        String::from("Summarise this thread in one long paragraph, with every name and task.\n");
    for part in 0..parts {
        text.push_str(&format!(
            "\nFrom {}: For the workshop on day {}, please check {} before {} o'clock and tell {} if anything is missing.",
            NAMES[part % 5], part + 1, THINGS[part % 7], 8 + part % 9, NAMES[(part + 2) % 5],
        ));
    }
    text
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    /// The highest footprint, and the least that was left of the app's limit,
    /// during this step.
    pub highest: Option<u64>,
    pub least_left: Option<u64>,
    /// The longest time between two looks at them. More than a moment means
    /// that iOS had suspended the app, and that the step's times are wrong.
    pub longest_gap_ms: u64,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase", tag = "step")]
pub enum Line {
    #[serde(rename_all = "camelCase")]
    Loaded {
        model: String,
        context: usize,
        threads: Option<usize>,
        kv_bytes_per_token: usize,
        load_ms: f64,
        footprint_before: Option<u64>,
        left_before: Option<u64>,
        memory: Memory,
    },
    #[serde(rename_all = "camelCase")]
    Answered {
        prompt: &'static str,
        round: usize,
        prompt_tokens: usize,
        reply_tokens: usize,
        first_text_ms: f64,
        /// Tokens after the first, per second.
        reply_speed: Option<f64>,
        memory: Memory,
    },
    #[serde(rename_all = "camelCase")]
    Stopped {
        during: &'static str,
        /// From the request to stop until the engine is free again.
        slowest_ms: f64,
        tries: usize,
        missed: usize,
        memory: Memory,
    },
}

/// Watches the app's memory while a step runs.
struct Watch {
    done: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<Memory>,
}
impl Watch {
    fn start() -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let thread = std::thread::spawn(move || {
            let mut seen = Memory {
                highest: None,
                least_left: None,
                longest_gap_ms: 0,
            };
            let mut before = SystemTime::now();
            loop {
                let last = stop.load(Ordering::Relaxed);
                seen.highest = seen.highest.max(memory::footprint().map(|(now, _)| now));
                let left = memory::available();
                seen.least_left = seen.least_left.map_or(left, |least| {
                    Some(left.map_or(least, |left| least.min(left)))
                });
                // The wall clock, which goes on while the app is suspended.
                let now = SystemTime::now();
                let gap = now.duration_since(before).unwrap_or_default();
                seen.longest_gap_ms = seen.longest_gap_ms.max(gap.as_millis() as u64);
                before = now;
                if last {
                    return seen;
                }
                std::thread::sleep(SAMPLE);
            }
        });
        Self { done, thread }
    }
    fn finish(self) -> Memory {
        self.done.store(true, Ordering::Relaxed);
        self.thread.join().expect("only looks at memory")
    }
}

fn request(text: String) -> GenerationRequest {
    let message = ChatMessage {
        role: Role::User,
        content: text,
    };
    GenerationRequest::messages(vec![message], REPLY)
}
/// The longest thread that leaves room for the reply.
fn full(engine: &mut NativeEngine) -> Result<GenerationRequest, String> {
    let room = engine.context() - REPLY;
    let mut longest = None;
    for parts in 0.. {
        let next = request(thread(parts));
        let tokens = engine
            .count_tokens(&next.input)
            .map_err(|e| e.to_string())?;
        if tokens > room {
            break;
        }
        longest = Some(next);
    }
    longest.ok_or("this context is too short for the check".into())
}

pub fn run(
    model: &Path,
    tokenizer: &Path,
    options: LoadOptions,
    mut tell: impl FnMut(Line),
) -> Result<(), String> {
    let failed = |e: flare_native::EngineError| e.to_string();
    let footprint_before = memory::footprint().map(|(now, _)| now);
    let left_before = memory::available();
    let (watch, started) = (Watch::start(), Instant::now());
    let mut engine = NativeEngine::load(model, tokenizer, options).map_err(failed)?;
    let name = model.file_stem().unwrap_or_default();
    tell(Line::Loaded {
        model: name.to_string_lossy().into_owned(),
        context: engine.context(),
        threads: options.threads.map(|t| t.get()),
        kv_bytes_per_token: engine.kv_bytes_per_token(),
        load_ms: ms(started),
        footprint_before,
        left_before,
        memory: watch.finish(),
    });
    let never = AtomicBool::new(false);
    let full = full(&mut engine)?;
    let mut wait = 0.0;
    for (prompt, request) in [("short", request(SHORT.into())), ("full", full.clone())] {
        for round in 1..=ROUNDS {
            let watch = Watch::start();
            let done = engine
                .generate(request.clone(), &never, |_| ControlFlow::Continue(()))
                .map_err(failed)?;
            let usage = done.usage;
            let first = usage.first_token_ms.unwrap_or(usage.elapsed_ms);
            wait = first;
            let after = usage.generated_tokens.saturating_sub(1);
            tell(Line::Answered {
                prompt,
                round,
                prompt_tokens: usage.prompt_tokens,
                reply_tokens: usage.generated_tokens,
                first_text_ms: first,
                reply_speed: (after > 0)
                    .then(|| after as f64 * 1000.0 / (usage.elapsed_ms - first)),
                memory: watch.finish(),
            });
        }
    }
    // Spread over the wait for a full prompt, which was just measured: a later
    // part of it takes longer.
    let reading = [0.3, 0.6, 0.9].map(|part| Duration::from_secs_f64(wait * part / 1000.0));
    tell(stop(&mut engine, &full, "reading", &reading)?);
    // Counted from the first text instead.
    let writing = [0, 95].map(Duration::from_millis);
    tell(stop(&mut engine, &full, "writing", &writing)?);
    Ok(())
}

/// Stops the same request at different moments, and gives the slowest stop.
fn stop(
    engine: &mut NativeEngine,
    request: &GenerationRequest,
    during: &'static str,
    moments: &[Duration],
) -> Result<Line, String> {
    let (mut slowest, mut missed) = (0.0f64, 0);
    let input: &Input = &request.input;
    let watch = Watch::start();
    for moment in moments {
        let cancel = Arc::new(AtomicBool::new(false));
        let (begin, begun) = std::sync::mpsc::channel::<()>();
        let (flag, wait) = (cancel.clone(), *moment);
        let stopper = std::thread::spawn(move || {
            begun.recv().ok()?;
            std::thread::sleep(wait);
            let asked = Instant::now();
            flag.store(true, Ordering::SeqCst);
            Some(asked)
        });
        if during == "reading" {
            let _ = begin.send(());
        }
        let request = GenerationRequest {
            input: input.clone(),
            max_tokens: request.max_tokens,
        };
        let done = engine
            .generate(request, &cancel, |_| {
                let _ = begin.send(());
                ControlFlow::Continue(())
            })
            .map_err(|e| e.to_string())?;
        let ended = Instant::now();
        drop(begin);
        let asked = stopper.join().ok().flatten();
        match asked {
            Some(asked) if done.reason == FinishReason::Cancelled => {
                slowest = slowest.max(ended.duration_since(asked).as_secs_f64() * 1000.0);
            }
            _ => missed += 1,
        }
    }
    Ok(Line::Stopped {
        during,
        slowest_ms: slowest,
        tries: moments.len(),
        missed,
        memory: watch.finish(),
    })
}
fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

#[cfg(all(target_os = "ios", debug_assertions))]
pub mod commands {
    use super::*;
    use objc2::{class, msg_send, runtime::AnyObject};
    use std::path::PathBuf;

    /// Starts the check if the app was started for it, and says whether it was.
    /// The app ends itself afterwards.
    pub fn start(app: &tauri::App, models: Result<PathBuf, String>) -> bool {
        let Ok(contexts) = std::env::var("FLARE_DESK_CONTEXT_CHECK") else {
            return false;
        };
        let ids = std::env::var("FLARE_DESK_CONTEXT_CHECK_MODELS").unwrap_or_default();
        let app = app.handle().clone();
        std::thread::spawn(move || {
            // Let the page finish loading, as it has when someone sends a message.
            std::thread::sleep(Duration::from_secs(3));
            // Locking would suspend the app. iOS ignores this while an app is
            // still starting.
            let _ = app.run_on_main_thread(|| {
                // SAFETY: on the main thread, where the shared application
                // exists. Both properties are a BOOL.
                unsafe {
                    let shared: *mut AnyObject =
                        msg_send![class!(UIApplication), sharedApplication];
                    let () = msg_send![shared, setIdleTimerDisabled: true];
                    let device: *mut AnyObject = msg_send![class!(UIDevice), currentDevice];
                    let () = msg_send![device, setBatteryMonitoringEnabled: true];
                }
            });
            std::thread::sleep(Duration::from_millis(500));
            match check(&contexts, &ids, models) {
                Ok(()) => tell(&serde_json::json!({"step": "done"})),
                Err(error) => tell(&serde_json::json!({"step": "failed", "error": error})),
            }
            std::process::exit(0);
        });
        true
    }
    fn check(contexts: &str, ids: &str, models: Result<PathBuf, String>) -> Result<(), String> {
        let contexts: Result<Vec<usize>, _> = contexts.split(',').map(str::parse).collect();
        let contexts = contexts.map_err(|_| "the context lengths must be numbers")?;
        let models = models?;
        let wanted = crate::models::catalog().iter().filter(|m| match ids {
            "" => m.recommended,
            ids => ids.split(',').any(|id| id == m.id),
        });
        for entry in wanted {
            // A model that isn't downloaded can be copied into the temporary
            // folder for the check, where the app itself never looks.
            let dirs = [models.clone(), std::env::temp_dir().join("context-check")];
            let dirs = dirs.map(|dir| dir.join(&entry.id));
            let dir = dirs
                .iter()
                .find(|dir| dir.join(&entry.model.file).is_file())
                .ok_or(format!("{} isn't on the phone", entry.id))?;
            let files = (dir.join(&entry.model.file), dir.join(&entry.tokenizer.file));
            for context in &contexts {
                let options = LoadOptions {
                    context: *context,
                    threads: crate::runtime::FlareNative::platform_threads(),
                };
                tell(&phone());
                run(&files.0, &files.1, options, |line| tell(&line))?;
            }
        }
        tell(&phone());
        Ok(())
    }
    fn tell(line: &impl Serialize) {
        use std::io::Write;
        // A line at a time, so that a run which iOS ends still shows how far it
        // got. Nothing the app prints reaches the computer reliably.
        let run = std::env::var("FLARE_DESK_CONTEXT_CHECK_RUN").unwrap_or_default();
        let run: String = run.chars().filter(char::is_ascii_alphanumeric).collect();
        let path = std::env::temp_dir().join(format!("context-check-{run}.txt"));
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path);
        if let Ok(mut file) = file {
            let line = serde_json::to_string(line).unwrap_or_default();
            let _ = writeln!(file, "{line}");
        }
    }
    /// What can make two runs differ: heat, power, and the phone itself.
    fn phone() -> serde_json::Value {
        // SAFETY: properties without side effects, with the types of the SDK's
        // headers. The battery's state can be read from any thread.
        unsafe {
            let process: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
            let heat: isize = msg_send![process, thermalState];
            let low_power: bool = msg_send![process, isLowPowerModeEnabled];
            let memory: u64 = msg_send![process, physicalMemory];
            let device: *mut AnyObject = msg_send![class!(UIDevice), currentDevice];
            let battery: isize = msg_send![device, batteryState];
            let heat = ["nominal", "fair", "serious", "critical"].get(heat as usize);
            let battery = ["unknown", "unplugged", "charging", "full"].get(battery as usize);
            serde_json::json!({
                "step": "phone",
                "heat": heat,
                "battery": battery,
                "lowPower": low_power,
                "physicalMemory": memory,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/flare-native")
            .join(name)
    }

    #[test]
    fn the_check_fills_the_context_and_stops_in_time() {
        let mut lines = Vec::new();
        let options = LoadOptions {
            context: 1024,
            threads: std::num::NonZeroUsize::new(2),
        };
        run(
            &fixture("tiny.gguf"),
            &fixture("tokenizer.json"),
            options,
            |line| lines.push(line),
        )
        .unwrap();
        assert_eq!(lines.len(), 1 + 2 * ROUNDS + 2);
        let prompts: Vec<_> = lines
            .iter()
            .filter_map(|line| match line {
                Line::Answered {
                    prompt,
                    prompt_tokens,
                    ..
                } => Some((*prompt, *prompt_tokens)),
                _ => None,
            })
            .collect();
        assert_eq!(prompts[0].0, "short");
        assert!(prompts[0].1 < 200, "{prompts:?}");
        let (name, tokens) = prompts[2];
        assert_eq!(name, "full");
        // The fixture has a token for each byte, so one message is about 150.
        assert!((700..=1024 - REPLY).contains(&tokens), "{tokens}");
        let json = serde_json::to_value(&lines[0]).unwrap();
        assert_eq!(json["step"], "loaded");
        assert_eq!(json["context"], 1024);
    }

    #[test]
    fn a_context_that_is_too_short_is_said_so() {
        let options = LoadOptions::with_context(100);
        let error = run(
            &fixture("tiny.gguf"),
            &fixture("tokenizer.json"),
            options,
            |_| (),
        );
        assert!(error.unwrap_err().contains("too short"));
    }

    /// The same steps with a real model on this computer:
    /// FLARE_MODEL=…/model.gguf FLARE_TOKENIZER=…/tokenizer.json FLARE_CONTEXT=2048
    /// cargo test --lib measure_on_this_computer -- --ignored --nocapture
    #[test]
    #[ignore = "needs a real model"]
    fn measure_on_this_computer() {
        let given = |name: &str| std::env::var(name).expect(name);
        let options = LoadOptions {
            context: given("FLARE_CONTEXT").parse().unwrap(),
            threads: std::num::NonZeroUsize::new(4),
        };
        let (model, tokenizer) = (given("FLARE_MODEL"), given("FLARE_TOKENIZER"));
        run(Path::new(&model), Path::new(&tokenizer), options, |line| {
            println!("{}", serde_json::to_string(&line).unwrap());
        })
        .unwrap();
    }
}
