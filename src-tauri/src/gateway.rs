//! The laptop's side of phone access: a small HTTP server on `127.0.0.1` that
//! Tailscale Serve publishes to the user's own tailnet. The design is in
//! docs/device-pairing.md.
//!
//! Being able to connect grants nothing. `Server::answer` is the only way in.
//! It checks where a request was sent and who Tailscale says sent it, and then
//! either handles one of the two endpoints a stranger may call or verifies the
//! paired phone's signature. There is no router that a new endpoint could be
//! added to without passing those checks.
//!
//! Nothing here writes a log.
use crate::{
    contract::{id, Status},
    devices::{valid_key, valid_name, Capability, Device, Gateway, MAX_DEVICES},
    host::Host,
    keys::{Consent, KeyError, KeyId, KeyRole, KeyStore},
    remote::{
        hex, is_id, summary, unhex, view, Authorization, ErrorCode, Hello, HelloRequest,
        PairingAnswer, PairingCode, PairingRequest, PairingState, PairingStatus, RemoteError,
        RemoteTask, RemoteTasks, RemoteUpdate, Request, ViewContext,
    },
    store::{err, Store},
};
use axum::{
    body::Body,
    http::{header, request::Parts, HeaderName, HeaderValue, Method, StatusCode, Uri},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    Json,
};
use futures_util::{stream, StreamExt};
use rusqlite::{params, OptionalExtension};
use std::{
    collections::HashMap,
    convert::Infallible,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{mpsc, watch, Notify, OwnedSemaphorePermit, Semaphore},
    task::JoinHandle,
};

/// A signed request is good for this long on either side of its time.
const WINDOW_MS: u64 = 60_000;
/// Nonces are kept for twice that, in case the laptop's clock is set back.
const NONCE_MS: u64 = 2 * WINDOW_MS;
/// Nonces remembered for one phone. Its request rate stays far below this.
const MAX_NONCES: usize = 4096;
const PAIRING_MS: u64 = 5 * 60_000;
/// How long the user has to answer once a phone has used the code.
const CONFIRM_MS: u64 = 2 * 60_000;
const MAX_WRONG_PROOFS: u8 = 5;
const MAX_BODY: usize = 64 * 1024;
/// A greeting or a pairing request, the two bodies a stranger may send.
const MAX_STRANGER_BODY: usize = 4 * 1024;
const MAX_HEADERS: usize = 16 * 1024;
const MAX_STREAMS: usize = 2;
const PAGE: usize = 50;
/// The name of the laptop's key in key storage.
const HOST_KEY: &str = "main";
const LOGIN: HeaderName = HeaderName::from_static("tailscale-user-login");

/// The limits that depend on time or load, so that tests can shorten them.
#[derive(Clone, Debug)]
pub struct Limits {
    pub connections: usize,
    /// Requests being read or answered for someone without a paired key.
    pub strangers: usize,
    pub header_time: Duration,
    pub body_time: Duration,
    /// Everything but a stream is over by then, however slowly it is read.
    pub request_time: Duration,
    pub per_second: f64,
    pub burst: f64,
    pub heartbeat: Duration,
    /// The shortest time between two updates of a stream.
    pub update_gap: Duration,
    pub stream_time: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            connections: 32,
            strangers: 8,
            header_time: Duration::from_secs(5),
            body_time: Duration::from_secs(10),
            request_time: Duration::from_secs(60),
            per_second: 10.0,
            burst: 30.0,
            heartbeat: Duration::from_secs(15),
            update_gap: Duration::from_millis(250),
            stream_time: Duration::from_secs(600),
        }
    }
}
#[derive(Clone)]
pub struct Options {
    pub limits: Limits,
    /// The laptop's time in milliseconds.
    pub clock: Arc<dyn Fn() -> u64 + Send + Sync>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            clock: Arc::new(crate::contract::now),
        }
    }
}

// ------------------------------------------------------------ Turning it on

/// Phone access on this laptop. Nothing listens until the user turns it on.
/// These are the laptop's own controls; none of them is an endpoint.
pub struct PhoneAccess {
    host: Arc<Host>,
    keys: Arc<dyn KeyStore>,
    options: Options,
    running: tokio::sync::Mutex<Option<Running>>,
}
struct Running {
    server: Arc<Server>,
    port: u16,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}
