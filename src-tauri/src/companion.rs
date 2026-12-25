//! The phone's side of phone access: pairs with a laptop, and lists, watches
//! and stops the tasks there. The design is in docs/device-pairing.md.
//!
//! Nothing is sent to an address, and nothing from it is believed, before the
//! machine there has signed a fresh greeting with the key from the pairing
//! code. `Client::greet` is the only way to get a `Greeting`, and every request
//! uses one up.
//!
//! Nothing here writes a log, and no error holds an address, a key or anything
//! the laptop said.
use crate::{
    contract::{id, now},
    devices::{valid_key, valid_name, Laptop, Operation},
    host::Host,
    keys::{Consent, KeyError, KeyId, KeyRole, KeyStore},
    remote::{
        hex, is_id, unhex, Actions, Authorization, ErrorCode, Hello, HelloRequest, PairingAnswer,
        PairingCode, PairingRequest, PairingState, PairingStatus, RemoteError, RemoteState,
        RemoteSummary, RemoteTask, RemoteTasks, RemoteUpdate, Request, UpdateNeeded, PROTOCOL,
    },
    store::Store,
};
use reqwest::{header, Method, Response, StatusCode};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{sync::watch, task::JoinHandle, time::timeout};

/// A greeting, an error, or an answer while pairing.
const MAX_SMALL: usize = 4 * 1024;
/// A page of 50 tasks without their conversations.
const MAX_LIST: usize = 1024 * 1024;
/// One task with its conversation, whole or as grown by a stream.
const MAX_TASK: usize = 16 * 1024 * 1024;
const MAX_CODE: usize = 2 * 1024;
const CLAIM_TRIES: usize = 3;
/// How often to ask when the laptop is too busy to greet or to read from.
const BUSY_TRIES: usize = 3;

#[derive(Clone, Debug)]
pub struct Limits {
    pub connect: Duration,
    /// A greeting, or a whole answer that isn't a stream.
    pub answer: Duration,
    /// A stream that says nothing for this long is dead. The laptop sends a
    /// heartbeat every 15 seconds.
    pub silence: Duration,
    /// The laptop ends a stream after ten minutes. This is for one that doesn't.
    pub stream: Duration,
    /// The pause before trying again, which doubles from the first to the last.
    pub first_pause: Duration,
    pub last_pause: Duration,
    /// How often, and for how long, to ask whether the laptop allowed this phone.
    pub ask_every: Duration,
    pub ask_for: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            answer: Duration::from_secs(30),
            silence: Duration::from_secs(40),
            stream: Duration::from_secs(660),
            first_pause: Duration::from_secs(1),
            last_pause: Duration::from_secs(30),
            ask_every: Duration::from_secs(1),
            ask_for: Duration::from_secs(150),
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub limits: Limits,
    /// The one authority tests trust. The laptop's name then leads to this
    /// machine, but the connection is HTTPS with the normal checks.
    #[cfg(test)]
    pub stand_in: Option<reqwest::Certificate>,
}

/// Why something didn't work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// No laptop answered, so nothing was sent. Why can't be known from here.
    Unreachable,
    /// The request was sent and no usable answer came. It may have arrived.
    Unanswered,
    /// Whoever answers there doesn't hold the pinned key. Nothing was sent.
    NotTheLaptop,
    UpdateNeeded(UpdateNeeded),
    /// The laptop's own answer.
    Refused(ErrorCode),
    /// The answer is larger than this phone accepts.
    TooLarge,
    /// This phone's key can't be used.
    Key(KeyError),
    /// This phone's storage failed.
    Storage,
    /// The code isn't one this version can use, or the phone's name isn't one
    /// a laptop will show.
    BadCode,
    BadName,
    /// The laptop was removed on this phone, or this phone on the laptop.
    NotPaired,
    /// An earlier request has to be settled first.
    Unsettled,
}
impl Problem {
    /// Trying the same thing again later may work.
    fn passes(self) -> bool {
        use ErrorCode::*;
        matches!(
            self,
            Self::Unreachable
                | Self::Unanswered
                // The phone is locked.
                | Self::Key(KeyError::Refused)
                | Self::Refused(TooManyRequests | Unavailable | ClockSkew | Replayed)
        )
    }
    /// The laptop said that it did not carry out the request. A `Replayed` one
    /// was copied on the way, so the copy may have been carried out, and a
    /// failure may have come after the change.
    fn says_not_done(self) -> bool {
        use ErrorCode::*;
        matches!(self, Self::Refused(code) if !matches!(code, Replayed | Unavailable | Unknown))
    }
}

// --------------------------------------------------------------- The laptop

