//! Google's sign-in for installed apps: the system browser, a listener on
//! loopback, PKCE and a checked `state`. The design is in docs/gmail.md.
//!
//! Nothing here writes a token, a code or anything that Google answered into
//! an error or a log.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use reqwest::{Client, Response, StatusCode, Url};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fmt, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};

/// The only permission this app ever asks for.
pub const SCOPE: &str = "https://www.googleapis.com/auth/gmail.readonly";
const MAX_ANSWER: usize = 64 * 1024;
const MAX_REQUEST: usize = 8 * 1024;
/// Browsers open connections that they never use.
const REQUEST_TIME: Duration = Duration::from_secs(10);
const MAX_CONNECTIONS: usize = 16;

/// A value that must not be shown. It has no `Debug` and no `Serialize`.
#[derive(Clone)]
pub struct Secret(String);
impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}
/// Why something with Google didn't work, in words for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Offline,
    Busy,
    /// The refresh token no longer works.
    Expired,
    /// Google doesn't accept the client ID and secret.
    Client,
    ApiOff,
    /// The user said no on Google's page.
    Refused,
    /// Google gave another permission than the one asked for.
    Scope,
    TimedOut,
    /// An answer longer than the app reads.
    TooLarge,
    Unexpected,
}
impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Offline => "Google can’t be reached. Check your internet connection.",
            Self::Busy => "Google is busy. Try again in a minute.",
            Self::Expired => "Your sign-in to Gmail has ended. Sign in again in Settings.",
            Self::Client => "Google doesn’t accept this client ID and secret. Check both in your Google Cloud project.",
            Self::ApiOff => "The Gmail API is off in your Google Cloud project. Turn it on, wait a few minutes and try again.",
            Self::Refused => "Gmail wasn’t connected, because access was not allowed on Google’s page.",
            Self::Scope => "Gmail wasn’t connected. Google has to give permission to read mail, and nothing else.",
            Self::TimedOut => "The sign-in took too long. Try again.",
            Self::TooLarge => "Google’s answer is too large to read.",
            Self::Unexpected => "Google gave an answer that Flare Desk doesn’t understand. Try again.",
        })
    }
}
/// The user's own OAuth client.
#[derive(Clone)]
pub struct OAuthClient {
    pub id: String,
    pub secret: Secret,
}
/// Where Google is. Fixed in the code, so that nothing the user or a page
/// enters can send a secret elsewhere.
pub struct Google {
    pub sign_in: String,
    token: String,
    revoke: String,
    pub api: String,
    pub http: Client,
}
impl Google {
    pub fn real() -> Result<Self, String> {
        Ok(Self {
            sign_in: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            revoke: "https://oauth2.googleapis.com/revoke".into(),
            api: "https://gmail.googleapis.com".into(),
            http: client(true)?,
        })
    }
    /// A made-up Google on this computer.
    #[cfg(test)]
    pub fn at(base: &str) -> Self {
        Self {
            sign_in: format!("{base}/auth"),
            token: format!("{base}/token"),
            revoke: format!("{base}/revoke"),
            api: base.into(),
            http: client(false).unwrap(),
        }
    }
    #[cfg(test)]
    pub fn addresses(&self) -> [&str; 4] {
        [&self.sign_in, &self.token, &self.revoke, &self.api]
    }
    pub async fn exchange(
        &self,
        client: &OAuthClient,
        code: &Secret,
        verifier: &Secret,
        redirect: &str,
    ) -> Result<Tokens, Problem> {
        self.tokens(&[
            ("grant_type", "authorization_code"),
            ("client_id", &client.id),
            ("client_secret", client.secret.expose()),
            ("code", code.expose()),
            ("code_verifier", verifier.expose()),
            ("redirect_uri", redirect),
        ])
        .await
    }
    pub async fn refresh(&self, client: &OAuthClient, token: &Secret) -> Result<Tokens, Problem> {
        self.tokens(&[
            ("grant_type", "refresh_token"),
            ("client_id", &client.id),
            ("client_secret", client.secret.expose()),
            ("refresh_token", token.expose()),
        ])
        .await
    }
    async fn tokens(&self, form: &[(&str, &str)]) -> Result<Tokens, Problem> {
        let sent = self.http.post(&self.token).form(form).send().await;
        let response = sent.map_err(|_| Problem::Offline)?;
        let status = response.status();
        let body = read(response, MAX_ANSWER).await?;
        if !status.is_success() {
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            return Err(match body["error"].as_str() {
                Some("invalid_grant") => Problem::Expired,
                Some("invalid_client" | "unauthorized_client" | "deleted_client") => {
                    Problem::Client
                }
                _ => trouble(status),
            });
        }
        #[derive(Deserialize)]
        struct Answer {
            access_token: String,
            expires_in: u64,
            refresh_token: Option<String>,
            scope: Option<String>,
            token_type: String,
        }
        let answer: Answer = serde_json::from_slice(&body).map_err(|_| Problem::Unexpected)?;
        // It goes into a header.
        let usable = !answer.access_token.is_empty()
            && answer.access_token.bytes().all(|b| b.is_ascii_graphic())
            && answer.token_type.eq_ignore_ascii_case("bearer");
        if !usable {
            return Err(Problem::Unexpected);
        }
        Ok(Tokens {
            access: Secret(answer.access_token),
            lasts: Duration::from_secs(answer.expires_in.min(24 * 60 * 60)),
            refresh: answer.refresh_token.filter(|t| !t.is_empty()).map(Secret),
            scope: answer.scope,
        })
    }
    /// Ends the access at Google. A token that Google no longer knows is
    /// already of no use, so that counts as done.
    pub async fn revoke(&self, token: &Secret) -> Result<(), Problem> {
        let form = [("token", token.expose())];
        let sent = self.http.post(&self.revoke).form(&form).send().await;
        let response = sent.map_err(|_| Problem::Offline)?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let body = read(response, MAX_ANSWER).await?;
        let body: Value = serde_json::from_slice(&body).unwrap_or_default();
        if body["error"] == "invalid_token" {
            Ok(())
        } else {
            Err(trouble(status))
        }
    }
    /// The address of the account that a token belongs to, as Gmail knows it.
    pub async fn address(&self, access: &Secret) -> Result<String, Problem> {
        let url = format!("{}/gmail/v1/users/me/profile", self.api);
        let sent = self.http.get(url).bearer_auth(access.expose()).send().await;
        let response = sent.map_err(|_| Problem::Offline)?;
        let status = response.status();
        let body = read(response, MAX_ANSWER).await?;
        let body: Value = serde_json::from_slice(&body).unwrap_or_default();
        if !status.is_success() {
            return Err(refused(status, &body));
        }
        let address = body["emailAddress"].as_str().unwrap_or_default();
        let plain = |c: char| !c.is_control() && !c.is_whitespace();
        if address.len() > 320 || !address.contains('@') || !address.chars().all(plain) {
            return Err(Problem::Unexpected);
        }
        Ok(address.into())
    }
}
pub struct Tokens {
    pub access: Secret,
    pub lasts: Duration,
    pub refresh: Option<Secret>,
    pub scope: Option<String>,
}
impl Tokens {
    /// Whether they allow reading mail and nothing else.
    pub fn only_read(&self) -> bool {
        let scope = self.scope.as_deref().unwrap_or_default();
        scope.split_whitespace().eq([SCOPE])
    }
}
/// HTTPS only, and no redirect is followed: it could take a token elsewhere.
fn client(https_only: bool) -> Result<Client, String> {
    Client::builder()
        .https_only(https_only)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| "Gmail is unavailable on this computer.".into())
}
/// Reads an answer, but never more than `limit`.
pub async fn read(mut response: Response, limit: usize) -> Result<Vec<u8>, Problem> {
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await.map_err(|_| Problem::Offline)? {
        if body.len() + part.len() > limit {
            return Err(Problem::TooLarge);
        }
        body.extend_from_slice(&part);
    }
    Ok(body)
}
fn trouble(status: StatusCode) -> Problem {
    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        Problem::Busy
    } else {
        Problem::Unexpected
    }
}
/// What a refusal from the Gmail API means. Only the reason codes are read.
pub fn refused(status: StatusCode, body: &Value) -> Problem {
    let error = &body["error"];
    let listed = |list: &str, reason: &str| {
        let mut reasons = error[list].as_array().into_iter().flatten();
        reasons.any(|e| e["reason"] == reason)
    };
    match status {
        StatusCode::UNAUTHORIZED => Problem::Expired,
        StatusCode::FORBIDDEN
            if listed("errors", "accessNotConfigured") || listed("details", "SERVICE_DISABLED") =>
        {
            Problem::ApiOff
        }
        StatusCode::FORBIDDEN
            if [
                "rateLimitExceeded",
                "userRateLimitExceeded",
                "dailyLimitExceeded",
            ]
            .iter()
            .any(|reason| listed("errors", reason)) =>
        {
            Problem::Busy
        }
        status => trouble(status),
    }
}

