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
use reqwest::{
    header::{ACCEPT, CONTENT_TYPE},
    Response,
};
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tokio::{
    task::spawn_blocking,
    time::{timeout_at, Instant},
};

/// Conversations looked at in one search, and emails in a list.
pub const MAX_RESULTS: usize = 10;
/// Messages read in full for one question.
pub const MAX_READ: usize = 3;
/// Messages that a search shows of one conversation, as Google documents it.
const MAX_SHOWN: usize = 5;
/// Of one conversation, the last ones.
const MAX_THREAD: usize = 100;
/// A page can hold little that is wanted although there are more.
const MAX_PAGES: usize = 3;
/// How long after its start a search that found something still goes on. A
/// question has 30 seconds in all, and the emails are yet to be read.
const MORE_TIME: Duration = Duration::from_secs(8);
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
/// What a search is for.
pub trait Wanted: Sync {
    fn fits(&self, mail: &Mail) -> bool;
    /// Takes out what isn't to be used, once long conversations are complete.
    fn keep(&self, found: &mut Vec<Mail>) {
        found.retain(|mail| self.fits(mail));
    }
}
impl<F: Fn(&Mail) -> bool + Sync> Wanted for F {
    fn fits(&self, mail: &Mail) -> bool {
        self(mail)
    }
}
/// Which email it is, and in which conversation.
pub type Place = (String, String);