/// A laptop's address, key and this phone's identity there.
struct Client {
    http: reqwest::Client,
    limits: Limits,
    keys: Arc<dyn KeyStore>,
    address: String,
    host_id: String,
    host_key: Vec<u8>,
    device: String,
    key: KeyId,
    /// One greeting at a time: the laptop answers only two at once for all the
    /// phones of one Tailscale login.
    greeting: tokio::sync::Mutex<()>,
}
/// Proof that the pinned laptop was there a moment ago. Good for one request.
struct Greeting {
    time: u64,
    at: Instant,
}
struct Call<'a> {
    method: Method,
    target: &'a str,
    body: Vec<u8>,
}
impl<'a> Call<'a> {
    fn get(target: &'a str) -> Self {
        Self {
            method: Method::GET,
            target,
            body: Vec::new(),
        }
    }
}
/// HTTPS only, no redirects, no proxy, and no way to skip a certificate check.
fn http(address: &str, options: &Options) -> Result<reqwest::Client, Problem> {
    let builder = reqwest::Client::builder()
        .https_only(true)
        .http1_only()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(options.limits.connect)
        // Only the code below decides to send something twice.
        .retry(reqwest::retry::never())
        .pool_max_idle_per_host(0);
    #[cfg(test)]
    let builder = match &options.stand_in {
        None => builder,
        Some(authority) => builder
            .tls_built_in_root_certs(false)
            .add_root_certificate(authority.clone())
            .resolve(name_in(address), ([127, 0, 0, 1], 0).into()),
    };
    let _ = address;
    builder.build().map_err(|_| Problem::Unreachable)
}
/// The machine's full name in an address `serve_address` accepted.
fn name_in(address: &str) -> &str {
    let host = address.strip_prefix("https://").unwrap_or_default();
    host.split(':').next().unwrap_or_default()
}
impl Client {
    /// Asks whoever is there to prove that it is the paired laptop.
    async fn greet(&self) -> Result<Greeting, Problem> {
        let _greeting = self.greeting.lock().await;
        let mut tries = 0;
        let (request, response) = loop {
            tries += 1;
            let request = HelloRequest {
                nonce: hex(&random::<16>()?),
            };
            let response = self
                .http
                .post(format!("{}/v1/hello", self.address))
                .timeout(self.limits.answer)
                .json(&request)
                .send()
                .await
                .map_err(|_| Problem::Unreachable)?;
            // Other devices can use up the laptop's few places for greetings.
            // Nothing has been sent yet, so asking again is safe.
            if response.status() != StatusCode::TOO_MANY_REQUESTS || tries >= BUSY_TRIES {
                break (request, response);
            }
            self.pause().await?;
        };
        // Nobody has proved anything yet, so an error here means only that no
        // laptop answered. Serve sends one of its own when the app is closed.
        if response.status() != StatusCode::OK {
            return Err(Problem::Unreachable);
        }
        let hello = read(response, MAX_SMALL).await;
        let hello: Hello = hello.and_then(json).map_err(|problem| match problem {
            Problem::TooLarge => Problem::NotTheLaptop,
            _ => Problem::Unreachable,
        })?;
        let signed = hello.verify(&request.nonce, &self.address, &self.host_key);
        if signed.is_err() || hello.host_id != self.host_id {
            return Err(Problem::NotTheLaptop);
        }
        PROTOCOL
            .shared(hello.protocol)
            .map_err(Problem::UpdateNeeded)?;
        Ok(Greeting {
            time: hello.time,
            at: Instant::now(),
        })
    }
    /// Sends one request, once. An error is `Unanswered` whenever it could
    /// have arrived.
    async fn send(
        &self,
        greeting: Greeting,
        call: Call<'_>,
        signed: bool,
    ) -> Result<Response, Problem> {
        let url = format!("{}{}", self.address, call.target);
        let mut request = self.http.request(call.method.clone(), url);
        if signed {
            let header = self.sign(greeting, &call).await?;
            request = request.header(header::AUTHORIZATION, header);
        }
        if !call.body.is_empty() {
            request = request
                .header(header::CONTENT_TYPE, "application/json")
                .body(call.body);
        }
        // The time to read a body is limited where it is read.
        let sent = timeout(self.limits.answer, request.send()).await;
        let response = sent
            .map_err(|_| Problem::Unanswered)?
            .map_err(|_| Problem::Unanswered)?;
        if response.status() == StatusCode::OK {
            return Ok(response);
        }
        // A redirect ends here as well: it isn't an answer.
        if !response.status().is_client_error() && !response.status().is_server_error() {
            return Err(Problem::Unanswered);
        }
        let error = timeout(self.limits.answer, read(response, MAX_SMALL)).await;
        let error = error.map_err(|_| Problem::Unanswered)?;
        let error: RemoteError = error.and_then(json).map_err(|_| Problem::Unanswered)?;
        Err(Problem::Refused(error.code))
    }
    /// A short wait of random length, so that two phones don't keep meeting.
    async fn pause(&self) -> Result<(), Problem> {
        let part = f64::from(random::<1>()?[0]) / 255.0;
        tokio::time::sleep(self.limits.first_pause.mul_f64(0.25 + part / 2.0)).await;
        Ok(())
    }
    async fn sign(&self, greeting: Greeting, call: &Call<'_>) -> Result<String, Problem> {
        let (keys, key) = (self.keys.clone(), self.key.clone());
        let (host, device) = (self.host_id.clone(), self.device.clone());
        let (method, target) = (call.method.to_string(), call.target.to_string());
        let (body, nonce) = (call.body.clone(), random()?);
        blocking(move || {
            let request = Request {
                host: &host,
                method: &method,
                target: &target,
                body: &body,
            };
            // The gateway's own clock, which can be far from the time of day. It
            // is never compared with the phone's.
            let ts = greeting.time;
            let ts = ts.saturating_add(greeting.at.elapsed().as_millis() as u64);
            let sign = |text: &[u8]| keys.sign(&key, text, Consent::NotNeeded);
            Authorization::sign(&request, &device, ts, nonce, sign).map_err(Problem::Key)
        })
        .await?
        .map(|authorization| authorization.header())
    }
    async fn answer<T: DeserializeOwned>(
        &self,
        greeting: Greeting,
        call: Call<'_>,
        signed: bool,
        limit: usize,
    ) -> Result<T, Problem> {
        let response = self.send(greeting, call, signed).await?;
        let body = timeout(self.limits.answer, read(response, limit)).await;
        json(body.map_err(|_| Problem::Unanswered)??)
    }
    async fn get<T: DeserializeOwned>(&self, target: &str, limit: usize) -> Result<T, Problem> {
        let response = self.open(target).await?;
        let body = timeout(self.limits.answer, read(response, limit)).await;
        json(body.map_err(|_| Problem::Unanswered)??)
    }
    /// Sends a request that only reads. So, unlike any other, it is sent again
    /// if the laptop refused it for its time, which happens when the phone
    /// slept between the greeting and the request, or was too busy.
    async fn open(&self, target: &str) -> Result<Response, Problem> {
        let mut tries = 0;
        loop {
            tries += 1;
            let greeting = self.greet().await?;
            match self.send(greeting, Call::get(target), true).await {
                Err(Problem::Refused(ErrorCode::ClockSkew)) if tries == 1 => {}
                Err(Problem::Refused(ErrorCode::TooManyRequests)) if tries < BUSY_TRIES => {
                    self.pause().await?;
                }
                other => return other,
            }
        }
    }
    async fn task(&self, id: &str) -> Result<RemoteTask, Problem> {
        if !is_id(id) {
            return Err(Problem::Refused(ErrorCode::Invalid));
        }
        let task: RemoteTask = self.get(&format!("/v1/tasks/{id}"), MAX_TASK).await?;
        same_task(task, id)
    }
}
fn same_task(task: RemoteTask, id: &str) -> Result<RemoteTask, Problem> {
    if task.summary.id == id {
        Ok(task)
    } else {
        Err(Problem::Unanswered)
    }
}
async fn read(mut response: Response, limit: usize) -> Result<Vec<u8>, Problem> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(Problem::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Problem::Unanswered)? {
        if body.len() + chunk.len() > limit {
            return Err(Problem::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
fn json<T: DeserializeOwned>(body: Vec<u8>) -> Result<T, Problem> {
    serde_json::from_slice(&body).map_err(|_| Problem::Unanswered)
}
fn random<const N: usize>() -> Result<[u8; N], Problem> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Problem::Key(KeyError::Unavailable(0)))?;
    Ok(bytes)
}
/// Runs work that can wait for the database or for key storage.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Problem> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Problem::Storage)
}

