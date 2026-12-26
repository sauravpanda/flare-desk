//! Reading mail from the Gmail API: searching, and fetching a few messages.
//! There is no call here that could change anything. The design is in
//! docs/gmail.md.
use crate::{
    gmail::Gmail,
    gmail_auth::{read, refused, Problem},
    mail_text::{is_id, mail, Mail},
};
use futures_util::{stream, StreamExt, TryStreamExt};
use reqwest::{StatusCode, Url};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::task::spawn_blocking;

/// Results looked at in one search.
pub const MAX_RESULTS: usize = 10;
/// Messages read in full for one question.
pub const MAX_READ: usize = 3;
const MAX_ANSWER: usize = 5 * 1024 * 1024;
const MAX_QUERY: usize = 500;
const TRIES: u32 = 3;
/// Google may refuse more requests at the same time.
const AT_ONCE: usize = 4;
/// What the headers alone tell. The body isn't sent then.
const HEADERS: [&str; 6] = [
    "From",
    "Subject",
    "List-Unsubscribe",
    "List-Id",
    "Auto-Submitted",
    "Precedence",
];

/// What a request for several messages gave.
#[derive(Default)]
pub struct Fetched {
    pub mail: Vec<Mail>,
    /// How many of them are gone or couldn't be read.
    pub missing: usize,
}
impl Gmail {
    /// The newest messages that a Gmail search finds, with headers and Gmail's
    /// short preview.
    pub async fn search(self: &Arc<Self>, query: &str) -> Result<Fetched, String> {
        if query.trim().is_empty() || query.len() > MAX_QUERY {
            return Err("That search can’t be used.".into());
        }
        let most = MAX_RESULTS.to_string();
        let found = self
            .get("messages", &[("q", query), ("maxResults", &most)])
            .await?;
        let found = found["messages"].as_array().into_iter().flatten();
        let ids: Vec<String> = found
            .filter_map(|m| m["id"].as_str().filter(|id| is_id(id)).map(String::from))
            .take(MAX_RESULTS)
            .collect();
        self.fetch(&ids, false).await
    }
    /// Messages with their text, in the order asked for. At most `MAX_READ`.
    pub async fn read(self: &Arc<Self>, ids: &[String]) -> Result<Fetched, String> {
        self.fetch(&ids[..ids.len().min(MAX_READ)], true).await
    }
    /// The same messages with headers and preview only.
    pub async fn headers(self: &Arc<Self>, ids: &[String]) -> Result<Fetched, String> {
        self.fetch(&ids[..ids.len().min(MAX_RESULTS)], false).await
    }
    /// The headers of a conversation's messages, oldest first.
    pub async fn thread(self: &Arc<Self>, id: &str) -> Result<Vec<Mail>, String> {
        if !is_id(id) {
            return Err(Problem::Unexpected.to_string());
        }
        let thread = self.get(&format!("threads/{id}"), &headers_only()).await?;
        let read = spawn_blocking(move || {
            let messages = thread["messages"].as_array().into_iter().flatten();
            messages.filter_map(mail).collect()
        });
        read.await.map_err(|_| Problem::Unexpected.to_string())
    }
    async fn fetch(self: &Arc<Self>, ids: &[String], full: bool) -> Result<Fetched, String> {
        let each = ids.to_vec().into_iter().map(|id| async move {
            if !is_id(&id) {
                return Ok(None);
            }
            let query = if full {
                vec![("format", "full")]
            } else {
                headers_only()
            };
            match self.request(&format!("messages/{id}"), &query).await {
                // Whoever wrote it can make this slow. Stop doesn't wait for it.
                Ok(message) => {
                    let mail = spawn_blocking(move || mail(&message)).await;
                    Ok(mail.ok().flatten().filter(|mail| mail.id == id))
                }
                // Deleted since the search, far too large, or made to be
                // unreadable: go on without it.
                Err(Failed::Gone | Failed::TooLarge | Failed::Unreadable) => Ok(None),
                Err(Failed::Said(error)) => Err(error),
            }
        });
        let found: Vec<Option<Mail>> = stream::iter(each).buffered(AT_ONCE).try_collect().await?;
        let missing = found.iter().filter(|mail| mail.is_none()).count();
        Ok(Fetched {
            mail: found.into_iter().flatten().collect(),
            missing,
        })
    }
    async fn get(self: &Arc<Self>, path: &str, query: &[(&str, &str)]) -> Result<Value, String> {
        self.request(path, query)
            .await
            .map_err(|failed| match failed {
                Failed::Gone => "That email isn’t in Gmail any more.".into(),
                Failed::TooLarge => "Gmail’s answer is too large to read.".into(),
                Failed::Unreadable => Problem::Unexpected.to_string(),
                Failed::Said(error) => error,
            })
    }
    async fn request(
        self: &Arc<Self>,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Value, Failed> {
        let said = |problem: Problem| Failed::Said(problem.to_string());
        let url = format!("{}/gmail/v1/users/me/{path}", self.google.api);
        let url = Url::parse_with_params(&url, query).map_err(|_| said(Problem::Unexpected))?;
        let mut renewed = false;
        let mut tries = 0;
        loop {
            let access = self.access().await.map_err(Failed::Said)?;
            let asked = self.google.http.get(url.clone());
            let sent = asked.bearer_auth(access.expose()).send().await;
            let response = sent.map_err(|_| said(Problem::Offline))?;
            let status = response.status();
            if status == StatusCode::NOT_FOUND {
                return Err(Failed::Gone);
            }
            let body = match read(response, MAX_ANSWER).await {
                Err(Problem::TooLarge) => return Err(Failed::TooLarge),
                body => body.map_err(said)?,
            };
            if status.is_success() {
                return serde_json::from_slice(&body).map_err(|_| Failed::Unreadable);
            }
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            match refused(status, &body) {
                // The token may have been ended early. A new one shows whether
                // the sign-in still works.
                Problem::Expired if !renewed => {
                    renewed = true;
                    self.forget_access(&access);
                }
                Problem::Busy if tries + 1 < TRIES => {
                    tokio::time::sleep(self.pause * 2u32.pow(tries)).await;
                    tries += 1;
                }
                problem => {
                    if problem == Problem::Expired {
                        self.expire(&access);
                    }
                    return Err(said(problem));
                }
            }
        }
    }
}
/// How long to wait after the first refusal. It doubles each time.
pub const PAUSE: Duration = Duration::from_secs(1);
enum Failed {
    Gone,
    TooLarge,
    /// Not JSON, or nested too deep.
    Unreadable,
    /// In words for the user.
    Said(String),
}
fn headers_only() -> Vec<(&'static str, &'static str)> {
    let names = HEADERS.iter().map(|name| ("metadataHeaders", *name));
    std::iter::once(("format", "metadata"))
        .chain(names)
        .collect()
}

#[cfg(test)]
#[path = "gmail_api_tests.rs"]
mod tests;