const OFF: &str = "Phone access is off.";
impl PhoneAccess {
    pub fn new(host: Arc<Host>, keys: Arc<dyn KeyStore>, options: Options) -> Self {
        Self {
            host,
            keys,
            options,
            running: tokio::sync::Mutex::new(None),
        }
    }
    /// Starts listening and remembers that phone access is on. `address` is
    /// the one Tailscale Serve printed.
    pub async fn turn_on(&self, port: u16, address: &str) -> Result<(), String> {
        let address = serve_address(address)?;
        let host = self.host.clone();
        let mut gateway = blocking(move || host.store.lock().unwrap().gateway()).await??;
        gateway.enabled = true;
        gateway.port = port;
        gateway.address = Some(address);
        self.start(gateway).await
    }
    /// Starts listening again if phone access was on when the app last ran.
    pub async fn resume(&self) -> Result<bool, String> {
        let host = self.host.clone();
        let gateway = blocking(move || host.store.lock().unwrap().gateway()).await??;
        let on = gateway.enabled;
        if on {
            self.start(gateway).await?;
        }
        Ok(on)
    }
    pub async fn turn_off(&self) -> Result<(), String> {
        let mut running = self.running.lock().await;
        // Stop first: whatever happens to the record, nothing listens.
        stop(&mut running).await;
        let host = self.host.clone();
        blocking(move || turn_off(&mut host.store.lock().unwrap())).await?
    }
    /// The port in use, or none when nothing is listening.
    pub async fn port(&self) -> Option<u16> {
        let running = self.running.lock().await;
        let running = running.as_ref().filter(|r| !r.task.is_finished());
        running.map(|r| r.port)
    }
    async fn start(&self, mut gateway: Gateway) -> Result<(), String> {
        let mut running = self.running.lock().await;
        stop(&mut running).await;
        let address = gateway.address.clone().ok_or(OFF)?;
        let keys = self.keys.clone();
        let recorded = gateway.public_key.clone();
        let public_key = blocking(move || host_key(&*keys, recorded.as_deref())).await??;
        gateway.public_key = Some(public_key.clone());
        let port = gateway.port;
        let listener = TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::AddrInUse {
                format!("Port {port} is used by another app. Choose another one.")
            } else {
                format!("Flare Desk can't listen on port {port}.")
            }
        })?;
        let host = self.host.clone();
        let host_id = blocking(move || {
            let mut store = host.store.lock().unwrap();
            store.save_gateway(&gateway)?;
            Ok::<_, String>(store.device.clone())
        })
        .await??;
        let server = Arc::new(Server {
            host: self.host.clone(),
            keys: self.keys.clone(),
            host_id,
            public_key,
            authority: address
                .strip_prefix("https://")
                .unwrap_or_default()
                .to_string(),
            address,
            started: (self.options.clock)(),
            strangers: Semaphore::new(self.options.limits.strangers),
            options: self.options.clone(),
            phones: Mutex::default(),
            pairing: Mutex::default(),
        });
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(server.clone().listen(listener, stopped));
        *running = Some(Running {
            server,
            port,
            stop,
            task,
        });
        Ok(())
    }
    async fn server(&self) -> Result<Arc<Server>, String> {
        let running = self.running.lock().await;
        let running = running.as_ref().filter(|r| !r.task.is_finished());
        Ok(running.ok_or(OFF)?.server.clone())
    }
    /// Makes a new pairing code, and drops any earlier one. `ask` is called at
    /// most once, on its own thread, when a phone has proved that it saw the
    /// code. It should ask in a dialog that a page can't answer, and pass the
    /// user's choice to `answer_pairing`.
    pub async fn begin_pairing(
        &self,
        ask: impl FnOnce(PairingQuestion) + Send + 'static,
    ) -> Result<PairingCode, String> {
        let server = self.server().await?;
        blocking(move || server.begin_pairing(Box::new(ask))).await?
    }
    pub async fn answer_pairing(&self, pairing: &str, answer: Answer) -> Result<(), String> {
        let server = self.server().await?;
        let pairing = pairing.to_string();
        blocking(move || server.answer_pairing(&pairing, answer)).await?
    }
    /// The user closed the pairing screen, which refuses a phone that waits.
    pub async fn end_pairing(&self) {
        if let Ok(server) = self.server().await {
            if let Some(pairing) = server.pairing.lock().unwrap().as_mut() {
                if pairing.state == PairingState::Waiting {
                    pairing.state = PairingState::Refused;
                }
            }
        }
    }
    /// Removes a phone. Its streams close, and with the last phone gone
    /// nothing listens any more.
    pub async fn remove_phone(&self, id: &str) -> Result<(), String> {
        let pairing = self.server().await.is_ok_and(|server| server.is_pairing());
        let (host, id, now) = (self.host.clone(), id.to_string(), (self.options.clock)());
        blocking(move || remove(&mut host.store.lock().unwrap(), &id, now, pairing)).await?
    }
}
async fn stop(running: &mut Option<Running>) {
    if let Some(running) = running.take() {
        let _ = running.stop.send(true);
        // Once it has ended, the port is free.
        let _ = running.task.await;
    }
}
fn turn_off(store: &mut Store) -> Result<(), String> {
    let mut gateway = store.gateway()?;
    gateway.enabled = false;
    store.save_gateway(&gateway)
}
/// Turns phone access off with the last phone, unless another is being paired.
/// The running server sees the change in the store and stops.
fn remove(store: &mut Store, id: &str, now: u64, pairing: bool) -> Result<(), String> {
    store.revoke_device(id, now)?;
    if !pairing && store.devices()?.iter().all(|d| d.revoked_at.is_some()) {
        turn_off(store)?;
    }
    Ok(())
}
/// The laptop's public key, in hex. A key is made only if none was ever
/// recorded. After that, one that is missing or different is an error: a new
/// one would look like an impostor to every paired phone.
fn host_key(keys: &dyn KeyStore, recorded: Option<&str>) -> Result<String, String> {
    let id = KeyId::new(KeyRole::Host, HOST_KEY).map_err(|e| e.to_string())?;
    let found = match recorded {
        Some(_) => keys.public_key(&id),
        // It exists when the app ended before recording it. No phone knows it.
        None => match keys.create(&id) {
            Err(KeyError::Exists) => keys.public_key(&id),
            other => other,
        },
    };
    let found = hex(&found.map_err(|e| e.to_string())?);
    if recorded.is_some_and(|recorded| recorded != found) {
        return Err("This laptop's key for phone access has changed.".into());
    }
    Ok(found)
}
/// Accepts only what Tailscale Serve prints, in its one spelling, because the
/// phone and the laptop both sign it.
fn serve_address(input: &str) -> Result<String, String> {
    let input = input.trim();
    let input = input.strip_suffix('/').unwrap_or(input);
    let host = input.strip_prefix("https://").unwrap_or_default();
    let (name, port) = host.split_once(':').unwrap_or((host, "443"));
    let label = |label: &str| {
        !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let valid = name.ends_with(".ts.net")
        && name.len() <= 253
        && name.split('.').count() >= 4
        && name.split('.').all(label)
        && port
            .parse::<u16>()
            .is_ok_and(|p| p > 0 && p.to_string() == port);
    if !valid {
        return Err(
            "Use the address Tailscale printed, such as https://laptop.example.ts.net:7443.".into(),
        );
    }
    Ok(input.strip_suffix(":443").unwrap_or(input).into())
}
/// Runs work that can wait for the database, the disk or the keychain.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| "Phone access failed.".into())
}