// ------------------------------------------------------------------ Streams

/// Splits server-sent events. Only `data` matters to this protocol.
#[derive(Default)]
struct Events {
    line: Vec<u8>,
    data: Vec<u8>,
}
impl Events {
    /// Takes the next bytes and returns the events they complete.
    fn push(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, Problem> {
        let mut events = Vec::new();
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            if self.line.len() + self.data.len() + part.len() > MAX_TASK {
                return Err(Problem::TooLarge);
            }
            self.line.extend_from_slice(part);
            if !part.ends_with(b"\n") {
                break;
            }
            let line = std::mem::take(&mut self.line);
            let line = line.strip_suffix(b"\n").unwrap_or(&line);
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.is_empty() {
                let data = std::mem::take(&mut self.data);
                if !data.is_empty() {
                    events.push(data);
                }
            } else if let Some(data) = line.strip_prefix(b"data:") {
                if !self.data.is_empty() {
                    self.data.push(b'\n');
                }
                self.data
                    .extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
            }
        }
        Ok(events)
    }
}

// ------------------------------------------------------------------ Pairing

/// The text of a pairing code, scanned or pasted.
fn read_code(text: &str) -> Result<PairingCode, Problem> {
    let text = text.trim();
    if text.len() > MAX_CODE {
        return Err(Problem::BadCode);
    }
    let code: PairingCode = serde_json::from_str(text).map_err(|_| Problem::BadCode)?;
    let valid = code.version == 1
        && address(&code.address).is_ok()
        && is_id(&code.host_id)
        && valid_key(&code.public_key)
        && is_id(&code.id)
        && unhex(&code.secret).is_some_and(|secret| secret.len() == 32);
    valid.then_some(code).ok_or(Problem::BadCode)
}
/// Accepts an address only in the one spelling that the laptop signs.
fn address(address: &str) -> Result<(), Problem> {
    match crate::remote::serve_address(address) {
        Ok(same) if same == address => Ok(()),
        _ => Err(Problem::BadCode),
    }
}
/// A key nobody uses yet. It is deleted unless the pairing succeeds.
struct NewKey {
    keys: Arc<dyn KeyStore>,
    id: KeyId,
    keep: bool,
}
impl Drop for NewKey {
    fn drop(&mut self) {
        if !self.keep {
            let _ = self.keys.delete(&self.id);
        }
    }
}
/// A pairing that waits for the laptop's user. Dropping it gives up.
pub struct Pairing {
    /// The laptop shows the same six digits.
    pub digits: String,
    host: Arc<Host>,
    client: Client,
    id: String,
    laptop: Laptop,
    key: NewKey,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Paired {
    /// The laptop's ID, to open it with.
    Allowed(String),
    Refused,
    Expired,
}
impl Pairing {
    /// Uses a pairing code. `name` is what the laptop will call this phone.
    pub async fn begin(
        host: Arc<Host>,
        keys: Arc<dyn KeyStore>,
        options: Options,
        code: &str,
        name: &str,
    ) -> Result<Self, Problem> {
        let code = read_code(code)?;
        if !valid_name(name) {
            return Err(Problem::BadName);
        }
        let laptop = Laptop {
            id: code.host_id.clone(),
            public_key: code.public_key.clone(),
            name: label(&code.address),
            address: code.address.clone(),
            device_id: id(),
            key_name: id(),
            unanswered: None,
        };
        let client = client(&laptop, keys.clone(), &options)?;
        // No key is made for a machine that can't prove who it is.
        client.greet().await?;
        let (key, public) = {
            let id = client.key.clone();
            blocking(move || {
                let public = keys.create(&id).map_err(Problem::Key)?;
                let keep = false;
                Ok::<_, Problem>((NewKey { keys, id, keep }, public))
            })
            .await??
        };
        let request = PairingRequest::new(&code, &laptop.device_id, &public, name, random()?)
            .map_err(|_| Problem::BadCode)?;
        let answer = claim(&client, &code.id, &request).await?;
        // Unsigned digits could be made to match by whoever passes them on.
        answer
            .verify(&request, &code.host_id, &code.id, &client.host_key)
            .map_err(|_| Problem::NotTheLaptop)?;
        let digits = answer
            .digits(&request, &code.host_id, &code.id, &code.public_key)
            .map_err(|_| Problem::NotTheLaptop)?;
        Ok(Self {
            digits,
            host,
            client,
            id: code.id,
            laptop,
            key,
        })
    }
    /// Waits for the answer on the laptop, and records the laptop if it is yes.
    /// After an error the pairing may still go through: wait again, or drop it.
    pub async fn wait(&mut self) -> Result<Paired, Problem> {
        let target = format!("/v1/pairings/{}", self.id);
        let limits = self.client.limits.clone();
        let end = Instant::now() + limits.ask_for;
        loop {
            let status = self.client.get::<PairingStatus>(&target, MAX_SMALL).await;
            let problem = match status {
                Ok(PairingStatus { state }) => match state {
                    PairingState::Allowed => return self.finish().await,
                    PairingState::Refused => return Ok(Paired::Refused),
                    PairingState::Expired => return Ok(Paired::Expired),
                    PairingState::Waiting | PairingState::Unknown => Problem::Unanswered,
                },
                // The laptop no longer has this pairing.
                Err(Problem::Refused(ErrorCode::Unauthorized)) => return Ok(Paired::Expired),
                Err(problem) if problem.passes() => problem,
                Err(problem) => return Err(problem),
            };
            if Instant::now() >= end {
                return Err(problem);
            }
            tokio::time::sleep(limits.ask_every).await;
        }
    }
    async fn finish(&mut self) -> Result<Paired, Problem> {
        let (host, laptop) = (self.host.clone(), self.laptop.clone());
        let (keys, id) = (self.key.keys.clone(), laptop.id.clone());
        blocking(move || {
            let mut store = host.store.lock().unwrap();
            let before = store.laptop(&laptop.id).map_err(|_| Problem::Storage)?;
            store.save_laptop(&laptop).map_err(|_| Problem::Storage)?;
            drop(store);
            // Paired again: the key from last time has no use any more.
            let old = before.filter(|before| before.key_name != laptop.key_name);
            if let Some(old) = old.and_then(|old| device_key(&old).ok()) {
                let _ = keys.delete(&old);
            }
            Ok::<_, Problem>(())
        })
        .await??;
        self.key.keep = true;
        Ok(Paired::Allowed(id))
    }
}
/// Sends the proof. The laptop gives the same phone the same answer, so this
/// one request may be repeated when a reply is lost.
async fn claim(
    client: &Client,
    pairing: &str,
    request: &PairingRequest,
) -> Result<PairingAnswer, Problem> {
    let target = format!("/v1/pairings/{pairing}");
    let body = serde_json::to_vec(request).map_err(|_| Problem::BadCode)?;
    let mut tries = 0;
    loop {
        tries += 1;
        let answer = async {
            let greeting = client.greet().await?;
            let call = Call {
                method: Method::POST,
                target: &target,
                body: body.clone(),
            };
            client.answer(greeting, call, false, MAX_SMALL).await
        };
        match answer.await {
            Err(problem) if problem.passes() && tries < CLAIM_TRIES => {
                tokio::time::sleep(client.limits.first_pause).await;
            }
            other => return other,
        }
    }
}
/// What to call a laptop: the first part of its name on the tailnet.
fn label(address: &str) -> String {
    let name = name_in(address).split('.').next().unwrap_or_default();
    name.to_string()
}
fn device_key(laptop: &Laptop) -> Result<KeyId, Problem> {
    KeyId::new(KeyRole::Device, &laptop.key_name).map_err(Problem::Key)
}
fn client(laptop: &Laptop, keys: Arc<dyn KeyStore>, options: &Options) -> Result<Client, Problem> {
    address(&laptop.address)?;
    Ok(Client {
        http: http(&laptop.address, options)?,
        limits: options.limits.clone(),
        keys,
        address: laptop.address.clone(),
        host_id: laptop.id.clone(),
        host_key: unhex(&laptop.public_key).ok_or(Problem::BadCode)?,
        device: laptop.device_id.clone(),
        key: device_key(laptop)?,
        greeting: tokio::sync::Mutex::default(),
    })
}

// ----------------------------------------------------------- A paired laptop

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Connection {
    Connecting,
    Connected,
    /// What is shown stays, with its time. A task keeps running on the laptop.
    Unreachable,
    NotTheLaptop,
    OtherAccount,
    UpdatePhone,
    UpdateLaptop,
    /// The laptop doesn't know this phone, or the phone lost its key.
    PairAgain,
    /// This phone was removed on the laptop. Its key and views are gone.
    Removed,
    /// The laptop was removed on this phone.
    Forgotten,
}
impl Connection {
    /// Nothing may be shown or sent any more.
    fn over(self) -> bool {
        matches!(self, Self::Removed | Self::Forgotten)
    }
    /// What a problem says about the connection. None: nothing against it.
    fn after(problem: Problem) -> Option<Self> {
        Some(match problem {
            // It did answer, and the next request has a new greeting.
            Problem::Refused(ErrorCode::ClockSkew) => return None,
            problem if problem.passes() => Self::Unreachable,
            Problem::NotTheLaptop => Self::NotTheLaptop,
            Problem::UpdateNeeded(UpdateNeeded::Ours) => Self::UpdatePhone,
            Problem::UpdateNeeded(UpdateNeeded::Theirs) => Self::UpdateLaptop,
            Problem::Refused(ErrorCode::IdentityChanged) => Self::OtherAccount,
            Problem::Refused(ErrorCode::Revoked) => Self::Removed,
            Problem::Refused(ErrorCode::Unauthorized) | Problem::Key(_) => Self::PairAgain,
            _ => return None,
        })
    }
}
/// Why the watched task can't be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NotShown {
    /// It isn't on the laptop any more.
    Deleted,
    TooLong,
    /// The laptop doesn't let this phone see it, or gave no usable reason.
    Refused,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Delivery {
    /// It may have arrived.
    Checking,
    /// The laptop shows no sign of it. Only the user can send it again.
    NotSent,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Unanswered {
    pub id: String,
    /// The task it would stop.
    pub task: Option<String>,
    pub delivery: Delivery,
}
/// Everything the phone shows about a laptop. Kept in memory only.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub laptop: String,
    pub name: String,
    pub connection: Connection,
    pub tasks: Vec<RemoteSummary>,
    /// There are older tasks to ask for.
    pub more: bool,
    pub busy: bool,
    /// The watched task, and why there is none.
    pub task: Option<RemoteTask>,
    pub not_shown: Option<NotShown>,
    /// When the laptop last answered, by this phone's clock.
    pub updated_at: Option<u64>,
    pub unanswered: Option<Unanswered>,
}
impl View {
    /// What to offer for the watched task: nothing that couldn't be delivered.
    pub fn actions(&self) -> Actions {
        match &self.task {
            Some(task) if self.connection == Connection::Connected => task.actions(),
            _ => Actions::default(),
        }
    }
}
/// One paired laptop. Dropping it closes the stream; the laptop's task goes on.
pub struct Companion {
    link: Arc<Link>,
    watching: Mutex<Watching>,
}
#[derive(Default)]
struct Watching {
    task: Option<String>,
    stream: Option<JoinHandle<()>>,
    suspended: bool,
}
impl Drop for Companion {
    fn drop(&mut self) {
        self.stop(&mut self.watching.lock().unwrap());
    }
}
impl Companion {
    /// Ends the stream. An aborted one can still be running for a moment, so it
    /// also loses its right to change what is shown.
    fn stop(&self, watching: &mut Watching) {
        self.link.stream.fetch_add(1, Ordering::SeqCst);
        if let Some(stream) = watching.stream.take() {
            stream.abort();
        }
    }
    /// Opens a laptop this phone is paired with. Sends nothing yet.
    pub async fn open(
        host: Arc<Host>,
        keys: Arc<dyn KeyStore>,
        options: Options,
        laptop: &str,
    ) -> Result<Self, Problem> {
        let (records, id) = (host.clone(), laptop.to_string());
        let laptop = blocking(move || records.store.lock().unwrap().laptop(&id)).await?;
        let laptop = laptop
            .map_err(|_| Problem::Storage)?
            .ok_or(Problem::NotPaired)?;
        let view = View {
            laptop: laptop.id.clone(),
            name: laptop.name.clone(),
            connection: Connection::Connecting,
            tasks: Vec::new(),
            more: false,
            busy: false,
            task: None,
            not_shown: None,
            updated_at: None,
            unanswered: laptop
                .unanswered
                .as_ref()
                .map(|operation| shown(operation, Delivery::Checking)),
        };
        let link = Link {
            host,
            client: client(&laptop, keys, &options)?,
            view: watch::Sender::new(view),
            listing: tokio::sync::Mutex::default(),
            operating: tokio::sync::Mutex::default(),
            stream: AtomicU64::new(0),
        };
        Ok(Self {
            link: Arc::new(link),
            watching: Mutex::default(),
        })
    }
    pub fn view(&self) -> watch::Receiver<View> {
        self.link.view.subscribe()
    }
    /// Loads the newest tasks, and asks about an unanswered request.
    pub async fn refresh(&self) -> Result<(), Problem> {
        self.link.refresh().await
    }
    /// Loads the next older tasks.
    pub async fn older(&self) -> Result<(), Problem> {
        self.link.older().await
    }
    /// Shows a task and keeps it current, through lost connections too.
    pub fn watch(&self, task: &str) -> Result<(), Problem> {
        if !is_id(task) {
            return Err(Problem::Refused(ErrorCode::Invalid));
        }
        let mut watching = self.watching.lock().unwrap();
        self.stop(&mut watching);
        watching.task = Some(task.into());
        self.link.update(|view| {
            view.not_shown = None;
            view.task = view.task.take().filter(|t| t.summary.id == task);
        });
        if !watching.suspended {
            let number = self.link.stream.load(Ordering::SeqCst);
            watching.stream = Some(tokio::spawn(self.link.clone().follow(task.into(), number)));
        }
        Ok(())
    }
    pub fn unwatch(&self) {
        let mut watching = self.watching.lock().unwrap();
        self.stop(&mut watching);
        watching.task = None;
        self.link.update(|view| {
            view.task = None;
            view.not_shown = None;
        });
    }
    /// The app leaves the foreground, where its connections don't survive.
    pub fn suspend(&self) {
        let mut watching = self.watching.lock().unwrap();
        watching.suspended = true;
        self.stop(&mut watching);
    }
    /// The app is back: greets the laptop, reloads the list and watches again.
    pub async fn resume(&self) -> Result<(), Problem> {
        self.link
            .update(|view| view.connection = Connection::Connecting);
        self.watching.lock().unwrap().suspended = false;
        let refreshed = self.link.refresh().await;
        let task = {
            let watching = self.watching.lock().unwrap();
            // Suspended again meanwhile, or already watching something new.
            let idle = !watching.suspended && watching.stream.is_none();
            watching.task.clone().filter(|_| idle)
        };
        if let Some(task) = task {
            self.watch(&task)?;
        }
        refreshed
    }
    /// Stops a task. When no answer came, the view says whether it is known to
    /// have arrived, and nothing is sent again without `send_again`.
    pub async fn cancel(&self, task: &str) -> Result<RemoteTask, Problem> {
        if !is_id(task) {
            return Err(Problem::Refused(ErrorCode::Invalid));
        }
        let _operating = self.link.operating.lock().await;
        let target = format!("/v1/tasks/{task}/cancel");
        let operation = match self.link.unanswered().await? {
            // The user asked for the same thing again.
            Some(before) if before.target == target => before,
            Some(_) => return Err(Problem::Unsettled),
            None => Operation {
                id: id(),
                target,
                body: String::new(),
                created_at: now(),
            },
        };
        self.link.deliver(operation).await
    }
    /// The user chose to send an unanswered request again.
    pub async fn send_again(&self, operation: &str) -> Result<RemoteTask, Problem> {
        let _operating = self.link.operating.lock().await;
        let shown = self.link.view.borrow().unanswered.clone();
        let not_sent = shown.is_some_and(|u| u.delivery == Delivery::NotSent);
        let stored = self.link.unanswered().await?;
        let stored = stored.filter(|stored| stored.id == operation && not_sent);
        self.link.deliver(stored.ok_or(Problem::Unsettled)?).await
    }
    /// The user chose not to.
    pub async fn dismiss(&self, operation: &str) -> Result<(), Problem> {
        let _operating = self.link.operating.lock().await;
        let stored = self.link.unanswered().await?;
        if stored.is_some_and(|stored| stored.id == operation) {
            self.link.record(None).await?;
        }
        Ok(())
    }
    /// Removes the laptop from this phone, and asks it to do the same. False
    /// means that the laptop still lists this phone.
    pub async fn forget(&self) -> Result<bool, Problem> {
        self.unwatch();
        let _operating = self.link.operating.lock().await;
        let told = match self.link.client.greet().await {
            Ok(greeting) => {
                let call = Call {
                    method: Method::DELETE,
                    target: "/v1/device",
                    body: Vec::new(),
                };
                let sent = self.link.client.send(greeting, call, true).await;
                matches!(sent, Ok(_) | Err(Problem::Refused(ErrorCode::Revoked)))
            }
            Err(_) => false,
        };
        self.link.wipe(Connection::Forgotten).await?;
        Ok(told)
    }
}
fn shown(operation: &Operation, delivery: Delivery) -> Unanswered {
    Unanswered {
        id: operation.id.clone(),
        task: cancelled(&operation.target).map(Into::into),
        delivery,
    }
}
/// The task a request asks to stop.
fn cancelled(target: &str) -> Option<&str> {
    target.strip_prefix("/v1/tasks/")?.strip_suffix("/cancel")
}

/// The record of this very pairing, not of a later one with the same laptop.
fn pairing(store: &Store, laptop: &str, device: &str) -> Result<Laptop, Problem> {
    let laptop = store.laptop(laptop).map_err(|_| Problem::Storage)?;
    let laptop = laptop.filter(|laptop| laptop.device_id == device);
    laptop.ok_or(Problem::NotPaired)
}

struct Link {
    host: Arc<Host>,
    client: Client,
    view: watch::Sender<View>,
    /// One list request at a time, so an old page can't replace a newer one.
    listing: tokio::sync::Mutex<()>,
    /// One request that changes something at a time.
    operating: tokio::sync::Mutex<()>,
    /// The number of the stream that may change what is shown.
    stream: AtomicU64,
}
impl Link {
    /// Changes what is shown. Once the pairing is over, a late answer can't
    /// bring anything back.
    fn update(&self, change: impl FnOnce(&mut View)) {
        self.view.send_if_modified(|view| {
            let live = !view.connection.over();
            if live {
                change(view);
            }
            live
        });
    }
    fn live(&self) -> Result<(), Problem> {
        if self.view.borrow().connection.over() {
            return Err(Problem::NotPaired);
        }
        Ok(())
    }
    /// Changes what is shown on behalf of a stream, unless it was replaced.
    /// The number is read while the view is locked, and it moves before the view
    /// is changed for the next stream, so nothing old comes after that.
    fn show(&self, stream: u64, change: impl FnOnce(&mut View)) {
        self.update(|view| {
            if self.stream.load(Ordering::SeqCst) == stream {
                change(view);
            }
        });
    }
    /// The laptop answered.
    fn heard(&self, change: impl FnOnce(&mut View)) {
        self.update(|view| {
            view.connection = Connection::Connected;
            view.updated_at = Some(now());
            change(view);
        });
    }
    /// Shows what a problem means, and passes it on.
    async fn learn<T>(&self, result: Result<T, Problem>) -> Result<T, Problem> {
        if let Err(problem) = result {
            match Connection::after(problem) {
                Some(Connection::Removed) => {
                    // If something can't be deleted now, the record stays, and
                    // the laptop says the same the next time.
                    let _ = self.wipe(Connection::Removed).await;
                }
                Some(connection) => self.update(|view| view.connection = connection),
                None if matches!(problem, Problem::Refused(_) | Problem::TooLarge) => {
                    self.heard(|_| {});
                }
                None => {}
            }
        }
        result
    }
    /// Deletes the key, the record and everything shown.
    async fn wipe(&self, why: Connection) -> Result<(), Problem> {
        self.update(|view| {
            view.connection = why;
            view.tasks.clear();
            view.more = false;
            view.busy = false;
            view.task = None;
            view.not_shown = None;
            view.updated_at = None;
            view.unanswered = None;
        });
        let (host, keys) = (self.host.clone(), self.client.keys.clone());
        let (id, device) = (self.client.host_id.clone(), self.client.device.clone());
        let key = self.client.key.clone();
        blocking(move || {
            // The key first. If that fails, the record stays and says which
            // key is left, and the next try starts from there.
            keys.delete(&key).map_err(Problem::Key)?;
            let mut store = host.store.lock().unwrap();
            match pairing(&store, &id, &device) {
                Ok(_) => store.forget_laptop(&id).map_err(|_| Problem::Storage),
                Err(Problem::NotPaired) => Ok(()),
                Err(problem) => Err(problem),
            }
        })
        .await?
    }

