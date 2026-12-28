//! Reading mail through Google's MCP server for Gmail: searching, and fetching
//! a few messages. The app calls three tools that are fixed here, and none of
//! them can change anything. It never asks the server which tools it has, and
//! nothing that the server says about them is read. The design is in
//! docs/gmail.md.
use crate::{
    gmail::Gmail,
    gmail_auth::{read, reason, refused, Problem},
    mail_text::{is_id, mail, Mail},
};
use futures_util::{stream, StreamExt, TryStreamExt};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use tokio::task::spawn_blocking;

/// Conversations looked at in one search, and emails in a list.
pub const MAX_RESULTS: usize = 10;
/// Messages read in full for one question.
pub const MAX_READ: usize = 3;
/// Messages that a search shows of one conversation, as Google documents it.
const MAX_SHOWN: usize = 5;
/// Of one conversation, the last ones.
const MAX_THREAD: usize = 100;
/// A page can be empty although there are more.
const MAX_PAGES: usize = 3;
const MAX_PAGE_TOKEN: usize = 2048;
const MAX_ANSWER: usize = 5 * 1024 * 1024;
const MAX_QUERY: usize = 500;
const TRIES: u32 = 3;
/// Google may refuse more requests at the same time.
const AT_ONCE: usize = 4;
/// The version of the protocol. This one needs no session.
const VERSION: &str = "2026-07-28";

/// All that this app can ask the server to do.
#[derive(Clone, Copy)]
enum Tool {
    Search,
    Thread,
    Message,
}
impl Tool {
    fn name(self) -> &'static str {
        match self {
            Self::Search => "search_threads",
            Self::Thread => "get_thread",
            Self::Message => "get_message",
        }
    }
}
/// What a search shows of each conversation.
#[derive(Clone, Copy, PartialEq)]
pub enum View {
    /// Up to five of its emails.
    Some,
    /// Only the last one.
    Last,
}
/// Which email it is, and in which conversation.
pub type Place = (String, String);