// ------------------------------------------------------------------ Pairing

/// What the laptop asks the user when a phone has used the code.
#[derive(Clone, Debug, PartialEq)]
pub struct PairingQuestion {
    pub pairing: String,
    pub name: String,
    pub login: String,
    /// The phone shows the same six digits.
    pub digits: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Refuse,
    Allow {
        /// The user also chose to let this phone approve notes.
        may_approve: bool,
    },
}
struct Pairing {
    id: String,
    secret: [u8; 32],
    expires: u64,
    wrong_proofs: u8,
    ask: Option<Box<dyn FnOnce(PairingQuestion) + Send>>,
    claim: Option<Claim>,
    state: PairingState,
}
/// The one phone that used the code.
struct Claim {
    request: PairingRequest,
    login: String,
    answer: PairingAnswer,
}
impl Pairing {
    fn state(&self, now: u64) -> PairingState {
        if self.state == PairingState::Waiting && now > self.expires {
            PairingState::Expired
        } else {
            self.state
        }
    }
}
impl Server {
    fn is_pairing(&self) -> bool {
        let pairing = self.pairing.lock().unwrap();
        pairing
            .as_ref()
            .is_some_and(|p| p.state(self.now()) == PairingState::Waiting)
    }
    fn begin_pairing(
        &self,
        ask: Box<dyn FnOnce(PairingQuestion) + Send>,
    ) -> Result<PairingCode, String> {
        let devices = self.host.store.lock().unwrap().devices()?;
        if devices.iter().filter(|d| d.revoked_at.is_none()).count() >= MAX_DEVICES {
            return Err(format!(
                "{MAX_DEVICES} phones are already paired. Remove one first."
            ));
        }
        let secret: [u8; 32] = random()?;
        let pairing = Pairing {
            id: id(),
            secret,
            expires: self.now() + PAIRING_MS,
            wrong_proofs: 0,
            ask: Some(ask),
            claim: None,
            state: PairingState::Waiting,
        };
        let code = PairingCode {
            version: 1,
            address: self.address.clone(),
            host_id: self.host_id.clone(),
            public_key: self.public_key.clone(),
            id: pairing.id.clone(),
            secret: hex(&secret),
        };
        *self.pairing.lock().unwrap() = Some(pairing);
        Ok(code)
    }
    /// Step 4 of the ceremony: a phone proves that it saw the code.
    fn claim(
        &self,
        id: &str,
        login: String,
        request: PairingRequest,
    ) -> Result<PairingAnswer, ErrorCode> {
        let mut open = self.pairing.lock().unwrap();
        let pairing = open
            .as_mut()
            .filter(|p| p.id == id && p.state(self.now()) == PairingState::Waiting)
            .ok_or(ErrorCode::NotFound)?;
        if request
            .verify(&pairing.secret, &self.host_id, &pairing.id)
            .is_err()
        {
            // Only someone who knows the pairing's ID gets here, so a stranger
            // can't end a pairing by guessing.
            if pairing.claim.is_none() {
                pairing.wrong_proofs += 1;
                if pairing.wrong_proofs >= MAX_WRONG_PROOFS {
                    *open = None;
                }
            }
            return Err(ErrorCode::Unauthorized);
        }
        if let Some(claim) = &pairing.claim {
            // The same phone asking again, because the reply was lost.
            return if claim.request == request && claim.login == login {
                Ok(claim.answer.clone())
            } else {
                Err(ErrorCode::PairingUsed)
            };
        }
        let device = new_device(&request, &login, 0, false);
        let store = self.host.store.lock().unwrap();
        let taken = store.device_record(&request.device).map_err(unavailable)?;
        drop(store);
        if taken.is_some() || !valid_name(&device.name) || !valid_key(&device.public_key) {
            return Err(ErrorCode::Invalid);
        }
        let nonce = random().map_err(unavailable)?;
        let answer = PairingAnswer::sign(&request, &self.host_id, &pairing.id, nonce, |t| {
            self.sign(t)
        })
        .map_err(unavailable)?;
        let digits = answer
            .digits(&request, &self.host_id, &pairing.id, &self.public_key)
            .map_err(|_| ErrorCode::Invalid)?;
        let question = PairingQuestion {
            pairing: pairing.id.clone(),
            name: request.name.clone(),
            login: login.clone(),
            digits,
        };
        pairing.expires = self.now() + CONFIRM_MS;
        pairing.claim = Some(Claim {
            request,
            login,
            answer: answer.clone(),
        });
        if let Some(ask) = pairing.ask.take() {
            std::thread::spawn(move || ask(question));
        }
        Ok(answer)
    }
    fn answer_pairing(&self, id: &str, answer: Answer) -> Result<(), String> {
        let now = self.now();
        let mut open = self.pairing.lock().unwrap();
        let waiting = open
            .as_mut()
            .filter(|p| p.id == id && p.state(now) == PairingState::Waiting);
        let Some((pairing, claim)) = waiting.and_then(|p| Some((&mut p.state, p.claim.as_ref()?)))
        else {
            return Err("This pairing has ended. Start again.".into());
        };
        // Whatever goes wrong below, the phone is not paired.
        *pairing = PairingState::Refused;
        if let Answer::Allow { may_approve } = answer {
            let device = new_device(&claim.request, &claim.login, now, may_approve);
            self.host.store.lock().unwrap().add_device(&device)?;
            *pairing = PairingState::Allowed;
        }
        Ok(())
    }
    /// Step 6: the phone waits for the laptop's user. It signs with the key it
    /// offered, which is not a paired one until the answer is yes.
    fn pairing_state(
        &self,
        id: &str,
        signed: &Signed,
        login: &str,
    ) -> Result<PairingStatus, ErrorCode> {
        let pairing = self.pairing.lock().unwrap();
        let pairing = pairing.as_ref().filter(|p| p.id == id);
        let (pairing, claim) = pairing
            .and_then(|p| Some((p, p.claim.as_ref()?)))
            .filter(|(_, claim)| claim.request.device == signed.authorization.device)
            .ok_or(ErrorCode::Unauthorized)?;
        signed.verify(&self.host_id, &claim.request.public_key)?;
        if claim.login != login {
            return Err(ErrorCode::IdentityChanged);
        }
        self.admit(&signed.authorization)?;
        Ok(PairingStatus {
            state: pairing.state(self.now()),
        })
    }
}
fn new_device(request: &PairingRequest, login: &str, now: u64, may_approve: bool) -> Device {
    let mut capabilities = Capability::DEFAULT.to_vec();
    if may_approve {
        capabilities.push(Capability::Approve);
    }
    Device {
        id: request.device.clone(),
        name: request.name.clone(),
        public_key: request.public_key.clone(),
        approval_key: None,
        capabilities,
        login: login.into(),
        paired_at: now,
        last_seen: None,
        revoked_at: None,
    }
}
fn random<const N: usize>() -> Result<[u8; N], String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "This device can't make a secure random number.")?;
    Ok(bytes)
}