/// 256 random bits as 43 characters that need no escaping.
fn random() -> Result<Secret, String> {
    let mut bytes = [0; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "This computer gave no random numbers.")?;
    Ok(Secret(URL_SAFE_NO_PAD.encode(bytes)))
}
/// One sign-in that waits for the browser to come back.
pub struct Waiting {
    listener: TcpListener,
    state: Secret,
    pub verifier: Secret,
    pub redirect: String,
}
impl Waiting {
    pub async fn start() -> Result<Self, String> {
        let unavailable = |_| "Flare Desk couldn’t get ready for the sign-in. Try again.";
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(unavailable)?;
        let port = listener.local_addr().map_err(unavailable)?.port();
        Ok(Self {
            listener,
            state: random()?,
            verifier: random()?,
            redirect: format!("http://127.0.0.1:{port}"),
        })
    }
    /// The page at Google to open in the browser.
    pub fn page(&self, google: &Google, client: &OAuthClient) -> Result<String, String> {
        let challenge = Sha256::digest(self.verifier.expose().as_bytes());
        let query = [
            ("client_id", client.id.as_str()),
            ("redirect_uri", &self.redirect),
            ("response_type", "code"),
            ("scope", SCOPE),
            ("state", self.state.expose()),
            ("code_challenge", &URL_SAFE_NO_PAD.encode(challenge)),
            ("code_challenge_method", "S256"),
            // Shows which account it is, and always gives a refresh token.
            ("prompt", "select_account consent"),
        ];
        let page = Url::parse_with_params(&google.sign_in, query);
        Ok(page.map_err(|_| "Google’s address is invalid.")?.into())
    }
    /// Waits for the answer from Google's page. Requests that aren't it get an
    /// error page and change nothing, so they can't end the sign-in either.
    pub async fn code(self) -> Result<Secret, Problem> {
        let (found, mut answers) = mpsc::channel(1);
        let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
        let host = self.redirect.trim_start_matches("http://").to_string();
        // Dropping these ends the connections that are still open.
        let mut open = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                // Sent only after the browser got its page.
                Some(answer) = answers.recv() => return answer,
                accepted = self.listener.accept() => {
                    let Ok((stream, _)) = accepted else {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    };
                    while open.try_join_next().is_some() {}
                    let Ok(slot) = slots.clone().try_acquire_owned() else {
                        continue;
                    };
                    let (host, state, found) = (host.clone(), self.state.clone(), found.clone());
                    open.spawn(async move {
                        let _slot = slot;
                        let answer = serve(stream, &host, &state);
                        if let Ok(Some(answer)) = tokio::time::timeout(REQUEST_TIME, answer).await {
                            let _ = found.try_send(answer);
                        }
                    });
                }
            }
        }
    }
}
/// Answers one request, and says what Google's page answered if this was it.
async fn serve(
    mut stream: TcpStream,
    host: &str,
    state: &Secret,
) -> Option<Result<Secret, Problem>> {
    let mut head = Vec::new();
    let mut part = [0; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut part).await.ok()?;
        if n == 0 || head.len() + n > MAX_REQUEST {
            return None;
        }
        head.extend_from_slice(&part[..n]);
    }
    let answer = answer(&head, host, state);
    let (status, text) = match answer {
        Some(_) => (
            "200 OK",
            "You can close this window and go back to Flare Desk.",
        ),
        None => (
            "400 Bad Request",
            "This isn’t the answer to a sign-in that Flare Desk is waiting for.",
        ),
    };
    let page = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Flare Desk</title>\
         <body style=\"font:16px system-ui;margin:20vh auto;max-width:28em;padding:0 1em\"><p>{text}</p>"
    );
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\n\
         cache-control: no-store\r\nreferrer-policy: no-referrer\r\nx-content-type-options: nosniff\r\n\
         content-security-policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'\r\n\
         connection: close\r\n\r\n{page}",
        page.len()
    );
    // The answer counts even if the browser has gone.
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
    answer
}
/// What Google's page answered, if `head` is that answer: a `GET` for `/` on
/// this very address, with the one `state` of this sign-in.
fn answer(head: &[u8], host: &str, state: &Secret) -> Option<Result<Secret, Problem>> {
    let head = std::str::from_utf8(head).ok()?;
    let mut lines = head.split("\r\n");
    let mut request = lines.next()?.split(' ');
    let (method, target, version) = (request.next()?, request.next()?, request.next()?);
    let mut hosts = lines.filter_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("host").then(|| value.trim())
    });
    let here = hosts.next() == Some(host) && hosts.next().is_none();
    if method != "GET" || !version.starts_with("HTTP/1.") || !target.starts_with("/?") || !here {
        return None;
    }
    let url = Url::parse(&format!("http://{host}{target}")).ok()?;
    let only = |name: &str| {
        let mut values = url.query_pairs().filter(|(key, _)| key == name);
        let first = values.next()?.1.into_owned();
        values.next().is_none().then_some(first)
    };
    if only("state")? != state.expose() {
        return None;
    }
    match (only("error"), only("code")) {
        (Some(error), None) if error == "access_denied" => Some(Err(Problem::Refused)),
        (Some(_), None) => Some(Err(Problem::Unexpected)),
        (None, Some(code)) if !code.is_empty() => Some(Ok(Secret(code))),
        _ => None,
    }
}
