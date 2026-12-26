//! The phone's side of phone access: pairs with a laptop, and lists, watches,
//! starts and stops the tasks there. The design is in docs/device-pairing.md.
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
    devices::{unseen, valid_key, valid_name, Laptop, Operation},
    host::Host,
    keys::{Consent, KeyError, KeyId, KeyRole, KeyStore, PublicKey},
    remote::{
        hex, is_id, unhex, Actions, Authorization, ErrorCode, Hello, HelloRequest, KeyChange,
        KeyChanged, PairingAnswer, PairingCode, PairingRequest, PairingState, PairingStatus,
        RemoteApproval, RemoteChanged, RemoteError, RemoteFolder, RemoteFolders, RemoteRevoked,
        RemoteState, RemoteSubmit, RemoteSummary, RemoteTask, RemoteTasks, RemoteUpdate, Request,
        UpdateNeeded, PROTOCOL,
    },
    review::Review,
    store::Store,
};
use reqwest::{header, Method, Response, StatusCode};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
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
/// How much time after a greeting is added when signing. So the laptop refuses a
/// request that waited for long, and it is known when one can't arrive any more.
const MAX_AGE: Duration = Duration::from_secs(10);
/// How many pages of 50 to look through for one task.
const MAX_PAGES: usize = 20;
/// How many folders to offer, and how much of a name to show.
const MAX_FOLDERS: usize = 100;
const MAX_LABEL: usize = 300;