// --------------------------------------------------------------- The server

struct Server {
    host: Arc<Host>,
    keys: Arc<dyn KeyStore>,
    options: Options,
    host_id: String,
    public_key: String,
    /// The address phones use, and the `Host` header that goes with it.
    address: String,
    authority: String,
    /// Nonces live in memory, so a request older than this run is refused.
    started: u64,
    strangers: Semaphore,
    phones: Mutex<HashMap<String, Phone>>,
    // Lock order: `pairing`, then the store.
    pairing: Mutex<Option<Pairing>>,
}
/// What is remembered about a phone while the server runs. An entry is made
/// only after a valid signature, so strangers can't fill the table.
struct Phone {
    /// Nonces already used, and until when they matter.
    nonces: HashMap<[u8; 16], u64>,
    /// Requests it may still make, as of `counted`.
    allowance: f64,
    counted: Instant,
    streams: Vec<Arc<Notify>>,
}
/// One TCP connection, which carries one request.
#[derive(Default)]
struct Connection {
    streaming: AtomicBool,
    /// Ends the connection even if the other side has stopped reading.
    cut: Notify,
}
impl Server {
    fn now(&self) -> u64 {
        (self.options.clock)()
    }
    fn sign(&self, text: &[u8]) -> Result<Vec<u8>, KeyError> {
        let id = KeyId::new(KeyRole::Host, HOST_KEY)?;
        self.keys.sign(&id, text, Consent::NotNeeded)
    }
    /// Accepts connections until told to stop, or until phone access is off in
    /// the store. Dropping `open` ends every connection.
    async fn listen(self: Arc<Self>, listener: TcpListener, mut stop: watch::Receiver<bool>) {
        let slots = Arc::new(Semaphore::new(self.options.limits.connections));
        let mut open = tokio::task::JoinSet::new();
        let turned_off = self.turned_off();
        tokio::pin!(turned_off);
        loop {
            tokio::select! {
                _ = stop.changed() => return,
                () = &mut turned_off => return,
                Some(_) = open.join_next() => {}
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        // With no slot free, the connection is simply closed.
                        if let Ok(slot) = slots.clone().try_acquire_owned() {
                            open.spawn(self.clone().serve(stream, slot));
                        }
                    }
                    // Out of file handles, most likely. Don't spin.
                    Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                },
            }
        }
    }
    async fn turned_off(&self) {
        let mut changes = self.host.store.lock().unwrap().changes();
        loop {
            changes.mark_unchanged();
            let host = self.host.clone();
            let gateway = blocking(move || host.store.lock().unwrap().gateway()).await;
            if matches!(gateway, Ok(Ok(gateway)) if !gateway.enabled) {
                // A phone that removed itself still gets its answer.
                tokio::time::sleep(Duration::from_millis(500)).await;
                return;
            }
            if changes.changed().await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    async fn serve(self: Arc<Self>, stream: TcpStream, _slot: OwnedSemaphorePermit) {
        let limits = self.options.limits.clone();
        let connection = Arc::new(Connection::default());
        let service = {
            let connection = connection.clone();
            hyper::service::service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                let (server, connection) = (self.clone(), connection.clone());
                async move {
                    let (parts, body) = request.into_parts();
                    let answer = server.answer(parts, Body::new(body), &connection).await;
                    let mut response = answer.unwrap_or_else(refusal);
                    for (name, value) in [
                        (header::CACHE_CONTROL, "no-store"),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    ] {
                        let headers = response.headers_mut();
                        headers.insert(name, HeaderValue::from_static(value));
                    }
                    Ok::<_, Infallible>(response)
                }
            })
        };
        // One request per connection, so a limit on one is a limit on both. It
        // costs little over loopback.
        let served = hyper::server::conn::http1::Builder::new()
            .timer(hyper_util::rt::TokioTimer::new())
            .keep_alive(false)
            .header_read_timeout(limits.header_time)
            .max_buf_size(MAX_HEADERS)
            .serve_connection(hyper_util::rt::TokioIo::new(stream), service);
        let too_long = async {
            tokio::time::sleep(limits.request_time).await;
            if connection.streaming.load(Ordering::SeqCst) {
                tokio::time::sleep(limits.stream_time).await;
            }
        };
        tokio::select! {
            _ = served => {}
            () = connection.cut.notified() => {}
            () = too_long => {}
        }
    }

    /// Every request goes through here, in the order the design gives.
    async fn answer(
        self: &Arc<Self>,
        parts: Parts,
        body: Body,
        connection: &Arc<Connection>,
    ) -> Result<Response, ErrorCode> {
        let login = self.addressed(&parts)?;
        let Some(route) = Route::of(&parts.method, &parts.uri) else {
            return Ok(StatusCode::NOT_FOUND.into_response());
        };
        if let Route::Hello | Route::Claim(_) = route {
            let _slot = self
                .strangers
                .try_acquire()
                .map_err(|_| ErrorCode::TooManyRequests)?;
            let body = self.read(&parts, body, MAX_STRANGER_BODY).await?;
            let server = self.clone();
            return blocking(move || match route {
                Route::Claim(id) => {
                    let answer = server.claim(&id, login, json(&body)?)?;
                    Ok(Json(answer).into_response())
                }
                _ => Ok(Json(server.hello(json(&body)?)?).into_response()),
            })
            .await
            .map_err(unavailable)?;
        }

        let header = single(&parts, header::AUTHORIZATION).ok_or(ErrorCode::Unauthorized)?;
        let authorization = Authorization::parse(header).map_err(|_| ErrorCode::Unauthorized)?;
        // Nobody's body is read before the phone it names is a known one.
        let server = self.clone();
        let device = authorization.device.clone();
        if !blocking(move || server.knows(&device))
            .await
            .map_err(unavailable)??
        {
            return Err(ErrorCode::Unauthorized);
        }
        let signed = Signed {
            body: self.read(&parts, body, MAX_BODY).await?,
            authorization,
            method: parts.method.to_string(),
            target: parts
                .uri
                .path_and_query()
                .map_or("/", |t| t.as_str())
                .into(),
        };
        if let Route::PairingState(id) = route {
            let server = self.clone();
            let state = blocking(move || server.pairing_state(&id, &signed, &login));
            return Ok(Json(state.await.map_err(unavailable)??).into_response());
        }
        let server = self.clone();
        let needs = route.needs();
        let device = blocking(move || server.authorize(&signed, &login, needs))
            .await
            .map_err(unavailable)??;
        self.act(route, device, connection).await
    }
    /// Refuses a request that didn't come through the published address, or
    /// that a web page sent. Returns the Tailscale login.
    fn addressed(&self, parts: &Parts) -> Result<String, ErrorCode> {
        let host = single(parts, header::HOST).ok_or(ErrorCode::Forbidden)?;
        if !host.eq_ignore_ascii_case(&self.authority)
            || parts.uri.authority().is_some()
            || parts.headers.contains_key(header::ORIGIN)
        {
            return Err(ErrorCode::Forbidden);
        }
        // Serve sets this itself and leaves it out for Funnel and tagged
        // devices. A local program can forge it, so it only ever refuses.
        single(parts, LOGIN)
            .filter(|login| {
                (1..=256).contains(&login.len()) && login.bytes().all(|b| b.is_ascii_graphic())
            })
            .map(Into::into)
            .ok_or(ErrorCode::Forbidden)
    }
    async fn read(&self, parts: &Parts, body: Body, limit: usize) -> Result<Vec<u8>, ErrorCode> {
        let length = single(parts, header::CONTENT_LENGTH).and_then(|v| v.parse::<usize>().ok());
        if length.is_some_and(|length| length > limit) {
            return Err(ErrorCode::TooLarge);
        }
        let read = async {
            let (mut read, mut chunks) = (Vec::new(), body.into_data_stream());
            while let Some(chunk) = chunks.next().await {
                let chunk = chunk.map_err(|_| ErrorCode::Invalid)?;
                if read.len() + chunk.len() > limit {
                    return Err(ErrorCode::TooLarge);
                }
                read.extend_from_slice(&chunk);
            }
            Ok(read)
        };
        tokio::time::timeout(self.options.limits.body_time, read)
            .await
            .map_err(|_| ErrorCode::Invalid)?
    }
    fn hello(&self, request: HelloRequest) -> Result<Hello, ErrorCode> {
        // The only way to make this fail is a nonce of the wrong form.
        if unhex(&request.nonce).is_none_or(|bytes| bytes.len() != 16) {
            return Err(ErrorCode::Invalid);
        }
        Hello::sign(
            &request.nonce,
            &self.address,
            &self.host_id,
            self.now(),
            env!("CARGO_PKG_VERSION"),
            |text| self.sign(text),
        )
        .map_err(unavailable)
    }
    /// A paired phone, a removed one, or the one being paired now.
    fn knows(&self, device: &str) -> Result<bool, ErrorCode> {
        let pairing = self.pairing.lock().unwrap();
        let claim = pairing.as_ref().and_then(|p| p.claim.as_ref());
        if claim.is_some_and(|claim| claim.request.device == device) {
            return Ok(true);
        }
        drop(pairing);
        let store = self.host.store.lock().unwrap();
        Ok(store.device_record(device).map_err(unavailable)?.is_some())
    }
    /// The checks that only a paired phone passes. Nothing is remembered about
    /// a request until its signature is known to be good.
    fn authorize(
        &self,
        signed: &Signed,
        login: &str,
        needs: &[Capability],
    ) -> Result<Device, ErrorCode> {
        let id = &signed.authorization.device;
        let mut store = self.host.store.lock().unwrap();
        let device = store.device_record(id).map_err(unavailable)?;
        let device = device.ok_or(ErrorCode::Unauthorized)?;
        signed.verify(&self.host_id, &device.public_key)?;
        if device.revoked_at.is_some() {
            return Err(ErrorCode::Revoked);
        }
        if device.login != login {
            return Err(ErrorCode::IdentityChanged);
        }
        self.admit(&signed.authorization)?;
        if !needs.iter().all(|capability| device.may(*capability)) {
            return Err(ErrorCode::Forbidden);
        }
        store.touch_device(id, self.now()).map_err(unavailable)?;
        Ok(device)
    }
    /// The time, the nonce and the request rate, for a signature that is good.
    fn admit(&self, authorization: &Authorization) -> Result<(), ErrorCode> {
        let (now, ts) = (self.now(), authorization.ts);
        // `<=`: a request from the same moment may have been answered by the
        // run before this one.
        if ts.abs_diff(now) > WINDOW_MS || ts <= self.started {
            return Err(ErrorCode::ClockSkew);
        }
        let limits = &self.options.limits;
        let mut phones = self.phones.lock().unwrap();
        let phone = phones
            .entry(authorization.device.clone())
            .or_insert_with(|| Phone {
                nonces: HashMap::new(),
                allowance: limits.burst,
                counted: Instant::now(),
                streams: Vec::new(),
            });
        phone.nonces.retain(|_, until| *until >= now);
        if phone.nonces.contains_key(&authorization.nonce) {
            return Err(ErrorCode::Replayed);
        }
        if phone.nonces.len() >= MAX_NONCES {
            return Err(ErrorCode::TooManyRequests);
        }
        // Used up even if the rate limit refuses it now, or a copy of this
        // request could succeed after the phone was told it had failed.
        phone.nonces.insert(authorization.nonce, ts + NONCE_MS);
        let earned = phone.counted.elapsed().as_secs_f64() * limits.per_second;
        phone.allowance = (phone.allowance + earned).min(limits.burst);
        phone.counted = Instant::now();
        if phone.allowance < 1.0 {
            return Err(ErrorCode::TooManyRequests);
        }
        phone.allowance -= 1.0;
        Ok(())
    }

    // ------------------------------------------------------------ Endpoints

    async fn act(
        self: &Arc<Self>,
        route: Route,
        device: Device,
        connection: &Arc<Connection>,
    ) -> Result<Response, ErrorCode> {
        let server = self.clone();
        if let Route::Stream(id) = route {
            let task = id.clone();
            blocking(move || server.view(&task))
                .await
                .map_err(unavailable)??;
            return Ok(self.stream(id, device.id, connection.clone()));
        }
        blocking(move || match route {
            Route::Tasks { before } => Ok(Json(server.tasks(before.as_deref())?).into_response()),
            Route::Task(id) => Ok(Json(server.view(&id)?).into_response()),
            Route::Cancel(id) => {
                server.view(&id)?;
                server.host.cancel(&id).map_err(unavailable)?;
                Ok(Json(server.view(&id)?).into_response())
            }
            Route::Leave => {
                let (now, pairing) = (server.now(), server.is_pairing());
                let mut store = server.host.store.lock().unwrap();
                remove(&mut store, &device.id, now, pairing).map_err(unavailable)?;
                Ok(Json(serde_json::json!({})).into_response())
            }
            // Handled before a phone is authorized, or just above.
            Route::Hello | Route::Claim(_) | Route::PairingState(_) | Route::Stream(_) => {
                Err(ErrorCode::NotFound)
            }
        })
        .await
        .map_err(unavailable)?
    }
    fn tasks(&self, before: Option<&str>) -> Result<RemoteTasks, ErrorCode> {
        self.host.healthy().map_err(unavailable)?;
        let store = self.host.store.lock().unwrap();
        let page = page(&store, before).map_err(unavailable)?;
        let (tasks, more, busy) = page.ok_or(ErrorCode::NotFound)?;
        let tasks = tasks
            .iter()
            .map(|(task, title)| {
                let grant = task.grant_id.as_ref().and_then(|id| store.grant(id).ok());
                let context = ViewContext {
                    grant: grant.as_ref(),
                    ..ViewContext::default()
                };
                summary(task, title, context)
            })
            .collect();
        Ok(RemoteTasks { tasks, more, busy })
    }
    fn view(&self, id: &str) -> Result<RemoteTask, ErrorCode> {
        self.host.healthy().map_err(unavailable)?;
        let store = self.host.store.lock().unwrap();
        let sql = "SELECT 1 FROM tasks WHERE id=?1";
        let known: Option<i64> = store
            .db
            .query_row(sql, [id], |r| r.get(0))
            .optional()
            .map_err(|_| ErrorCode::Unavailable)?;
        known.ok_or(ErrorCode::NotFound)?;
        let task = store.task(id).map_err(unavailable)?;
        let conversation = store.conversation(&task.conversation_id);
        let conversation = conversation.map_err(unavailable)?;
        let approvals = store.approvals_for(id).map_err(unavailable)?;
        let grant = task.grant_id.as_ref().and_then(|id| store.grant(id).ok());
        let context = ViewContext {
            grant: grant.as_ref(),
            requested_by: None,
            // Approving from a phone comes with its own endpoint. Until then
            // no phone is told that it may.
            may_approve: false,
        };
        Ok(view(&task, &conversation, &approvals, context))
    }

    // --------------------------------------------------------------- Streams

    fn stream(
        self: &Arc<Self>,
        task: String,
        device: String,
        connection: Arc<Connection>,
    ) -> Response {
        connection.streaming.store(true, Ordering::SeqCst);
        // Room for one update. While the phone hasn't taken it, later changes
        // are merged into the next one.
        let (updates, mut waiting) = mpsc::channel::<Event>(1);
        let end = Arc::new(Notify::new());
        if let Some(phone) = self.phones.lock().unwrap().get_mut(&device) {
            phone.streams.push(end.clone());
            // A phone that lost its connection opens a new stream before the
            // laptop knows that the old one is dead. So the oldest one goes.
            while phone.streams.len() > MAX_STREAMS {
                phone.streams.remove(0).notify_one();
            }
        }
        let server = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = server.feed(&task, &device, &updates) => {}
                () = updates.closed() => {}
                () = end.notified() => {}
                () = tokio::time::sleep(server.options.limits.stream_time) => {}
            }
            if let Some(phone) = server.phones.lock().unwrap().get_mut(&device) {
                phone.streams.retain(|open| !Arc::ptr_eq(open, &end));
            }
            // Ends the response. If nobody reads it, end the connection too.
            drop(updates);
            drop(server);
            tokio::time::sleep(Duration::from_millis(500)).await;
            connection.cut.notify_one();
        });
        let updates = stream::poll_fn(move |cx| waiting.poll_recv(cx)).map(Ok::<_, Infallible>);
        Sse::new(updates)
            .keep_alive(KeepAlive::new().interval(self.options.limits.heartbeat))
            .into_response()
    }
    /// Sends the task, then what changes, until the phone may not see it or
    /// there is nothing left to see. It waits for the store to change and never
    /// touches the task, so losing a stream has no effect on the work.
    async fn feed(self: &Arc<Self>, task: &str, device: &str, updates: &mpsc::Sender<Event>) {
        let mut changes = self.host.store.lock().unwrap().changes();
        let mut shown: Option<RemoteTask> = None;
        loop {
            changes.mark_unchanged();
            let (server, task, device) = (self.clone(), task.to_string(), device.to_string());
            let next = blocking(move || server.watch(&task, &device)).await;
            let Ok(Some(next)) = next else { return };
            let update = match &shown {
                None => Some(RemoteUpdate::Task(next.clone())),
                Some(shown) => shown.update_to(&next),
            };
            if let Some(update) = update {
                let Ok(event) = Event::default().json_data(&update) else {
                    return;
                };
                tokio::select! {
                    biased;
                    slot = updates.reserve() => {
                        let Ok(slot) = slot else { return };
                        slot.send(event);
                        shown = Some(next);
                    }
                    // Newer than what is waiting: look again.
                    changed = changes.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        tokio::time::sleep(self.options.limits.update_gap).await;
                        continue;
                    }
                }
            }
            if changes.changed().await.is_err() {
                return;
            }
            tokio::time::sleep(self.options.limits.update_gap).await;
        }
    }
    /// The task as this phone may see it now, or nothing.
    fn watch(&self, task: &str, device: &str) -> Option<RemoteTask> {
        let device = {
            let store = self.host.store.lock().unwrap();
            store.device_record(device).ok()??
        };
        if !device.may(Capability::View) {
            return None;
        }
        self.view(task).ok()
    }
}
/// A page of tasks with their conversations' titles, whether there are older
/// ones, and whether the laptop is working. None if `before` isn't a task.
#[allow(clippy::type_complexity)]
fn page(
    store: &Store,
    before: Option<&str>,
) -> Result<Option<(Vec<(crate::contract::Task, String)>, bool, bool)>, String> {
    let from: i64 = match before {
        None => i64::MAX,
        Some(id) => {
            let sql = "SELECT rowid FROM tasks WHERE id=?1";
            let row = store.db.query_row(sql, [id], |r| r.get(0)).optional();
            match row.map_err(err)? {
                Some(row) => row,
                None => return Ok(None),
            }
        }
    };
    // Titles only: a conversation can hold megabytes.
    let mut rows = store
        .db
        .prepare(
            "SELECT t.data, json_extract(c.data,'$.title') FROM tasks t
             JOIN conversations c ON c.id=json_extract(t.data,'$.conversationId')
             WHERE t.rowid<?1 ORDER BY t.rowid DESC LIMIT ?2",
        )
        .map_err(err)?;
    let mut tasks = rows
        .query_map(params![from, PAGE as i64 + 1], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(err)?
        .map(|row| {
            let (task, title) = row.map_err(err)?;
            Ok((serde_json::from_str(&task).map_err(err)?, title))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let more = tasks.len() > PAGE;
    tasks.truncate(PAGE);
    let mut states = store
        .db
        .prepare("SELECT DISTINCT json_extract(data,'$.state') FROM tasks")
        .map_err(err)?;
    let states = states
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(err)?;
    let mut busy = false;
    for state in states {
        let state = serde_json::Value::String(state.map_err(err)?);
        let state: Status = serde_json::from_value(state).map_err(err)?;
        busy |= state.active();
    }
    Ok(Some((tasks, more, busy)))
}

// ----------------------------------------------------------------- Requests

/// Everything a request can ask for. Anything else is an empty 404.
#[derive(Clone, Debug, PartialEq)]
enum Route {
    Hello,
    Claim(String),
    PairingState(String),
    Tasks {
        before: Option<String>,
    },
    Task(String),
    Stream(String),
    Cancel(String),
    /// The phone removes itself.
    Leave,
}
impl Route {
    /// Reads the path as it was sent. Nothing is decoded, so there is one
    /// spelling of each, and the signature covers it.
    fn of(method: &Method, uri: &Uri) -> Option<Self> {
        let id = |id: &str| is_id(id).then(|| id.to_string());
        let parts: Vec<_> = uri.path().strip_prefix("/v1/")?.split('/').collect();
        if (method.as_str(), &parts[..]) == ("GET", &["tasks"]) {
            let before = match uri.query() {
                None => None,
                Some(query) => Some(id(query.strip_prefix("before=")?)?),
            };
            return Some(Self::Tasks { before });
        }
        if uri.query().is_some() {
            return None;
        }
        Some(match (method.as_str(), &parts[..]) {
            ("POST", ["hello"]) => Self::Hello,
            ("POST", ["pairings", pairing]) => Self::Claim(id(pairing)?),
            ("GET", ["pairings", pairing]) => Self::PairingState(id(pairing)?),
            ("GET", ["tasks", task]) => Self::Task(id(task)?),
            ("GET", ["tasks", task, "stream"]) => Self::Stream(id(task)?),
            ("POST", ["tasks", task, "cancel"]) => Self::Cancel(id(task)?),
            ("DELETE", ["device"]) => Self::Leave,
            _ => return None,
        })
    }
    /// What a paired phone must have been given to use it.
    fn needs(&self) -> &'static [Capability] {
        match self {
            Self::Tasks { .. } | Self::Task(_) | Self::Stream(_) => &[Capability::View],
            // It answers with the task.
            Self::Cancel(_) => &[Capability::View, Capability::Cancel],
            // Leaving needs no permission. The others aren't for paired phones.
            Self::Leave | Self::Hello | Self::Claim(_) | Self::PairingState(_) => &[],
        }
    }
}
/// A request as it was signed.
struct Signed {
    authorization: Authorization,
    method: String,
    target: String,
    body: Vec<u8>,
}
impl Signed {
    fn verify(&self, host: &str, public_key: &str) -> Result<(), ErrorCode> {
        let request = Request {
            host,
            method: &self.method,
            target: &self.target,
            body: &self.body,
        };
        let key = unhex(public_key).ok_or(ErrorCode::Unauthorized)?;
        self.authorization
            .verify(&request, &key)
            .map_err(|_| ErrorCode::Unauthorized)
    }
}
/// A header that is there exactly once. Two would leave open which one counts.
fn single(parts: &Parts, name: HeaderName) -> Option<&str> {
    let mut values = parts.headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}
fn json<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, ErrorCode> {
    serde_json::from_slice(body).map_err(|_| ErrorCode::Invalid)
}
/// The laptop's own errors can name files or keys, so a phone gets none of
/// them, only that something failed.
fn unavailable<E>(_: E) -> ErrorCode {
    ErrorCode::Unavailable
}
fn refusal(code: ErrorCode) -> Response {
    use ErrorCode::*;
    let (status, message) = match code {
        Unauthorized => (401, "This phone is not paired with this laptop."),
        ClockSkew => (401, "The phone's and the laptop's clocks differ."),
        Replayed => (401, "This request was already used."),
        Revoked => (403, "This phone was removed from this laptop."),
        IdentityChanged => (
            403,
            "This phone is signed in to Tailscale with another account.",
        ),
        Forbidden => (403, "This isn't allowed."),
        Invalid => (400, "This request isn't valid."),
        TooLarge => (413, "This request is too large."),
        TooManyRequests => (429, "Too many requests. Try again in a moment."),
        NotFound => (404, "This isn't on the laptop any more."),
        PairingUsed => (
            409,
            "This code was already used. Make a new one on the laptop.",
        ),
        _ => (503, "The laptop can't answer right now."),
    };
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
    let message = message.into();
    (status, Json(RemoteError { code, message })).into_response()
}
#[cfg(test)]
#[path = "gateway_tests.rs"]
mod tests;