/// What a request for several messages gave.
#[derive(Default)]
pub struct Fetched {
    pub mail: Vec<Mail>,
    /// How many of them are gone or couldn't be read. A search counts
    /// conversations.
    pub missing: usize,
    /// Conversations that fit, but that Google says it kept back. There may be
    /// more of them.
    pub withheld: u64,
    /// There are more results than these.
    pub more: bool,
    /// The conversations of which not all emails are here.
    pub partly: Vec<String>,
}
/// The IDs that earlier pages of a search had.
#[derive(Default)]
struct Seen {
    threads: HashSet<String>,
    mail: HashSet<String>,
}
/// The last emails of a conversation, oldest first.
pub struct Thread {
    pub mail: Vec<Mail>,
    /// How many it has in all.
    pub count: usize,
    /// Emails of it that Google says it kept back, at least.
    pub withheld: u64,
}
impl Gmail {
    /// The emails of the newest conversations that a Gmail search finds, with
    /// Gmail's short preview. The newest come first. Goes on to the next page
    /// until `MAX_RESULTS` emails fit.
    pub async fn search(
        self: &Arc<Self>,
        query: &str,
        view: View,
        wanted: &impl Wanted,
    ) -> Result<Fetched, String> {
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
        let until = Instant::now() + MORE_TIME;
        let mut all = Fetched::default();
        // Conversations to complete, for all pages together.
        let mut left = MAX_RESULTS;
        let (mut seen, mut unseen) = (Seen::default(), false);
        for _ in 0..MAX_PAGES {
            let page = self.page(&asked, view, wanted, &mut seen, &mut left);
            let (found, next) = if all.mail.is_empty() {
                page.await?
            } else {
                // What was found is of use without the rest, too. `more` says
                // already that there is one.
                match timeout_at(until, page).await {
                    Ok(Ok(page)) => page,
                    _ => break,
                }
            };
            all.missing += found.missing;
            all.withheld = all.withheld.saturating_add(found.withheld);
            all.partly.extend(found.partly);
            let known: HashSet<_> = all.mail.iter().map(|mail| mail.id.clone()).collect();
            let new = found.mail.into_iter();
            all.mail
                .extend(new.filter(|mail| !known.contains(&mail.id)));
            // One that can't be used still says that there are more.
            let more = !next.is_null() && next != "";
            // More on one page than was asked for, or than may be completed.
            unseen |= found.more;
            all.more = more || unseen;
            let usable = next.as_str().is_some_and(|t| t.len() <= MAX_PAGE_TOKEN);
            let fit = all.mail.iter().filter(|mail| wanted.fits(mail)).count();
            if !more || !usable || fit >= MAX_RESULTS {
                break;
            }
            asked["pageToken"] = next;
        }
        Ok(all)
    }
    /// What is wanted of one page, and the token for the next one.
    async fn page(
        self: &Arc<Self>,
        asked: &Value,
        view: View,
        wanted: &impl Wanted,
        seen: &mut Seen,
        left: &mut usize,
    ) -> Result<(Fetched, Value), String> {
        let page = self.get(Tool::Search, asked).await?;
        let next = page["nextPageToken"].clone();
        let mut before = std::mem::take(seen);
        let read = spawn_blocking(move || (results(&page, view, &mut before), before));
        let unexpected = || Problem::Unexpected.to_string();
        let (found, now) = read.await.map_err(|_| unexpected())?;
        *seen = now;
        let mut found = found.ok_or_else(unexpected)?;
        let failed = self.complete(&mut found, wanted, left).await?;
        wanted.keep(&mut found.mail);
        let used = |id: &String| found.mail.iter().any(|mail| mail.thread == *id);
        found.missing += failed.iter().filter(|id| !used(id)).count();
        Ok((found, next))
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
    /// A search shows only a few emails of a long conversation. This fetches the
    /// previews of the others, wherever none of those shown fits, for `left`
    /// conversations at most. Returns those that couldn't be read.
    async fn complete(
        self: &Arc<Self>,
        found: &mut Fetched,
        wanted: &impl Wanted,
        left: &mut usize,
    ) -> Result<Vec<String>, String> {
        let fits = |id: &str| {
            let mut mails = found.mail.iter().filter(|mail| mail.thread == id);
            mails.any(|mail| wanted.fits(mail))
        };
        let unfit = found.partly.iter().filter(|id| !fits(id));
        let mut unfit: Vec<_> = unfit.cloned().collect();
        // Those beyond the limit stay unseen.
        found.more |= unfit.len() > *left;
        unfit.truncate(*left);
        *left -= unfit.len();
        let each = unfit.into_iter().map(|id| async move {
            match self.whole(&id).await {
                Ok(thread) => Ok((id, Some(thread))),
                Err(Failed::Gone | Failed::TooLarge | Failed::Unreadable) => Ok((id, None)),
                Err(failed) => Err(failed.to_string()),
            }
        });
        let read: Vec<_> = stream::iter(each).buffered(AT_ONCE).try_collect().await?;
        let mut failed = Vec::new();
        for (id, thread) in read {
            let Some(mut thread) = thread else {
                failed.push(id);
                continue;
            };
            let at = found.mail.iter().position(|mail| mail.thread == id);
            found.mail.retain(|mail| mail.thread != id);
            if thread.mail.len() == thread.count && thread.withheld == 0 {
                found.partly.retain(|partly| *partly != id);
            }
            let known: HashSet<_> = found.mail.iter().map(|mail| mail.id.clone()).collect();
            thread.mail.retain(|mail| !known.contains(&mail.id));
            let at = at.unwrap_or(found.mail.len());
            found.mail.splice(at..at, thread.mail.into_iter().rev());
        }
        Ok(failed)
    }
    /// A conversation, with only the preview of each email.
    pub async fn thread(self: &Arc<Self>, id: &str) -> Result<Thread, String> {
        self.whole(id).await.map_err(|failed| failed.to_string())
    }
    async fn whole(self: &Arc<Self>, id: &str) -> Result<Thread, Failed> {
        if !is_id(id) {
            return Err(Failed::Unreadable);
        }
        let asked = json!({"threadId": id, "messageFormat": "MINIMAL"});
        let thread = self.request(Tool::Thread, &asked).await?;
        if thread["id"] != id {
            return Err(Failed::Unreadable);
        }
        let id = id.to_string();
        let read = spawn_blocking(move || {
            let messages = unique(thread["messages"].as_array()?, &mut HashSet::new());
            let first = messages.len().saturating_sub(MAX_THREAD);
            let mail = messages[first..].iter();
            let said = number(&thread["messageCount"]).unwrap_or(0);
            Some(Thread {
                mail: mail.filter_map(|m| mail_in(m, &id)).collect(),
                count: messages.len().max(said.min(100_000) as usize),
                withheld: kept_back(&thread),
            })
        });
        read.await.ok().flatten().ok_or(Failed::Unreadable)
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
                Err(failed) => Err(failed.to_string()),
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
            .map_err(|failed| failed.to_string())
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
            let answer = if events {
                from_events(response, MAX_ANSWER).await
            } else {
                let body = read(response, MAX_ANSWER).await;
                body.map(|body| serde_json::from_slice(&body).ok())
            };
            let answer = answer.map_err(|problem| match problem {
                Problem::TooLarge => Failed::TooLarge,
                problem => Failed::Because(problem),
            })?;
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
impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Gone => f.write_str("That email isn’t in Gmail any more."),
            Self::TooLarge => f.write_str("Gmail’s answer is too large to read."),
            Self::Unreadable => Problem::Unexpected.fmt(f),
            Self::Because(problem) => problem.fmt(f),
            Self::Said(error) => f.write_str(error),
        }
    }
}
/// The answer to the call among the events that the server sends. The server
/// may keep the connection open after it, so nothing more is read then.
async fn from_events(mut response: Response, limit: usize) -> Result<Option<Value>, Problem> {
    let (mut events, mut size) = (Events::default(), 0);
    while let Some(part) = response.chunk().await.map_err(|_| Problem::Offline)? {
        size += part.len();
        if size > limit {
            return Err(Problem::TooLarge);
        }
        if let Some(answer) = events.next(&part) {
            return Ok(Some(answer));
        }
    }
    // An empty line ends an event. The last one may lack it.
    Ok(events.next(b"\n\n"))
}
#[derive(Default)]
struct Events {
    line: Vec<u8>,
    data: Vec<u8>,
}
impl Events {
    fn next(&mut self, part: &[u8]) -> Option<Value> {
        for piece in part.split_inclusive(|&byte| byte == b'\n') {
            self.line.extend_from_slice(piece);
            if !piece.ends_with(b"\n") {
                break;
            }
            let line = std::mem::take(&mut self.line);
            let line = line.strip_suffix(b"\n").unwrap_or(&line);
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if let Some(more) = line.strip_prefix(b"data:") {
                if !self.data.is_empty() {
                    self.data.push(b'\n');
                }
                let more = more.strip_prefix(b" ").unwrap_or(more);
                self.data.extend_from_slice(more);
            } else if line.is_empty() && !self.data.is_empty() {
                let event: Option<Value> = serde_json::from_slice(&self.data).ok();
                self.data.clear();
                // Others tell how far the server is, or ask for something.
                let answers = |event: &Value| {
                    event["id"] == CALL
                        && (event.get("result").is_some() || event.get("error").is_some())
                };
                if let Some(answer) = event.filter(answers) {
                    return Some(answer);
                }
            }
        }
        None
    }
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
    // Taking something out of anything else would panic.
    if !result.is_object() {
        return Err(Failed::Unreadable);
    }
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
    let given = given.filter(Value::is_object).ok_or(Failed::Unreadable)?;
    // An error can also come as if it were what the tool gave.
    match &given["error"] {
        Value::Null => Ok(given),
        error => Err(because(error).unwrap_or(Failed::Unreadable)),
    }
}
/// A page of a search, without what was seen before. `None` if it isn't one.
fn results(page: &Value, view: View, seen: &mut Seen) -> Option<Fetched> {
    let mut found = Fetched::default();
    let none = Vec::new();
    // Left out if there are none. Then nothing else may be there either, as it
    // could be an error.
    let threads = match page.get("threads") {
        Some(threads) => threads.as_array()?,
        None => {
            let known = ["nextPageToken", "omittedContent", "resultCountEstimate"];
            let mut names = page.as_object()?.keys();
            names
                .all(|name| known.contains(&name.as_str()))
                .then_some(&none)?
        }
    };
    found.more = threads.len() > MAX_RESULTS;
    for thread in threads.iter().take(MAX_RESULTS) {
        let id = thread["id"].as_str().filter(|id| is_id(id));
        if id.is_some_and(|id| !seen.threads.insert(id.into())) {
            continue;
        }
        let messages = thread["messages"].as_array().unwrap_or(&none);
        let messages = unique(messages, &mut seen.mail);
        let shown = if view == View::Last { 1 } else { MAX_SHOWN };
        let mails = messages.iter().rev().take(shown);
        let mails: Vec<Mail> = id
            .map(|id| mails.filter_map(|m| mail_in(m, id)).collect())
            .unwrap_or_default();
        if mails.is_empty() {
            found.missing += 1;
            continue;
        }
        let said = number(&thread["messageCount"]).unwrap_or(0);
        let count = said.max(messages.len() as u64);
        if view == View::Some && count > mails.len() as u64 {
            found.partly.extend(id.map(String::from));
        }
        found.mail.extend(mails);
    }
    found.withheld = kept_back(page);
    Some(found)
}
/// How much Google says it left out of an answer.
fn kept_back(answer: &Value) -> u64 {
    let omitted = &answer["omittedContent"];
    let reasons = omitted["omittedReasonCounts"].as_array();
    let count = reasons
        .into_iter()
        .flatten()
        // That something was left out counts, even if the number is odd.
        .map(|reason| number(&reason["omittedCount"]).unwrap_or(1))
        .fold(0, u64::saturating_add);
    count.max(u64::from(!omitted.is_null()))
}
/// Without those whose ID was there before.
fn unique<'a>(messages: &'a [Value], seen: &mut HashSet<String>) -> Vec<&'a Value> {
    let mut found = Vec::new();
    for message in messages {
        if message["id"]
            .as_str()
            .is_none_or(|id| seen.insert(id.into()))
        {
            found.push(message);
        }
    }
    found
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
