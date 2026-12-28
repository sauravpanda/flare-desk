//! A diagnostic report that is safe to share. It is built only from numbers,
//! booleans and words written in this source code or the model catalog. Text
//! from storage (messages, errors, model names, paths, endpoints, IDs) is
//! matched against known values and never copied, so anything unexpected
//! becomes "other" instead of leaking.
use crate::{contract::*, models};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const RECENT_TASKS: usize = 20;
pub const MAX_BYTES: usize = 256 * 1024;

/// The flarellm revision this app is built with, from its own manifest.
fn engine_revision() -> &'static str {
    include_str!("../Cargo.toml")
        .lines()
        .find(|line| line.starts_with("flarellm-native"))
        .and_then(|line| line.split("rev = \"").nth(1)?.split('"').next())
        .unwrap_or("unknown")
}

/// What kind of failure an error message describes. Order matters: the first
/// match wins.
fn error_category(error: &str) -> &'static str {
    const KNOWN: &[(&str, &str)] = &[
        ("Could not reach Flare", "server-unreachable"),
        ("Flare returned HTTP", "server-error"),
        ("Flare: ", "server-error"),
        ("Something other than a Flare server", "server-not-flare"),
        ("The server at this address points", "server-not-flare"),
        ("Runtime generation failed", "server-error"),
        ("Malformed response event", "server-response-invalid"),
        ("Invalid UTF-8 response", "server-response-invalid"),
        ("SSE event exceeds", "server-response-invalid"),
        ("Response connection interrupted", "connection-lost"),
        ("The response ended unexpectedly", "connection-lost"),
        ("Task deadline exceeded", "deadline"),
        ("Output budget exceeded", "output-limit"),
        ("Step budget exhausted", "step-limit"),
        ("Tool budget exhausted", "tool-limit"),
        ("Unknown or unauthorized tool", "tool-rejected"),
        ("That folder", "folder-unavailable"),
        ("Host restarted", "app-restarted"),
        ("Flare Desk left the foreground", "app-backgrounded"),
        (
            "External action outcome is unknown",
            "action-outcome-unknown",
        ),
        ("Imported", "imported-unfinished"),
        ("Choose a model and its tokenizer", "model-not-chosen"),
        ("This model can't run on this device", "model-unsupported"),
        ("This model's weights", "model-unsupported"),
        ("Flare can't open the model file", "model-unreadable"),
        ("Flare can't read this model file", "model-unreadable"),
        ("Flare can't use this tokenizer", "tokenizer-invalid"),
        ("This tokenizer doesn't belong", "tokenizer-invalid"),
        // Three wordings: the first also matches errors stored before the
        // overflow message said what did not fit.
        ("Your message is too long", "context-too-small"),
        ("The last tool result does not fit", "context-too-small"),
        ("The conversation does not fit", "context-too-small"),
        ("Your message contains text", "tokenizer-invalid"),
        ("The on-device model stopped", "engine-crashed"),
        ("On-device generation failed", "engine-error"),
        ("This database requires a newer", "storage-newer"),
        ("Another Flare Desk host owns", "storage-in-use"),
        ("Task storage is", "storage-failed"),
        ("Application data directory", "storage-failed"),
    ];
    KNOWN
        .iter()
        .find(|(start, _)| error.starts_with(start))
        .map_or("other", |(_, category)| category)
}
fn cancellation(value: &str) -> &'static str {
    const KNOWN: [&str; 7] = [
        "none",
        "requested",
        "confirmed",
        "client-disconnected-backend-unconfirmed",
        "unknown-after-restart",
        "unknown-after-crash",
        "imported",
    ];
    known(&KNOWN, value)
}
fn known(values: &[&'static str], value: &str) -> &'static str {
    values
        .iter()
        .find(|v| **v == value)
        .copied()
        .unwrap_or("other")
}
/// The catalog ID of the selected model. Servers and the user's own files can
/// have any name, so those are not reported.
fn model(settings: &Settings) -> &'static str {
    let catalog = models::catalog();
    match catalog
        .iter()
        .find(|m| m.id == settings.model || m.name == settings.model)
    {
        Some(found) => &found.id,
        None if settings.runtime == RuntimeKind::Http => "server model",
        None if settings.model_path.is_none() => "none",
        None => "own file",
    }
}
fn count<T: Into<String>>(values: impl Iterator<Item = T>) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for value in values {
        *counts.entry(value.into()).or_insert(0) += 1;
    }
    counts
}
fn state(status: Status) -> String {
    // A fieldless enum serializes to its own name.
    serde_json::to_value(status)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

/// Where an action with an unknown outcome stands: open, or what the user said.
fn review(task: &Task) -> Option<&'static str> {
    match task.review.map(|r| r.outcome) {
        Some(ReviewOutcome::Saved) => Some("saved"),
        Some(ReviewOutcome::NotSaved) => Some("not-saved"),
        None => task.needs_review.then_some("open"),
    }
}

pub fn report(snapshot: Result<&Snapshot, &str>, installed: Option<&models::ModelsView>) -> Value {
    let mut report = json!({
        "format": "flare-desk-diagnostics",
        "version": 1,
        "app": {
            "version": env!("CARGO_PKG_VERSION"),
            "debugBuild": cfg!(debug_assertions),
            "platform": std::env::consts::OS,
            "architecture": std::env::consts::ARCH,
        },
        "engine": { "name": "flarellm-native", "revision": engine_revision() },
        "storage": {
            "schema": crate::store::SCHEMA,
            "status": snapshot.err().map_or("ok", error_category),
        },
        "models": installed.map(|view| view.models.iter().map(|m| {
            // The ID comes from the catalog built into the app.
            let id = known_model(&m.catalog.id);
            json!({
                "id": id,
                "status": if m.damaged.is_some() { "damaged" }
                    else if m.installed.is_some() { "installed" }
                    else { "not installed" },
            })
        }).collect::<Vec<_>>()),
    });
    if let Ok(s) = snapshot {
        report["selected"] = json!({ "runtime": s.settings.runtime, "model": model(&s.settings) });
        report["counts"] = json!({
            "conversations": s.conversations.len(),
            "foldersShared": s.grants.iter().filter(|g| g.revoked_at.is_none()).count(),
            "tasks": s.tasks.len(),
            "tasksByState": count(s.tasks.iter().map(|t| state(t.state))),
            "uncertainActions": count(s.tasks.iter().filter_map(review)),
            "errorsByCategory": count(s.tasks.iter().filter_map(|t| t.error.as_deref()).map(error_category)),
        });
        let recent = s.tasks.iter().rev().take(RECENT_TASKS);
        report["recentTasks"] = recent
            .map(|t| {
                json!({
                    "state": state(t.state),
                    "error": t.error.as_deref().map(error_category),
                    "cancellation": cancellation(&t.cancellation),
                    "needsReview": t.needs_review,
                    "review": review(t),
                    "runtime": t.settings.runtime,
                    "model": model(&t.settings),
                    "attempt": t.attempt,
                    "usedFolder": t.grant_id.is_some(),
                    "modelSteps": t.model_steps_used,
                    "toolCalls": t.tool_calls_used,
                })
            })
            .collect();
    }
    report
}
fn known_model(id: &str) -> &'static str {
    let catalog = models::catalog();
    catalog
        .iter()
        .find(|m| m.id == id)
        .map_or("other", |m| &m.id)
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod tests;
