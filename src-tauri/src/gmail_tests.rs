//! Signing in against a made-up Google on this computer. The accounts are
//! made up too, and no test reaches the user's Keychain or browser.
use super::*;
use crate::gmail_auth::SCOPE;
use axum::{
    extract::State as With,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use reqwest::Url;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const ID: &str = "123-made-up.apps.googleusercontent.com";
const SECRET: &str = "made-up-client-secret";
const ALEX: &str = "alex@example.com";
const CODE: &str = "made-up-code";
const REFRESH: &str = "made-up-refresh-token";
const ACCESS: &str = "made-up-access-token";

#[derive(Default)]
pub(crate) struct MemoryVault {
    items: Mutex<BTreeMap<String, String>>,
    /// The calls that fail, separated by spaces.
    refuse: Mutex<Option<&'static str>>,
    /// Called while something is being written, as if macOS asked the user.
    meanwhile: Mutex<Option<Box<dyn Fn() + Send>>>,
}
impl MemoryVault {
    fn check(&self, call: &str) -> Result<(), String> {
        let refused = self.refuse.lock().unwrap().unwrap_or_default();
        if refused.split(' ').any(|refused| refused == call) {
            return Err("Flare Desk wasn’t allowed to use the Keychain.".into());
        }
        Ok(())
    }
    pub(crate) fn has(&self, name: &str) -> bool {
        self.items.lock().unwrap().contains_key(name)
    }
}
impl Vault for MemoryVault {
    fn names(&self) -> Result<Vec<String>, String> {
        self.check("names")?;
        Ok(self.items.lock().unwrap().keys().cloned().collect())
    }
    fn read(&self, name: &str) -> Result<Secret, String> {
        self.check("read")?;
        let items = self.items.lock().unwrap();
        items.get(name).map(Secret::new).ok_or("missing".into())
    }
    fn write(&self, name: &str, value: &Secret) -> Result<(), String> {
        // The old one is deleted first, as in the real one.
        self.delete(name)?;
        self.check("write")?;
        let mut items = self.items.lock().unwrap();
        items.insert(name.into(), value.expose().into());
        drop(items);
        if let Some(act) = self.meanwhile.lock().unwrap().take() {
            act();
        }
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<(), String> {
        self.check("delete")?;
        self.items.lock().unwrap().remove(name);
        Ok(())
    }
}

/// What the made-up Google does and has seen.
pub(crate) struct Fake {
    address: Mutex<&'static str>,
    scope: Mutex<String>,
    /// Answers for the next requests to a path, instead of the usual ones.
    instead: Mutex<HashMap<&'static str, (u16, Value)>>,
    seen: Mutex<Vec<(&'static str, HashMap<String, String>)>>,
    /// Holds every answer about a token until released.
    pub(crate) hold: tokio::sync::Semaphore,
    page: Mutex<Option<Url>>,
    /// The mailbox, newest first, as the API gives it.
    pub(crate) mail: Mutex<Vec<Value>>,
}
type Shared = With<Arc<Fake>>;
impl Fake {
    fn answer(&self, path: &'static str, usual: Value) -> axum::response::Response {
        let instead = self.instead.lock().unwrap().get(path).cloned();
        let (status, body) = instead.unwrap_or((200, usual));
        (StatusCode::from_u16(status).unwrap(), Json(body)).into_response()
    }
    pub(crate) fn say(&self, path: &'static str, status: u16, body: Value) {
        self.instead.lock().unwrap().insert(path, (status, body));
    }
    pub(crate) fn usual(&self, path: &'static str) {
        self.instead.lock().unwrap().remove(path);
    }
    pub(crate) fn count(&self, path: &str) -> usize {
        let seen = self.seen.lock().unwrap();
        seen.iter().filter(|(at, _)| *at == path).count()
    }
    /// Waits until there were this many requests to a path.
    pub(crate) async fn asked(&self, path: &str, times: usize) {
        for _ in 0..2000 {
            if self.count(path) >= times {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no request to {path}");
    }
    pub(crate) fn last(&self, path: &str) -> HashMap<String, String> {
        let seen = self.seen.lock().unwrap();
        let mut found = seen.iter().rev().filter(|(at, _)| *at == path);
        found.next().expect("no such request").1.clone()
    }
}
fn form(body: &str) -> HashMap<String, String> {
    let url = Url::parse(&format!("http://form/?{body}")).unwrap();
    url.query_pairs().into_owned().collect()
}
async fn token(With(fake): Shared, body: String) -> axum::response::Response {
    let form = form(&body);
    fake.seen.lock().unwrap().push(("token", form.clone()));
    let _held = fake.hold.acquire().await;
    if form["client_id"] != ID || form["client_secret"] != SECRET {
        let error = Json(json!({"error": "invalid_client"}));
        return (StatusCode::UNAUTHORIZED, error).into_response();
    }
    let mut answer = json!({
        "access_token": ACCESS, "expires_in": 3599, "token_type": "Bearer",
        "scope": *fake.scope.lock().unwrap(),
    });
    if form["grant_type"] == "authorization_code" {
        // Google itself checks that the verifier belongs to the page.
        let page = fake.page.lock().unwrap().clone().unwrap();
        let challenge = Sha256::digest(form["code_verifier"].as_bytes());
        let proven = param(&page, "code_challenge") == URL_SAFE_NO_PAD.encode(challenge);
        if form["code"] != CODE || !proven || form["redirect_uri"] != param(&page, "redirect_uri") {
            let error = Json(json!({"error": "invalid_grant"}));
            return (StatusCode::BAD_REQUEST, error).into_response();
        }
        answer["refresh_token"] = json!(REFRESH);
    }
    fake.answer("token", answer)
}
async fn revoke(With(fake): Shared, body: String) -> axum::response::Response {
    fake.seen.lock().unwrap().push(("revoke", form(&body)));
    let _held = fake.hold.acquire().await;
    fake.answer("revoke", json!({}))
}
async fn profile(With(fake): Shared, headers: HeaderMap) -> axum::response::Response {
    assert_eq!(headers["authorization"], format!("Bearer {ACCESS}"));
    let address = *fake.address.lock().unwrap();
    fake.answer("profile", json!({ "emailAddress": address }))
}
/// A message in the form the API gives it. The body is plain text.
pub(crate) fn letter(id: &str, from: &str, subject: &str, body: &str) -> Value {
    json!({
        "id": id, "threadId": format!("t{id}"), "labelIds": ["INBOX"],
        "snippet": body.chars().take(100).collect::<String>(),
        "internalDate": crate::contract::now().to_string(),
        "payload": {
            "mimeType": "text/plain",
            "headers": [{"name": "From", "value": from}, {"name": "Subject", "value": subject}],
            "body": {"data": URL_SAFE_NO_PAD.encode(body)},
        },
    })
}
fn query(headers: &HeaderMap, uri: &axum::http::Uri) -> HashMap<String, String> {
    assert_eq!(headers["authorization"], format!("Bearer {ACCESS}"));
    form(uri.query().unwrap_or(""))
}
async fn list(
    With(fake): Shared,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> axum::response::Response {
    let asked = query(&headers, &uri);
    let mail = fake.mail.lock().unwrap().clone();
    let most = asked["maxResults"].parse().unwrap();
    let found = mail.iter().filter(|m| matches(m, &asked["q"])).take(most);
    let found: Vec<_> = found
        .map(|m| json!({"id": m["id"], "threadId": m["threadId"]}))
        .collect();
    fake.seen.lock().unwrap().push(("list", asked));
    // An empty result has no list at all.
    fake.answer(
        "list",
        if found.is_empty() {
            json!({"resultSizeEstimate": 0})
        } else {
            json!({ "messages": found })
        },
    )
}
async fn message(
    With(fake): Shared,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> axum::response::Response {
    let asked = query(&headers, &uri);
    let id = uri.path().rsplit('/').next().unwrap();
    let full = asked["format"] == "full";
    fake.seen
        .lock()
        .unwrap()
        .push((if full { "full" } else { "headers" }, asked));
    let mail = fake.mail.lock().unwrap();
    let Some(mail) = mail.iter().find(|m| m["id"] == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    fake.answer("message", if full { mail.clone() } else { bare(mail) })
}
async fn thread(
    With(fake): Shared,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> axum::response::Response {
    let asked = query(&headers, &uri);
    fake.seen.lock().unwrap().push(("thread", asked));
    let id = uri.path().rsplit('/').next().unwrap();
    let mail = fake.mail.lock().unwrap();
    let messages = mail.iter().rev().filter(|m| m["threadId"] == id);
    let messages: Vec<_> = messages.map(bare).collect();
    if messages.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    fake.answer("thread", json!({"id": id, "messages": messages}))
}
/// Without the body, as the API gives it when only headers are asked for.
fn bare(message: &Value) -> Value {
    let mut bare = message.clone();
    bare["payload"] = json!({"mimeType": message["payload"]["mimeType"],
        "headers": message["payload"]["headers"]});
    bare
}
/// The part of Gmail's search language that this app writes. Anything else is
/// a mistake in the app, or something that got into the search from outside.
fn matches(message: &Value, query: &str) -> bool {
    let header = |name: &str| {
        let headers = message["payload"]["headers"].as_array().unwrap();
        let found = headers.iter().find(|h| h["name"] == name);
        found.map_or(String::new(), |h| {
            h["value"].as_str().unwrap().to_lowercase()
        })
    };
    let body = crate::mail_text::mail(message).unwrap().text.to_lowercase();
    let age = crate::contract::now()
        .saturating_sub(message["internalDate"].as_str().unwrap().parse().unwrap())
        / 1000;
    let one = |term: &str| -> bool {
        let (no, term) = term.strip_prefix('-').map_or((false, term), |t| (true, t));
        let words = |text: &str, value: &str| {
            let split = |s: &str| {
                let s = s.to_lowercase();
                let words = s.split(|c: char| !c.is_alphanumeric());
                format!(
                    " {} ",
                    words
                        .filter(|w| !w.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            };
            split(text).contains(&split(value))
        };
        let found = if let Some(value) = term.strip_prefix('"') {
            let value = value.strip_suffix('"').expect("an open quote");
            words(
                &format!("{} {} {body}", header("From"), header("Subject")),
                value,
            )
        } else {
            let (field, value) = term
                .split_once(':')
                .unwrap_or_else(|| panic!("bare: {term}"));
            let value = value.trim_matches('"');
            match field {
                "from" => words(&header("From"), value),
                "subject" => words(&header("Subject"), value),
                "after" => crate::contract::now() / 1000 - age >= value.parse().unwrap(),
                "before" => crate::contract::now() / 1000 - age < value.parse().unwrap(),
                "in" | "category" | "is" => {
                    let label = value.to_uppercase();
                    let label = if field == "category" {
                        format!("CATEGORY_{label}")
                    } else {
                        label
                    };
                    message["labelIds"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|l| *l == label)
                }
                other => panic!("not in Gmail's language, or not expected: {other}"),
            }
        };
        found != no
    };
    // Terms are parted by spaces outside of quotes. Braces mean "one of".
    let mut terms: Vec<Vec<String>> = Vec::new();
    let (mut quoted, mut group, mut term) = (false, false, String::new());
    for c in query.chars().chain([' ']) {
        match c {
            '"' => {
                quoted = !quoted;
                term.push(c);
            }
            '{' if !quoted => {
                group = true;
                terms.push(Vec::new());
            }
            ' ' | '}' if !quoted => {
                if !term.is_empty() {
                    let term = std::mem::take(&mut term);
                    if group {
                        terms.last_mut().unwrap().push(term);
                    } else {
                        terms.push(vec![term]);
                    }
                }
                group &= c != '}';
            }
            _ => term.push(c),
        }
    }
    assert!(!quoted && !group, "unfinished: {query}");
    terms.iter().all(|any| any.iter().any(|term| one(term)))
}
fn param(url: &Url, name: &str) -> String {
    let mut found = url.query_pairs().filter(|(key, _)| key == name);
    let value = found.next().unwrap_or_else(|| panic!("no {name}")).1;
    assert!(found.next().is_none(), "{name} is there twice");
    value.into_owned()
}

pub(crate) struct Desk {
    pub(crate) gmail: Arc<Gmail>,
    pub(crate) vault: Arc<MemoryVault>,
    pub(crate) google: Arc<Fake>,
    base: String,
    folder: Folder,
}
struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("desk-gmail-{}", crate::contract::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn unfinished(&self) -> PathBuf {
        self.0.join("unfinished")
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
impl Desk {
    async fn new() -> Self {
        Self::with(MemoryVault::default(), SIGN_IN_TIME).await
    }
    async fn with(vault: MemoryVault, time: Duration) -> Self {
        let google = Arc::new(Fake {
            address: Mutex::new(ALEX),
            scope: Mutex::new(SCOPE.into()),
            instead: Mutex::default(),
            seen: Mutex::default(),
            hold: tokio::sync::Semaphore::new(1),
            page: Mutex::default(),
            mail: Mutex::default(),
        });
        let routes = Router::new()
            .route("/token", post(token))
            .route("/revoke", post(revoke))
            .route("/gmail/v1/users/me/profile", get(profile))
            .route("/gmail/v1/users/me/messages", get(list))
            .route("/gmail/v1/users/me/messages/{id}", get(message))
            .route("/gmail/v1/users/me/threads/{id}", get(thread))
            .with_state(google.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let vault = Arc::new(vault);
        let folder = Folder::new();
        let gmail = Self::started(&base, &vault, &google, &folder, time);
        Self {
            gmail,
            vault,
            google,
            base,
            folder,
        }
    }
    fn started(
        base: &str,
        vault: &Arc<MemoryVault>,
        google: &Arc<Fake>,
        folder: &Folder,
        time: Duration,
    ) -> Arc<Gmail> {
        let browser = google.clone();
        let open = move |page: &str| {
            *browser.page.lock().unwrap() = Some(Url::parse(page).unwrap());
            Ok(())
        };
        let mut gmail = Gmail::new(Google::at(base), vault.clone(), folder.unfinished(), open);
        gmail.sign_in_time = time;
        gmail.pause = Duration::from_millis(1);
        Arc::new(gmail)
    }
    /// The app after quitting and opening it again.
    pub(crate) fn refuse(&self, calls: &'static str) {
        *self.vault.refuse.lock().unwrap() = Some(calls);
    }
    pub(crate) fn reopened(&self) -> Arc<Gmail> {
        Self::started(
            &self.base,
            &self.vault,
            &self.google,
            &self.folder,
            SIGN_IN_TIME,
        )
    }
    async fn opened(&self) -> Url {
        self.gmail.sign_in().await.unwrap();
        self.google.page.lock().unwrap().clone().unwrap()
    }
    /// How the sign-in ended.
    async fn ended(&self) -> Status {
        for _ in 0..2000 {
            let status = self.gmail.status().await.unwrap();
            if !status.signing_in {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the sign-in never ended");
    }
    pub(crate) async fn connected() -> Self {
        let desk = Self::new().await;
        desk.gmail.set_client(ID, SECRET).await.unwrap();
        desk.agree().await;
        desk
    }
    async fn agree(&self) -> Status {
        let page = self.opened().await;
        let query = format!("state={}&code={CODE}", param(&page, "state"));
        assert_eq!(visit(&page, &query).await, 200);
        self.ended().await
    }
}
/// Sends raw bytes to the listener, and returns the whole answer.
async fn send(page: &Url, request: &str) -> String {
    let redirect = Url::parse(&param(page, "redirect_uri")).unwrap();
    let mut stream = TcpStream::connect(("127.0.0.1", redirect.port().unwrap()))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer).await;
    answer
}
fn status_of(answer: &str) -> u16 {
    let status = answer.split(' ').nth(1).unwrap_or("0");
    status.parse().unwrap()
}
fn host(page: &Url) -> String {
    param(page, "redirect_uri").replace("http://", "")
}
async fn visit(page: &Url, query: &str) -> u16 {
    let request = format!("GET /?{query} HTTP/1.1\r\nHost: {}\r\n\r\n", host(page));
    status_of(&send(page, &request).await)
}

#[tokio::test]
async fn signing_in_asks_for_reading_only_and_stores_one_key() {
    let desk = Desk::new().await;
    assert_eq!(desk.gmail.status().await.unwrap(), Status::default());
    desk.gmail
        .set_client(&format!(" {ID}\n"), SECRET)
        .await
        .unwrap();

    let page = desk.opened().await;
    assert!(page.as_str().starts_with(&format!("{}/auth?", desk.base)));
    assert_eq!(param(&page, "client_id"), ID);
    assert_eq!(
        param(&page, "scope"),
        "https://www.googleapis.com/auth/gmail.readonly"
    );
    assert_eq!(param(&page, "response_type"), "code");
    assert_eq!(param(&page, "code_challenge_method"), "S256");
    assert!(param(&page, "redirect_uri").starts_with("http://127.0.0.1:"));
    assert_eq!(param(&page, "state").len(), 43);
    assert!(!page.as_str().contains(SECRET));

    let answer = send(
        &page,
        &format!(
            "GET /?state={}&code={CODE}&scope=x HTTP/1.1\r\nHost: {}\r\n\r\n",
            param(&page, "state"),
            host(&page)
        ),
    )
    .await;
    assert_eq!(status_of(&answer), 200);
    // The browser's page tells nothing, and keeps nothing.
    assert!(!answer.contains(CODE) && !answer.contains(ALEX));
    assert!(answer.contains("no-store") && answer.contains("default-src 'none'"));

    let status = desk.ended().await;
    assert_eq!(status.account.as_deref(), Some(ALEX));
    assert_eq!(status.problem, None);
    let sent = desk.google.last("token");
    assert_eq!(sent["code_verifier"].len(), 43);
    assert!(!page.as_str().contains(&sent["code_verifier"]));
    // Two items: the client and the key. No access token.
    let items = desk.vault.items.lock().unwrap().clone();
    let names: Vec<_> = items.keys().collect();
    assert_eq!(names, ["account:alex@example.com", "client"]);
    assert_eq!(items["account:alex@example.com"], REFRESH);
    // The page learns no secret.
    let shown = serde_json::to_string(&status).unwrap();
    for secret in [SECRET, REFRESH, ACCESS, CODE, ID] {
        assert!(!shown.contains(secret));
    }
    // It lasts after a restart, and is known without reading the key.
    let reopened = desk.reopened();
    *desk.vault.refuse.lock().unwrap() = Some("read");
    let after = reopened.status().await.unwrap();
    assert_eq!(after.account.as_deref(), Some(ALEX));
}

#[tokio::test]
async fn each_sign_in_has_its_own_state_and_verifier() {
    let desk = Desk::new().await;
    desk.gmail.set_client(ID, SECRET).await.unwrap();
    let first = desk.opened().await;
    // Only one at a time.
    assert!(desk.gmail.sign_in().await.is_err());
    desk.gmail.cancel().await;
    let second = desk.opened().await;
    for name in ["state", "code_challenge"] {
        assert_ne!(param(&first, name), param(&second, name));
    }
}

#[tokio::test]
async fn a_forged_redirect_changes_nothing() {
    let desk = Desk::new().await;
    desk.gmail.set_client(ID, SECRET).await.unwrap();
    let page = desk.opened().await;
    let (state, here) = (param(&page, "state"), host(&page));
    let good = format!("state={state}&code={CODE}");
    let bad = [
        "GET /?code=theirs HTTP/1.1".to_string(),
        "GET /?state=wrong&code=theirs HTTP/1.1".into(),
        "GET /?state=wrong&error=access_denied HTTP/1.1".into(),
        "GET /?state=&code=theirs HTTP/1.1".into(),
        format!("GET /?state={state}&state=wrong&code=theirs HTTP/1.1"),
        format!("GET /?state={state}&code=a&code=b HTTP/1.1"),
        format!("GET /?state={state}&code=a&error=b HTTP/1.1"),
        format!("GET /?state={state} HTTP/1.1"),
        format!("GET /other?{good} HTTP/1.1"),
        format!("POST /?{good} HTTP/1.1"),
        "GET / HTTP/1.1".into(),
        "GET /favicon.ico HTTP/1.1".into(),
        "nonsense".into(),
    ];
    for request in bad {
        let answer = send(&page, &format!("{request}\r\nHost: {here}\r\n\r\n")).await;
        assert_eq!(status_of(&answer), 400, "{request}");
    }
    // A name that leads here is a website's trick, not Google's answer.
    let port = here.split(':').nth(1).unwrap();
    for hosts in [
        String::new(),
        format!("Host: evil.example:{port}\r\n"),
        format!("Host: localhost:{port}\r\n"),
        format!("Host: {here}\r\nHost: {here}\r\n"),
    ] {
        let answer = send(&page, &format!("GET /?{good} HTTP/1.1\r\n{hosts}\r\n")).await;
        assert_eq!(status_of(&answer), 400, "{hosts}");
    }
    // Too long, and one that never says anything.
    let long = format!("GET /?{good}&x={} HTTP/1.1\r\n", "x".repeat(10_000));
    assert_eq!(send(&page, &long).await, "");
    let port: u16 = port.parse().unwrap();
    let _silent = TcpStream::connect(("127.0.0.1", port)).await.unwrap();

    assert_eq!(desk.google.count("token"), 0);
    assert!(desk.gmail.status().await.unwrap().signing_in);
    // The real answer still gets through.
    assert_eq!(visit(&page, &good).await, 200);
    assert_eq!(desk.ended().await.account.as_deref(), Some(ALEX));
}

#[tokio::test]
async fn a_code_needs_the_verifier_of_its_own_sign_in() {
    let desk = Desk::new().await;
    desk.gmail.set_client(ID, SECRET).await.unwrap();
    let page = desk.opened().await;
    // Somebody else's code, sent with the right state.
    let query = format!("state={}&code=theirs", param(&page, "state"));
    visit(&page, &query).await;
    let status = desk.ended().await;
    assert_eq!(status.account, None);
    assert_eq!(status.problem, Some(Problem::Unexpected.to_string()));
}

#[tokio::test]
async fn refusing_or_waiting_too_long_connects_nothing() {
    let desk = Desk::new().await;
    desk.gmail.set_client(ID, SECRET).await.unwrap();
    let page = desk.opened().await;
    let query = format!("state={}&error=access_denied", param(&page, "state"));
    visit(&page, &query).await;
    let status = desk.ended().await;
    assert_eq!(status.problem, Some(Problem::Refused.to_string()));
    assert_eq!(desk.google.count("token"), 0);

    let slow = Desk::with(MemoryVault::default(), Duration::from_millis(50)).await;
    slow.gmail.set_client(ID, SECRET).await.unwrap();
    let page = slow.opened().await;
    let status = slow.ended().await;
    assert_eq!(status.problem, Some(Problem::TimedOut.to_string()));
    // Nothing listens any more.
    let port = Url::parse(&param(&page, "redirect_uri")).unwrap().port();
    assert!(TcpStream::connect(("127.0.0.1", port.unwrap()))
        .await
        .is_err());
}

#[tokio::test]
async fn more_or_less_than_reading_is_given_back() {
    for scope in [
        "",
        "openid",
        "https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/gmail.send",
        "https://mail.google.com/",
    ] {
        let desk = Desk::new().await;
        desk.gmail.set_client(ID, SECRET).await.unwrap();
        *desk.google.scope.lock().unwrap() = scope.into();
        let status = desk.agree().await;
        assert_eq!(status.account, None, "{scope}");
        assert_eq!(status.problem, Some(Problem::Scope.to_string()));
        assert_eq!(desk.google.last("revoke")["token"], REFRESH);
        assert!(!desk.vault.has("account:alex@example.com"));
    }
}

#[tokio::test]
async fn what_goes_wrong_is_said_in_plain_words_without_googles_answer() {
    const PRIVATE: &str = "text-from-google";
    let off = json!({"error": {"code": 403, "message": PRIVATE,
        "errors": [{"reason": "accessNotConfigured", "message": PRIVATE}]}});
    let cases = [
        (
            "token",
            401,
            json!({"error": "invalid_client", "error_description": PRIVATE}),
            Problem::Client,
        ),
        ("token", 503, json!(PRIVATE), Problem::Busy),
        (
            "token",
            200,
            json!({"access_token": PRIVATE}),
            Problem::Unexpected,
        ),
        (
            "token",
            200,
            json!({"access_token": format!("{PRIVATE}\n"), "expires_in": 1, "token_type": "Bearer"}),
            Problem::Unexpected,
        ),
        (
            "token",
            200,
            json!({"access_token": "x".repeat(100_000), "expires_in": 1, "token_type": "Bearer"}),
            Problem::TooLarge,
        ),
        ("token", 302, json!({}), Problem::Unexpected),
        ("profile", 403, off, Problem::ApiOff),
        ("profile", 429, json!({}), Problem::Busy),
        (
            "profile",
            200,
            json!({"emailAddress": "no address\n"}),
            Problem::Unexpected,
        ),
    ];
    for (path, status, body, problem) in cases {
        let desk = Desk::new().await;
        desk.gmail.set_client(ID, SECRET).await.unwrap();
        desk.google.say(path, status, body);
        let after = desk.agree().await;
        assert_eq!(after.account, None);
        assert_eq!(after.problem, Some(problem.to_string()));
        assert!(!format!("{after:?}").contains(PRIVATE));
        // Access that Google gave is ended again.
        assert_eq!(desk.google.count("revoke"), usize::from(path == "profile"));
        assert!(!desk.vault.has("account:alex@example.com"));
    }
}

#[tokio::test]
async fn a_sign_in_that_was_cancelled_stores_nothing() {
    let desk = Desk::new().await;
    desk.gmail.set_client(ID, SECRET).await.unwrap();
    let page = desk.opened().await;
    // Google is slow, and the user gives up meanwhile.
    let held = desk.google.hold.acquire().await.unwrap();
    let query = format!("state={}&code={CODE}", param(&page, "state"));
    visit(&page, &query).await;
    desk.google.asked("token", 1).await;
    let cancelling = tokio::spawn({
        let gmail = desk.gmail.clone();
        async move { gmail.cancel().await }
    });
    while desk.gmail.status().await.unwrap().signing_in {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // A new one has to wait, or the late revoke would end its access.
    let early = desk.gmail.sign_in().await.err().unwrap();
    assert!(early.contains("still being cancelled"));
    assert!(!cancelling.is_finished());
    drop(held);
    cancelling.await.unwrap();
    assert_eq!(desk.google.count("revoke"), 1);
    assert_eq!(desk.google.last("revoke")["token"], REFRESH);
    assert!(!desk.vault.has("account:alex@example.com"));
    let status = desk.gmail.status().await.unwrap();
    assert_eq!((status.account, status.signing_in), (None, false));
    assert_eq!(status.problem, None);
    assert_eq!(desk.agree().await.account.as_deref(), Some(ALEX));
    assert_eq!(desk.google.count("revoke"), 1);
}

#[tokio::test]
async fn cancelling_while_the_key_is_stored_still_undoes_it() {
    for (status, renewing) in [(200, false), (503, false), (200, true)] {
        let mut desk = if renewing {
            Desk::connected().await
        } else {
            Desk::new().await
        };
        if renewing {
            desk.gmail = desk.reopened();
            desk.google
                .say("token", 400, json!({"error": "invalid_grant"}));
            assert!(desk.gmail.access().await.is_err());
            desk.google.usual("token");
        } else {
            desk.gmail.set_client(ID, SECRET).await.unwrap();
        }
        desk.google.say("revoke", status, json!({}));
        let gmail = desk.gmail.clone();
        *desk.vault.meanwhile.lock().unwrap() = Some(Box::new(move || gmail.stop()));
        let page = desk.opened().await;
        let query = format!("state={}&code={CODE}", param(&page, "state"));
        visit(&page, &query).await;
        desk.google.asked("revoke", 1).await;
        desk.gmail.cancel().await;
        assert_eq!(desk.google.last("revoke")["token"], REFRESH);
        let after = desk.gmail.status().await.unwrap();
        // Access that may go on is told to the user, although they cancelled.
        let told = after
            .problem
            .is_some_and(|told| told.contains("connections"));
        assert_eq!(told, status == 503);
        let items = desk.vault.items.lock().unwrap().clone();
        assert!(!items.values().any(|value| value == REFRESH));
        // An account that was only being renewed is still known.
        assert_eq!(items.contains_key("account:alex@example.com"), renewing);
        assert_eq!(
            (after.account.is_some(), after.expired),
            (renewing, renewing)
        );
    }
}

#[tokio::test]
async fn a_cancelled_key_that_can_not_be_deleted_is_not_connected() {
    let desk = Desk::new().await;
    desk.gmail.set_client(ID, SECRET).await.unwrap();
    let (gmail, vault) = (desk.gmail.clone(), desk.vault.clone());
    *desk.vault.meanwhile.lock().unwrap() = Some(Box::new(move || {
        gmail.stop();
        *vault.refuse.lock().unwrap() = Some("read delete");
    }));
    let page = desk.opened().await;
    let query = format!("state={}&code={CODE}", param(&page, "state"));
    visit(&page, &query).await;
    desk.google.asked("revoke", 1).await;
    desk.gmail.cancel().await;
    let status = desk.gmail.status().await.unwrap();
    assert_eq!(status.leftover, Some(Leftover { revoked: true }));
    assert!(desk.gmail.access().await.is_err());
}

#[tokio::test]
async fn an_access_token_is_reused_until_it_runs_out() {
    let desk = Desk::connected().await;
    assert_eq!(desk.gmail.access().await.unwrap().expose(), ACCESS);
    assert_eq!(desk.google.count("token"), 1);
    // After a restart it is fetched with the stored key, and only once.
    let reopened = desk.reopened();
    let (a, b) = tokio::join!(reopened.access(), reopened.access());
    assert!(a.is_ok() && b.is_ok());
    assert_eq!(desk.google.count("token"), 2);
    let sent = desk.google.last("token");
    assert_eq!(sent["grant_type"], "refresh_token");
    assert_eq!(sent["refresh_token"], REFRESH);
    // One that is about to run out isn't used, and a replaced key is kept.
    let replaced = json!({"access_token": "next", "expires_in": 30, "token_type": "Bearer",
        "refresh_token": "next-key", "scope": SCOPE});
    desk.google.say("token", 200, replaced);
    let reopened = desk.reopened();
    reopened.access().await.unwrap();
    reopened.access().await.unwrap();
    assert_eq!(desk.google.count("token"), 4);
    assert_eq!(desk.google.last("token")["refresh_token"], "next-key");
}

#[tokio::test]
async fn an_expired_sign_in_is_kept_and_can_be_renewed_for_the_same_account_only() {
    let desk = Desk::connected().await;
    let gmail = desk.reopened();
    // No network, and a busy Google, are not the end of the sign-in.
    desk.google.say("token", 503, json!({}));
    let busy = gmail.access().await.err().unwrap();
    assert_eq!(busy, Problem::Busy.to_string());
    assert!(!gmail.status().await.unwrap().expired);

    desk.google
        .say("token", 400, json!({"error": "invalid_grant"}));
    let ended = gmail.access().await.err().unwrap();
    assert_eq!(ended, Problem::Expired.to_string());
    let status = gmail.status().await.unwrap();
    assert!(status.expired && status.account.as_deref() == Some(ALEX));
    // Google isn't asked again and again.
    let asked = desk.google.count("token");
    assert!(gmail.access().await.is_err());
    assert_eq!(desk.google.count("token"), asked);

    let desk = Desk { gmail, ..desk };
    desk.google.usual("token");
    *desk.google.address.lock().unwrap() = "sam@example.com";
    let status = desk.agree().await;
    assert!(status.problem.unwrap().contains("another account"));
    assert_eq!(status.account.as_deref(), Some(ALEX));
    assert!(!desk.vault.has("account:sam@example.com"));

    *desk.google.address.lock().unwrap() = ALEX;
    let status = desk.agree().await;
    assert!(!status.expired && status.problem.is_none());
    assert!(desk.gmail.access().await.is_ok());
}

#[tokio::test]
async fn disconnecting_revokes_the_key_and_deletes_it_also_without_google() {
    let desk = Desk::connected().await;
    // The client can't be swapped under a key that needs it.
    assert!(desk.gmail.set_client(ID, "other").await.is_err());
    assert!(desk.gmail.remove_client().await.is_err());
    let done = desk.gmail.disconnect().await.unwrap();
    assert!(done.revoked);
    assert_eq!(desk.google.last("revoke")["token"], REFRESH);
    assert!(!desk.vault.has("account:alex@example.com"));
    assert_eq!(desk.gmail.status().await.unwrap().account, None);
    assert!(desk.gmail.access().await.is_err());
    // The client is there for the next time, until it is removed.
    assert!(desk.vault.has("client"));
    desk.gmail.remove_client().await.unwrap();
    assert!(desk.vault.items.lock().unwrap().is_empty());

    // Only a success counts. That Google doesn't know a token says nothing
    // about other access.
    for (status, body, revoked) in [
        (400, json!({"error": "invalid_token"}), false),
        (400, json!({"error": "invalid_request"}), false),
        (503, json!({}), false),
    ] {
        let desk = Desk::connected().await;
        desk.google.say("revoke", status, body);
        assert_eq!(desk.gmail.disconnect().await.unwrap().revoked, revoked);
        assert!(!desk.vault.has("account:alex@example.com"));
    }
    // The key can't be read: the access token ends the access as well.
    let desk = Desk::connected().await;
    *desk.vault.refuse.lock().unwrap() = Some("read");
    assert!(desk.gmail.disconnect().await.unwrap().revoked);
    assert_eq!(desk.google.last("revoke")["token"], ACCESS);
    assert!(!desk.vault.has("account:alex@example.com"));
    // Without one it can't be revoked, but it goes.
    let desk = Desk::connected().await;
    *desk.vault.refuse.lock().unwrap() = Some("read");
    let done = desk.reopened().disconnect().await.unwrap();
    assert!(!done.revoked && done.deleted);
    assert!(!desk.vault.has("account:alex@example.com"));
}

#[tokio::test]
async fn a_key_that_could_not_be_deleted_is_not_called_gone() {
    for revoked in [false, true] {
        let desk = Desk::connected().await;
        if !revoked {
            desk.google.say("revoke", 503, json!({}));
        }
        *desk.vault.refuse.lock().unwrap() = Some("read delete");
        let done = desk.gmail.disconnect().await.unwrap();
        let expected = Disconnected {
            revoked,
            deleted: false,
        };
        assert_eq!(done, expected);
        // Neither connected nor just expired, also after a restart.
        for gmail in [desk.gmail.clone(), desk.reopened()] {
            let status = gmail.status().await.unwrap();
            assert_eq!(status.account.as_deref(), Some(ALEX));
            assert_eq!(status.leftover, Some(Leftover { revoked }));
            assert!(!status.expired);
            let asked = desk.google.count("token");
            assert_eq!(gmail.access().await.err().unwrap(), STILL_THERE);
            assert_eq!(gmail.sign_in().await.err().unwrap(), STILL_THERE);
            assert_eq!(desk.google.count("token"), asked);
        }
        // Trying again finishes it, and what Google confirmed stays confirmed.
        *desk.vault.refuse.lock().unwrap() = Some("read");
        let gmail = desk.reopened();
        let done = gmail.disconnect().await.unwrap();
        assert_eq!((done.revoked, done.deleted), (revoked, true));
        for gmail in [gmail, desk.reopened()] {
            let status = gmail.status().await.unwrap();
            assert_eq!((status.account, status.leftover), (None, None));
        }
    }
}

#[tokio::test]
async fn a_disconnect_that_finds_no_keychain_leaves_no_access_in_memory() {
    let desk = Desk::connected().await;
    assert!(desk.gmail.state.lock().unwrap().access.is_some());
    *desk.vault.refuse.lock().unwrap() = Some("names");
    desk.google.say("revoke", 503, json!({}));
    let done = desk.gmail.disconnect().await.unwrap();
    assert!(!done.revoked && !done.deleted);
    assert!(desk.gmail.state.lock().unwrap().access.is_none());
    assert!(desk.gmail.access().await.is_err());
    // Trying again can still end the access.
    desk.google.usual("revoke");
    let done = desk.gmail.disconnect().await.unwrap();
    assert!(done.revoked && !done.deleted);
    assert_eq!(desk.google.last("revoke")["token"], ACCESS);
}

const KEY: &str = "account:alex@example.com";

#[tokio::test]
async fn a_note_about_an_old_key_does_not_outlive_it() {
    // The old key goes by hand, with or without the app looking in between.
    for looked in [true, false] {
        let mut desk = Desk::connected().await;
        *desk.vault.refuse.lock().unwrap() = Some("read delete");
        let done = desk.gmail.disconnect().await.unwrap();
        assert!(done.revoked && !done.deleted);
        assert!(desk.folder.unfinished().exists());
        desk.vault.items.lock().unwrap().remove(KEY);
        *desk.vault.refuse.lock().unwrap() = None;
        desk.gmail = desk.reopened();
        if looked {
            assert_eq!(desk.gmail.status().await.unwrap().account, None);
            assert!(!desk.folder.unfinished().exists());
        }
        assert_eq!(desk.agree().await.account.as_deref(), Some(ALEX));
        desk.gmail = desk.reopened();
        let status = desk.gmail.status().await.unwrap();
        assert_eq!((status.leftover, status.expired), (None, false));
        assert!(desk.gmail.access().await.is_ok());
        // What Google confirmed for the old key says nothing about this one.
        desk.google.say("revoke", 503, json!({}));
        let asked = desk.google.count("revoke");
        assert!(!desk.gmail.disconnect().await.unwrap().revoked);
        assert_eq!(desk.google.count("revoke"), asked + 1);
    }
}

#[tokio::test]
async fn a_note_that_can_not_be_removed_stops_the_sign_in() {
    let desk = Desk::new().await;
    desk.gmail.set_client(ID, SECRET).await.unwrap();
    // A folder in its place can't be removed as a file.
    std::fs::create_dir(desk.folder.unfinished()).unwrap();
    let status = desk.agree().await;
    assert_eq!(status.account, None);
    assert!(status.problem.unwrap().contains("own folder"));
    assert!(!desk.vault.has(KEY));
    assert_eq!(desk.google.last("revoke")["token"], REFRESH);
}

#[tokio::test]
async fn a_missing_key_is_not_called_ended_without_asking_google() {
    for (status, revoked) in [(200, true), (503, false)] {
        let desk = Desk::connected().await;
        desk.vault.items.lock().unwrap().remove(KEY);
        desk.google.say("revoke", status, json!({}));
        let done = desk.gmail.disconnect().await.unwrap();
        assert_eq!((done.revoked, done.deleted), (revoked, true));
        assert_eq!(desk.google.last("revoke")["token"], ACCESS);
    }
    // With no token at all, nothing can be confirmed.
    let desk = Desk::connected().await;
    let gmail = desk.reopened();
    gmail.status().await.unwrap();
    desk.vault.items.lock().unwrap().remove(KEY);
    assert!(!gmail.disconnect().await.unwrap().revoked);
    assert_eq!(desk.google.count("revoke"), 0);
    // Nor when nothing was connected.
    assert!(!gmail.disconnect().await.unwrap().revoked);
    assert_eq!(desk.google.count("revoke"), 0);
}

/// Connected, but the sign-in has run out.
async fn run_out() -> Desk {
    let mut desk = Desk::connected().await;
    desk.gmail = desk.reopened();
    desk.google
        .say("token", 400, json!({"error": "invalid_grant"}));
    assert!(desk.gmail.access().await.is_err());
    desk.google.usual("token");
    desk
}

#[tokio::test]
async fn access_from_a_failed_renewal_is_ended_by_the_disconnect() {
    for cancelled in [false, true] {
        // How Google answers the first and the second request to end it.
        for (first, second) in [(200, 503), (503, 200), (503, 503)] {
            let desk = run_out().await;
            desk.google.say("revoke", first, json!({}));
            if cancelled {
                let gmail = desk.gmail.clone();
                *desk.vault.meanwhile.lock().unwrap() = Some(Box::new(move || gmail.stop()));
            } else {
                *desk.vault.refuse.lock().unwrap() = Some("write");
            }
            let page = desk.opened().await;
            let query = format!("state={}&code={CODE}", param(&page, "state"));
            visit(&page, &query).await;
            desk.google.asked("revoke", 1).await;
            desk.gmail.cancel().await;
            desk.ended().await;
            *desk.vault.refuse.lock().unwrap() = None;
            *desk.vault.meanwhile.lock().unwrap() = None;
            desk.google.say("revoke", second, json!({}));
            let done = desk.gmail.disconnect().await.unwrap();
            assert!(done.deleted);
            assert_eq!(done.revoked, first == 200 || second == 200);
            assert_eq!(desk.google.last("revoke")["token"], REFRESH);
        }
    }
}

#[tokio::test]
async fn ending_access_to_another_account_says_nothing_about_this_one() {
    let desk = run_out().await;
    *desk.google.address.lock().unwrap() = "sam@example.com";
    let status = desk.agree().await;
    assert!(status.problem.unwrap().contains("another account"));
    assert_eq!(desk.google.count("revoke"), 1);
    desk.google.say("revoke", 503, json!({}));
    assert!(!desk.gmail.disconnect().await.unwrap().revoked);
    assert_eq!(desk.google.count("revoke"), 2);
}

#[tokio::test]
async fn the_placeholder_is_never_sent_as_a_key() {
    let desk = Desk::connected().await;
    let items = &desk.vault.items;
    items.lock().unwrap().insert(KEY.into(), ENDED.into());
    let done = desk.reopened().disconnect().await.unwrap();
    assert!(!done.revoked && done.deleted);
    assert_eq!(desk.google.count("revoke"), 0);
}

#[tokio::test]
async fn quitting_while_a_disconnect_waits_does_not_lose_it() {
    let desk = run_out().await;
    let held = desk.google.hold.acquire().await.unwrap();
    let page = desk.opened().await;
    let query = format!("state={}&code={CODE}", param(&page, "state"));
    let asked = desk.google.count("token");
    visit(&page, &query).await;
    desk.google.asked("token", asked + 1).await;
    let gmail = desk.gmail.clone();
    let leaving = tokio::spawn(async move { gmail.disconnect().await });
    while !desk.folder.unfinished().exists() {
        assert!(!leaving.is_finished());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(!leaving.is_finished());
    let status = desk.reopened().status().await.unwrap();
    assert_eq!(status.leftover, Some(Leftover { revoked: false }));
    drop(held);
    leaving.await.unwrap().unwrap();
    assert!(!desk.folder.unfinished().exists());
}

#[tokio::test]
async fn a_new_key_that_can_not_be_stored_is_ended() {
    for status in [200, 503] {
        let desk = Desk::connected().await;
        let gmail = desk.reopened();
        gmail.status().await.unwrap();
        desk.google.say(
            "token",
            200,
            json!({"access_token": ACCESS, "expires_in": 3599, "token_type": "Bearer",
                "refresh_token": "next-key"}),
        );
        desk.google.say("revoke", status, json!({}));
        *desk.vault.refuse.lock().unwrap() = Some("write");
        let said = gmail.access().await.err().unwrap();
        assert!(said.contains("couldn’t be stored"));
        assert_eq!(said.contains("connections"), status == 503);
        assert_eq!(desk.google.last("revoke")["token"], "next-key");
        let after = gmail.status().await.unwrap();
        assert!(after.expired && after.problem == Some(said));
        assert!(gmail.access().await.is_err());
        // The disconnect goes on with the new key, not with the old one.
        *desk.vault.refuse.lock().unwrap() = None;
        assert_eq!(gmail.disconnect().await.unwrap().revoked, status == 200);
        assert_eq!(desk.google.last("revoke")["token"], "next-key");
    }
}

#[tokio::test]
async fn a_disconnect_during_a_refresh_leaves_no_key_behind() {
    let desk = Desk::connected().await;
    let gmail = desk.reopened();
    desk.google.say(
        "token",
        200,
        json!({"access_token": ACCESS, "expires_in": 3599, "token_type": "Bearer",
            "refresh_token": "next-key"}),
    );
    let held = desk.google.hold.acquire().await.unwrap();
    let refreshing = tokio::spawn({
        let gmail = gmail.clone();
        async move { gmail.access().await.is_ok() }
    });
    desk.google.asked("token", 2).await;
    let ending = tokio::spawn({
        let gmail = gmail.clone();
        async move { gmail.disconnect().await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(held);
    assert!(refreshing.await.unwrap());
    assert!(ending.await.unwrap().unwrap().revoked);
    assert_eq!(desk.google.last("revoke")["token"], "next-key");
    assert!(!desk.vault.has("account:alex@example.com"));
    assert!(gmail.access().await.is_err());
}

#[tokio::test]
async fn a_replaced_key_is_stored_before_a_disconnect_also_if_nobody_waits() {
    let desk = Desk::connected().await;
    let gmail = desk.reopened();
    let replaced = json!({"access_token": "next", "expires_in": 3599, "token_type": "Bearer",
        "refresh_token": "next-key", "scope": SCOPE});
    desk.google.say("token", 200, replaced);
    let (writing, written) = std::sync::mpsc::channel();
    let (go_on, wait) = std::sync::mpsc::channel::<()>();
    *desk.vault.meanwhile.lock().unwrap() = Some(Box::new(move || {
        writing.send(()).unwrap();
        let _ = wait.recv();
    }));
    // A question that has run out of time while macOS asks about the Keychain.
    let asking = gmail.access();
    let gave_up = tokio::time::timeout(Duration::from_millis(300), asking).await;
    assert!(gave_up.is_err());
    written.recv().unwrap();
    let leaving = tokio::spawn({
        let gmail = gmail.clone();
        async move { gmail.disconnect().await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!leaving.is_finished());
    go_on.send(()).unwrap();
    let done = leaving.await.unwrap();
    assert!(done.revoked && done.deleted);
    assert_eq!(desk.google.last("revoke")["token"], "next-key");
    assert!(!desk.vault.has(KEY));
}

#[tokio::test]
async fn no_network_is_said_so() {
    let vault = Arc::new(MemoryVault::default());
    // Nothing listens there once this is dropped.
    let port = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", port.local_addr().unwrap());
    drop(port);
    vault
        .write("account:alex@example.com", &Secret::new(REFRESH))
        .unwrap();
    let client = json!({"id": ID, "secret": SECRET}).to_string();
    vault.write("client", &Secret::new(client)).unwrap();
    let folder = Folder::new();
    let gmail = Gmail::new(
        Google::at(&base),
        vault.clone(),
        folder.unfinished(),
        |_| Ok(()),
    );
    let gmail = Arc::new(gmail);
    let error = gmail.access().await.err().unwrap();
    assert_eq!(error, Problem::Offline.to_string());
    assert!(!gmail.status().await.unwrap().expired);
    assert!(!gmail.disconnect().await.unwrap().revoked);
    assert!(!vault.has("account:alex@example.com"));
}

#[tokio::test]
async fn secrets_go_to_googles_fixed_addresses_over_https_and_nowhere_else() {
    let real = Google::real().unwrap();
    for address in real.addresses() {
        let url = Url::parse(address).unwrap();
        assert_eq!(url.scheme(), "https");
        let host = url.host_str().unwrap();
        assert!(host == "accounts.google.com" || host.ends_with(".googleapis.com"));
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    assert!(real.http.get(&base).send().await.is_err());
    let nobody = tokio::time::timeout(Duration::from_millis(50), listener.accept()).await;
    assert!(nobody.is_err(), "it connected without HTTPS");

    // A redirect isn't followed.
    let elsewhere = Arc::new(Mutex::new(0));
    let count = elsewhere.clone();
    let there = format!("{base}/there");
    let routes = Router::new()
        .route(
            "/token",
            post(move || async move {
                (StatusCode::TEMPORARY_REDIRECT, [("location", there)]).into_response()
            }),
        )
        .route(
            "/there",
            post(move || async move { *count.lock().unwrap() += 1 }),
        );
    tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let client = OAuthClient {
        id: ID.into(),
        secret: Secret::new(SECRET),
    };
    let key = Secret::new(REFRESH);
    let answer = Google::at(&base).refresh(&client, &key).await;
    assert_eq!(answer.err(), Some(Problem::Unexpected));
    assert_eq!(*elsewhere.lock().unwrap(), 0);
}

#[tokio::test]
async fn a_client_has_to_look_like_one() {
    let desk = Desk::new().await;
    assert!(desk.gmail.sign_in().await.is_err());
    for (id, secret) in [
        ("", SECRET),
        ("alex@example.com", SECRET),
        ("a b.apps.googleusercontent.com", SECRET),
        (ID, ""),
        (ID, "two words"),
    ] {
        assert!(desk.gmail.set_client(id, secret).await.is_err());
    }
    assert!(desk.vault.items.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_browser_that_does_not_open_ends_the_sign_in() {
    let desk = Desk::new().await;
    desk.gmail.set_client(ID, SECRET).await.unwrap();
    let vault = desk.vault.clone();
    let gmail = Arc::new(Gmail::new(
        Google::at(&desk.base),
        vault,
        desk.folder.unfinished(),
        |_| Err("Your browser couldn’t be opened.".into()),
    ));
    assert!(gmail.sign_in().await.is_err());
    assert!(!gmail.status().await.unwrap().signing_in);
}

/// The real store, in a keychain file of its own. The user's is never used.
fn own_keychain() -> (Folder, PathBuf, Keychain) {
    use security_framework::os::macos::keychain::{CreateOptions, SecKeychain};
    let folder = Folder::new();
    let path = folder.0.join("test.keychain");
    CreateOptions::new()
        .password("only for this test")
        .create(&path)
        .unwrap();
    let at = path.clone();
    let vault = Keychain {
        service: "test.flare-desk.gmail".into(),
        open: Box::new(move || SecKeychain::open(&at)),
    };
    (folder, path, vault)
}

#[test]
fn the_keychain_keeps_replaces_lists_and_deletes() {
    let (_folder, path, vault) = own_keychain();
    assert_eq!(vault.names(), Ok(vec![]));
    let missing = vault.read("client").err().unwrap();
    assert!(missing.contains("missing"));
    vault.delete("client").unwrap();
    vault.write("client", &Secret::new("one")).unwrap();
    vault.write("client", &Secret::new("two")).unwrap();
    assert_eq!(vault.read("client").unwrap().expose(), "two");
    vault
        .write("account:alex@example.com", &Secret::new(REFRESH))
        .unwrap();
    // Another app's item isn't listed or deleted.
    let theirs = || security_framework::os::macos::keychain::SecKeychain::open(&path).unwrap();
    theirs()
        .add_generic_password("another.app", "client", b"x")
        .unwrap();
    let mut names = vault.names().unwrap();
    names.sort();
    assert_eq!(names, ["account:alex@example.com", "client"]);
    vault.delete("client").unwrap();
    assert_eq!(vault.names().unwrap(), ["account:alex@example.com"]);
    assert!(theirs()
        .find_generic_password("another.app", "client")
        .is_ok());
}

/// An item that another program made, which this one may not read without the
/// user's word. Starts that program, so it runs alone (scripts/test-alone.sh).
#[test]
#[ignore = "starts another process; run by scripts/test-alone.sh"]
fn an_item_of_another_program_is_replaced_without_reading_it() {
    use security_framework::os::macos::keychain::SecKeychain;
    let (_folder, path, vault) = own_keychain();
    // No question may appear, so one that would fails instead.
    let _quiet = SecKeychain::disable_user_interaction().unwrap();
    let plant = || {
        let made = std::process::Command::new("/usr/bin/security")
            .args(["add-generic-password", "-s", "test.flare-desk.gmail"])
            .args(["-a", "client", "-w", "planted", "-T", "/usr/bin/security"])
            .arg(&path)
            .status();
        assert!(made.unwrap().success());
    };
    plant();
    assert!(vault.read("client").is_err());
    vault.write("client", &Secret::new("ours")).unwrap();
    assert_eq!(vault.read("client").unwrap().expose(), "ours");
    vault.delete("client").unwrap();
    plant();
    vault.delete("client").unwrap();
    assert_eq!(vault.names(), Ok(vec![]));
}