#[derive(Clone, Debug)]
pub struct Limits {
    pub connect: Duration,
    /// A greeting, with asking again while the laptop is busy. Other requests
    /// wait for it, so it is shorter than the rest.
    pub greeting: Duration,
    /// For an answer to begin, and then for one that isn't a stream to end.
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
    /// How long digits to compare are shown without a newer answer that this
    /// phone's approval key still waits.
    pub digits: Duration,
    /// How long the question before Face ID may stay open.
    pub question: Duration,
    /// How often to repeat a decision about a note that has no answer.
    pub repeat: Duration,
    /// How long the laptop may still accept a signed request that was held up
    /// on the way: its own 60 seconds, `MAX_AGE`, and some more to be sure.
    pub valid: Duration,
    /// How long to try to tell a laptop that this phone is leaving.
    pub goodbye: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            greeting: Duration::from_secs(10),
            answer: Duration::from_secs(30),
            silence: Duration::from_secs(40),
            stream: Duration::from_secs(660),
            first_pause: Duration::from_secs(1),
            last_pause: Duration::from_secs(30),
            ask_every: Duration::from_secs(1),
            ask_for: Duration::from_secs(150),
            digits: Duration::from_secs(8),
            question: crate::keys::QUESTION,
            repeat: Duration::from_secs(5),
            valid: Duration::from_secs(75),
            goodbye: Duration::from_secs(5),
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
    /// Stands in for Tailscale Serve, which the Simulator can't use: requests go
    /// straight to the gateway's port on the same machine, with the headers that
    /// Serve would add. The address, the pinned key and every signature stay the
    /// same, and the laptop has no exception for it. No other app build has this.
    #[cfg(any(test, all(debug_assertions, target_os = "ios", target_abi = "sim")))]
    pub loopback: Option<u16>,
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
    /// The user wasn't there to approve, or the key for approving can't be
    /// used. Nothing was approved.
    ApprovalKey(KeyError),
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
    /// A new device key would end the approval key's request on the laptop.
    ApprovalWaiting,
    /// A change of the device key isn't finished. Finishing it would end the
    /// offer of an approval key.
    Renewing,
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
    /// The same, except in the Simulator.
    base: String,
    host_id: String,
    host_key: Vec<u8>,
    device: String,
    key: Mutex<DeviceKeys>,
    /// One greeting at a time: all the phones of one Tailscale login share the
    /// laptop's six places for greetings.
    greeting: tokio::sync::Mutex<()>,
}
/// This phone's keys for a laptop.
struct DeviceKeys {
    /// Signs requests.
    used: KeyId,
    /// The other one, while a change of the key is unanswered. The laptop takes
    /// one of the two, and only its signed answer says which.
    other: Option<KeyId>,
}
/// An answer, and the nonce of the request it is for.
struct Answered {
    response: Response,
    nonce: Option<[u8; 16]>,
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
    #[cfg(any(test, all(debug_assertions, target_os = "ios", target_abi = "sim")))]
    let builder = match options.loopback {
        None => builder,
        Some(_) => {
            let host = address.strip_prefix("https://").unwrap_or_default();
            let host = header::HeaderValue::from_str(host).map_err(|_| Problem::BadCode)?;
            let login = header::HeaderValue::from_static("simulator@example.invalid");
            let serve = [
                (header::HOST, host),
                (
                    header::HeaderName::from_static("tailscale-user-login"),
                    login,
                ),
            ];
            builder
                .https_only(false)
                .default_headers(serve.into_iter().collect())
        }
    };
    let _ = address;
    builder.build().map_err(|_| Problem::Unreachable)
}
/// Where requests for an address go, which is that address.
fn base(address: &str, options: &Options) -> String {
    #[cfg(any(test, all(debug_assertions, target_os = "ios", target_abi = "sim")))]
    if let Some(port) = options.loopback {
        return format!("http://127.0.0.1:{port}");
    }
    let _ = options;
    address.into()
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
        timeout(self.limits.greeting, self.ask_to_greet())
            .await
            .map_err(|_| Problem::Unreachable)?
    }
    async fn ask_to_greet(&self) -> Result<Greeting, Problem> {
        let mut tries = 0;
        let (request, response) = loop {
            tries += 1;
            let request = HelloRequest {
                nonce: hex(&random::<16>()?),
            };
            let sent = self
                .http
                .post(format!("{}/v1/hello", self.base))
                .json(&request)
                .send()
                .await;
            // Other devices can use up the laptop's few places for greetings.
            // It then says so or closes the connection, for which Serve sends
            // an error of its own. Nothing that matters has been sent yet, so
            // asking again is safe.
            let busy = match &sent {
                Ok(response) => matches!(
                    response.status(),
                    StatusCode::TOO_MANY_REQUESTS | StatusCode::BAD_GATEWAY
                ),
                Err(error) => !error.is_connect() && !error.is_timeout(),
            };
            if !busy || tries >= BUSY_TRIES {
                break (request, sent.map_err(|_| Problem::Unreachable)?);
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
        let key = signed.then(|| self.key());
        self.send_with(greeting, call, key.as_ref()).await
    }
    async fn send_with(
        &self,
        greeting: Greeting,
        call: Call<'_>,
        key: Option<&KeyId>,
    ) -> Result<Response, Problem> {
        let answered = self.exchange(greeting, call, key).await?;
        if answered.response.status() == StatusCode::OK {
            return Ok(answered.response);
        }
        let (code, _) = self.refusal(answered, MAX_SMALL).await?;
        Err(Problem::Refused(code))
    }
    /// The key that signs requests now.
    fn key(&self) -> KeyId {
        self.key.lock().unwrap().used.clone()
    }
    /// Another key to try after the laptop refused this one: the one in use, if
    /// that changed meanwhile, or the other one of an unanswered change.
    fn key_besides(&self, tried: &KeyId) -> Option<KeyId> {
        let keys = self.key.lock().unwrap();
        if keys.used != *tried {
            return Some(keys.used.clone());
        }
        keys.other.clone()
    }
    fn all_keys(&self) -> Vec<KeyId> {
        self.key.lock().unwrap().all()
    }
    /// The laptop took this key.
    fn prefer(&self, key: &KeyId) {
        let mut keys = self.key.lock().unwrap();
        if keys.other.as_ref() == Some(key) {
            let used = std::mem::replace(&mut keys.used, key.clone());
            keys.other = Some(used);
        }
    }
    /// The laptop's reason for not doing something, and all that it said.
    async fn refusal(
        &self,
        answered: Answered,
        limit: usize,
    ) -> Result<(ErrorCode, Vec<u8>), Problem> {
        let Answered { response, nonce } = answered;
        // A redirect ends here as well: it isn't an answer.
        if !response.status().is_client_error() && !response.status().is_server_error() {
            return Err(Problem::Unanswered);
        }
        let body = timeout(self.limits.answer, read(response, limit)).await;
        let body = body
            .map_err(|_| Problem::Unanswered)?
            .map_err(|_| Problem::Unanswered)?;
        let error: RemoteError = serde_json::from_slice(&body).map_err(|_| Problem::Unanswered)?;
        // This one ends the pairing, so it needs the laptop's signature.
        // Without it, it is nobody's answer.
        if error.code == ErrorCode::Revoked {
            let revoked: RemoteRevoked = json(body.clone())?;
            let nonce = nonce.ok_or(Problem::Unanswered)?;
            revoked
                .verify(&self.host_id, &self.device, &nonce, &self.host_key)
                .map_err(|_| Problem::Unanswered)?;
        }
        Ok((error.code, body))
    }
    /// Sends a message, once. Only a changed conversation comes with an error
    /// that is larger than a few words.
    async fn submit(&self, greeting: Greeting, body: &str) -> Result<Submitted, Problem> {
        let call = Call {
            method: Method::POST,
            target: SUBMIT,
            body: body.as_bytes().to_vec(),
        };
        let answered = self.exchange(greeting, call, Some(&self.key())).await?;
        if answered.response.status() == StatusCode::OK {
            let body = timeout(self.limits.answer, read(answered.response, MAX_TASK)).await;
            return json(body.map_err(|_| Problem::Unanswered)??).map(Submitted::Started);
        }
        let (code, body) = self.refusal(answered, MAX_TASK).await?;
        if code == ErrorCode::ConversationChanged {
            if let Ok(changed) = json::<RemoteChanged>(body) {
                return Ok(Submitted::Changed(changed.task));
            }
        }
        Err(Problem::Refused(code))
    }
    async fn exchange(
        &self,
        greeting: Greeting,
        call: Call<'_>,
        key: Option<&KeyId>,
    ) -> Result<Answered, Problem> {
        let url = format!("{}{}", self.base, call.target);
        let mut request = self.http.request(call.method.clone(), url);
        let mut nonce = None;
        if let Some(key) = key {
            let authorization = self.sign(greeting, &call, key).await?;
            request = request.header(header::AUTHORIZATION, authorization.header());
            nonce = Some(authorization.nonce);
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
        Ok(Answered { response, nonce })
    }
    /// A short wait of random length, so that two phones don't keep meeting.
    async fn pause(&self) -> Result<(), Problem> {
        let part = f64::from(random::<1>()?[0]) / 255.0;
        tokio::time::sleep(self.limits.first_pause.mul_f64(0.25 + part / 2.0)).await;
        Ok(())
    }
    async fn sign(
        &self,
        greeting: Greeting,
        call: &Call<'_>,
        key: &KeyId,
    ) -> Result<Authorization, Problem> {
        let (keys, key) = (self.keys.clone(), key.clone());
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
            let ts = ts.saturating_add(greeting.at.elapsed().min(MAX_AGE).as_millis() as u64);
            let sign = |text: &[u8]| keys.sign(&key, text, Consent::NotNeeded);
            Authorization::sign(&request, &device, ts, nonce, sign).map_err(Problem::Key)
        })
        .await?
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
    /// slept between the greeting and the request, or was too busy. After an
    /// unanswered change of the key, the other key is tried as well.
    async fn open(&self, target: &str) -> Result<Response, Problem> {
        let mut key = self.key();
        let mut changed = false;
        let mut tries = 0;
        loop {
            tries += 1;
            let greeting = self.greet().await?;
            let sent = self.send_with(greeting, Call::get(target), Some(&key));
            match sent.await {
                Err(Problem::Refused(ErrorCode::Unauthorized)) if !changed => {
                    let other = self.key_besides(&key);
                    key = other.ok_or(Problem::Refused(ErrorCode::Unauthorized))?;
                    (changed, tries) = (true, 0);
                }
                Err(Problem::Refused(ErrorCode::ClockSkew)) if tries == 1 => {}
                Err(Problem::Refused(ErrorCode::TooManyRequests)) if tries < BUSY_TRIES => {
                    self.pause().await?;
                }
                Err(Problem::Refused(ErrorCode::Unauthorized)) => {
                    return Err(Problem::Refused(ErrorCode::Unauthorized));
                }
                other => {
                    // Only an answer shows that the laptop took the key.
                    if matches!(other, Ok(_) | Err(Problem::Refused(_))) {
                        self.prefer(&key);
                    }
                    return other;
                }
            }
        }
    }
    /// Asks the laptop to take `new` in place of the phone's key, once. Asking
    /// again is safe for as long as it is the same key.
    async fn change_key(&self, new: &KeyId) -> Result<(), Problem> {
        let (keys, id) = (self.keys.clone(), new.clone());
        let (host, device) = (self.host_id.clone(), self.device.clone());
        let change = blocking(move || {
            let public = keys.public_key(&id).map_err(Problem::Key)?;
            let sign = |text: &[u8]| keys.sign(&id, text, Consent::NotNeeded);
            KeyChange::new(&host, &device, &public, sign).map_err(Problem::Key)
        })
        .await??;
        let body = serde_json::to_vec(&change).map_err(|_| Problem::Storage)?;
        let mut key = self.key();
        let mut tried = false;
        loop {
            let greeting = self.greet().await?;
            let call = Call {
                method: Method::POST,
                target: "/v1/device/keys",
                body: body.clone(),
            };
            let answered = self.exchange(greeting, call, Some(&key)).await?;
            if answered.response.status() == StatusCode::OK {
                let read = timeout(self.limits.answer, read(answered.response, MAX_SMALL)).await;
                let read = read.map_err(|_| Problem::Unanswered)?;
                let changed: KeyChanged = json(read.map_err(|_| Problem::Unanswered)?)?;
                let nonce = answered.nonce.ok_or(Problem::Unanswered)?;
                let signed = changed.verify(&self.host_id, &self.device, &nonce, &self.host_key);
                let same = changed.public_key == change.public_key;
                return (signed.is_ok() && same)
                    .then_some(())
                    .ok_or(Problem::Unanswered);
            }
            let (code, _) = self.refusal(answered, MAX_SMALL).await?;
            if code != ErrorCode::Unauthorized {
                self.prefer(&key);
                return Err(Problem::Refused(code));
            }
            // An earlier copy may have arrived. Then the new key is the phone's.
            match self.key_besides(&key) {
                Some(other) if !tried => (key, tried) = (other, true),
                _ => return Err(Problem::Refused(code)),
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
/// The endpoint that takes messages.
const SUBMIT: &str = "/v1/tasks";
/// The laptop's answer to a message.
enum Submitted {
    Started(RemoteTask),
    /// Nothing was stored. This is the conversation as it is now.
    Changed(RemoteTask),
}
/// What became of a request that the user sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Sent {
    /// The task to show. None: it arrived, but is too long for this phone.
    pub task: Option<String>,
    /// The message was not sent, because the conversation has changed. The task
    /// is the newest one there.
    pub changed: bool,
}
/// The message in a saved request. None: it is another kind of request.
fn message_in(operation: &Operation) -> Option<RemoteSubmit> {
    let message = (operation.target == SUBMIT).then_some(&operation.body)?;
    serde_json::from_str(message).ok()
}
/// Whether a task can be the answer to this message.
fn answers(task: &RemoteTask, message: &RemoteSubmit) -> bool {
    let conversation = message.conversation_id.as_ref();
    is_id(&task.summary.id) && conversation.is_none_or(|id| *id == task.summary.conversation_id)
}
/// Whether the laptop knows that this phone left.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Told {
    Yes,
    /// It still lists this phone.
    No,
    /// It may have been told, but the answer was lost.
    Unknown,
}
impl Client {
    /// A task's state, even if its conversation is too long for this phone.
    async fn state_of(&self, id: &str) -> Result<RemoteSummary, Problem> {
        match self.task(id).await {
            Err(Problem::TooLarge) => {}
            other => return other.map(|task| task.summary),
        }
        let mut target = "/v1/tasks".to_string();
        for _ in 0..MAX_PAGES {
            let mut page: RemoteTasks = self.get(&target, MAX_LIST).await?;
            if let Some(at) = page.tasks.iter().position(|task| task.id == id) {
                return Ok(page.tasks.swap_remove(at));
            }
            match page.tasks.last() {
                Some(last) if page.more && is_id(&last.id) => {
                    target = format!("/v1/tasks?before={}", last.id);
                }
                _ => break,
            }
        }
        Err(Problem::TooLarge)
    }
    /// Asks the laptop to remove this phone. Tried once with each key it may
    /// know, and not for long.
    async fn leave(&self) -> Told {
        let key = self.key();
        match self.leave_with(&key).await {
            Err(()) => {}
            Ok(told) => return told,
        }
        // `unauthorized` isn't signed, and it is no proof that the phone is off
        // the list.
        let Some(other) = self.key_besides(&key) else {
            return Told::Unknown;
        };
        self.leave_with(&other).await.unwrap_or(Told::Unknown)
    }
    /// An error means that the laptop doesn't know this key.
    async fn leave_with(&self, key: &KeyId) -> Result<Told, ()> {
        let Ok(Ok(greeting)) = timeout(self.limits.goodbye, self.greet()).await else {
            return Ok(Told::No);
        };
        let call = Call {
            method: Method::DELETE,
            target: "/v1/device",
            body: Vec::new(),
        };
        let sent = self.send_with(greeting, call, Some(key));
        Ok(match timeout(self.limits.goodbye, sent).await {
            // It was removed before.
            Ok(Ok(_) | Err(Problem::Refused(ErrorCode::Revoked))) => Told::Yes,
            Ok(Err(Problem::Refused(ErrorCode::Unauthorized))) => return Err(()),
            Ok(Err(problem)) if problem.says_not_done() => Told::No,
            _ => Told::Unknown,
        })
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
/// The ID of the laptop a pairing code is from.
pub fn laptop_in(code: &str) -> Result<String, Problem> {
    read_code(code).map(|code| code.host_id)
}
/// Accepts an address only in the one spelling that the laptop signs.
fn address(address: &str) -> Result<(), Problem> {
    match crate::remote::serve_address(address) {
        Ok(same) if same == address => Ok(()),
        _ => Err(Problem::BadCode),
    }
}
/// A key nobody uses yet. It is deleted unless its name is saved.
struct NewKey {
    keys: Arc<dyn KeyStore>,
    id: KeyId,
    keep: AtomicBool,
}
impl NewKey {
    fn create(keys: Arc<dyn KeyStore>, id: KeyId) -> Result<(Arc<Self>, PublicKey), Problem> {
        let public = keys.create(&id).map_err(Problem::Key)?;
        let keep = AtomicBool::new(false);
        Ok((Arc::new(Self { keys, id, keep }), public))
    }
}
impl Drop for NewKey {
    fn drop(&mut self) {
        if !self.keep.load(Ordering::SeqCst) {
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
    options: Options,
    /// Shared with the work that saves the pairing, which goes on if nobody
    /// waits for it any more.
    key: Arc<NewKey>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Paired {
    Allowed {
        /// The laptop's ID, to open it with.
        laptop: String,
        /// This phone was paired before, and the laptop may still list it from
        /// then as well. The user can remove that entry there.
        listed_twice: bool,
    },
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
            next_key_name: None,
            approval_key_names: Vec::new(),
            approval_key_offer: None,
            unanswered: None,
        };
        let client = client(&laptop, keys.clone(), &options)?;
        // No key is made for a machine that can't prove who it is.
        client.greet().await?;
        let (key, public) = {
            let id = client.key();
            blocking(move || NewKey::create(keys, id)).await??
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
            options,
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
                // The laptop no longer has this pairing: it was restarted, or
                // began another one. The user may have allowed this one first.
                Err(Problem::Refused(ErrorCode::Unauthorized)) => match self.is_paired().await {
                    Ok(true) => return self.finish().await,
                    Ok(false) => return Ok(Paired::Expired),
                    Err(problem) if problem.passes() => problem,
                    Err(problem) => return Err(problem),
                },
                Err(problem) if problem.passes() => problem,
                Err(problem) => return Err(problem),
            };
            if Instant::now() >= end {
                return Err(problem);
            }
            tokio::time::sleep(limits.ask_every).await;
        }
    }
    /// Whether the laptop accepts the new key for more than pairing.
    async fn is_paired(&self) -> Result<bool, Problem> {
        match self.client.open("/v1/tasks").await {
            Ok(_) | Err(Problem::Refused(ErrorCode::Forbidden)) => Ok(true),
            Err(Problem::Refused(ErrorCode::Unauthorized)) => Ok(false),
            Err(problem) => Err(problem),
        }
    }
    async fn finish(&mut self) -> Result<Paired, Problem> {
        let (host, mut laptop) = (self.host.clone(), self.laptop.clone());
        let key = self.key.clone();
        let old = blocking(move || {
            let mut store = host.store.lock().unwrap();
            let old = store.laptop(&laptop.id).map_err(|_| Problem::Storage)?;
            let old = old.filter(|old| old.device_id != laptop.device_id);
            // The laptop and its tasks are the same, so a request that is still
            // unanswered can be asked about, and sent, by the new pairing.
            if let Some(old) = &old {
                laptop.unanswered = old.unanswered.clone();
            }
            store.save_laptop(&laptop).map_err(|_| Problem::Storage)?;
            key.keep.store(true, Ordering::SeqCst);
            Ok::<_, Problem>(old)
        })
        .await??;
        let mut listed_twice = old.is_some();
        if let Some(old) = old {
            // It may have another key or address by now, but not another ID.
            let approving = old.approval_key_names.clone();
            let approving = approving.into_iter().filter_map(|n| approval_key(&n).ok());
            let old = Laptop {
                public_key: self.laptop.public_key.clone(),
                address: self.laptop.address.clone(),
                ..old
            };
            // The new pairing is saved, so no problem here makes it fail.
            if let Ok(old) = client(&old, self.key.keys.clone(), &self.options) {
                // This goes on if nobody waits for it any more.
                let left = tokio::spawn(async move {
                    let told = old.leave().await;
                    let _ = blocking(move || {
                        for key in old.all_keys().into_iter().chain(approving) {
                            let _ = old.keys.delete(&key);
                        }
                    })
                    .await;
                    told
                });
                listed_twice = !matches!(left.await, Ok(Told::Yes));
            }
        }
        let laptop = self.laptop.id.clone();
        Ok(Paired::Allowed {
            laptop,
            listed_twice,
        })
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
fn key_named(name: &str) -> Result<KeyId, Problem> {
    KeyId::new(KeyRole::Device, name).map_err(Problem::Key)
}
impl DeviceKeys {
    fn of(laptop: &Laptop) -> Result<Self, Problem> {
        let other = laptop.next_key_name.as_deref().map(key_named);
        Ok(Self {
            used: key_named(&laptop.key_name)?,
            other: other.transpose()?,
        })
    }
    fn all(&self) -> Vec<KeyId> {
        let other = self.other.iter();
        std::iter::once(&self.used).chain(other).cloned().collect()
    }
}
fn client(laptop: &Laptop, keys: Arc<dyn KeyStore>, options: &Options) -> Result<Client, Problem> {
    address(&laptop.address)?;
    Ok(Client {
        http: http(&laptop.address, options)?,
        limits: options.limits.clone(),
        keys,
        address: laptop.address.clone(),
        base: base(&laptop.address, options),
        host_id: laptop.id.clone(),
        host_key: unhex(&laptop.public_key).ok_or(Problem::BadCode)?,
        device: laptop.device_id.clone(),
        key: Mutex::new(DeviceKeys::of(laptop)?),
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
    /// Trying again by itself won't help.
    fn stuck(self) -> bool {
        !matches!(self, Self::Connecting | Self::Connected | Self::Unreachable)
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
    /// A message is on its way.
    Sending,
    /// It may have arrived.
    Checking,
    /// The laptop shows no sign of it. Only the user can send it again.
    NotSent,
    /// The message arrived, and its conversation was deleted there since.
    Deleted,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Unanswered {
    pub id: String,
    /// The task it is about.
    pub task: Option<String>,
    /// What it decides about a note in that task, instead of stopping it.
    pub decision: Option<Decision>,
    /// The message it carries, and the conversation it continues.
    pub text: Option<String>,
    pub conversation: Option<String>,
    /// The folder that the message asks about.
    pub folder: Option<String>,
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
    /// The folders that this phone may ask about. None: the laptop hasn't said.
    pub folders: Option<Vec<RemoteFolder>>,
    /// The watched task, and why there is none.
    #[serde(serialize_with = "shared")]
    pub task: Option<Arc<RemoteTask>>,
    /// The task's own stream is open, so what is shown is current.
    pub live: bool,
    pub not_shown: Option<NotShown>,
    /// When the laptop last answered, by this phone's clock.
    pub updated_at: Option<u64>,
    pub unanswered: Option<Unanswered>,
    /// The laptop hasn't confirmed this phone's new key yet. Both work until it
    /// has, and it is asked again with every refresh.
    pub renewing: bool,
    /// None: the laptop hasn't been asked yet.
    pub approving: Option<Approving>,
}
fn shared<S: serde::Serializer>(task: &Option<Arc<RemoteTask>>, to: S) -> Result<S::Ok, S::Error> {
    task.as_deref().serialize(to)
}
impl View {
    fn answered(&mut self) {
        self.connection = Connection::Connected;
        self.updated_at = Some(now());
    }
    /// An open stream still works. That doesn't undo a problem that a newer
    /// request found, such as another key.
    fn alive(&mut self) {
        if !self.connection.stuck() {
            self.connection = Connection::Connected;
        }
        self.updated_at = Some(now());
    }
    /// What to offer for the watched task: nothing that couldn't be delivered.
    pub fn actions(&self) -> Actions {
        match &self.task {
            Some(task) if self.live && self.connection == Connection::Connected => task.actions(),
            _ => Actions::default(),
        }
    }
}
/// One paired laptop. Dropping it closes the stream; the laptop's task goes on.
/// The app keeps one of these for each laptop, and opens a new one after pairing
/// again.
pub struct Companion {
    link: Arc<Link>,
    /// Where streams run, so that `watch` works from any thread.
    runtime: tokio::runtime::Handle,
    watching: Mutex<Watching>,
    /// The note the user is reading before approving it.
    review: Mutex<Option<Arc<Review>>>,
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
        self.link.ask_later(None);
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
        self.link.update(|view| view.live = false);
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
            folders: None,
            task: None,
            live: false,
            not_shown: None,
            updated_at: None,
            unanswered: laptop
                .unanswered
                .as_ref()
                .map(|operation| shown(operation, Delivery::Checking)),
            renewing: laptop.next_key_name.is_some(),
            approving: None,
        };
        let link = Link {
            host,
            client: client(&laptop, keys, &options)?,
            view: watch::Sender::new(view),
            listing: tokio::sync::Mutex::default(),
            operating: tokio::sync::Mutex::default(),
            renewing: tokio::sync::Mutex::default(),
            stream: AtomicU64::new(0),
            asking: Mutex::default(),
            comparing: Mutex::default(),
            deciding: Mutex::default(),
        };
        Ok(Self {
            link: Arc::new(link),
            runtime: tokio::runtime::Handle::current(),
            watching: Mutex::default(),
            review: Mutex::default(),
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
    /// Asks which folders this phone may ask about now.
    pub async fn folders(&self) -> Result<(), Problem> {
        self.link.ask_folders().await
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
            watching.stream = Some(
                self.runtime
                    .spawn(self.link.clone().follow(task.into(), number)),
            );
        }
        Ok(())
    }
    pub fn unwatch(&self) {
        self.end_review();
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
        self.link.ask_later(None);
        self.link.update(View::hide_digits);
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
            let ended = watching.stream.as_ref().is_none_or(|s| s.is_finished());
            let idle = !watching.suspended && ended;
            watching.task.clone().filter(|_| idle)
        };
        if let Some(task) = task {
            self.watch(&task)?;
        }
        refreshed
    }
    /// Keeps the approval as it is shown now, for the user to read and approve.
    /// There is one at a time.
    pub fn review(&self, approval: &str) -> Result<Arc<Review>, Problem> {
        let review = Arc::new(Review::of(&self.link.view.borrow(), approval)?);
        *self.review.lock().unwrap() = Some(review.clone());
        Ok(review)
    }
    pub fn end_review(&self) {
        *self.review.lock().unwrap() = None;
    }
    /// The copy on the screen, if the laptop still waits for exactly that.
    pub fn reviewed(&self, review: &str) -> Result<Arc<Review>, Problem> {
        let kept = self.review.lock().unwrap().clone();
        let kept = kept.filter(|kept| kept.id == review);
        let kept = kept.ok_or(Problem::Refused(ErrorCode::ApprovalChanged))?;
        kept.still_waits(&self.link.view.borrow())?;
        Ok(kept)
    }
    /// Stops a task. When no answer came, the view says whether it is known to
    /// have arrived, and nothing is sent again without `send_again`.
    pub async fn cancel(&self, task: &str) -> Result<RemoteSummary, Problem> {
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
                // Set when it is sent.
                created_at: 0,
            },
        };
        self.link.deliver(operation).await
    }
    /// Starts a task with a message. `after` is the conversation it continues
    /// and the last message the user saw there. `folder` is one of the view's, and
    /// for this message only. When it is `Unanswered`, the view has the message and says what is known. After any other error,
    /// nothing was sent or the laptop kept nothing.
    pub async fn send(
        &self,
        text: String,
        after: Option<(String, String)>,
        folder: Option<String>,
    ) -> Result<Sent, Problem> {
        let (conversation_id, after) = after.unzip();
        let message = RemoteSubmit {
            operation_id: id(),
            conversation_id,
            after,
            text,
            folder_id: folder,
        };
        message.validate().map_err(Problem::Refused)?;
        if !self.link.offers(message.folder_id.as_deref()) {
            return Err(Problem::Refused(ErrorCode::Forbidden));
        }
        let _operating = self.link.operating.lock().await;
        if self.link.unanswered().await?.is_some() {
            return Err(Problem::Unsettled);
        }
        let operation = Operation {
            id: message.operation_id.clone(),
            target: SUBMIT.into(),
            // Kept as it is, since a repeat must have the same contents.
            body: serde_json::to_string(&message).map_err(|_| Problem::Storage)?,
            created_at: 0,
        };
        self.link.deliver_message(operation, message, true).await
    }
    /// The user chose to send an unanswered request again.
    pub async fn send_again(&self, operation: &str) -> Result<Sent, Problem> {
        let _operating = self.link.operating.lock().await;
        let shown = self.link.view.borrow().unanswered.clone();
        let not_sent = shown.is_some_and(|u| u.delivery == Delivery::NotSent);
        let stored = self.link.unanswered().await?;
        let stored = stored.filter(|stored| stored.id == operation && not_sent);
        let stored = stored.ok_or(Problem::Unsettled)?;
        if let Some(message) = message_in(&stored) {
            return self.link.deliver_message(stored, message, false).await;
        }
        let task = self.link.deliver(stored).await?;
        Ok(Sent {
            task: Some(task.id),
            changed: false,
        })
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
    /// Gives this phone a new key. When no answer came, both keys are kept, and
    /// the laptop is asked about the same new one again with every refresh.
    pub async fn renew(&self) -> Result<(), Problem> {
        // A message on its way was signed with the old key.
        let _operating = self.link.operating.lock().await;
        self.link.live()?;
        // No key is made for a laptop that isn't there.
        self.link.learn(self.link.client.greet().await).await?;
        self.link.no_approval_waits().await?;
        self.link.offer_key().await?;
        match self.link.settle_key().await {
            Err(problem @ Problem::Refused(ErrorCode::Unauthorized)) => {
                Err(self.link.why_not(problem).await)
            }
            other => other,
        }
    }
    /// Removes the laptop from this phone, and asks it to do the same. What was
    /// shown goes at once. The rest is finished even if nobody waits for it.
    pub async fn forget(&self) -> Result<Told, Problem> {
        self.stop(&mut self.watching.lock().unwrap());
        self.link.ask_later(None);
        let link = self.link.clone();
        let left = tokio::spawn(async move {
            link.clear(Connection::Forgotten);
            let told = link.client.leave().await;
            link.delete().await.map(|()| told)
        });
        left.await.map_err(|_| Problem::Storage)?
    }
}
fn shown(operation: &Operation, delivery: Delivery) -> Unanswered {
    let message = message_in(operation);
    let folder = message.as_ref().and_then(|m| m.folder_id.clone());
    let (text, conversation) = message.map(|m| (m.text, m.conversation_id)).unzip();
    let decided = decided_in(operation);
    let (task, decision) = decided.map(|d| (d.task, d.decision)).unzip();
    Unanswered {
        id: operation.id.clone(),
        task: task.or_else(|| cancelled(&operation.target).map(Into::into)),
        decision,
        text,
        conversation: conversation.flatten(),
        folder,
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
    /// One change of the key at a time. Nothing else is locked after this.
    renewing: tokio::sync::Mutex<()>,
    /// The number of the stream that may change what is shown.
    stream: AtomicU64,
    /// Waits to ask about an unanswered request again.
    asking: Mutex<Option<JoinHandle<()>>>,
    /// Waits to take the digits off the screen.
    comparing: Mutex<Option<JoinHandle<()>>>,
    /// The decision about a note that has no answer, to repeat it exactly. Only
    /// here, because it holds the approval's signature.
    deciding: Mutex<Option<Deciding>>,
}
/// What became of an unanswered request.
enum Checked {
    /// There is none any more. The task, if the request arrived. For a message,
    /// none means that its task is too long to show.
    Settled(Option<RemoteSummary>),
    /// The message arrived, but the laptop's user deleted what came of it.
    Deleted,
    /// It didn't arrive, and it no longer can.
    NotSent,
    /// It may still arrive for this long.
    TooEarly(Duration),
}
impl Link {
    /// Changes what is shown. Once the pairing is over, a late answer can't
    /// bring anything back.
    fn update(&self, change: impl FnOnce(&mut View)) {
        self.change(None, change);
    }
    /// The same on behalf of a stream, unless it was replaced. The number is read
    /// while the view is locked, and it moves before the view is changed for the
    /// next stream, so nothing old comes after that.
    fn show(&self, stream: u64, change: impl FnOnce(&mut View)) {
        self.change(Some(stream), change);
    }
    fn change(&self, stream: Option<u64>, change: impl FnOnce(&mut View)) {
        self.view.send_if_modified(|view| {
            let allowed = self.allows(stream, view);
            if allowed {
                change(view);
            }
            allowed
        });
    }
    fn allows(&self, stream: Option<u64>, view: &View) -> bool {
        let now = self.stream.load(Ordering::SeqCst);
        !view.connection.over() && stream.is_none_or(|stream| stream == now)
    }
    fn live(&self) -> Result<(), Problem> {
        if self.view.borrow().connection.over() {
            return Err(Problem::NotPaired);
        }
        Ok(())
    }
    /// A stream is alive, though nothing changed. Readers hear of it at most
    /// once a second.
    fn beat(&self, stream: u64) {
        self.view.send_if_modified(|view| {
            let recent = view.updated_at.is_some_and(|t| now().abs_diff(t) < 1000);
            let current = recent && view.connection != Connection::Unreachable;
            let news = !current && self.allows(Some(stream), view);
            if news {
                view.alive();
            }
            news
        });
    }
    /// The laptop answered.
    fn heard(&self, change: impl FnOnce(&mut View)) {
        self.update(|view| {
            view.answered();
            change(view);
        });
    }
    /// Shows what a problem means, and passes it on.
    async fn learn<T>(&self, result: Result<T, Problem>) -> Result<T, Problem> {
        self.learn_from(None, result).await
    }
    async fn learn_from<T>(
        &self,
        stream: Option<u64>,
        result: Result<T, Problem>,
    ) -> Result<T, Problem> {
        if let Err(problem) = result {
            match Connection::after(problem) {
                Some(Connection::Removed) => {
                    // If something can't be deleted now, the record stays, and
                    // the laptop says the same the next time.
                    let _ = self.wipe(Connection::Removed).await;
                }
                Some(connection) => self.change(stream, |view| view.connection = connection),
                None if matches!(problem, Problem::Refused(_) | Problem::TooLarge) => {
                    self.change(stream, View::answered);
                }
                None => {}
            }
        }
        result
    }
    /// Deletes the key, the record and everything shown.
    async fn wipe(&self, why: Connection) -> Result<(), Problem> {
        self.clear(why);
        self.delete().await
    }
    fn clear(&self, why: Connection) {
        self.update(|view| {
            view.connection = why;
            view.tasks.clear();
            view.more = false;
            view.busy = false;
            view.folders = None;
            view.task = None;
            view.live = false;
            view.not_shown = None;
            view.updated_at = None;
            view.unanswered = None;
            view.renewing = false;
            view.approving = None;
        });
    }
    /// Once started, this is finished even if nobody waits for it.
    async fn delete(&self) -> Result<(), Problem> {
        let (host, keys) = (self.host.clone(), self.client.keys.clone());
        let (id, device) = (self.client.host_id.clone(), self.client.device.clone());
        let mut left = self.client.all_keys();
        blocking(move || {
            let mut gone = Vec::new();
            loop {
                // The keys first. If that fails, the record stays and says
                // which are left, and the next try starts from there.
                for key in left {
                    keys.delete(&key).map_err(Problem::Key)?;
                    gone.push(key);
                }
                let mut store = host.store.lock().unwrap();
                let laptop = match pairing(&store, &id, &device) {
                    Ok(laptop) => laptop,
                    Err(Problem::NotPaired) => return Ok(()),
                    Err(problem) => return Err(problem),
                };
                // A new one may have been saved meanwhile.
                left = DeviceKeys::of(&laptop)?.all();
                for name in &laptop.approval_key_names {
                    left.push(approval_key(name)?);
                }
                left.retain(|key| !gone.contains(key));
                if left.is_empty() {
                    return store.forget_laptop(&id).map_err(|_| Problem::Storage);
                }
            }
        })
        .await?
    }

    // --------------------------------------------------------- A new key

    /// Makes the next key and saves its name, unless there is one already. The
    /// laptop may know that one, so no other is offered until it has answered.
    async fn offer_key(&self) -> Result<(), Problem> {
        let _renewing = self.renewing.lock().await;
        if self.client.key.lock().unwrap().other.is_some() {
            return Ok(());
        }
        let (host, keys) = (self.host.clone(), self.client.keys.clone());
        let (id, device) = (self.client.host_id.clone(), self.client.device.clone());
        let new = blocking(move || {
            let name = crate::contract::id();
            let (key, _) = NewKey::create(keys, key_named(&name)?)?;
            let mut store = host.store.lock().unwrap();
            let mut laptop = pairing(&store, &id, &device)?;
            laptop.next_key_name = Some(name);
            store.save_laptop(&laptop).map_err(|_| Problem::Storage)?;
            key.keep.store(true, Ordering::SeqCst);
            Ok::<_, Problem>(key.id.clone())
        });
        let new = new.await??;
        self.client.key.lock().unwrap().other = Some(new);
        self.update(|view| view.renewing = true);
        Ok(())
    }
    /// Finishes a change of the key, if there is one. Only the laptop's signed
    /// answer does, and the old key is deleted after that.
    async fn settle_key(&self) -> Result<(), Problem> {
        let _renewing = self.renewing.lock().await;
        if self.client.key.lock().unwrap().other.is_none() {
            return Ok(());
        }
        self.live()?;
        let (id, device) = (self.client.host_id.clone(), self.client.device.clone());
        let host = self.host.clone();
        let laptop = blocking(move || pairing(&host.store.lock().unwrap(), &id, &device)).await??;
        let Some(name) = laptop.next_key_name else {
            return Ok(());
        };
        let new = key_named(&name)?;
        match self.client.change_key(&new).await {
            Ok(()) => {}
            // What that means is for the caller to find out, since a request
            // without a body gets a better answer.
            Err(problem @ Problem::Refused(ErrorCode::Unauthorized)) => return Err(problem),
            // This says something about a key, but nothing about the laptop.
            Err(problem @ Problem::Key(_)) => return Err(problem),
            Err(problem) => return self.learn(Err(problem)).await,
        }
        let (id, device) = (self.client.host_id.clone(), self.client.device.clone());
        let (host, saved) = (self.host.clone(), name.clone());
        blocking(move || {
            let mut store = host.store.lock().unwrap();
            let mut laptop = pairing(&store, &id, &device)?;
            laptop.key_name = saved;
            laptop.next_key_name = None;
            store.save_laptop(&laptop).map_err(|_| Problem::Storage)
        })
        .await??;
        let old: Vec<_> = {
            let mut used = self.client.key.lock().unwrap();
            let now = DeviceKeys {
                used: new.clone(),
                other: None,
            };
            let before = std::mem::replace(&mut *used, now).all();
            before.into_iter().filter(|key| *key != new).collect()
        };
        self.heard(|view| view.renewing = false);
        let keys = self.client.keys.clone();
        // One that is left is found at the next start.
        blocking(move || {
            for key in old {
                let _ = keys.delete(&key);
            }
        })
        .await
    }
    /// Before anything else is sent: the laptop may have the new key by now.
    /// Its refusal to change the key keeps nothing else from working.
    async fn key_first(&self) -> Result<(), Problem> {
        match self.settle_key().await {
            Err(problem @ Problem::Refused(ErrorCode::Revoked)) => Err(problem),
            Err(Problem::Refused(_) | Problem::Key(_)) => Ok(()),
            other => other,
        }
    }
    /// The same before a request that changes something. It hasn't been sent
    /// yet, so an unanswered change of the key must not look like an answer it
    /// is waiting for.
    async fn key_before_sending(&self) -> Result<(), Problem> {
        match self.key_first().await {
            Err(Problem::Unanswered) => Err(Problem::Unreachable),
            other => other,
        }
    }

    async fn refresh(self: &Arc<Self>) -> Result<(), Problem> {
        {
            let _listing = self.listing.lock().await;
            self.live()?;
            match self.key_first().await {
                // The laptop is there, and reading works with either key.
                Ok(()) | Err(Problem::Unanswered) => {}
                Err(problem) => return Err(problem),
            }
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
        match self.check().await {
            Ok(Checked::TooEarly(wait)) => self.ask_later(Some(wait)),
            Ok(_) => {}
            Err(problem) if Connection::after(problem).is_some() => return Err(problem),
            // Only about that request. The list is here.
            Err(_) => {}
        }
        Ok(())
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
    /// Loads the folders to offer. An older laptop has no answer to this, so none
    /// says nothing about the connection.
    async fn ask_folders(&self) -> Result<(), Problem> {
        let _listing = self.listing.lock().await;
        self.live()?;
        let asked = self.client.get::<RemoteFolders>("/v1/folders", MAX_LIST);
        let folders = match asked.await {
            Err(Problem::Unanswered) => return Err(Problem::Unanswered),
            other => self.learn(other).await?.folders,
        };
        let mut offered: Vec<RemoteFolder> = Vec::new();
        for RemoteFolder { id, label } in folders {
            let known = offered.iter().any(|folder| folder.id == id);
            if known || !is_id(&id) || offered.len() == MAX_FOLDERS {
                continue;
            }
            let shown = |c| if unseen(c) { '\u{fffd}' } else { c };
            let label = label.chars().take(MAX_LABEL).map(shown).collect();
            offered.push(RemoteFolder { id, label });
        }
        self.heard(|view| view.folders = Some(offered));
        Ok(())
    }
    /// Whether a message may ask about this folder, as far as this phone knows.
    fn offers(&self, folder: Option<&str>) -> bool {
        let view = self.view.borrow();
        let mut offered = view.folders.iter().flatten();
        folder.is_none_or(|id| offered.any(|folder| folder.id == id))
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
        let view = operation.as_ref().map(|o| match o.target.as_str() {
            SUBMIT => shown(o, Delivery::Sending),
            _ if decided_in(o).is_some() => shown(o, Delivery::Sending),
            _ => shown(o, Delivery::Checking),
        });
        if operation.is_none() {
            *self.deciding.lock().unwrap() = None;
        }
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
    async fn deliver(self: &Arc<Self>, mut operation: Operation) -> Result<RemoteSummary, Problem> {
        let target = operation.target.clone();
        let task = cancelled(&target).ok_or(Problem::Unsettled)?;
        self.key_before_sending().await?;
        let greeting = self.learn(self.client.greet().await).await?;
        // By the gateway's clock, which decides how long the request is valid.
        operation.created_at = greeting.time;
        let call = Call {
            method: Method::POST,
            target: &target,
            body: operation.body.clone().into_bytes(),
        };
        self.record(Some(operation)).await?;
        let answer = self.client.answer(greeting, call, true, MAX_TASK).await;
        let answer = answer.and_then(|answer| same_task(answer, task));
        match self.learn(answer).await {
            Ok(answer) => {
                self.record(None).await?;
                self.stopped(&answer.summary);
                Ok(answer.summary)
            }
            // The record went with the pairing.
            Err(problem) if self.live().is_err() => Err(problem),
            Err(problem) if problem.says_not_done() => {
                self.record(None).await?;
                Err(problem)
            }
            // The laptop may have it. Ask, but don't send it again.
            Err(problem) => match self.check().await {
                Ok(Checked::Settled(Some(answer))) => Ok(answer),
                Ok(Checked::TooEarly(wait)) => {
                    self.ask_later(Some(wait));
                    Err(problem)
                }
                _ => Err(problem),
            },
        }
    }
    /// The same for a message. A refusal means that this request stored nothing,
    /// but says nothing about an earlier copy of it. So the record goes only if
    /// this is the `first` time it is sent, or once the laptop was asked.
    async fn deliver_message(
        self: &Arc<Self>,
        mut operation: Operation,
        message: RemoteSubmit,
        first: bool,
    ) -> Result<Sent, Problem> {
        self.key_before_sending().await?;
        let greeting = self.learn(self.client.greet().await).await?;
        let before = std::mem::replace(&mut operation.created_at, greeting.time);
        self.record(Some(operation.clone())).await?;
        let problem = match self.client.submit(greeting, &operation.body).await {
            Ok(Submitted::Started(task)) if answers(&task, &message) => {
                self.record(None).await?;
                return Ok(self.started(Some(task.summary)));
            }
            Ok(Submitted::Changed(task)) if first && answers(&task, &message) => {
                self.record(None).await?;
                let sent = self.started(Some(task.summary));
                return Ok(Sent {
                    changed: true,
                    ..sent
                });
            }
            Ok(Submitted::Changed(_)) => Problem::Refused(ErrorCode::ConversationChanged),
            Ok(Submitted::Started(_)) => Problem::Unanswered,
            Err(problem) => problem,
        };
        // The laptop doesn't say whether it is about the folder.
        let refused = problem == Problem::Refused(ErrorCode::Forbidden);
        if refused && message.folder_id.is_some() {
            let _ = self.ask_folders().await;
        }
        // Without a signature it didn't leave the phone.
        if first && (problem.says_not_done() || matches!(problem, Problem::Key(_))) {
            self.record(None).await?;
            return Err(self.why_not(problem).await);
        }
        if problem.says_not_done() {
            // This copy can't arrive any more. The ones before it are as old as
            // they were.
            operation.created_at = before;
            self.record(Some(operation)).await?;
        }
        // The laptop may have it. Ask, but don't send it again.
        match self.check().await {
            Ok(Checked::Settled(task)) => return Ok(self.started(task)),
            Ok(Checked::TooEarly(wait)) => self.ask_later(Some(wait)),
            _ => {}
        }
        Err(if first { Problem::Unanswered } else { problem })
    }
    /// What a refused message says about the laptop. A phone that was removed
    /// hears why only from a request without a body.
    async fn why_not(&self, problem: Problem) -> Problem {
        match problem {
            Problem::Refused(ErrorCode::Unauthorized) => {
                let list = self.client.get::<RemoteTasks>("/v1/tasks", MAX_LIST).await;
                if let Err(why) = self.learn(list).await {
                    return why;
                }
                self.heard(|_| {});
                problem
            }
            // It did answer. Trying again in a moment helps.
            Problem::Refused(ErrorCode::TooManyRequests) => {
                self.heard(|_| {});
                problem
            }
            _ => self
                .learn::<()>(Err(problem))
                .await
                .err()
                .unwrap_or(problem),
        }
    }
    /// Puts the task of a message on top of the list.
    fn started(&self, task: Option<RemoteSummary>) -> Sent {
        self.heard(|view| {
            let Some(task) = &task else { return };
            if !view.tasks.iter().any(|t| t.id == task.id) {
                view.tasks.insert(0, task.clone());
            }
            listed(view, task);
        });
        Sent {
            task: task.map(|task| task.id),
            changed: false,
        }
    }
    /// Asks the laptop whether a message arrived. Its answers to this question
    /// are final. Anything else, a refusal too, leaves it open.
    async fn check_message(
        &self,
        operation: Operation,
        message: RemoteSubmit,
    ) -> Result<Checked, Problem> {
        self.delivery(&operation, Delivery::Checking);
        // The time comes first, as below.
        let time = self.learn(self.client.greet().await).await?.time;
        let left = self.left(&operation, time);
        let target = format!("/v1/operations/{}", operation.id);
        let found = self.client.get::<RemoteTask>(&target, MAX_TASK).await;
        match self.learn(found).await {
            Ok(task) if answers(&task, &message) => {
                self.record(None).await?;
                self.started(Some(task.summary.clone()));
                Ok(Checked::Settled(Some(task.summary)))
            }
            Ok(_) => Err(Problem::Unanswered),
            Err(Problem::TooLarge) => {
                self.record(None).await?;
                Ok(Checked::Settled(None))
            }
            Err(Problem::Refused(ErrorCode::Deleted)) => {
                self.delivery(&operation, Delivery::Deleted);
                Ok(Checked::Deleted)
            }
            Err(Problem::Refused(ErrorCode::NotFound)) => match left {
                Some(wait) => Ok(Checked::TooEarly(wait)),
                None => {
                    self.delivery(&operation, Delivery::NotSent);
                    Ok(Checked::NotSent)
                }
            },
            Err(problem) => Err(problem),
        }
    }
    fn delivery(&self, operation: &Operation, delivery: Delivery) {
        let view = shown(operation, delivery);
        self.update(|shown| shown.unanswered = Some(view));
    }
    /// How long a request may still arrive, by the laptop's clock. Never longer
    /// than a new one would be valid.
    fn left(&self, operation: &Operation, time: u64) -> Option<Duration> {
        let valid = self.client.limits.valid.as_millis() as u64;
        let end = operation.created_at.saturating_add(valid);
        let left = end.saturating_sub(time).min(valid);
        (left > 0).then(|| Duration::from_millis(left))
    }
    /// Asks the laptop what became of an unanswered request.
    async fn check(&self) -> Result<Checked, Problem> {
        let nothing = Ok(Checked::Settled(None));
        let Some(operation) = self.unanswered().await? else {
            return nothing;
        };
        if let Some(message) = message_in(&operation) {
            return self.check_message(operation, message).await;
        }
        if let Some(decided) = decided_in(&operation) {
            return self.check_decision(operation, decided).await;
        }
        let Some(id) = cancelled(&operation.target) else {
            return nothing;
        };
        // The time comes first: a request that is too old by then can't arrive
        // after the task was looked at.
        let time = self.learn(self.client.greet().await).await?.time;
        let left = self.left(&operation, time);
        use RemoteState::*;
        match self.learn(self.client.state_of(id).await).await {
            Ok(task)
                if matches!(
                    task.state,
                    Cancelling | Cancelled | Completed | Failed | Interrupted
                ) =>
            {
                self.record(None).await?;
                self.stopped(&task);
                return Ok(Checked::Settled(Some(task)));
            }
            Err(Problem::Refused(ErrorCode::NotFound | ErrorCode::Deleted)) => {
                self.record(None).await?;
                return nothing;
            }
            Err(problem) if problem.passes() || Connection::after(problem).is_some() => {
                return Err(problem);
            }
            // The task still runs, or the laptop won't say. Then the user decides.
            _ => {}
        }
        if let Some(wait) = left {
            return Ok(Checked::TooEarly(wait));
        }
        self.heard(|_| {});
        self.delivery(&operation, Delivery::NotSent);
        Ok(Checked::NotSent)
    }
    /// Asks again once the request can't arrive any more. It replaces an
    /// earlier plan, and none only drops that.
    fn ask_later(self: &Arc<Self>, wait: Option<Duration>) {
        let next = wait.map(|mut wait| {
            let link = Arc::downgrade(self);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(wait).await;
                    let Some(link) = link.upgrade() else { return };
                    let _operating = link.operating.lock().await;
                    match link.check().await {
                        Ok(Checked::TooEarly(more)) => wait = more,
                        // After an error, the next refresh asks.
                        _ => return,
                    }
                }
            })
        });
        let before = std::mem::replace(&mut *self.asking.lock().unwrap(), next);
        if let Some(before) = before {
            before.abort();
        }
    }
    /// Updates the list. A watched task is left to its stream, whose changes
    /// only fit what that stream sent before.
    fn stopped(&self, task: &RemoteSummary) {
        self.heard(|view| listed(view, task));
    }

    // -------------------------------------------------------------- Watching

    async fn follow(self: Arc<Self>, task: String, number: u64) {
        let limits = &self.client.limits;
        let mut pause = limits.first_pause;
        let mut lost = false;
        loop {
            let ended = self.follow_once(&task, number, lost, &mut pause).await;
            self.show(number, |view| view.live = false);
            lost = ended.is_err();
            if let Err(problem) = self.learn_from(Some(number), ended).await {
                if self.live().is_err() {
                    return;
                }
                let connection = Connection::after(problem);
                if !problem.passes() && connection.is_none() {
                    let why = match problem {
                        Problem::Refused(ErrorCode::NotFound | ErrorCode::Deleted) => {
                            NotShown::Deleted
                        }
                        Problem::TooLarge => NotShown::TooLong,
                        _ => NotShown::Refused,
                    };
                    self.show(number, |view| {
                        view.task = None;
                        view.not_shown = Some(why);
                    });
                    return;
                }
                // What was loaded stays, marked with its time. A connection that
                // needs the user is left alone until something else works again.
                let mut view = self.view.subscribe();
                let mended = view.wait_for(|v| v.connection.over() || !v.connection.stuck());
                if mended.await.is_err() {
                    return;
                }
            }
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(limits.last_pause);
        }
    }
    async fn follow_once(
        self: &Arc<Self>,
        task: &str,
        number: u64,
        lost: bool,
        pause: &mut Duration,
    ) -> Result<(), Problem> {
        // After a gap, the list and an unanswered request come first. Only a
        // problem with the connection matters here: this task may be fine.
        if lost {
            match self.refresh().await {
                Err(problem) if problem.passes() || Connection::after(problem).is_some() => {
                    return Err(problem);
                }
                _ => {}
            }
        }
        self.stream(task, number, pause).await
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
        let mut started = false;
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
                return started.then_some(()).ok_or(Problem::Unanswered);
            };
            for event in events.push(&chunk)? {
                let length = event.len();
                let update: RemoteUpdate = json(event)?;
                let whole = matches!(update, RemoteUpdate::Task(_));
                if !whole && !started {
                    return Err(Problem::Unanswered);
                }
                size = if whole { length } else { size + length };
                if size > MAX_TASK {
                    return Err(Problem::TooLarge);
                }
                let mut fits = true;
                match update {
                    RemoteUpdate::Unknown => continue,
                    RemoteUpdate::Task(next) => {
                        let next = Arc::new(same_task(next, task)?);
                        *pause = limits.first_pause;
                        let opened = !std::mem::replace(&mut started, true);
                        self.show(number, |view| {
                            // It was greeted just now, so that counts for all.
                            if opened {
                                view.answered();
                            }
                            view.alive();
                            current(view, next);
                        });
                    }
                    text => self.show(number, |view| {
                        // Only this stream changes the task while it may show
                        // anything. It is copied only if a reader still has it.
                        let Some(mut shown) = view.task.take() else {
                            return;
                        };
                        fits = Arc::make_mut(&mut shown).apply(text);
                        view.alive();
                        current(view, shown);
                    }),
                }
                if !fits {
                    return Ok(());
                }
            }
            // Heartbeats count too: they show that the laptop is there.
            if started {
                self.beat(number);
            }
        }
    }
}
fn current(view: &mut View, task: Arc<RemoteTask>) {
    listed(view, &task.summary);
    view.task = Some(task);
    view.live = true;
}
fn listed(view: &mut View, summary: &RemoteSummary) {
    if let Some(row) = view.tasks.iter_mut().find(|t| t.id == summary.id) {
        *row = summary.clone();
    }
}
#[path = "companion_approving.rs"]
mod approving;
use approving::{approval_key, decided_in, Deciding};
pub use approving::{Approving, Decision};
#[cfg(test)]
#[path = "companion_tests.rs"]
mod tests;