    async fn refresh(&self) -> Result<(), Problem> {
        {
            let _listing = self.listing.lock().await;
            self.live()?;
            let page = self.client.get::<RemoteTasks>("/v1/tasks", MAX_LIST).await;
            let page = self.learn(page).await?;
            self.heard(|view| {
                view.tasks = page.tasks;
                view.more = page.more;
                view.busy = page.busy;
            });
        }
        // A request on its way now is looked after by the one who sends it.
        let Ok(_operating) = self.operating.try_lock() else {
            return Ok(());
        };
        self.check().await.map(|_| ())
    }
    async fn older(&self) -> Result<(), Problem> {
        let _listing = self.listing.lock().await;
        self.live()?;
        let last = self.view.borrow().tasks.last().map(|t| t.id.clone());
        let Some(last) = last.filter(|id| is_id(id)) else {
            return Ok(());
        };
        let target = format!("/v1/tasks?before={last}");
        let page = self.client.get::<RemoteTasks>(&target, MAX_LIST).await;
        let page = self.learn(page).await?;
        self.heard(|view| {
            view.tasks.extend(page.tasks);
            view.more = page.more;
            view.busy = page.busy;
        });
        Ok(())
    }

    // ------------------------------------------------- Unanswered requests

    async fn unanswered(&self) -> Result<Option<Operation>, Problem> {
        self.live()?;
        let (id, device) = (self.client.host_id.clone(), self.client.device.clone());
        let host = self.host.clone();
        let laptop = blocking(move || pairing(&host.store.lock().unwrap(), &id, &device)).await?;
        Ok(laptop?.unanswered)
    }
    /// Saves the request that is about to be sent, or that it is settled.
    async fn record(&self, operation: Option<Operation>) -> Result<(), Problem> {
        let view = operation.as_ref().map(|o| shown(o, Delivery::Checking));
        let (id, device) = (self.client.host_id.clone(), self.client.device.clone());
        let host = self.host.clone();
        blocking(move || {
            let mut store = host.store.lock().unwrap();
            let mut laptop = pairing(&store, &id, &device)?;
            laptop.unanswered = operation;
            store.save_laptop(&laptop).map_err(|_| Problem::Storage)
        })
        .await??;
        self.update(|shown| shown.unanswered = view);
        Ok(())
    }
    /// Sends a request once. It is saved before that, and the record goes only
    /// when the laptop says what became of it.
    async fn deliver(&self, operation: Operation) -> Result<RemoteTask, Problem> {
        let task = cancelled(&operation.target).ok_or(Problem::Unsettled)?;
        let greeting = self.learn(self.client.greet().await).await?;
        self.record(Some(operation.clone())).await?;
        let call = Call {
            method: Method::POST,
            target: &operation.target,
            body: operation.body.clone().into_bytes(),
        };
        let answer = self.client.answer(greeting, call, true, MAX_TASK).await;
        let answer = answer.and_then(|answer| same_task(answer, task));
        match self.learn(answer).await {
            Ok(answer) => {
                self.record(None).await?;
                self.stopped(&answer);
                Ok(answer)
            }
            // The record went with the pairing.
            Err(problem) if self.live().is_err() => Err(problem),
            Err(problem) if problem.says_not_done() => {
                self.record(None).await?;
                Err(problem)
            }
            // The laptop may have it. Ask, but don't send it again.
            Err(problem) => match self.check().await {
                Ok(Some(answer)) => Ok(answer),
                _ => Err(problem),
            },
        }
    }
    /// Asks the laptop what became of an unanswered request. Returns the task
    /// if there was one and it arrived.
    async fn check(&self) -> Result<Option<RemoteTask>, Problem> {
        let Some(operation) = self.unanswered().await? else {
            return Ok(None);
        };
        let Some(id) = cancelled(&operation.target) else {
            return Ok(None);
        };
        let task = match self.learn(self.client.task(id).await).await {
            Err(Problem::Refused(ErrorCode::NotFound | ErrorCode::Deleted)) => {
                self.record(None).await?;
                return Ok(None);
            }
            other => other?,
        };
        use RemoteState::*;
        let ended = matches!(
            task.summary.state,
            Cancelling | Cancelled | Completed | Failed | Interrupted
        );
        if ended {
            self.record(None).await?;
            self.stopped(&task);
            return Ok(Some(task));
        }
        let view = shown(&operation, Delivery::NotSent);
        self.heard(|shown| shown.unanswered = Some(view));
        Ok(None)
    }
    /// Updates the list. A watched task is left to its stream, whose changes
    /// only fit what that stream sent before.
    fn stopped(&self, task: &RemoteTask) {
        self.heard(|view| listed(view, &task.summary));
    }

