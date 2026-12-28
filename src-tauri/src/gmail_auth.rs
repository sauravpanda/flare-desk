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
use std::{fmt, io::Read, os::unix::fs::OpenOptionsExt, path::Path, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};

/// All that this app ever asks for: reading mail, and the account's address.
/// `openid` is what makes Google send the address with the sign-in.
pub const SCOPE: &str = "openid email https://www.googleapis.com/auth/gmail.readonly";
/// Google's longer name for `email`, which its answer uses.
const EMAIL: &str = "https://www.googleapis.com/auth/userinfo.email";
/// How far this computer's clock may be off.
const CLOCK: u64 = 5 * 60;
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
    /// Gmail didn't take a token that Google had just given out.
    NotAccepted,
    /// Google doesn't accept the client ID and secret.
    Client,
    /// The stored key was made with another client than the build's.
    OtherClient,
    /// There is no client for the stored key any more.
    NoClient,
    ApiOff,
    /// Gmail said no, and not why.
    NotAllowed,
    /// The account's administrator said no.
    Administrator,
    /// Google wants the user to approve the reading in a form that this app
    /// doesn't have.
    Confirm,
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
            Self::Client => "Google doesn’t accept the client that Flare Desk uses. If you made your own, check it in your Google Cloud project.",
            Self::OtherClient => "This version of Flare Desk uses another Google client than the one that you connected with. Sign in again in Settings. You don’t have to disconnect, which would remove the answers from your mail.",
            Self::NoClient => "Flare Desk has no Google client any more, so it can’t read your mail. Open the version that you connected with. Or disconnect Gmail in Settings and connect it again, but disconnecting also removes every answer that used your mail.",
            Self::NotAccepted => "Gmail doesn’t accept your sign-in. If you made your own Google client, check in your Google Cloud project that it is marked for an AI-powered agent. Then sign in again in Settings.",
            Self::ApiOff => "The Gmail API or the Gmail MCP API is off in the Google Cloud project that Flare Desk uses. If you made your own, turn on both there, wait a few minutes and try again.",
            Self::NotAllowed => "Google didn’t let Flare Desk read your mail. If you made your own Google client, check in your Google Cloud project that the Gmail API and the Gmail MCP API are on, and that the client is marked for an AI-powered agent. Otherwise this may not be available for your account yet. Google says that this can take up to 10 days.",
            Self::Administrator => "The administrator of your Google account doesn’t let apps like Flare Desk read its mail.",
            Self::Confirm => "Google wants you to approve this first, in a way that Flare Desk doesn’t support. No mail was read.",
            Self::Refused => "Gmail wasn’t connected, because access was not allowed on Google’s page.",
            Self::Scope => "Flare Desk can’t use this sign-in. Google has to give permission to read your mail and to see your email address, no more and no less. Sign in again and allow both.",
            Self::TimedOut => "The sign-in took too long. Try again.",
            Self::TooLarge => "Google’s answer is too large to read.",
            Self::Unexpected => "Google gave an answer that Flare Desk doesn’t understand. Try again.",
        })
    }
}
/// The app's OAuth client: the user's own, or one that the build carries.
#[derive(Clone)]
pub struct OAuthClient {
    pub id: String,
    pub secret: Secret,
}
/// Google's file with a client has about 500 bytes.
const MAX_CLIENT_FILE: u64 = 64 * 1024;
const WRONG_FILE: &str = "That isn’t the file with your Google client. Choose the JSON file that you downloaded from Google’s setup page.";
/// What is used of Google's file. It also names Google's addresses, which are
/// ignored: see `Google`.
#[derive(Deserialize)]
struct ClientFile {
    installed: Option<Installed>,
    web: Option<serde::de::IgnoredAny>,
}
#[derive(Deserialize)]
struct Installed {
    client_id: String,
    client_secret: Option<String>,
}
impl OAuthClient {
    /// Reads the file that Google offers for a new client. What is wrong with
    /// it is said without anything from it.
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let unreadable = |_| "Flare Desk can’t open that file.".to_string();
        // Opening a pipe would wait for ever without the flag. It changes nothing
        // for a file.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
            .map_err(unreadable)?;
        if !file.metadata().map_err(unreadable)?.is_file() {
            return Err(WRONG_FILE.into());
        }
        let mut read = Vec::new();
        let mut file = file.take(MAX_CLIENT_FILE + 1);
        file.read_to_end(&mut read).map_err(unreadable)?;
        if read.len() as u64 > MAX_CLIENT_FILE {
            return Err(WRONG_FILE.into());
        }
        let file: ClientFile = serde_json::from_slice(&read).map_err(|_| WRONG_FILE)?;
        let Some(client) = file.installed else {
            return Err(match file.web {
                Some(_) => "This client is for a website, so Flare Desk can’t sign in with it. Make a new one on Google’s setup page, and choose Desktop app as the application type.",
                None => WRONG_FILE,
            }
            .into());
        };
        let secret = client.client_secret.filter(|secret| !secret.is_empty());
        let secret = secret.ok_or("The client secret is missing in this file. Google gives it only right after the client was made. Make a new client on Google’s setup page and download its file there.")?;
        Self::new(&client.client_id, &secret).map_err(|_| WRONG_FILE.into())
    }
    /// Tells clients apart, without saying which this is.
    pub fn mark(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(&self.id))
    }
    /// The same for its Google Cloud project, whose number the ID starts with.
    /// Google gives and ends access for all clients of a project together.
    pub fn project_mark(&self) -> String {
        let project = self.id.split('-').next().unwrap_or_default();
        URL_SAFE_NO_PAD.encode(Sha256::digest(project))
    }
    /// The client that this build was given, if any: see
    /// docs/gmail-shared-client.md. Never in the repository.
    #[cfg(not(test))]
    pub fn of_this_build() -> Result<Option<Self>, String> {
        Self::built_in(
            option_env!("FLARE_GOOGLE_CLIENT_ID"),
            option_env!("FLARE_GOOGLE_CLIENT_SECRET"),
        )
    }
    pub fn built_in(id: Option<&str>, secret: Option<&str>) -> Result<Option<Self>, String> {
        // A build system may set what it doesn't have to nothing.
        let given = |value: Option<&str>| value.is_some_and(|value| !value.trim().is_empty());
        if !given(id) && !given(secret) {
            return Ok(None);
        }
        Self::new(id.unwrap_or_default(), secret.unwrap_or_default())
            .map(Some)
            .map_err(|_| "This build’s Google client is incomplete or wrong.".into())
    }
    pub fn new(id: &str, secret: &str) -> Result<Self, String> {
        let (id, secret) = (id.trim(), secret.trim());
        let plain =
            |s: &str| !s.is_empty() && s.len() <= 256 && s.bytes().all(|b| b.is_ascii_graphic());
        if !plain(id) || !id.ends_with(".apps.googleusercontent.com") {
            return Err("That isn’t a client ID. It ends in .apps.googleusercontent.com.".into());
        }
        if !plain(secret) {
            return Err("Enter the client secret as Google shows it.".into());
        }
        Ok(Self {
            id: id.into(),
            secret: Secret::new(secret),
        })
    }
}
/// Where Google is. Fixed in the code, so that nothing the user or a page
/// enters can send a secret elsewhere.
pub struct Google {
    pub sign_in: String,
    token: String,
    revoke: String,
    /// Google's MCP server for Gmail, in the form that asks the user itself
    /// before anything risky. See docs/gmail-mcp.md.
    pub mail: String,
    pub http: Client,
}
impl Google {
    pub fn real() -> Result<Self, String> {
        Ok(Self {
            sign_in: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            revoke: "https://oauth2.googleapis.com/revoke".into(),
            mail: "https://gmailmcp.googleapis.com/mcp/v1self".into(),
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
            mail: format!("{base}/mcp/v1self"),
            http: client(false).unwrap(),
        }
    }
    #[cfg(test)]
    pub fn addresses(&self) -> [&str; 4] {
        [&self.sign_in, &self.token, &self.revoke, &self.mail]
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
            id_token: Option<String>,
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
            id: answer.id_token.map(Secret),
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
        // Also when Google doesn't know the token: another one may still work.
        Err(trouble(status))
    }
}
pub struct Tokens {
    pub access: Secret,
    pub lasts: Duration,
    pub refresh: Option<Secret>,
    pub scope: Option<String>,
    /// Google's statement about who signed in.
    id: Option<Secret>,
}
impl Tokens {
    /// Whether they allow what the app asked for, no more and no less.
    pub fn as_asked(&self) -> bool {
        let given = self.scope.as_deref().unwrap_or_default();
        let given = given.split_whitespace();
        let mut given: Vec<_> = given
            .map(|s| if s == EMAIL { "email" } else { s })
            .collect();
        given.sort_unstable();
        given.dedup();
        let mut asked: Vec<_> = SCOPE.split(' ').collect();
        asked.sort_unstable();
        given == asked
    }
    /// The address of the account that signed in, if Google's statement is
    /// about this very sign-in. It came straight from Google over HTTPS, so
    /// its signature says nothing new (OpenID Connect Core, 3.1.3.7).
    pub fn address(&self, client: &OAuthClient, nonce: &Secret, now: u64) -> Option<String> {
        let mut parts = self.id.as_ref()?.expose().split('.');
        let (_, said, _) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        let said = URL_SAFE_NO_PAD.decode(said).ok()?;
        let said: Value = serde_json::from_slice(&said).ok()?;
        let from_google = ["https://accounts.google.com", "accounts.google.com"]
            .iter()
            .any(|google| said["iss"] == *google);
        let for_us = said["aud"] == client.id.as_str()
            && (said["azp"].is_null() || said["azp"] == client.id.as_str());
        let this_time = said["nonce"] == nonce.expose()
            && said["exp"].as_u64()? > now.saturating_sub(CLOCK)
            && said["iat"].as_u64()? < now.saturating_add(CLOCK);
        // Google's own example has it as text.
        let verified = said["email_verified"] == true || said["email_verified"] == "true";
        let address = said["email"].as_str()?;
        let plain = |c: char| !c.is_control() && !c.is_whitespace();
        let usable = address.len() <= 320 && address.contains('@') && address.chars().all(plain);
        (from_google && for_us && this_time && verified && usable).then(|| address.into())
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
/// What a refusal means. Only codes are read, and the app's own words are said.
pub fn refused(status: StatusCode, body: &Value) -> Problem {
    let error = &body["error"];
    if error["code"] == NEEDS_FORM {
        return Problem::Confirm;
    }
    match status {
        StatusCode::UNAUTHORIZED => Problem::Expired,
        // So Google answers if the project hasn't turned on the MCP server: with
        // a description of all its tools, which nothing here looks at.
        StatusCode::FORBIDDEN if body["result"]["tools"].is_array() => Problem::ApiOff,
        StatusCode::FORBIDDEN => reason(error).unwrap_or(Problem::NotAllowed),
        // Fixed in the code, so it is Google that doesn't have it.
        StatusCode::NOT_FOUND => Problem::NotAllowed,
        status => trouble(status),
    }
}
/// The MCP specification's code for "this needs a form that the app lacks".
const NEEDS_FORM: i64 = -32021;
/// What Google's codes for a refusal mean, if they are known here.
pub fn reason(error: &Value) -> Option<Problem> {
    let lists = ["errors", "details"].map(|list| error[list].as_array().into_iter().flatten());
    let reasons = lists.into_iter().flatten().take(20);
    let known = reasons.filter_map(|e| match e["reason"].as_str()? {
        "accessNotConfigured" | "SERVICE_DISABLED" => Some(Problem::ApiOff),
        "AdminPolicyBlock" => Some(Problem::Administrator),
        "UserDeniedAction" => Some(Problem::Confirm),
        "rateLimitExceeded"
        | "userRateLimitExceeded"
        | "dailyLimitExceeded"
        | "RATE_LIMIT_EXCEEDED" => Some(Problem::Busy),
        _ => None,
    });
    let status = || match error["status"].as_str()? {
        "UNAUTHENTICATED" => Some(Problem::Expired),
        "PERMISSION_DENIED" => Some(Problem::NotAllowed),
        "RESOURCE_EXHAUSTED" | "UNAVAILABLE" | "INTERNAL" | "DEADLINE_EXCEEDED" => {
            Some(Problem::Busy)
        }
        _ => None,
    };
    known.into_iter().next().or_else(status)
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
    /// Comes back in Google's statement about who signed in.
    pub nonce: Secret,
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
            nonce: random()?,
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
            ("nonce", self.nonce.expose()),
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