/// What a request for several messages gave.
#[derive(Default)]
pub struct Fetched {
    pub mail: Vec<Mail>,
    /// How many of them are gone or couldn't be read.
    pub missing: usize,
    /// Conversations that fit, but that Google says it kept back. There may be
    /// more of them.
    pub withheld: u64,
    /// There are more results than these.
    pub more: bool,
    /// Not all emails of the conversations are here.
    pub partly: bool,
}
/// The last emails of a conversation, oldest first.
pub struct Thread {
    pub mail: Vec<Mail>,
    /// How many it has in all.
    pub count: usize,
}
impl Gmail {
    /// The emails of the newest conversations that a Gmail search finds, with
    /// Gmail's short preview. The newest come first.
    pub async fn search(self: &Arc<Self>, query: &str, view: View) -> Result<Fetched, String> {
        if query.trim().is_empty() || query.len() > MAX_QUERY {
            return Err("That search can’t be used.".into());
        }
        let mut asked = json!({
            "query": query,
            "pageSize": MAX_RESULTS,
            "view": match view {
                View::Some => "THREAD_VIEW_MINIMAL",
                View::Last => "THREAD_VIEW_SUMMARY",
            },
        });
        let mut all = Fetched::default();
        for _ in 0..MAX_PAGES {
            let page = self.get(Tool::Search, &asked).await?;
            let next = page["nextPageToken"].as_str();
            let next = next.filter(|t| !t.is_empty() && t.len() <= MAX_PAGE_TOKEN);
            let next = next.map(String::from);
            let found = spawn_blocking(move || results(&page, view)).await;
            let found = found
                .ok()
                .flatten()
                .ok_or_else(|| Problem::Unexpected.to_string())?;
            all = Fetched {
                withheld: all.withheld.saturating_add(found.withheld),
                more: next.is_some(),
                ..found
            };
            match next {
                Some(next) if all.mail.is_empty() && all.missing == 0 => {
                    asked["pageToken"] = next.into();
                }
                _ => break,
            }
        }
        Ok(all)
    }
    /// Messages with their text, in the order asked for. At most `MAX_READ`.
    pub async fn read(self: &Arc<Self>, places: &[Place]) -> Result<Fetched, String> {
        self.fetch(&places[..places.len().min(MAX_READ)], true)
            .await
    }
    /// The same messages with sender, subject and preview only.
    pub async fn headers(self: &Arc<Self>, places: &[Place]) -> Result<Fetched, String> {
        self.fetch(&places[..places.len().min(MAX_RESULTS)], false)
            .await
    }
    /// A conversation, with only the preview of each email.
    pub async fn thread(self: &Arc<Self>, id: &str) -> Result<Thread, String> {
        let unexpected = || Problem::Unexpected.to_string();
        if !is_id(id) {
            return Err(unexpected());
        }
        let asked = json!({"threadId": id, "messageFormat": "MINIMAL"});
        let thread = self.get(Tool::Thread, &asked).await?;
        if thread["id"] != id {
            return Err(unexpected());
        }
        let id = id.to_string();
        let read = spawn_blocking(move || {
            let messages = thread["messages"].as_array()?;
            let first = messages.len().saturating_sub(MAX_THREAD);
            let mail = messages[first..].iter();
            let said = number(&thread["messageCount"]).unwrap_or(0);
            Some(Thread {
                mail: mail.filter_map(|m| mail_in(m, &id)).collect(),
                count: messages.len().max(said.min(100_000) as usize),
            })
        });
        read.await.ok().flatten().ok_or_else(unexpected)
    }
    async fn fetch(self: &Arc<Self>, places: &[Place], full: bool) -> Result<Fetched, String> {
        let each = places.to_vec().into_iter().map(|(id, thread)| async move {
            if !is_id(&id) || !is_id(&thread) {
                return Ok(None);
            }
            let format = if full { "FULL_CONTENT" } else { "MINIMAL" };
            let asked = json!({"messageId": id, "messageFormat": format});
            match self.request(Tool::Message, &asked).await {
                // Whoever wrote it can make this slow. Stop doesn't wait for it.
                Ok(message) => {
                    let mail = spawn_blocking(move || mail(&message, &thread, full)).await;
                    Ok(mail.ok().flatten().filter(|mail| mail.id == id))
                }
                // Deleted since the search, far too large, or made to be
                // unreadable: go on without it.
                Err(Failed::Gone | Failed::TooLarge | Failed::Unreadable) => Ok(None),
                Err(Failed::Because(problem)) => Err(problem.to_string()),
                Err(Failed::Said(error)) => Err(error),
            }
        });
        let found: Vec<Option<Mail>> = stream::iter(each).buffered(AT_ONCE).try_collect().await?;
        let missing = found.iter().filter(|mail| mail.is_none()).count();
        Ok(Fetched {
            mail: found.into_iter().flatten().collect(),
            missing,
            ..Fetched::default()
        })
    }
    async fn get(self: &Arc<Self>, tool: Tool, asked: &Value) -> Result<Value, String> {
        self.request(tool, asked)
            .await
            .map_err(|failed| match failed {
                Failed::Gone => "That email isn’t in Gmail any more.".into(),
                Failed::TooLarge => "Gmail’s answer is too large to read.".into(),
                Failed::Unreadable => Problem::Unexpected.to_string(),
                Failed::Because(problem) => problem.to_string(),
                Failed::Said(error) => error,
            })
    }
    /// Calls a tool and returns what it gave, which is always an object.
    async fn request(self: &Arc<Self>, tool: Tool, asked: &Value) -> Result<Value, Failed> {
        let call = json!({
            "jsonrpc": "2.0",
            "id": CALL,
            "method": "tools/call",
            "params": {
                "name": tool.name(),
                "arguments": asked,
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": VERSION,
                    "io.modelcontextprotocol/clientInfo": {
                        "name": "flare-desk",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    // It has no form with which a server could ask the user.
                    "io.modelcontextprotocol/clientCapabilities": {},
                },
            },
        });
        let mut renewed = false;
        let mut tries = 0;
        loop {
            let access = self.access().await.map_err(Failed::Said)?;
            let sent = self
                .google
                .http
                .post(&self.google.mail)
                .bearer_auth(access.expose())
                .header(ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", VERSION)
                .header("mcp-method", "tools/call")
                .header("mcp-name", tool.name())
                .json(&call)
                .send()
                .await;
            let response = sent.map_err(|_| Failed::Because(Problem::Offline))?;
            let status = response.status();
            let kind = response.headers().get(CONTENT_TYPE);
            let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or("");
            let events = kind
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("text/event-stream");
            let body = match read(response, MAX_ANSWER).await {
                Err(Problem::TooLarge) => return Err(Failed::TooLarge),
                body => body.map_err(Failed::Because)?,
            };
            let answer = if events {
                from_events(&body)
            } else {
                serde_json::from_slice(&body).ok()
            };
            let given = if status.is_success() {
                output(answer.ok_or(Failed::Unreadable)?)
            } else {
                Err(Failed::Because(refused(
                    status,
                    &answer.unwrap_or_default(),
                )))
            };
            match given {
                // The token may have been ended early. A new one shows whether
                // the sign-in still works.
                Err(Failed::Because(Problem::Expired)) if !renewed => {
                    renewed = true;
                    self.forget_access(&access);
                }
                Err(Failed::Because(Problem::Expired)) => {
                    self.expire(&access);
                    return Err(Failed::Because(Problem::NotAccepted));
                }
                Err(Failed::Because(Problem::Busy)) if tries + 1 < TRIES => {
                    tokio::time::sleep(self.pause * 2u32.pow(tries)).await;
                    tries += 1;
                }
                given => return given,
            }
        }
    }
}
/// How long to wait after the first refusal. It doubles each time.
pub const PAUSE: Duration = Duration::from_secs(1);
/// Each request has one call, so the number is always the same.
const CALL: u64 = 1;
enum Failed {
    Gone,
    TooLarge,
    /// Not in the form that Google documents, or nested too deep. Also if the
    /// tool failed and didn't say why in a way that is known here.
    Unreadable,
    Because(Problem),
    /// In words for the user.
    Said(String),
}
/// The answer to the call among the events that the server sent.
fn from_events(body: &[u8]) -> Option<Value> {
    let body = std::str::from_utf8(body).ok()?;
    let mut data = String::new();
    // An empty line ends an event. The last one may lack it.
    for line in body.lines().chain([""]) {
        if let Some(more) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(more.strip_prefix(' ').unwrap_or(more));
        } else if line.is_empty() && !data.is_empty() {
            let event: Option<Value> = serde_json::from_str(&data).ok();
            data.clear();
            // Others tell how far the server is.
            if let Some(answer) = event.filter(|event| event["id"] == CALL) {
                return Some(answer);
            }
        }
    }
    None
}
/// What the tool gave, out of the protocol's answer.
fn output(mut answer: Value) -> Result<Value, Failed> {
    let because = |error: &Value| match error["status"].as_str() {
        Some("NOT_FOUND") => Some(Failed::Gone),
        _ => reason(error).map(Failed::Because),
    };
    if answer["error"].is_object() {
        let known = because(&answer["error"]).or_else(|| because(&answer["error"]["data"]));
        let usual = || Failed::Because(refused(reqwest::StatusCode::OK, &answer));
        return Err(known.unwrap_or_else(usual));
    }
    if answer["id"] != CALL {
        return Err(Failed::Unreadable);
    }
    let result = &mut answer["result"];
    match result["resultType"].as_str() {
        Some("complete") => {}
        // Older versions of the protocol don't say it.
        None if result["resultType"].is_null() => {}
        Some("input_required") => return Err(Failed::Because(Problem::Confirm)),
        _ => return Err(Failed::Unreadable),
    }
    if result["isError"] == true {
        let known = because(&result["_meta"]["google.com/error"]);
        return Err(known.unwrap_or_else(|| {
            // Google doesn't always add the code. This is its documented text.
            let said = result["content"][0]["text"].as_str().unwrap_or("");
            if said.contains("administrator has blocked") {
                Failed::Because(Problem::Administrator)
            } else {
                Failed::Unreadable
            }
        }));
    }
    let given = match result["structuredContent"].take() {
        Value::Null => {
            let text = result["content"][0]["text"].as_str();
            text.and_then(|text| serde_json::from_str(text).ok())
        }
        given => Some(given),
    };
    given.filter(Value::is_object).ok_or(Failed::Unreadable)
}
/// A page of a search. `None` if it isn't one.
fn results(page: &Value, view: View) -> Option<Fetched> {
    let mut found = Fetched::default();
    let none = Vec::new();
    // Left out if there are none.
    let threads = match &page["threads"] {
        Value::Null => &none,
        threads => threads.as_array()?,
    };
    found.partly = threads.len() > MAX_RESULTS;
    for thread in threads.iter().take(MAX_RESULTS) {
        let id = thread["id"].as_str().filter(|id| is_id(id));
        let messages = thread["messages"].as_array().unwrap_or(&none);
        let shown = if view == View::Last { 1 } else { MAX_SHOWN };
        let mails = messages.iter().rev().take(shown);
        let mails: Vec<Mail> = id
            .map(|id| mails.filter_map(|m| mail_in(m, id)).collect())
            .unwrap_or_default();
        if mails.is_empty() {
            found.missing += 1;
        }
        let count = number(&thread["messageCount"]).unwrap_or(0);
        found.partly |= view == View::Some && count > mails.len() as u64;
        found.mail.extend(mails);
    }
    let kept_back = &page["omittedContent"]["omittedReasonCounts"];
    let kept_back = kept_back.as_array().into_iter().flatten();
    found.withheld = kept_back
        // That something was left out counts, even if the number is odd.
        .map(|reason| number(&reason["omittedCount"]).unwrap_or(1))
        .fold(0, u64::saturating_add);
    if found.withheld == 0 && page["omittedContent"].is_object() {
        found.withheld = 1;
    }
    Some(found)
}
fn mail_in(message: &Value, thread: &str) -> Option<Mail> {
    mail(message, thread, false)
}
/// Google writes large numbers as text.
fn number(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

#[cfg(test)]
#[path = "gmail_api_tests.rs"]
mod tests;
