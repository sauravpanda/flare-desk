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
use crate::phone_folders::{unsay, FolderQuestion, PhoneFolder};
use crate::remote::{RemoteFolder, RemoteFolders};
use crate::{
    contract::{id, Approval, Conversation, Grant, Task},
    devices::{valid_key, valid_name, Capability, Device, Gateway, MAX_DEVICES},
    host::Host,
    keys::{Consent, KeyError, KeyId, KeyRole, KeyStore},
    remote::{
        approval_digits, conversation_of, folder_label, hex, is_id, operation_key, serve_address,
        summary, unhex, view, ApprovalKey, ApprovalKeyState, ApprovalKeyStatus, Authorization,
        ErrorCode, Hello, HelloRequest, KeyChange, KeyChanged, PairingAnswer, PairingCode,
        PairingRequest, PairingState, PairingStatus, RemoteChanged, RemoteError, RemoteRevoked,
        RemoteSubmit, RemoteTask, RemoteTasks, RemoteUpdate, Request, ViewContext,
    },
    store::{err, Store},
};
use axum::{
    body::{Body, HttpBody},
    http::{header, request::Parts, HeaderName, HeaderValue, Method, StatusCode, Uri},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    Json,
};
use futures_util::{stream, StreamExt};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{mpsc, watch, Notify},
    task::JoinHandle,
};

/// A signed request is good for this long on either side of its time.
const WINDOW_MS: u64 = 60_000;
/// How far ahead the gateway reserves time in the store. See `Clock`.
const RESERVE_MS: u64 = 10 * 60_000;
/// Nonces remembered for one phone. Its request rate stays far below this.
const MAX_NONCES: usize = 4096;
const PAIRING_MS: u64 = 5 * 60_000;
/// How long the user has to answer once a phone has used the code.
const CONFIRM_MS: u64 = 2 * 60_000;
const MAX_WRONG_PROOFS: u8 = 5;
/// How long a phone's approval key waits for the laptop's user.
const OFFER_MS: u64 = 5 * 60_000;
/// Every folder ever shared, oldest first.
const GRANTS: &str = "SELECT data FROM grants ORDER BY rowid";
/// A greeting or a pairing request, which anyone may send.
const MAX_BODY: usize = 4 * 1024;
/// A message from a paired phone, whose text has a limit of its own.
const MAX_SUBMISSION: usize = 64 * 1024;
/// Messages being received for one phone ID. Whether that phone really sent
/// them is known only when all of it is there, and anyone may know an ID.
const SUBMISSIONS: usize = 2;
/// Greetings being read or answered: for logins of paired phones, and for all
/// others. The two don't share, so strangers can't use up what phones need.
const PAIRED_GREETINGS: usize = 8;
const OTHER_GREETINGS: usize = 4;
const CLAIMS: usize = 4;
/// The most of each kind for one login. A phone may send a greeting before
/// every request, and two phones can share a login, each starting a refresh, a
/// stream and a cancel at once.
const PAIRED_PER_LOGIN: usize = 6;
const OTHER_PER_LOGIN: usize = 2;
/// Requests of any kind being checked, for one login, and for all logins
/// without a paired phone. With two to spare for one paired login, because a
/// connection that was answered takes a moment to close.
const PAIRED_ASKING: usize = 8;
const OTHERS_PER_LOGIN: usize = 4;
const OTHERS_ASKING: usize = 9;
/// Places out of `Limits::unverified` that requests being checked never take.
/// The login is known only once a request was read, so every connection must
/// get that far, however busy the laptop is.
const ARRIVING: usize = 3;
/// A connection may be silent this long before another can take its place.
const GRACE: Duration = Duration::from_millis(20);
const MAX_HEADERS: usize = 16 * 1024;
const MAX_STREAMS: usize = 2;
const PAGE: usize = 50;
/// The port phones use. Funnel, Tailscale's public option, can't use it.
const SERVE_PORT: u16 = 7443;
/// Ports to try when the usual one is taken.
const PORTS_TO_TRY: u16 = 20;
/// The name of the laptop's first key. A reset gives the next one another.
const HOST_KEY: &str = "main";
const LOGIN: HeaderName = HeaderName::from_static("tailscale-user-login");