    // -------------------------------------------------------------- Watching

    async fn follow(self: Arc<Self>, task: String, number: u64) {
        let limits = &self.client.limits;
        let mut pause = limits.first_pause;
        let mut lost = false;
        loop {
            // After a gap, the list and an unanswered request come first.
            let ended = if lost { self.refresh().await } else { Ok(()) };
            let ended = match ended {
                Ok(()) => self.stream(&task, number, &mut pause).await,
                problem => problem,
            };
            lost = ended.is_err();
            if let Err(problem) = self.learn(ended).await {
                if !problem.passes() {
                    let why = match problem {
                        Problem::Refused(ErrorCode::NotFound | ErrorCode::Deleted) => {
                            NotShown::Deleted
                        }
                        Problem::TooLarge => NotShown::TooLong,
                        _ => NotShown::Refused,
                    };
                    // With the connection itself in doubt, what was loaded
                    // stays, marked with its time.
                    if Connection::after(problem).is_none() {
                        self.show(number, |view| {
                            view.task = None;
                            view.not_shown = Some(why);
                        });
                    }
                    return;
                }
            }
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(limits.last_pause);
        }
    }
    /// Shows one stream until it ends. `Ok` means it ended as streams do, or
    /// no longer fits what is shown; opening another starts from a full view.
    async fn stream(&self, task: &str, number: u64, pause: &mut Duration) -> Result<(), Problem> {
        self.live()?;
        let limits = &self.client.limits;
        let target = format!("/v1/tasks/{task}/stream");
        let mut response = self.client.open(&target).await?;
        let end = tokio::time::Instant::now() + limits.stream;
        let mut events = Events::default();
        let mut current: Option<RemoteTask> = None;
        let mut size = 0;
        loop {
            let wait = limits.silence.min(end - tokio::time::Instant::now());
            if wait.is_zero() {
                return Ok(());
            }
            let chunk = timeout(wait, response.chunk()).await;
            let chunk = chunk.map_err(|_| Problem::Unanswered)?;
            let Some(chunk) = chunk.map_err(|_| Problem::Unanswered)? else {
                // Ended without showing the task: not a stream at all.
                return current.map(|_| ()).ok_or(Problem::Unanswered);
            };
            for event in events.push(&chunk)? {
                let length = event.len();
                match json(event)? {
                    RemoteUpdate::Task(whole) => {
                        current = Some(same_task(whole, task)?);
                        size = length;
                        *pause = limits.first_pause;
                    }
                    update => {
                        size += length;
                        let current = current.as_mut().ok_or(Problem::Unanswered)?;
                        if !current.apply(update) {
                            return Ok(());
                        }
                    }
                }
                if size > MAX_TASK {
                    return Err(Problem::TooLarge);
                }
            }
            // Heartbeats count too: they show that the laptop is there.
            if let Some(current) = &current {
                self.show(number, |view| {
                    view.connection = Connection::Connected;
                    view.updated_at = Some(now());
                    listed(view, &current.summary);
                    view.task = Some(current.clone());
                });
            }
        }
    }
}
fn listed(view: &mut View, summary: &RemoteSummary) {
    if let Some(row) = view.tasks.iter_mut().find(|t| t.id == summary.id) {
        *row = summary.clone();
    }
}
#[cfg(test)]
#[path = "companion_tests.rs"]
mod tests;
