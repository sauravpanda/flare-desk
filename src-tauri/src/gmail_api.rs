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
use std::time::Duration;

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

impl Gmail {
    /// The newest messages that a Gmail search finds, with headers and Gmail's
    /// short preview.
    pub async fn search(&self, query: &str) -> Result<Vec<Mail>, String> {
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
    pub async fn read(&self, ids: &[String]) -> Result<Vec<Mail>, String> {
        self.fetch(&ids[..ids.len().min(MAX_READ)], true).await
    }
    /// The same messages with headers and preview only.
    pub async fn headers(&self, ids: &[String]) -> Result<Vec<Mail>, String> {
        self.fetch(&ids[..ids.len().min(MAX_RESULTS)], false).await
    }
    /// The headers of a conversation's messages, oldest first.
    pub async fn thread(&self, id: &str) -> Result<Vec<Mail>, String> {
        if !is_id(id) {
            return Err(Problem::Unexpected.to_string());
        }
        let thread = self.get(&format!("threads/{id}"), &headers_only()).await?;
        let messages = thread["messages"].as_array().into_iter().flatten();
        Ok(messages.filter_map(mail).collect())
    }
    async fn fetch(&self, ids: &[String], full: bool) -> Result<Vec<Mail>, String> {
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
                Ok(message) => Ok(mail(&message).filter(|mail| mail.id == id)),
                // Deleted since the search, or far too large: go on without it.
                Err(Failed::Gone | Failed::TooLarge) => Ok(None),
                Err(Failed::Said(error)) => Err(error),
            }
        });
        let found: Vec<Option<Mail>> = stream::iter(each).buffered(AT_ONCE).try_collect().await?;
        Ok(found.into_iter().flatten().collect())
    }
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, String> {
        self.request(path, query)
            .await
            .map_err(|failed| match failed {
                Failed::Gone => "That email isn’t in Gmail any more.".into(),
                Failed::TooLarge => "Gmail’s answer is too large to read.".into(),
                Failed::Said(error) => error,
            })
    }
    async fn request(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, Failed> {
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
                return serde_json::from_slice(&body).map_err(|_| said(Problem::Unexpected));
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
                problem => return Err(said(problem)),
            }
        }
    }
}
/// How long to wait after the first refusal. It doubles each time.
pub const PAUSE: Duration = Duration::from_secs(1);
enum Failed {
    Gone,
    TooLarge,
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