/// The limits that depend on time or load, so that tests can shorten them.
#[derive(Clone, Debug)]
pub struct Limits {
    /// All connections. What `unverified` leaves is for phones' signed requests.
    pub connections: usize,
    /// Connections that haven't carried a valid signature: idle ones, those
    /// still sending, and all strangers.
    pub unverified: usize,
    /// Connections one phone may have, streams included.
    pub per_phone: usize,
    pub header_time: Duration,
    pub body_time: Duration,
    /// For a message, which is larger and may come over a slow network.
    pub submission_time: Duration,
    /// A message may arrive for this long before another request can cut it.
    pub submission_grace: Duration,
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
            unverified: 20,
            per_phone: 6,
            header_time: Duration::from_secs(5),
            body_time: Duration::from_millis(1500),
            submission_time: Duration::from_secs(10),
            submission_grace: Duration::from_secs(2),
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
    /// The laptop's date and time in milliseconds. The user or the system can
    /// set it, so it is only written down and never decides anything alone.
    pub wall: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// Milliseconds that only ever go forward, also while the laptop sleeps.
    pub steady: Arc<dyn Fn() -> u64 + Send + Sync>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            wall: Arc::new(crate::contract::now),
            steady: Arc::new(steady_ms),
        }
    }
}
/// `Instant` stands still while a Mac or a Linux laptop sleeps. The phone's
/// clock doesn't, so its requests would then seem to come from the future.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn steady_ms() -> u64 {
    // On macOS this one counts sleep, like CLOCK_MONOTONIC, and unlike it is
    // not moved when the date is set.
    #[cfg(target_os = "macos")]
    const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC_RAW;
    #[cfg(target_os = "linux")]
    const CLOCK: libc::clockid_t = libc::CLOCK_BOOTTIME;
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a valid place for the result.
    let failed = unsafe { libc::clock_gettime(CLOCK, &mut time) };
    assert_eq!(failed, 0, "this system has no steady clock");
    time.tv_sec as u64 * 1000 + time.tv_nsec as u64 / 1_000_000
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn steady_ms() -> u64 {
    static BEGAN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_millis() as u64
}
/// The time that requests are signed with. It starts from the laptop's clock,
/// then goes its own steady way: setting the laptop's clock neither locks a
/// phone out nor makes an old request good again. Phones learn it from the
/// greeting, so it doesn't have to be right.
///
/// It never repeats across runs either. The store holds a time that no run has
/// reached yet (`Gateway::reserved`), and the next run starts there or later.
struct Clock {
    steady: Arc<dyn Fn() -> u64 + Send + Sync>,
    began: u64,
    started: u64,
    /// Requests from after this time wait until more is reserved.
    reserved: AtomicU64,
}
impl Clock {
    fn new(options: &Options, reserved: u64) -> Self {
        let started = (options.wall)().max(reserved);
        Self {
            steady: options.steady.clone(),
            began: (options.steady)(),
            started,
            reserved: AtomicU64::new(started + RESERVE_MS),
        }
    }
    fn now(&self) -> u64 {
        self.started + (self.steady)().saturating_sub(self.began)
    }
    fn reserved(&self) -> u64 {
        self.reserved.load(Ordering::SeqCst)
    }
    fn is_running_out(&self) -> bool {
        self.now() + RESERVE_MS / 2 > self.reserved()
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
    /// Why phone access couldn't start with the app.
    problem: Mutex<Option<String>>,
}
/// What the laptop's own screen shows.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneStatus {
    pub enabled: bool,
    pub listening: bool,
    pub problem: Option<String>,
    pub address: Option<String>,
    pub off_command: String,
    pub phones: Vec<PairedPhone>,
    /// The shared folders that can be allowed for a phone.
    pub folders: Vec<PhoneFolder>,
    pub pairing: Option<PairingProgress>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedPhone {
    pub id: String,
    pub name: String,
    pub login: String,
    pub may_approve: bool,
    /// It sent a key to approve with, which waits for the user's answer.
    pub asks_to_approve: bool,
    /// Such a key still keeps its place, but can't be allowed any more.
    pub request_ended: bool,
    /// The shared folders it may ask about.
    pub folders: Vec<PhoneFolder>,
    pub paired_at: u64,
    pub last_seen: Option<u64>,
    pub revoked_at: Option<u64>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingProgress {
    pub id: String,
    pub state: PairingState,
    /// A phone used the code, and the user is being asked about it.
    pub asking: bool,
    pub seconds_left: u64,
}
/// What to do in a terminal before phone access can be turned on.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Setup {
    pub port: u16,
    /// The usual port was taken.
    pub moved: bool,
    pub command: String,
}
struct Running {
    server: Arc<Server>,
    port: u16,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}
pub(crate) const OFF: &str = "Phone access is off.";
impl PhoneAccess {
    pub fn new(host: Arc<Host>, keys: Arc<dyn KeyStore>, options: Options) -> Self {
        Self {
            host,
            keys,
            options,
            running: tokio::sync::Mutex::new(None),
            problem: Mutex::default(),
        }
    }
    pub async fn status(&self) -> Result<PhoneStatus, String> {
        let server = self.server().await.ok();
        let problem = self.problem.lock().unwrap().clone();
        let host = self.host.clone();
        blocking(move || {
            let (gateway, devices, folders) = {
                let store = host.store.lock().unwrap();
                let devices = store.devices()?.into_iter().map(|device| {
                    let folders = store.shown_folders_of(&device)?;
                    Ok((device, folders))
                });
                let devices: Vec<_> = devices.collect::<Result<_, String>>()?;
                (store.gateway()?, devices, store.shown_folders()?)
            };
            let offers = server.as_ref().map(|server| server.waiting_offers());
            let offers = offers.unwrap_or_default();
            // By phone: whether the offer is from the key that it has now.
            let asks = |d: &Device| {
                offers
                    .get(&d.id)
                    .map(|key| key.as_ref() == Some(&d.public_key))
            };
            let phones = devices.into_iter().map(|(d, folders)| PairedPhone {
                folders,
                may_approve: approves(&d),
                asks_to_approve: asks(&d) == Some(true),
                request_ended: asks(&d) == Some(false),
                id: d.id,
                name: d.name,
                login: d.login,
                paired_at: d.paired_at,
                last_seen: d.last_seen,
                revoked_at: d.revoked_at,
            });
            Ok(PhoneStatus {
                enabled: gateway.enabled,
                listening: gateway.enabled && server.is_some(),
                problem,
                address: gateway.address,
                off_command: format!("tailscale serve --https={SERVE_PORT} off"),
                phones: phones.collect(),
                folders,
                pairing: server.and_then(|server| server.progress()),
            })
        })
        .await?
    }
    /// Finds a free port and gives the command that publishes it. The port is
    /// taken only when phone access is turned on, with the address that the
    /// command prints.
    pub async fn setup(&self) -> Result<Setup, String> {
        let host = self.host.clone();
        let usual = blocking(move || host.store.lock().unwrap().gateway()).await??;
        let usual = usual.port;
        for port in usual..=usual.saturating_add(PORTS_TO_TRY) {
            if TcpListener::bind(("127.0.0.1", port)).await.is_ok() {
                // An address, because `localhost` can also mean `[::1]`, where
                // another account's program could be listening.
                let target = format!("http://127.0.0.1:{port}");
                return Ok(Setup {
                    port,
                    moved: port != usual,
                    command: format!("tailscale serve --bg --https={SERVE_PORT} {target}"),
                });
            }
        }
        Err("No free port was found. Close other apps and try again.".into())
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
        self.start(gateway).await?;
        *self.problem.lock().unwrap() = None;
        Ok(())
    }
    /// Starts listening again if phone access was on when the app last ran.
    pub async fn resume(&self) -> Result<bool, String> {
        let host = self.host.clone();
        let gateway = blocking(move || host.store.lock().unwrap().gateway()).await??;
        // The app may have ended during the pairing that kept access on after
        // the last phone was removed.
        let host = self.host.clone();
        let left = blocking(move || {
            let mut store = host.store.lock().unwrap();
            let left = gateway.enabled && !store.devices()?.is_empty() && no_phones(&store)?;
            if left {
                turn_off(&mut store)?;
            }
            Ok::<_, String>((left, gateway))
        });
        let (left, gateway) = left.await??;
        let on = gateway.enabled && !left;
        if on {
            let started = self.start(gateway).await;
            *self.problem.lock().unwrap() = started.clone().err();
            started?;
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
    /// Gives this laptop a new key, removes every phone and turns phone access
    /// off. For a laptop that may have been copied, one whose data came from a
    /// backup, and one whose key is gone.
    pub async fn reset(&self) -> Result<(), String> {
        let mut running = self.running.lock().await;
        stop(&mut running).await;
        let (host, keys) = (self.host.clone(), self.keys.clone());
        let now = (self.options.wall)();
        blocking(move || {
            let name = id();
            let key = KeyId::new(KeyRole::Host, &name).map_err(|e| e.to_string())?;
            let public_key = hex(&keys.create(&key).map_err(|e| e.to_string())?);
            let mut store = host.store.lock().unwrap();
            let reset = store.reset_phone_access(&public_key, &name, now);
            drop(store);
            if reset.is_err() {
                // The old key is still the recorded one.
                let _ = keys.delete(&key);
                return reset;
            }
            delete_other_host_keys(&*keys, &key);
            Ok(())
        })
        .await??;
        *self.problem.lock().unwrap() = None;
        Ok(())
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
        let (host, keys) = (self.host.clone(), self.keys.clone());
        // Read again, because a reset may have come first.
        let found = blocking(move || {
            let now = host.store.lock().unwrap().gateway()?;
            let id = host_key_id(&now).map_err(|e| e.to_string())?;
            let public_key = host_key(&*keys, &id, now.public_key.as_deref())?;
            Ok::<_, String>((now.key_name, id, public_key))
        });
        let (key_name, host_key, public_key) = found.await??;
        gateway.key_name = key_name;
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
        let options = self.options.clone();
        let (host_id, changes, clock, logins) = blocking(move || {
            let mut store = host.store.lock().unwrap();
            let clock = Clock::new(&options, store.gateway()?.reserved);
            gateway.reserved = clock.reserved();
            store.save_gateway(&gateway)?;
            let logins = paired_logins(&store)?;
            Ok::<_, String>((store.device.clone(), store.changes(), clock, logins))
        })
        .await??;
        let server = Arc::new(Server {
            host: self.host.clone(),
            keys: self.keys.clone(),
            host_key,
            host_id,
            public_key,
            authority: address
                .strip_prefix("https://")
                .unwrap_or_default()
                .to_string(),
            address,
            clock,
            changes,
            options: self.options.clone(),
            open: Mutex::default(),
            paired_logins: Mutex::new(logins),
            strangers: Mutex::default(),
            phones: Mutex::default(),
            pairing: Mutex::default(),
            offers: Mutex::default(),
            last_left: AtomicBool::new(false),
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
            let _ = blocking(move || {
                if let Some(pairing) = server.pairing.lock().unwrap().as_mut() {
                    if pairing.state == PairingState::Waiting {
                        pairing.state = PairingState::Refused;
                    }
                }
            })
            .await;
        }
    }
    pub(crate) async fn with_store<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let host = self.host.clone();
        blocking(move || work(&mut host.store.lock().unwrap())).await?
    }
    pub async fn rename_phone(&self, id: &str, name: &str) -> Result<(), String> {
        let (host, id, name) = (self.host.clone(), id.to_string(), name.trim().to_string());
        blocking(move || {
            let mut store = host.store.lock().unwrap();
            store.change_device(&id, |device| device.name = name)
        })
        .await??;
        Ok(())
    }
    /// What to ask the user about a phone that wants to approve notes.
    pub async fn approving_question(&self, id: &str) -> Result<ApprovingQuestion, String> {
        let (server, id) = (self.server().await?, id.to_string());
        blocking(move || server.approving_question(&id)).await?
    }
    /// Only for the answer of a system dialog that a page can't press.
    pub async fn answer_approving(
        &self,
        question: &ApprovingQuestion,
        answer: Answer,
    ) -> Result<(), String> {
        let (server, question) = (self.server().await?, question.clone());
        blocking(move || server.answer_approving(&question, answer)).await?
    }
    /// Takes the right to approve away, and with it the approval key. A key that
    /// waits for an answer is refused too.
    pub async fn stop_approving(&self, id: &str) -> Result<(), String> {
        let server = self.server().await.ok();
        let (host, id) = (self.host.clone(), id.to_string());
        blocking(move || {
            let mut offers = server.as_ref().map(|s| s.offers.lock().unwrap());
            if let Some(offer) = offers.as_mut().and_then(|offers| offers.get_mut(&id)) {
                offer.refused = true;
            }
            let mut store = host.store.lock().unwrap();
            store.change_device(&id, |device| {
                device.capabilities.retain(|c| *c != Capability::Approve);
            })
        })
        .await??;
        Ok(())
    }
    /// Frees the place of a request that can't be allowed any more, as a refusal
    /// does. One that can still be allowed is answered only by the dialog.
    pub async fn dismiss_request(&self, id: &str) -> Result<(), String> {
        let (server, id) = (self.server().await?, id.to_string());
        blocking(move || server.dismiss_request(&id)).await?
    }
    pub async fn folder_question(
        &self,
        device: &str,
        grant: &str,
    ) -> Result<FolderQuestion, String> {
        let (device, grant) = (device.to_string(), grant.to_string());
        self.with_store(move |store| store.folder_question(&device, &grant))
            .await
    }
    /// Only for the answer of a system dialog that a page can't press.
    pub async fn answer_folder(
        &self,
        question: &FolderQuestion,
        answer: Answer,
    ) -> Result<(), String> {
        if answer == Answer::Refuse {
            return Ok(());
        }
        let question = question.clone();
        self.with_store(move |store| {
            if !store.gateway()?.enabled {
                return Err(OFF.into());
            }
            store.allow_folder(&question)
        })
        .await
    }
    /// A task that is reading the folder for this phone stops by itself.
    pub async fn stop_folder(&self, device: &str, grant: &str) -> Result<(), String> {
        let (device, grant) = (device.to_string(), grant.to_string());
        self.with_store(move |store| {
            store.change_device(&device, |device| device.folders.retain(|id| *id != grant))
        })
        .await?;
        Ok(())
    }
    /// Removes a phone. Its streams close, and with the last phone gone
    /// nothing listens any more.
    pub async fn remove_phone(&self, id: &str) -> Result<(), String> {
        let id = id.to_string();
        if let Ok(server) = self.server().await {
            return blocking(move || server.remove(&id, |_| Ok(()))).await?;
        }
        let (host, now) = (self.host.clone(), (self.options.wall)());
        blocking(move || {
            let mut store = host.store.lock().unwrap();
            store.revoke_device(&id, now)?;
            if no_phones(&store)? {
                turn_off(&mut store)?;
            }
            Ok(())
        })
        .await?
    }
}
async fn stop(running: &mut Option<Running>) {
    if let Some(running) = running.take() {
        let _ = running.stop.send(true);
        // Once it has ended, the port is free.
        let _ = running.task.await;
        // A dialog that is still open can't pair a phone any more.
        let _ = blocking(move || *running.server.pairing.lock().unwrap() = None).await;
    }
}
fn turn_off(store: &mut Store) -> Result<(), String> {
    let mut gateway = store.gateway()?;
    gateway.enabled = false;
    store.save_gateway(&gateway)
}
fn paired_logins(store: &Store) -> Result<HashSet<String>, String> {
    let devices = store.devices()?.into_iter();
    let live = devices.filter(|d| d.revoked_at.is_none());
    Ok(live.map(|d| d.login).collect())
}
fn no_phones(store: &Store) -> Result<bool, String> {
    Ok(store.devices()?.iter().all(|d| d.revoked_at.is_some()))
}
fn host_key_id(gateway: &Gateway) -> Result<KeyId, KeyError> {
    let name = gateway.key_name.as_deref().unwrap_or(HOST_KEY);
    KeyId::new(KeyRole::Host, name)
}
/// Deletes laptop keys that a reset replaced and couldn't delete, or made and
/// never used. If this fails, the next start tries again.
fn delete_other_host_keys(keys: &dyn KeyStore, current: &KeyId) {
    for key in keys.list(KeyRole::Host).unwrap_or_default() {
        if key != *current {
            let _ = keys.delete(&key);
        }
    }
}
/// The laptop's public key, in hex. A key is made only if none was ever
/// recorded. After that, one that is missing or different is an error: a new
/// one would look like an impostor to every paired phone.
fn host_key(keys: &dyn KeyStore, id: &KeyId, recorded: Option<&str>) -> Result<String, String> {
    let found = match recorded {
        Some(_) => keys.public_key(id),
        // It exists when the app ended before recording it. No phone knows it.
        None => match keys.create(id) {
            Err(KeyError::Exists) => keys.public_key(id),
            other => other,
        },
    };
    let found = hex(&found.map_err(|e| e.to_string())?);
    if recorded.is_some_and(|recorded| recorded != found) {
        return Err("This laptop's key for phone access has changed.".into());
    }
    if recorded.is_some() {
        delete_other_host_keys(keys, id);
    }
    Ok(found)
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
    /// Pairs the phone, with the rights every phone gets. Approving notes is a
    /// question of its own.
    Allow,
}
struct Pairing {
    id: String,
    secret: [u8; 32],
    /// When it ends, by both clocks, whichever gets there first.
    expires: (u64, u64),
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
    fn state(&self, options: &Options) -> PairingState {
        let over = (options.steady)() > self.expires.0 || (options.wall)() > self.expires.1;
        if self.state == PairingState::Waiting && over {
            PairingState::Expired
        } else {
            self.state
        }
    }
    fn waits(&self, options: &Options) -> bool {
        self.state(options) == PairingState::Waiting
    }
}
fn from_now(options: &Options, ms: u64) -> (u64, u64) {
    ((options.steady)() + ms, (options.wall)() + ms)
}
impl Server {
    fn progress(&self) -> Option<PairingProgress> {
        let pairing = self.pairing.lock().unwrap();
        let pairing = pairing.as_ref()?;
        let options = &self.options;
        let (steady, wall) = pairing.expires;
        let left = steady.saturating_sub((options.steady)());
        let left = left.min(wall.saturating_sub((options.wall)()));
        let state = pairing.state(options);
        Some(PairingProgress {
            id: pairing.id.clone(),
            state,
            asking: state == PairingState::Waiting && pairing.claim.is_some(),
            seconds_left: left.div_ceil(1000),
        })
    }
    /// Whether a phone could use this code now. Asked before its request is
    /// read, so that only someone who saw a code can make the laptop wait.
    fn takes_claims(&self, id: &str) -> bool {
        let pairing = self.pairing.lock().unwrap();
        let pairing = pairing.as_ref().filter(|p| p.id == id);
        pairing.is_some_and(|p| p.waits(&self.options))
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
            expires: from_now(&self.options, PAIRING_MS),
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
            .filter(|p| p.id == id && p.waits(&self.options))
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
        let device = new_device(&request, &login, 0);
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
        pairing.expires = from_now(&self.options, CONFIRM_MS);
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
        let mut open = self.pairing.lock().unwrap();
        let waiting = open
            .as_mut()
            .filter(|p| p.id == id && p.waits(&self.options));
        let Some((pairing, claim)) = waiting.and_then(|p| Some((&mut p.state, p.claim.as_ref()?)))
        else {
            return Err("This pairing has ended. Start again.".into());
        };
        // Whatever goes wrong below, the phone is not paired.
        *pairing = PairingState::Refused;
        if answer == Answer::Allow {
            let now = (self.options.wall)();
            let device = new_device(&claim.request, &claim.login, now);
            let mut store = self.host.store.lock().unwrap();
            if !store.gateway()?.enabled {
                return Err(OFF.into());
            }
            store.add_device(&device)?;
            self.paired_logins.lock().unwrap().insert(device.login);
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
            state: pairing.state(&self.options),
        })
    }
}
/// The key with which the user allowed this phone to approve.
fn allowed_key(device: &Device) -> Option<&String> {
    let key = device.approval_key.as_ref();
    key.filter(|_| device.may(Capability::Approve))
}
fn approves(device: &Device) -> bool {
    allowed_key(device).is_some()
}
fn new_device(request: &PairingRequest, login: &str, now: u64) -> Device {
    Device {
        id: request.device.clone(),
        name: request.name.clone(),
        public_key: request.public_key.clone(),
        approval_key: None,
        capabilities: Capability::DEFAULT.to_vec(),
        folders: Vec::new(),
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

// ------------------------------------------------------- Keys for approving

/// `Offer::device_key` is None, or not the phone's any more.
const ENDED: &str = "This request can’t be allowed any more. Dismiss it, then start again on the phone. If you didn’t start it, remove the phone and pair it again.";

/// A key that a phone wants to approve with. It counts for nothing until the
/// user has compared the digits, and then exactly this key is stored.
struct Offer {
    key: String,
    /// Chosen after the key arrived.
    challenge: String,
    /// The key that signed the request. None once this can't be allowed any more:
    /// the phone has another key, or a yes came to nothing. It still keeps its
    /// place then, so nobody can ask for one challenge after another.
    device_key: Option<String>,
    expires: (u64, u64),
    refused: bool,
}
impl Offer {
    fn is_over(&self, options: &Options) -> bool {
        (options.steady)() > self.expires.0 || (options.wall)() > self.expires.1
    }
    fn is_from(&self, device_key: &String) -> bool {
        self.device_key.as_ref() == Some(device_key)
    }
}
/// What the laptop asks the user about such a key. The answer is only for the key
/// that these digits belong to.
#[derive(Clone, Debug, PartialEq)]
pub struct ApprovingQuestion {
    pub name: String,
    pub login: String,
    /// The laptop's date and time.
    pub paired: String,
    /// The phone shows the same six digits.
    pub digits: String,
    /// A yes replaces the key that this phone approves with now.
    pub replaces: bool,
    device: String,
    key: String,
    challenge: String,
}
#[cfg(test)]
impl ApprovingQuestion {
    pub fn example(replaces: bool) -> Self {
        Self {
            name: "Alex's iPhone".into(),
            login: "alex@example.com".into(),
            paired: "3 May 2026".into(),
            digits: "482913".into(),
            replaces,
            device: "phone-1".into(),
            key: "key".into(),
            challenge: "challenge".into(),
        }
    }
}
impl Server {
    /// Keeps the key a phone wants to approve with until the user answers. The
    /// first one waits alone: another one is refused, not put in its place, so
    /// nobody can try one after another. Only time or the user frees the place,
    /// and nothing the phone does. The same key again gets the same answer.
    fn offer_key(
        &self,
        offered: &ApprovalKey,
        phone: &Verified,
        needs: &[Capability],
    ) -> Result<ApprovalKeyStatus, ErrorCode> {
        let key = &offered.public_key;
        if !valid_key(key) || offered.verify(&self.host_id, &phone.id).is_err() {
            return Err(ErrorCode::Invalid);
        }
        let challenge = hex(&random::<16>().map_err(unavailable)?);
        let mut offers = self.offers.lock().unwrap();
        let store = self.host.store.lock().unwrap();
        let device = Self::asking(&store, phone, needs)?;
        let allowed = allowed_key(&device);
        if allowed == Some(key) {
            // Signing can take long, and the desktop window waits for the store.
            drop((offers, store));
            return self.key_status(ApprovalKeyState::Allowed, allowed, None, allowed, phone);
        }
        // A key that has another use already is no proof of anything.
        let devices = store.devices().map_err(unavailable)?;
        if devices
            .iter()
            .any(|d| d.public_key == *key || d.approval_key.as_ref() == Some(key))
        {
            return Err(ErrorCode::Invalid);
        }
        drop(store);
        offers.retain(|_, offer| !offer.is_over(&self.options));
        let waiting = offers.get(&phone.id).filter(|offer| !offer.refused);
        let challenge = match waiting {
            Some(offer) if offer.key != *key || !offer.is_from(&phone.key) => {
                return Err(ErrorCode::KeyWaiting)
            }
            Some(offer) => offer.challenge.clone(),
            None => {
                let offer = Offer {
                    key: key.clone(),
                    challenge: challenge.clone(),
                    device_key: Some(phone.key.clone()),
                    expires: from_now(&self.options, OFFER_MS),
                    refused: false,
                };
                offers.insert(phone.id.clone(), offer);
                challenge
            }
        };
        drop(offers);
        let (state, challenge) = (ApprovalKeyState::Waiting, Some(challenge));
        self.key_status(state, Some(key), challenge, allowed, phone)
    }
    /// What became of the key that this phone sent.
    fn offered_key(
        &self,
        phone: &Verified,
        needs: &[Capability],
    ) -> Result<ApprovalKeyStatus, ErrorCode> {
        let offers = self.offers.lock().unwrap();
        let device = Self::asking(&self.host.store.lock().unwrap(), phone, needs)?;
        let allowed = allowed_key(&device);
        let offer = offers.get(&phone.id);
        let offer = offer.filter(|o| !o.is_over(&self.options) && o.is_from(&phone.key));
        let (state, key, challenge) = match offer {
            Some(offer) if offer.refused => {
                (ApprovalKeyState::Refused, Some(offer.key.clone()), None)
            }
            Some(offer) => {
                let challenge = Some(offer.challenge.clone());
                (
                    ApprovalKeyState::Waiting,
                    Some(offer.key.clone()),
                    challenge,
                )
            }
            None if allowed.is_some() => (ApprovalKeyState::Allowed, allowed.cloned(), None),
            None => (ApprovalKeyState::None, None, None),
        };
        drop(offers);
        self.key_status(state, key.as_ref(), challenge, allowed, phone)
    }
    fn key_status(
        &self,
        state: ApprovalKeyState,
        key: Option<&String>,
        challenge: Option<String>,
        allowed: Option<&String>,
        phone: &Verified,
    ) -> Result<ApprovalKeyStatus, ErrorCode> {
        let sign = |text: &[u8]| self.sign(text);
        let status = ApprovalKeyStatus {
            state,
            public_key: key.cloned(),
            challenge,
            allowed_key: allowed.cloned(),
            signature: String::new(),
        };
        let signed = status.signed(&self.host_id, &phone.id, &phone.nonce, sign);
        signed.map_err(unavailable)
    }
    /// The phones whose offers keep their place, and the device key each is from.
    fn waiting_offers(&self) -> HashMap<String, Option<String>> {
        let offers = self.offers.lock().unwrap();
        let waiting = offers
            .iter()
            .filter(|(_, offer)| !offer.refused && !offer.is_over(&self.options));
        waiting
            .map(|(phone, offer)| (phone.clone(), offer.device_key.clone()))
            .collect()
    }
    fn dismiss_request(&self, id: &str) -> Result<(), String> {
        let mut offers = self.offers.lock().unwrap();
        let device = self.host.store.lock().unwrap().device_record(id)?;
        let offer = offers
            .get_mut(id)
            .filter(|offer| !offer.is_over(&self.options));
        // Nothing there is what the user wants.
        let (Some(offer), Some(device)) = (offer, device) else {
            return Ok(());
        };
        if !offer.refused && offer.is_from(&device.public_key) {
            return Err("This phone has started again. Compare the numbers.".into());
        }
        offer.refused = true;
        Ok(())
    }
    fn approving_question(&self, id: &str) -> Result<ApprovingQuestion, String> {
        let offers = self.offers.lock().unwrap();
        let store = self.host.store.lock().unwrap();
        let device = store.device_record(id)?;
        let device = device.filter(|d| d.revoked_at.is_none());
        let device = device.ok_or("This phone is not paired any more.")?;
        let offer = offers.get(id);
        let offer = offer.filter(|offer| !offer.refused && !offer.is_over(&self.options));
        let offer = offer.ok_or("This phone isn’t asking to approve notes. Start on the phone.")?;
        if !offer.is_from(&device.public_key) {
            return Err(ENDED.into());
        }
        let (key, challenge) = (&offer.key, &offer.challenge);
        let digits = approval_digits(&self.host_id, id, key, challenge, &self.public_key)
            .map_err(|_| "The numbers couldn’t be made.")?;
        Ok(ApprovingQuestion {
            replaces: approves(&device),
            name: device.name,
            login: device.login,
            paired: store.local_time(device.paired_at)?,
            digits,
            device: id.into(),
            key: key.clone(),
            challenge: challenge.clone(),
        })
    }
    /// Stores the right to approve and the key that the user was asked about,
    /// together, or neither.
    fn answer_approving(&self, asked: &ApprovingQuestion, answer: Answer) -> Result<(), String> {
        let mut offers = self.offers.lock().unwrap();
        let offer = offers.get_mut(&asked.device).filter(|offer| {
            !offer.refused
                && !offer.is_over(&self.options)
                && offer.key == asked.key
                && offer.challenge == asked.challenge
        });
        let offer = offer.ok_or("The question was open for too long. Start again on the phone.")?;
        if answer == Answer::Refuse {
            offer.refused = true;
            return Ok(());
        }
        // Whatever goes wrong below, this key doesn't count, and no other takes
        // its place before its time is up.
        let device_key = offer.device_key.take();
        let mut store = self.host.store.lock().unwrap();
        if !store.gateway()?.enabled {
            return Err(OFF.into());
        }
        let device = store.device_record(&asked.device)?;
        if device.is_none_or(|device| Some(device.public_key) != device_key) {
            return Err(ENDED.into());
        }
        store.change_device(&asked.device, |device| {
            device.capabilities.retain(|c| *c != Capability::Approve);
            device.capabilities.push(Capability::Approve);
            device.approval_key = Some(asked.key.clone());
        })?;
        offers.remove(&asked.device);
        Ok(())
    }
}

// --------------------------------------------------------------- The server

struct Server {
    host: Arc<Host>,
    keys: Arc<dyn KeyStore>,
    options: Options,
    host_id: String,
    host_key: KeyId,
    public_key: String,
    /// The address phones use, and the `Host` header that goes with it.
    address: String,
    authority: String,
    clock: Clock,
    changes: watch::Receiver<u64>,
    open: Mutex<Vec<Open>>,
    /// Kept here so that telling phones from strangers never waits for the
    /// store. It gives priority and nothing else.
    paired_logins: Mutex<HashSet<String>>,
    strangers: Mutex<Vec<Stranger>>,
    phones: Mutex<HashMap<String, Phone>>,
    // Lock order: `pairing` or `offers`, then the store. The others are held only for a
    // moment, with nothing locked after them but `open` after `strangers`.
    pairing: Mutex<Option<Pairing>>,
    /// Approval keys that phones sent, by phone. They give no rights.
    offers: Mutex<HashMap<String, Offer>>,
    /// The last phone was removed while another was being paired.
    last_left: AtomicBool,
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
struct Open {
    connection: Arc<Connection>,
    since: Instant,
    stage: Stage,
}
impl Open {
    fn is_verified(&self) -> bool {
        matches!(self.stage, Stage::Phone(_))
    }
}
#[derive(PartialEq)]
enum Stage {
    /// It hasn't sent a whole request head, or its request was refused by one
    /// of the limits here. Its place is free for another.
    Silent,
    /// Its request is being read or checked.
    Asking { login: String, paired: bool },
    /// This phone signed its request.
    Phone(String),
}
/// A request with a body from someone who isn't known yet, while it is read or
/// answered.
struct Stranger {
    kind: Kind,
    login: String,
    /// Whom the limit counts for: the login, or the phone ID that was named.
    who: String,
    since: Instant,
    /// Still sending. Told to stop when another request needs the place.
    sending: Option<Arc<Notify>>,
    connection: Arc<Connection>,
    id: u64,
}
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    PairedGreeting,
    OtherGreeting,
    Claim,
    Submission,
}
/// Gives the place back when the request is over, however it ends.
struct Place<'a> {
    server: &'a Server,
    id: u64,
    stop: Arc<Notify>,
}
impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut strangers = self.server.strangers.lock().unwrap();
        strangers.retain(|s| s.id != self.id);
    }
}
struct Closing<'a>(&'a Server, &'a Arc<Connection>);
impl Drop for Closing<'_> {
    fn drop(&mut self) {
        let mut open = self.0.open.lock().unwrap();
        open.retain(|o| !Arc::ptr_eq(&o.connection, self.1));
    }
}
impl Server {
    /// The time requests are signed with, not the time of day.
    fn now(&self) -> u64 {
        self.clock.now()
    }
    /// How long until a new connection can be taken in, or none if it can be
    /// now. Until then it waits in the system's queue and isn't refused.
    fn wait_for_room(&self) -> Option<Duration> {
        let open = self.open.lock().unwrap();
        let unverified = open.iter().filter(|o| !o.is_verified());
        if unverified.count() < self.options.limits.unverified {
            return None;
        }
        let mut silent = open.iter().filter(|o| o.stage == Stage::Silent);
        // One may also end or be verified before the oldest has had its time.
        let soon = Duration::from_millis(5);
        let left = silent.next().map_or(soon, |oldest| {
            GRACE.saturating_sub(oldest.since.elapsed()).min(soon)
        });
        (!left.is_zero()).then_some(left)
    }
    /// Takes in a new connection. A full house makes room by cutting the one
    /// that has been silent the longest: a real request arrives within
    /// moments, so whoever stalls loses.
    fn welcome(&self, connection: &Arc<Connection>) {
        let mut open = self.open.lock().unwrap();
        let unverified = open.iter().filter(|o| !o.is_verified()).count();
        if unverified >= self.options.limits.unverified {
            // There is always one: see `ARRIVING`.
            if let Some(silent) = open.iter().position(|o| o.stage == Stage::Silent) {
                open.remove(silent).connection.cut.notify_one();
            }
        }
        open.push(Open {
            connection: connection.clone(),
            since: Instant::now(),
            stage: Stage::Silent,
        });
    }
    /// The connection has sent a request, which may wait for the store while
    /// it is checked. So a flood of them must not take every place.
    ///
    /// Whoever only stalls must not keep the others of a paired login out: a
    /// removed phone can share it with good ones. So the oldest unfinished
    /// request of that login makes room, and a message only as the last.
    fn asks(&self, connection: &Arc<Connection>, login: &str) -> Result<(), ErrorCode> {
        let paired = self.is_paired(login);
        let mut strangers = self.strangers.lock().unwrap();
        let mut open = self.open.lock().unwrap();
        let (mut all, mut mine, mut others) = (0, 0, 0);
        for entry in open.iter() {
            if let Stage::Asking { login: l, paired } = &entry.stage {
                all += 1;
                mine += usize::from(l == login);
                others += usize::from(!paired);
            }
        }
        if paired && mine >= PAIRED_ASKING {
            let stalled = |message: bool| {
                strangers.iter().position(|s| {
                    s.login == login
                        && (s.kind == Kind::Submission) == message
                        && self.may_be_cut(s)
                })
            };
            if let Some(stalled) = stalled(false).or_else(|| stalled(true)) {
                Self::cut(strangers.remove(stalled), &mut open);
                (all, mine) = (all - 1, mine - 1);
            }
        }
        let full = if paired {
            mine >= PAIRED_ASKING
        } else {
            mine >= OTHERS_PER_LOGIN || others >= OTHERS_ASKING
        };
        if full || all + ARRIVING >= self.options.limits.unverified {
            return Err(ErrorCode::TooManyRequests);
        }
        let mut entries = open.iter_mut();
        let entry = entries.find(|o| Arc::ptr_eq(&o.connection, connection));
        // Missing if it was cut to make room.
        entry.ok_or(ErrorCode::TooManyRequests)?.stage = Stage::Asking {
            login: login.into(),
            paired,
        };
        Ok(())
    }
    fn may_be_cut(&self, stranger: &Stranger) -> bool {
        let grace = self.options.limits.submission_grace;
        stranger.sending.is_some()
            && (stranger.kind != Kind::Submission || stranger.since.elapsed() >= grace)
    }
    /// Ends an unfinished request. Its place is free at once, not when the
    /// connection has closed.
    fn cut(stalled: Stranger, open: &mut [Open]) {
        if let Some(stop) = stalled.sending {
            stop.notify_one();
        }
        let mut entries = open.iter_mut();
        if let Some(entry) = entries.find(|o| Arc::ptr_eq(&o.connection, &stalled.connection)) {
            entry.stage = Stage::Silent;
        }
    }
    fn is_paired(&self, login: &str) -> bool {
        self.paired_logins.lock().unwrap().contains(login)
    }
    /// The connection now counts as this phone's, if it may have one more.
    fn verified(&self, connection: &Arc<Connection>, phone: &str) -> Result<(), ErrorCode> {
        let limits = &self.options.limits;
        let stage = Stage::Phone(phone.into());
        let mut open = self.open.lock().unwrap();
        let all = open.iter().filter(|o| o.is_verified()).count();
        let mine = open.iter().filter(|o| o.stage == stage).count();
        if mine >= limits.per_phone || all + limits.unverified >= limits.connections {
            return Err(ErrorCode::TooManyRequests);
        }
        let mut entries = open.iter_mut();
        if let Some(entry) = entries.find(|o| Arc::ptr_eq(&o.connection, connection)) {
            entry.stage = stage;
        }
        Ok(())
    }
    /// A place for a request with a body. Each sender has few, and paired
    /// phones' logins don't share with others. Here too, the one that has been
    /// sending the longest makes room.
    fn place(
        &self,
        kind: Kind,
        login: &str,
        who: &str,
        connection: &Arc<Connection>,
    ) -> Result<Place<'_>, ErrorCode> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let (most, each) = match kind {
            Kind::PairedGreeting => (PAIRED_GREETINGS, PAIRED_PER_LOGIN),
            Kind::OtherGreeting => (OTHER_GREETINGS, OTHER_PER_LOGIN),
            Kind::Claim => (CLAIMS, OTHER_PER_LOGIN),
            Kind::Submission => (SUBMISSIONS * MAX_DEVICES, SUBMISSIONS),
        };
        let mut strangers = self.strangers.lock().unwrap();
        let mine = |s: &Stranger| s.kind == kind && s.who == who;
        let full = if strangers.iter().filter(|s| mine(s)).count() >= each {
            Some(true)
        } else if strangers.iter().filter(|s| s.kind == kind).count() >= most {
            Some(false)
        } else {
            None
        };
        if let Some(only_mine) = full {
            let stalled = strangers
                .iter()
                .position(|s| self.may_be_cut(s) && s.kind == kind && (!only_mine || s.who == who));
            let stalled = stalled.ok_or(ErrorCode::TooManyRequests)?;
            Self::cut(strangers.remove(stalled), &mut self.open.lock().unwrap());
        }
        let (id, stop) = (NEXT.fetch_add(1, Ordering::SeqCst), Arc::new(Notify::new()));
        strangers.push(Stranger {
            kind,
            login: login.into(),
            who: who.into(),
            since: Instant::now(),
            sending: Some(stop.clone()),
            connection: connection.clone(),
            id,
        });
        Ok(Place {
            server: self,
            id,
            stop,
        })
    }
    fn sign(&self, text: &[u8]) -> Result<Vec<u8>, KeyError> {
        self.keys.sign(&self.host_key, text, Consent::NotNeeded)
    }
    /// Accepts connections until told to stop, or until phone access is off in
    /// the store. Dropping `open` ends every connection.
    async fn listen(self: Arc<Self>, listener: TcpListener, mut stop: watch::Receiver<bool>) {
        let mut open = tokio::task::JoinSet::new();
        let housekeeping = self.clone().housekeeping();
        tokio::pin!(housekeeping);
        loop {
            let wait = self.wait_for_room();
            tokio::select! {
                _ = stop.changed() => return,
                () = &mut housekeeping => return,
                () = tokio::time::sleep(wait.unwrap_or_default()), if wait.is_some() => {}
                Some(_) = open.join_next() => {}
                accepted = listener.accept(), if wait.is_none() => match accepted {
                    Ok((stream, _)) => {
                        let connection = Arc::new(Connection::default());
                        self.welcome(&connection);
                        open.spawn(self.clone().serve(stream, connection));
                    }
                    // Out of file handles, most likely. Don't spin.
                    Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                },
            }
        }
    }
    /// Ends when phone access is off in the store, whoever turned it off.
    async fn housekeeping(self: Arc<Self>) {
        let mut changes = self.changes.clone();
        loop {
            changes.mark_unchanged();
            let server = self.clone();
            if let Ok(Ok(true)) = blocking(move || server.is_over()).await {
                // A phone that removed itself still gets its answer.
                tokio::time::sleep(Duration::from_millis(500)).await;
                return;
            }
            // Pairings end without a change in the store.
            let pause = if self.last_left.load(Ordering::SeqCst) {
                Duration::from_millis(500)
            } else {
                Duration::from_secs(30)
            };
            if let Ok(Err(_)) = tokio::time::timeout(pause, changes.changed()).await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    /// Whether to stop listening. Turns phone access off if the last phone is
    /// gone and the pairing that kept it on has ended, and reserves more time.
    fn is_over(&self) -> Result<bool, String> {
        let pairing = self.pairing.lock().unwrap();
        let waits = pairing.as_ref().is_some_and(|p| p.waits(&self.options));
        let mut store = self.host.store.lock().unwrap();
        if !store.gateway()?.enabled {
            return Ok(true);
        }
        *self.paired_logins.lock().unwrap() = paired_logins(&store)?;
        if !waits && self.last_left.load(Ordering::SeqCst) {
            // Forgotten only once it is done, so a failure is tried again.
            let over = no_phones(&store)?;
            if over {
                turn_off(&mut store)?;
            }
            self.last_left.store(false, Ordering::SeqCst);
            if over {
                return Ok(true);
            }
        }
        self.reserve(&mut store)?;
        Ok(false)
    }
    /// Writes down that time up to a while from now may be used.
    fn reserve(&self, store: &mut Store) -> Result<(), String> {
        if self.clock.is_running_out() {
            let mut gateway = store.gateway()?;
            gateway.reserved = self.now() + RESERVE_MS;
            store.save_gateway(&gateway)?;
            self.clock
                .reserved
                .store(gateway.reserved, Ordering::SeqCst);
        }
        Ok(())
    }
    /// Removes a phone if `allowed` agrees, both under one lock. The last one
    /// turns phone access off, unless another is being paired.
    fn remove<E: From<String>>(
        &self,
        id: &str,
        allowed: impl FnOnce(&Store) -> Result<(), E>,
    ) -> Result<(), E> {
        let pairing = self.pairing.lock().unwrap();
        let waits = pairing.as_ref().is_some_and(|p| p.waits(&self.options));
        let mut store = self.host.store.lock().unwrap();
        allowed(&store)?;
        store.revoke_device(id, (self.options.wall)())?;
        if no_phones(&store)? {
            if waits {
                self.last_left.store(true, Ordering::SeqCst);
            } else {
                turn_off(&mut store)?;
            }
        }
        Ok(())
    }
    async fn serve(self: Arc<Self>, stream: TcpStream, connection: Arc<Connection>) {
        let _closing = Closing(&self, &connection);
        let limits = self.options.limits.clone();
        let service = {
            let (server, connection) = (self.clone(), connection.clone());
            hyper::service::service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                let (server, connection) = (server.clone(), connection.clone());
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
        self.asks(connection, &login)?;
        let Some(route) = Route::of(&parts.method, &parts.uri) else {
            return Ok(StatusCode::NOT_FOUND.into_response());
        };
        if let Route::Hello | Route::Claim(_) = route {
            return self.stranger(route, login, body, connection).await;
        }

        let limit = match route {
            Route::Submit => MAX_SUBMISSION,
            Route::Key | Route::OfferKey | Route::Approve(_) | Route::Deny(_) => MAX_BODY,
            _ => 0,
        };
        if limit == 0 && !body.is_end_stream() {
            return Err(ErrorCode::Invalid);
        }
        let header = single(&parts, header::AUTHORIZATION).ok_or(ErrorCode::Unauthorized)?;
        let authorization = Authorization::parse(header).map_err(|_| ErrorCode::Unauthorized)?;
        // The place is kept until the signature was checked, which has to read
        // the whole body too.
        let (body, place) = if limit > 0 {
            let (body, place) = self
                .submission(&authorization.device, &login, body, limit, connection)
                .await?;
            (body, Some(place))
        } else {
            (Vec::new(), None)
        };
        let signed = Signed {
            authorization,
            body,
            method: parts.method.to_string(),
            target: parts
                .uri
                .path_and_query()
                .map_or("/", |t| t.as_str())
                .into(),
        };
        let device = signed.authorization.device.clone();
        let nonce = signed.authorization.nonce;
        let answer = self.signed(route, signed, login, place, connection).await;
        // It is said only after the phone's signature was found to be good.
        if answer.as_ref().err() == Some(&ErrorCode::Revoked) {
            let server = self.clone();
            let revoked = blocking(move || server.revoked(&device, &nonce)).await;
            return revoked.map_err(unavailable)?;
        }
        answer
    }
    /// A request that says which phone it is from.
    async fn signed(
        self: &Arc<Self>,
        route: Route,
        signed: Signed,
        login: String,
        place: Option<Place<'_>>,
        connection: &Arc<Connection>,
    ) -> Result<Response, ErrorCode> {
        let device = signed.authorization.device.clone();
        let until = signed.authorization.ts.saturating_add(WINDOW_MS);
        let server = self.clone();
        if let Route::PairingState(id) = route {
            let connection = connection.clone();
            return blocking(move || {
                let state = server.pairing_state(&id, &signed, &login)?;
                server.verified(&connection, &device)?;
                Ok(Json(state).into_response())
            })
            .await
            .map_err(unavailable)?;
        }
        let needs = route.needs();
        let checked = blocking(move || {
            let phone = server.authorize(&signed, &login, needs)?;
            Ok::<_, ErrorCode>((phone, signed.body))
        });
        let (phone, body) = checked.await.map_err(unavailable)??;
        drop(place);
        self.verified(connection, &phone.id)?;
        self.act(route, phone, body, until, connection).await
    }
    /// Tells a phone that it was removed, in a way that only this laptop can.
    fn revoked(&self, device: &str, nonce: &[u8; 16]) -> Result<Response, ErrorCode> {
        let (status, message) = explain(ErrorCode::Revoked);
        let sign = |text: &[u8]| self.sign(text);
        let revoked = RemoteRevoked::sign(message, &self.host_id, device, nonce, sign);
        Ok((status, Json(revoked.map_err(unavailable)?)).into_response())
    }
    /// Receives the body of a request for a phone that is paired and has this login. Whether
    /// that phone sent it is checked afterwards, so until then every refusal is
    /// the same and says nothing about the phone.
    async fn submission(
        self: &Arc<Self>,
        device: &str,
        login: &str,
        body: Body,
        limit: usize,
        connection: &Arc<Connection>,
    ) -> Result<(Vec<u8>, Place<'_>), ErrorCode> {
        let (server, id) = (self.clone(), device.to_string());
        let known = blocking(move || server.host.store.lock().unwrap().device_record(&id));
        let known = known.await.map_err(unavailable)?.map_err(unavailable)?;
        let known = known.filter(|d| d.revoked_at.is_none() && d.login == login);
        known.ok_or(ErrorCode::Unauthorized)?;
        let time = self.options.limits.submission_time;
        let place = self.place(Kind::Submission, login, device, connection)?;
        let body = self.receive(&place, body, limit, time).await?;
        Ok((body, place))
    }
    /// Reads a body until another request needs its place.
    async fn receive(
        &self,
        place: &Place<'_>,
        body: Body,
        limit: usize,
        time: Duration,
    ) -> Result<Vec<u8>, ErrorCode> {
        let body = tokio::select! {
            body = read(body, limit, time) => body?,
            () = place.stop.notified() => return Err(ErrorCode::TooManyRequests),
        };
        let mut strangers = self.strangers.lock().unwrap();
        if let Some(mine) = strangers.iter_mut().find(|s| s.id == place.id) {
            mine.sending = None;
        }
        Ok(body)
    }
    /// The two endpoints that need no key.
    async fn stranger(
        self: &Arc<Self>,
        route: Route,
        login: String,
        body: Body,
        connection: &Arc<Connection>,
    ) -> Result<Response, ErrorCode> {
        let kind = match &route {
            Route::Claim(id) => {
                let (server, id) = (self.clone(), id.clone());
                let takes = blocking(move || server.takes_claims(&id)).await;
                if !takes.map_err(unavailable)? {
                    return Err(ErrorCode::NotFound);
                }
                Kind::Claim
            }
            _ if self.is_paired(&login) => Kind::PairedGreeting,
            _ => Kind::OtherGreeting,
        };

        let place = self.place(kind, &login, &login, connection)?;
        let time = self.options.limits.body_time;
        let body = self.receive(&place, body, MAX_BODY, time).await?;
        let server = self.clone();
        blocking(move || match route {
            Route::Claim(id) => {
                let answer = server.claim(&id, login, json(&body)?)?;
                Ok(Json(answer).into_response())
            }
            _ => Ok(Json(server.hello(json(&body)?)?).into_response()),
        })
        .await
        .map_err(unavailable)?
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
    /// The checks that only a paired phone passes. Nothing is remembered about
    /// a request until its signature is known to be good. The signature is
    /// checked without holding up the store, so whatever the request then does
    /// asks `still` again.
    fn authorize(
        &self,
        signed: &Signed,
        login: &str,
        needs: &[Capability],
    ) -> Result<Verified, ErrorCode> {
        let id = &signed.authorization.device;
        let device = self.host.store.lock().unwrap().device_record(id);
        let device = device.map_err(unavailable)?;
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
        // Only for the laptop's list of phones, so a failure can wait for the
        // request itself to meet it.
        let mut store = self.host.store.lock().unwrap();
        let _ = store.touch_device(id, (self.options.wall)());
        Ok(Verified {
            id: device.id,
            key: device.public_key,
            nonce: signed.authorization.nonce,
        })
    }
    /// Whether the phone may still do this. Asked under the same lock as the
    /// read or the change it is for, so removing a phone, replacing its key or
    /// turning phone access off can't come in between.
    fn still(store: &Store, phone: &Verified, needs: &[Capability]) -> Result<(), ErrorCode> {
        Self::asking(store, phone, needs).map(|_| ())
    }
    /// The same, with the phone's record as it is now.
    fn asking(store: &Store, phone: &Verified, needs: &[Capability]) -> Result<Device, ErrorCode> {
        if !store.gateway().map_err(unavailable)?.enabled {
            return Err(ErrorCode::Unavailable);
        }
        let device = store.device_record(&phone.id).map_err(unavailable)?;
        // A request counts for as long as the key that signed it does.
        let device = device.filter(|device| device.public_key == phone.key);
        let device = device.ok_or(ErrorCode::Unauthorized)?;
        if device.revoked_at.is_some() {
            return Err(ErrorCode::Revoked);
        }
        if !needs.iter().all(|capability| device.may(*capability)) {
            return Err(ErrorCode::Forbidden);
        }
        Ok(device)
    }
    /// The time, the nonce and the request rate, for a signature that is good.
    fn admit(&self, authorization: &Authorization) -> Result<(), ErrorCode> {
        // The laptop may have slept past all the time that was reserved.
        if self.clock.is_running_out() {
            // If this fails, the request is refused below.
            let _ = self.reserve(&mut self.host.store.lock().unwrap());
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
        // Read with the nonces locked: another request may just have dropped
        // those that are out of date by a later time than one read before.
        let (now, ts) = (self.now(), authorization.ts);
        // Nonces live in memory, and a request from before this run may have
        // been answered by the last one.
        if ts <= self.clock.started || ts.saturating_add(WINDOW_MS) < now {
            return Err(ErrorCode::ClockSkew);
        }
        phone.nonces.retain(|_, until| *until >= now);
        if phone.nonces.contains_key(&authorization.nonce) {
            return Err(ErrorCode::Replayed);
        }
        if phone.nonces.len() >= MAX_NONCES {
            return Err(ErrorCode::TooManyRequests);
        }
        // Used up even if it is refused below, or a copy of this request could
        // succeed after the phone was told it had failed. That goes for one
        // from the future most of all, because its time will come.
        phone
            .nonces
            .insert(authorization.nonce, ts.saturating_add(WINDOW_MS));
        if ts > now + WINDOW_MS {
            return Err(ErrorCode::ClockSkew);
        }
        // The next run could take it for a new one.
        if ts > self.clock.reserved() {
            return Err(ErrorCode::Unavailable);
        }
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
        phone: Verified,
        body: Vec<u8>,
        until: u64,
        connection: &Arc<Connection>,
    ) -> Result<Response, ErrorCode> {
        let server = self.clone();
        let needs = route.needs();
        if let Route::Stream(id) = route {
            let (task, asker) = (id.clone(), phone.clone());
            blocking(move || server.view(&task, &asker))
                .await
                .map_err(unavailable)??;
            return Ok(self.stream(id, phone, connection.clone()));
        }
        blocking(move || match route {
            Route::Tasks { before } => {
                Ok(Json(server.tasks(before.as_deref(), &phone)?).into_response())
            }
            Route::Task(id) => Ok(Json(server.view(&id, &phone)?).into_response()),
            Route::Cancel(id) => {
                server.view(&id, &phone)?;
                let mut refused = ErrorCode::Unavailable;
                let cancelled = server.host.cancel_if(&id, |store| {
                    Self::still(store, &phone, needs).map_err(|code| {
                        refused = code;
                        String::new()
                    })
                });
                cancelled.map_err(|_| refused)?;
                Ok(Json(server.view(&id, &phone)?).into_response())
            }
            Route::Folders => Ok(Json(server.folders(&phone, needs)?).into_response()),
            Route::Submit => server.submit(&json(&body)?, &phone, needs, until),
            Route::Operation(id) => {
                let task = server.operation(&id, &phone, needs)?;
                // It did arrive. If it isn't there for a phone any more, that looks
                // like a conversation that was deleted.
                let view = server.view(&task, &phone).map_err(|code| match code {
                    ErrorCode::NotFound => ErrorCode::Deleted,
                    code => code,
                });
                Ok(Json(view?).into_response())
            }
            Route::Key => Ok(Json(server.change_key(&json(&body)?, &phone)?).into_response()),
            Route::OfferKey => {
                let status = server.offer_key(&json(&body)?, &phone, needs)?;
                Ok(Json(status).into_response())
            }
            Route::OfferedKey => Ok(Json(server.offered_key(&phone, needs)?).into_response()),
            Route::Approve(id) => {
                let allowed = |store: &Store| server.in_time(store, &phone, needs, until);
                let request = json(&body)?;
                let task =
                    server
                        .host
                        .approve_remote(&phone.id, &id, &request, allowed, |time| {
                            server.now().abs_diff(time) <= WINDOW_MS
                        })?;
                server.decided(&task, &phone)
            }
            Route::Deny(id) => {
                let allowed = |store: &Store| server.in_time(store, &phone, needs, until);
                let request = json(&body)?;
                let task = server.host.deny_remote(&phone.id, &id, &request, allowed)?;
                server.decided(&task, &phone)
            }
            Route::Leave => {
                let still = |store: &Store| Self::still(store, &phone, needs);
                server.remove(&phone.id, |store| still(store).map_err(Refused))?;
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
    /// Whether the phone may still do this and its request isn't out of date. It
    /// may have waited for the store since its time was checked.
    fn in_time(
        &self,
        store: &Store,
        phone: &Verified,
        needs: &[Capability],
        until: u64,
    ) -> Result<(), ErrorCode> {
        Self::still(store, phone, needs)?;
        if self.now() > until {
            return Err(ErrorCode::ClockSkew);
        }
        Ok(())
    }
    /// The answer after something was stored. The phone takes most refusals to
    /// mean that nothing was, so a failure now has to be `Unavailable`.
    fn decided(&self, task: &str, phone: &Verified) -> Result<Response, ErrorCode> {
        let view = self.view(task, phone);
        let view = view.map_err(|_| ErrorCode::Unavailable)?;
        Ok(Json(view).into_response())
    }
    /// Starts the task, unless the request is out of date by then. The phone
    /// takes most refusals to mean that nothing was stored, so a failure after
    /// that has to be `Unavailable`, which leaves it open.
    fn submit(
        &self,
        request: &RemoteSubmit,
        phone: &Verified,
        needs: &[Capability],
        until: u64,
    ) -> Result<Response, ErrorCode> {
        let still = |store: &Store| Self::still(store, phone, needs);
        let in_time = |store: &Store| self.in_time(store, phone, needs, until);
        let refused = match self.host.submit_remote(&phone.id, request, in_time) {
            Ok(task) => return self.decided(&task.id, phone),
            Err(refused) => refused,
        };
        let (ErrorCode::ConversationChanged, Some(conversation)) =
            (refused, &request.conversation_id)
        else {
            return Err(refused);
        };
        // The phone gets the conversation as it is now, to show what changed.
        let newest = {
            let store = self.host.store.lock().unwrap();
            still(&store)?;
            let sql = "SELECT id FROM tasks WHERE json_extract(data,'$.conversationId')=?1
                 ORDER BY rowid DESC LIMIT 1";
            texts(&store, sql, [conversation]).map_err(unavailable)?
        };
        let task = self.view(newest.first().ok_or(refused)?, phone)?;
        let (status, message) = explain(refused);
        let changed = RemoteChanged {
            code: refused,
            message: message.into(),
            task,
        };
        Ok((status, Json(changed)).into_response())
    }
    /// By the names that `RemoteSummary::folder` has. No path leaves the laptop.
    fn folders(&self, phone: &Verified, needs: &[Capability]) -> Result<RemoteFolders, ErrorCode> {
        let store = self.host.store.lock().unwrap();
        let device = Self::asking(&store, phone, needs)?;
        let folders = store.shown_folders_of(&device).map_err(unavailable)?;
        let folders = folders.into_iter().map(|folder| RemoteFolder {
            id: folder.id,
            label: folder.label,
        });
        Ok(RemoteFolders {
            folders: folders.collect(),
        })
    }
    /// Replaces the phone's key. A phone that got no answer sends the same new
    /// key again, signed with whichever of the two is current, and gets the same
    /// answer for as long as the new key is current.
    fn change_key(&self, change: &KeyChange, phone: &Verified) -> Result<KeyChanged, ErrorCode> {
        let valid =
            valid_key(&change.public_key) && change.verify(&self.host_id, &phone.id).is_ok();
        if !valid {
            return Err(ErrorCode::Invalid);
        }
        // Signed first: a laptop that can't answer must not change the key.
        let sign = |text: &[u8]| self.sign(text);
        let key = &change.public_key;
        let changed = KeyChanged::sign(key, &self.host_id, &phone.id, &phone.nonce, sign);
        let changed = changed.map_err(unavailable)?;
        let mut offers = self.offers.lock().unwrap();
        let mut store = self.host.store.lock().unwrap();
        Self::still(&store, phone, &[])?;
        if phone.key != *key {
            let device = store.device_record(&phone.id).map_err(unavailable)?;
            if device.is_some_and(|device| device.approval_key.as_ref() == Some(key)) {
                return Err(ErrorCode::Invalid);
            }
            let change = |device: &mut Device| device.public_key = key.clone();
            store
                .change_device(&phone.id, change)
                .map_err(unavailable)?;
            // What the old key offered can't be allowed, also if that key comes
            // back. It keeps its place.
            if let Some(offer) = offers.get_mut(&phone.id) {
                offer.device_key = None;
            }
        }
        Ok(changed)
    }
    /// The task that an operation started. The answer is final once the request
    /// that carried the operation is out of date: starting the task asks for
    /// the time under the lock that is held here.
    fn operation(
        &self,
        id: &str,
        phone: &Verified,
        needs: &[Capability],
    ) -> Result<String, ErrorCode> {
        let key = operation_key(id);
        let store = self.host.store.lock().unwrap();
        Self::still(&store, phone, needs)?;
        let sql = "SELECT id FROM tasks WHERE idempotency_key=?1";
        let found = texts(&store, sql, [&key]).map_err(unavailable)?.pop();
        // It did arrive if the conversation it started was deleted since.
        let deleted = || store.is_deleted(&conversation_of(&key));
        match found {
            Some(task) => Ok(task),
            None if deleted().map_err(unavailable)? => Err(ErrorCode::Deleted),
            None => Err(ErrorCode::NotFound),
        }
    }
    /// The names of all phones that were ever paired, by ID.
    fn names(store: &Store) -> Result<HashMap<String, String>, ErrorCode> {
        let devices = store.devices().map_err(unavailable)?.into_iter();
        Ok(devices.map(|d| (d.id, d.name)).collect())
    }
    // The desktop window waits for the store too. So these copy text while they
    // hold it, and read that text after letting go.

    fn tasks(&self, before: Option<&str>, phone: &Verified) -> Result<RemoteTasks, ErrorCode> {
        self.host.healthy().map_err(unavailable)?;
        let (rows, grants, names) = {
            let store = self.host.store.lock().unwrap();
            Self::still(&store, phone, &[Capability::View])?;
            let rows = page(&store, before).map_err(unavailable)?;
            let grants = texts(&store, GRANTS, []);
            (
                rows.ok_or(ErrorCode::NotFound)?,
                grants.map_err(unavailable)?,
                Self::names(&store)?,
            )
        };
        let grants = grants.iter().map(|text| parse::<Grant>(text));
        let grants = grants.collect::<Result<Vec<_>, _>>()?;
        let mut titles: HashMap<String, Option<String>> = HashMap::new();
        let mut tasks = Vec::new();
        for text in rows.iter().take(PAGE) {
            let task: Task = parse(text)?;
            let conversation = &task.conversation_id;
            if !titles.contains_key(conversation) {
                let title = self.title(conversation, phone)?;
                titles.insert(conversation.clone(), title);
            }
            // None if it was deleted a moment ago, and its tasks with it, or if
            // the user has just asked for their mail there.
            let Some(Some(title)) = titles.get(conversation) else {
                continue;
            };
            let grant = grants
                .iter()
                .find(|g| Some(&g.id) == task.grant_id.as_ref());
            let folder = grant.map(|grant| folder_label(&grants, grant));
            let context = ViewContext {
                grant,
                folder: folder.as_deref(),
                requested_by: requested_by(&task, &names),
                ..ViewContext::default()
            };
            tasks.push(summary(&task, title, context));
        }
        Ok(RemoteTasks {
            tasks,
            more: rows.len() > PAGE,
            busy: self.host.busy(),
        })
    }
    /// A conversation can hold megabytes, so each is copied on its own.
    fn title(&self, conversation: &str, phone: &Verified) -> Result<Option<String>, ErrorCode> {
        #[derive(serde::Deserialize)]
        struct Title {
            title: String,
        }
        let text = {
            let store = self.host.store.lock().unwrap();
            Self::still(&store, phone, &[Capability::View])?;
            // One with mail in it isn't there for a phone.
            let sql = format!("SELECT data FROM conversations WHERE id=?1 AND NOT {USES_MAIL}");
            texts(&store, &sql, [conversation]).map_err(unavailable)?
        };
        let title = text.first().map(|text| parse::<Title>(text)).transpose()?;
        Ok(title.map(|t| t.title))
    }
    /// The task as this phone may see it now.
    fn view(&self, id: &str, phone: &Verified) -> Result<RemoteTask, ErrorCode> {
        self.host.healthy().map_err(unavailable)?;
        let ([task, conversation, approvals, grants], names, device, cut) = {
            let store = self.host.store.lock().unwrap();
            let device = Self::asking(&store, phone, &[Capability::View])?;
            let read = |sql: &str| texts(&store, sql, [id]).map_err(unavailable);
            let texts = [
                read("SELECT data FROM tasks WHERE id=?1")?,
                read(&format!(
                    "SELECT data FROM conversations WHERE id=
                     (SELECT json_extract(data,'$.conversationId') FROM tasks WHERE id=?1)
                     AND NOT {USES_MAIL}"
                ))?,
                read("SELECT data FROM approvals WHERE task_id=?1 AND data<>'{}' ORDER BY rowid")?,
                texts(&store, GRANTS, []).map_err(unavailable)?,
            ];
            let cut = Self::cut_reply(&store, id)?;
            (texts, Self::names(&store)?, device, cut)
        };
        let task: Task = parse(task.first().ok_or(ErrorCode::NotFound)?)?;
        let conversation = conversation.first().ok_or(ErrorCode::NotFound)?;
        let mut conversation: Conversation = parse(conversation)?;
        if cut {
            unsay(&mut conversation);
        }
        let approvals = approvals.iter().map(|text| parse::<Approval>(text));
        let approvals = approvals.collect::<Result<Vec<_>, _>>()?;
        let grants = grants.iter().map(|text| parse::<Grant>(text));
        let grants = grants.collect::<Result<Vec<_>, _>>()?;
        let mut all = grants.iter();
        let grant = all.find(|g| Some(&g.id) == task.grant_id.as_ref());
        let folder = grant.map(|grant| folder_label(&grants, grant));
        let context = ViewContext {
            grant,
            folder: folder.as_deref(),
            requested_by: requested_by(&task, &names),
            may_approve: approves(&device),
        };
        Ok(view(&task, &conversation, &approvals, context))
    }

    /// Whether an answer is being written in this task's conversation, and the
    /// phone that asked for it may not use the folder any more. The host stops it,
    /// but until it has, no phone gets what is there already.
    fn cut_reply(store: &Store, id: &str) -> Result<bool, ErrorCode> {
        let sql = "SELECT data FROM tasks WHERE json_extract(data,'$.conversationId')=
             (SELECT json_extract(data,'$.conversationId') FROM tasks WHERE id=?1)
             ORDER BY rowid DESC LIMIT 1";
        let newest = texts(store, sql, [id]).map_err(unavailable)?;
        let Some(newest) = newest.first() else {
            return Ok(false);
        };
        let newest: Task = parse(newest)?;
        Ok(newest.state.active() && store.has_lost_folder(&newest).map_err(unavailable)?)
    }

    // --------------------------------------------------------------- Streams

    fn stream(
        self: &Arc<Self>,
        task: String,
        phone: Verified,
        connection: Arc<Connection>,
    ) -> Response {
        connection.streaming.store(true, Ordering::SeqCst);
        // Room for one update. While the phone hasn't taken it, later changes
        // are merged into the next one.
        let (updates, mut waiting) = mpsc::channel::<Event>(1);
        let end = Arc::new(Notify::new());
        if let Some(open) = self.phones.lock().unwrap().get_mut(&phone.id) {
            open.streams.push(end.clone());
            // A phone that lost its connection opens a new stream before the
            // laptop knows that the old one is dead. So the oldest one goes.
            while open.streams.len() > MAX_STREAMS {
                open.streams.remove(0).notify_one();
            }
        }
        let server = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = server.feed(&task, &phone, &updates) => {}
                () = updates.closed() => {}
                () = end.notified() => {}
                () = tokio::time::sleep(server.options.limits.stream_time) => {}
            }
            if let Some(open) = server.phones.lock().unwrap().get_mut(&phone.id) {
                open.streams.retain(|stream| !Arc::ptr_eq(stream, &end));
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
    async fn feed(self: &Arc<Self>, task: &str, phone: &Verified, updates: &mpsc::Sender<Event>) {
        let mut changes = self.changes.clone();
        let mut shown: Option<RemoteTask> = None;
        loop {
            changes.mark_unchanged();
            let (server, task, phone) = (self.clone(), task.to_string(), phone.clone());
            let next = blocking(move || server.view(&task, &phone)).await;
            let Ok(Ok(next)) = next else { return };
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
}
/// Lets `Server::remove` fail with a reason for the phone or with the store's
/// own error, which the phone doesn't get.
struct Refused(ErrorCode);
impl From<String> for Refused {
    fn from(_: String) -> Self {
        Self(ErrorCode::Unavailable)
    }
}
impl From<Refused> for ErrorCode {
    fn from(refused: Refused) -> Self {
        refused.0
    }
}
/// The name of the phone that asked for a task, also after it was removed.
fn requested_by<'a>(task: &Task, names: &'a HashMap<String, String>) -> Option<&'a str> {
    let remote = task.remote.as_ref()?;
    Some(names.get(&remote.device).map_or("A phone", |name| name))
}
/// Whether the user asked for their mail in a row of `conversations`.
const USES_MAIL: &str = "EXISTS(SELECT 1 FROM tasks WHERE json_extract(tasks.data,'$.mail')
     AND json_extract(tasks.data,'$.conversationId')=conversations.id)";
/// The first column of every row, as text.
fn texts(store: &Store, sql: &str, params: impl rusqlite::Params) -> Result<Vec<String>, String> {
    let mut rows = store.db.prepare(sql).map_err(err)?;
    let rows = rows.query_map(params, |r| r.get(0)).map_err(err)?;
    rows.collect::<Result<_, _>>().map_err(err)
}
fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, ErrorCode> {
    serde_json::from_str(text).map_err(unavailable)
}
/// The tasks of conversations that are there for a phone. One that used mail must
/// not show in how many there are either.
const SHOWN: &str = "json_extract(data,'$.conversationId') NOT IN
     (SELECT json_extract(data,'$.conversationId') FROM tasks WHERE json_extract(data,'$.mail'))";
/// A page of tasks, newest first, and one more if there are older ones. None
/// if `before` isn't a task that the phone may see.
fn page(store: &Store, before: Option<&str>) -> Result<Option<Vec<String>>, String> {
    let from: i64 = match before {
        None => i64::MAX,
        Some(id) => {
            let sql = format!("SELECT rowid FROM tasks WHERE id=?1 AND {SHOWN}");
            let row = store.db.query_row(&sql, [id], |r| r.get(0)).optional();
            match row.map_err(err)? {
                Some(row) => row,
                None => return Ok(None),
            }
        }
    };
    let sql =
        format!("SELECT data FROM tasks WHERE rowid<?1 AND {SHOWN} ORDER BY rowid DESC LIMIT ?2");
    texts(store, &sql, params![from, PAGE as i64 + 1]).map(Some)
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
    /// The folders that this phone may ask about.
    Folders,
    /// A message that starts a task.
    Submit,
    /// Whether this phone's message arrived, by its operation ID.
    Operation(String),
    /// The phone replaces its key.
    Key,
    /// The phone registers the key it approves with.
    OfferKey,
    OfferedKey,
    /// The phone decides about a note, by the approval's ID.
    Approve(String),
    Deny(String),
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
            ("GET", ["folders"]) => Self::Folders,
            ("POST", ["tasks"]) => Self::Submit,
            ("GET", ["operations", operation]) => Self::Operation(id(operation)?),
            ("POST", ["device", "keys"]) => Self::Key,
            ("POST", ["device", "approval-key"]) => Self::OfferKey,
            ("GET", ["device", "approval-key"]) => Self::OfferedKey,
            ("POST", ["approvals", approval, "approve"]) => Self::Approve(id(approval)?),
            ("POST", ["approvals", approval, "deny"]) => Self::Deny(id(approval)?),
            ("DELETE", ["device"]) => Self::Leave,
            _ => return None,
        })
    }
    /// What a paired phone must have been given to use it.
    fn needs(&self) -> &'static [Capability] {
        match self {
            Self::Tasks { .. } | Self::Task(_) | Self::Stream(_) | Self::Folders => {
                &[Capability::View]
            }
            // These answer with the task.
            Self::Cancel(_) | Self::Deny(_) => &[Capability::View, Capability::Cancel],
            // The host asks for the right to approve, unless it is a repeat.
            Self::Approve(_) | Self::OfferKey | Self::OfferedKey => &[Capability::View],
            Self::Submit | Self::Operation(_) => &[Capability::View, Capability::Submit],
            // Leaving and a new key need no permission. The others aren't for
            // paired phones.
            Self::Key | Self::Leave | Self::Hello | Self::Claim(_) | Self::PairingState(_) => &[],
        }
    }
}
/// The phone a request came from, and the key that verified its signature.
#[derive(Clone)]
struct Verified {
    id: String,
    key: String,
    /// The request's, for an answer that has to belong to it.
    nonce: [u8; 16],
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
async fn read(body: Body, limit: usize, time: Duration) -> Result<Vec<u8>, ErrorCode> {
    if body.size_hint().lower() > limit as u64 {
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
    let read = tokio::time::timeout(time, read).await;
    read.map_err(|_| ErrorCode::Invalid)?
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
    let (status, message) = explain(code);
    let message = message.into();
    (status, Json(RemoteError { code, message })).into_response()
}
fn explain(code: ErrorCode) -> (StatusCode, &'static str) {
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
        TooLarge => (413, "This request or its conversation is too large."),
        TooManyRequests => (429, "Too many requests. Try again in a moment."),
        NotFound => (404, "This isn't on the laptop any more."),
        Deleted => (410, "This conversation was deleted on the laptop."),
        Busy => (
            409,
            "The laptop is working on a task, or this conversation waits for an answer there.",
        ),
        ConversationChanged => (
            409,
            "This conversation has changed. Read it, then send again.",
        ),
        OperationMismatch => (409, "This message was already sent with other contents."),
        AlreadyDecided => (409, "This was already decided."),
        ApprovalChanged => (409, "This isn't what the laptop is asking about."),
        SignatureExpired => (409, "This took too long. Approve it again."),
        KeyWaiting => (
            409,
            "The laptop already has a request to approve notes from this phone. Refuse or dismiss it there, or wait five minutes. If you didn't start it, remove this phone on the laptop and pair it again.",
        ),
        FoldersUnavailable => (
            409,
            "The laptop can't read folders with its current settings. Send the message without a folder, or change the settings there.",
        ),
        PairingUsed => (
            409,
            "This code was already used. Make a new one on the laptop.",
        ),
        _ => (503, "The laptop can't answer right now."),
    };
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
    (status, message)
}
#[cfg(test)]
#[path = "gateway_tests.rs"]
mod tests;
