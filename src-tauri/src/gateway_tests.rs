use super::*;
use crate::{
    contract::*,
    keys::InMemory,
    runtime::{FakeRuntime, Runtime, RuntimeFuture},
    store::defaults,
};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicI64, AtomicUsize},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::Mutex as AsyncMutex,
};

const ADDRESS: &str = "https://laptop.example-name.ts.net:7443";
const AUTHORITY: &str = "laptop.example-name.ts.net:7443";
const LOGIN_NAME: &str = "alex@example.com";

// ------------------------------------------------------------------ Fixture

/// Says what the test tells it to, and ends when the test lets go. "call x y"
/// is a call of the tool x for the path y, and `END` ends one step.
struct Dictated {
    words: Arc<AsyncMutex<mpsc::UnboundedReceiver<&'static str>>>,
    /// What it was asked, and with which tools.
    seen: Arc<Mutex<Vec<(Vec<Message>, Vec<String>)>>>,
    tools: Arc<AtomicBool>,
    /// Whether it waits for the test, and the host has dealt with all it said.
    waits: Arc<AtomicBool>,
}
const END: &str = "\u{4}";
impl Runtime for Dictated {
    fn capabilities(&self) -> Capabilities {
        let fake = FakeRuntime {
            events: vec![],
            delay_ms: 0,
            confirmed_cancel: true,
            error: None,
        };
        let tools = self.tools.load(Ordering::SeqCst);
        Capabilities {
            tools,
            tools_note: (!tools).then(|| "PRIVATE model has no tools".into()),
            ..fake.capabilities()
        }
    }
    fn generate(
        &self,
        _: Settings,
        messages: Vec<Message>,
        tools: Option<ToolContext>,
        tx: mpsc::Sender<GenerationEvent>,
    ) -> RuntimeFuture {
        let (words, waits) = (self.words.clone(), self.waits.clone());
        let tools = tools.map(|t| t.tools).unwrap_or_default();
        let tools = tools.into_iter().map(|t| t.name).collect();
        self.seen.lock().unwrap().push((messages, tools));
        Box::pin(async move {
            let mut words = words.lock().await;
            // The host asks for more only once it has stored what it took, and
            // has looked at what changed since.
            let mut next = async || {
                std::future::poll_fn(|cx| {
                    let next = words.poll_recv(cx);
                    let taken = tx.capacity() == tx.max_capacity();
                    waits.store(next.is_pending() && taken, Ordering::SeqCst);
                    next
                })
                .await
            };
            while let Some(text) = next().await {
                if text == END {
                    break;
                }
                if let Some(error) = text.strip_prefix("fail ") {
                    return Err(error.into());
                }
                let call: Vec<_> = text.splitn(3, ' ').collect();
                let event = match call[..] {
                    ["call", name, path] => GenerationEvent::ToolRequest(ToolCall {
                        id: id(),
                        name: name.into(),
                        arguments: serde_json::json!({"path": path, "query": "Alex", "content": "x"}),
                    }),
                    _ => GenerationEvent::Text(text.into()),
                };
                tx.send(event).await.map_err(|_| "Host gone")?;
            }
            Ok(())
        })
    }
}
struct Files(PathBuf);
impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.with_extension("host-lock"));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
        }
    }
}
struct Laptop {
    access: PhoneAccess,
    host: Arc<Host>,
    keys: Arc<InMemory>,
    port: u16,
    /// How far the laptop's two clocks are ahead of the real one.
    wall: Arc<AtomicI64>,
    steady: Arc<AtomicU64>,
    /// What the model says next. Dropping it ends the reply.
    say: Option<mpsc::UnboundedSender<&'static str>>,
    #[allow(clippy::type_complexity)]
    seen: Arc<Mutex<Vec<(Vec<Message>, Vec<String>)>>>,
    tools: Arc<AtomicBool>,
    waits: Arc<AtomicBool>,
    _claim: std::net::UdpSocket,
    // Last, so that the database is closed before its files go.
    _files: Files,
}
impl Laptop {
    fn off(limits: Limits) -> Self {
        let files = Files(std::env::temp_dir().join(format!("desk-gateway-{}.sqlite", id())));
        let (say, words) = mpsc::unbounded_channel();
        let (seen, tools) = (Arc::default(), Arc::new(AtomicBool::new(true)));
        let waits = Arc::new(AtomicBool::new(false));
        let runtime = Arc::new(Dictated {
            words: Arc::new(AsyncMutex::new(words)),
            seen: Arc::clone(&seen),
            tools: tools.clone(),
            waits: waits.clone(),
        });
        let host = Host::new(Store::open(&files.0).unwrap(), runtime).unwrap();
        let (wall, steady) = (Arc::new(AtomicI64::new(0)), Arc::new(AtomicU64::new(0)));
        let (wall_ahead, steady_ahead) = (wall.clone(), steady.clone());
        let began = Instant::now();
        let options = Options {
            limits,
            wall: Arc::new(move || now().saturating_add_signed(wall_ahead.load(Ordering::SeqCst))),
            steady: Arc::new(move || {
                began.elapsed().as_millis() as u64 + steady_ahead.load(Ordering::SeqCst)
            }),
        };
        let keys = Arc::new(InMemory::default());
        let (port, claim) = own_port();
        Self {
            access: PhoneAccess::new(host.clone(), keys.clone(), options),
            host,
            keys,
            port,
            wall,
            steady,
            say: Some(say),
            seen,
            tools,
            waits,
            _claim: claim,
            _files: files,
        }
    }
    async fn on() -> Self {
        Self::with(Limits::default()).await
    }
    async fn with(limits: Limits) -> Self {
        let laptop = Self::off(limits);
        laptop.turn_on().await;
        laptop
    }
    async fn turn_on(&self) {
        self.access.turn_on(self.port, ADDRESS).await.unwrap();
        // A request from the very moment of the start counts as an old one.
        self.pass(1000);
    }
    /// Lets time pass, on both of the laptop's clocks.
    fn pass(&self, ms: u64) {
        self.steady.fetch_add(ms, Ordering::SeqCst);
        self.set_clock(ms as i64);
    }
    /// Someone sets the laptop's clock. No time passes.
    fn set_clock(&self, by: i64) {
        self.wall.fetch_add(by, Ordering::SeqCst);
    }
    fn server(&self) -> Arc<Server> {
        let running = self.access.running.try_lock().unwrap();
        running.as_ref().unwrap().server.clone()
    }
    /// The gateway's time, as a phone knows it from a greeting.
    fn now(&self) -> u64 {
        self.server().now()
    }
    fn host_id(&self) -> String {
        self.store().device.clone()
    }
    fn store(&self) -> std::sync::MutexGuard<'_, Store> {
        self.host.store.lock().unwrap()
    }
    /// A phone paired without the ceremony.
    fn phone(&self) -> Phone {
        let phone = Phone::new();
        let device = Device {
            id: phone.id.clone(),
            name: "Alex's iPhone".into(),
            public_key: phone.public_key(),
            approval_key: None,
            capabilities: Capability::DEFAULT.to_vec(),
            folders: Vec::new(),
            login: LOGIN_NAME.into(),
            paired_at: 1,
            last_seen: None,
            revoked_at: None,
        };
        let mut store = self.store();
        store.add_device(&device).unwrap();
        // The server would notice it a moment later.
        if let Some(running) = self.access.running.try_lock().unwrap().as_ref() {
            let mut logins = running.server.paired_logins.lock().unwrap();
            logins.insert(LOGIN_NAME.into());
        }
        drop(store);
        phone
    }
    fn submit(&self, text: &str) -> Task {
        let input = Submit {
            idempotency_key: id(),
            retry_of: None,
            grant_id: None,
            settings: Settings {
                system_prompt: "PRIVATE prompt".into(),
                ..defaults()
            },
            conversation: Conversation {
                id: id(),
                title: format!("About {text}"),
                updated_at: 1,
                messages: vec![Message::new("user", text.into())],
            },
        };
        self.host.submit(input).unwrap()
    }
    fn state(&self, task: &str) -> Status {
        self.store().task(task).unwrap().state
    }
    /// The stored reply of a task.
    fn reply(&self, task: &str) -> String {
        let store = self.store();
        let task = store.task(task).unwrap();
        let conversation = store.conversation(&task.conversation_id).unwrap();
        let reply = conversation.messages.iter().find(|m| m.role == "assistant");
        reply.map(|m| m.content.clone()).unwrap_or_default()
    }
    /// Everything stored, to show that a refused request changed nothing.
    fn everything(&self) -> Vec<String> {
        let store = self.store();
        let mut all = Vec::new();
        for table in [
            "meta",
            "conversations",
            "tasks",
            "approvals",
            "events",
            "devices",
        ] {
            let column = if table == "meta" { "value" } else { "data" };
            let sql = format!("SELECT {column} FROM {table} ORDER BY rowid");
            let mut rows = store.db.prepare(&sql).unwrap();
            let rows = rows.query_map([], |r| r.get::<_, String>(0)).unwrap();
            all.extend(rows.map(|row| format!("{table}: {}", row.unwrap())));
        }
        all
    }
    async fn send(&self, call: Call) -> Reply {
        call.send(self.port).await
    }
    async fn ask(&self, phone: &Phone, method: &str, target: &str) -> Reply {
        self.send(phone.call(self, method, target)).await
    }
    async fn watch(&self, phone: &Phone, task: &str) -> Watching {
        let call = phone.call(self, "GET", &format!("/v1/tasks/{task}/stream"));
        let response = call.start(self.port).await;
        assert_eq!(response.status(), 200);
        Watching {
            response,
            pending: String::new(),
            heartbeats: 0,
        }
    }
    async fn hello(&self) -> Reply {
        let body = serde_json::to_vec(&HelloRequest {
            nonce: "ab".repeat(16),
        })
        .unwrap();
        self.send(Call::new("POST", "/v1/hello", body)).await
    }
}
struct Phone {
    id: String,
    keys: InMemory,
}
impl Phone {
    fn new() -> Self {
        let phone = Self {
            id: id(),
            keys: InMemory::default(),
        };
        phone.keys.create(&Self::key()).unwrap();
        phone
    }
    fn key() -> KeyId {
        KeyId::new(KeyRole::Device, "laptop").unwrap()
    }
    fn public_key(&self) -> String {
        hex(&self.keys.public_key(&Self::key()).unwrap())
    }
    /// What the gateway knows once it has checked this phone's signature.
    fn verified(&self) -> Verified {
        Verified {
            id: self.id.clone(),
            key: self.public_key(),
            nonce: random().unwrap(),
        }
    }
    fn sign(&self, host: &str, method: &str, target: &str, body: &[u8], ts: u64) -> String {
        let request = Request {
            host,
            method,
            target,
            body,
        };
        let sign = |text: &[u8]| self.keys.sign(&Self::key(), text, Consent::NotNeeded);
        let nonce = random().unwrap();
        let signed = Authorization::sign(&request, &self.id, ts, nonce, sign);
        signed.unwrap().header()
    }
    fn call(&self, laptop: &Laptop, method: &str, target: &str) -> Call {
        self.call_with(laptop, method, target, Vec::new())
    }
    fn call_with(&self, laptop: &Laptop, method: &str, target: &str, body: Vec<u8>) -> Call {
        let header = self.sign(&laptop.host_id(), method, target, &body, laptop.now());
        Call::new(method, target, body).with("authorization", &header)
    }
    fn pairing(&self, code: &PairingCode, name: &str) -> PairingRequest {
        let key = unhex(&self.public_key()).unwrap();
        PairingRequest::new(code, &self.id, &key, name, random().unwrap()).unwrap()
    }
}
/// A request as Tailscale Serve would pass it on, unless the test changes it.
#[derive(Clone)]
struct Call {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}
impl Call {
    fn new(method: &str, target: &str, body: Vec<u8>) -> Self {
        let call = Self {
            method: method.into(),
            target: target.into(),
            headers: Vec::new(),
            body,
        };
        call.with("host", AUTHORITY)
            .with("tailscale-user-login", LOGIN_NAME)
    }
    fn with(mut self, name: &str, value: &str) -> Self {
        self = self.without(name);
        self.and(name, value)
    }
    /// Adds a header even if there is one already.
    fn and(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
    fn without(mut self, name: &str) -> Self {
        self.headers.retain(|(n, _)| n != name);
        self
    }
    async fn start(&self, port: u16) -> reqwest::Response {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let method = reqwest::Method::from_bytes(self.method.as_bytes()).unwrap();
        let url = format!("http://127.0.0.1:{port}{}", self.target);
        let mut request = client.request(method, url).body(self.body.clone());
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        request.send().await.unwrap()
    }
    async fn send(&self, port: u16) -> Reply {
        let response = self.start(port).await;
        Reply {
            status: response.status().as_u16(),
            stored: response.headers()["cache-control"] != "no-store",
            body: response.text().await.unwrap(),
        }
    }
}
#[derive(Debug)]
struct Reply {
    status: u16,
    stored: bool,
    body: String,
}
impl Reply {
    fn read<T: serde::de::DeserializeOwned>(&self) -> T {
        assert_eq!(self.status, 200, "{self:?}");
        assert!(!self.stored, "no reply may be cached");
        serde_json::from_str(&self.body).unwrap()
    }
    fn error(&self) -> ErrorCode {
        assert_ne!(self.status, 200, "{self:?}");
        serde_json::from_str::<RemoteError>(&self.body)
            .unwrap()
            .code
    }
    fn state(&self) -> PairingState {
        self.read::<PairingStatus>().state
    }
}
struct Watching {
    response: reqwest::Response,
    pending: String,
    heartbeats: usize,
}
impl Watching {
    /// The next update, or none once the laptop has ended the stream.
    async fn next(&mut self) -> Option<RemoteUpdate> {
        loop {
            if let Some((event, rest)) = self.pending.split_once("\n\n") {
                let (event, rest) = (event.to_string(), rest.to_string());
                self.pending = rest;
                match event.strip_prefix("data: ") {
                    Some(data) => return Some(serde_json::from_str(data).unwrap()),
                    None => self.heartbeats += 1,
                }
                continue;
            }
            let chunk = self.response.chunk();
            let chunk = tokio::time::timeout(Duration::from_secs(30), chunk);
            // A connection that was cut ends the stream too.
            let chunk = chunk.await.expect("the stream neither spoke nor ended");
            let text = String::from_utf8(chunk.ok()??.to_vec()).unwrap();
            self.pending.push_str(&text);
        }
    }
    async fn first(&mut self) -> RemoteTask {
        match self.next().await {
            Some(RemoteUpdate::Task(task)) => task,
            other => panic!("a stream begins with the whole task, not {other:?}"),
        }
    }
    /// Follows the stream until the view is as wanted.
    async fn until(&mut self, shown: &mut RemoteTask, wanted: impl Fn(&RemoteTask) -> bool) {
        while !wanted(shown) {
            let next = tokio::time::timeout(Duration::from_secs(30), self.next());
            let update = next.await.expect("no update came");
            let update = update.expect("the stream ended early");
            assert!(shown.apply(update), "an update didn't fit");
        }
    }
}
fn reply_in(task: &RemoteTask) -> &str {
    let reply = task
        .messages
        .iter()
        .rfind(|m| m.role == crate::remote::RemoteRole::Assistant);
    reply.map_or("", |m| &m.text)
}
async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !check() {
        assert!(Instant::now() < deadline, "Timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
/// Sends bytes as they are, and returns what comes back until the connection
/// closes.
async fn raw(port: u16, bytes: &[u8]) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    // The laptop may answer and close before it has read everything.
    let _ = stream.write_all(bytes).await;
    let mut reply = Vec::new();
    let read = stream.read_to_end(&mut reply);
    let read = tokio::time::timeout(Duration::from_secs(30), read).await;
    let _ = read.expect("the connection stayed open");
    String::from_utf8_lossy(&reply).into()
}
/// A port that no other test uses while the claim is held, also in another run
/// of these tests. The gateway has to open the port itself, so the claim is
/// the UDP port of the same number, which nothing else needs. The system picks
/// ports for others from higher numbers, 32768 and up at the lowest. The ports
/// after it are free too, for setup, which tries the next ones.
fn own_port() -> (u16, std::net::UdpSocket) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let first = std::process::id() as usize * 101;
    loop {
        const APART: usize = PORTS_TO_TRY as usize + 1;
        let place = first + NEXT.fetch_add(1, Ordering::SeqCst);
        let port = 20_000 + place % (12_000 / APART) * APART;
        let port = port as u16;
        let Ok(claim) = std::net::UdpSocket::bind(("127.0.0.1", port)) else {
            continue;
        };
        // Some other program may have it.
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return (port, claim);
        }
    }
}
async fn refused(address: &str, port: u16) -> bool {
    // A firewall may drop the attempt, which leaves it without an answer.
    let connect = TcpStream::connect((address, port));
    let connected = tokio::time::timeout(Duration::from_secs(2), connect).await;
    !matches!(connected, Ok(Ok(_)))
}

// ------------------------------------------------------------ Turning it on

#[tokio::test]
async fn nothing_listens_until_phone_access_is_on() {
    let laptop = Laptop::off(Limits::default());
    assert!(!laptop.access.resume().await.unwrap());
    assert_eq!(laptop.access.port().await, None);
    assert!(refused("127.0.0.1", laptop.port).await);
    assert_eq!(laptop.store().gateway().unwrap(), Gateway::default());

    laptop.turn_on().await;
    assert_eq!(laptop.access.port().await, Some(laptop.port));
    assert!(!refused("127.0.0.1", laptop.port).await);
    assert!(refused("::1", laptop.port).await);
    // This laptop's address on its network. Choosing a route sends nothing.
    let route = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    if route.connect("192.0.2.1:9").is_ok() {
        let address = route.local_addr().unwrap().ip();
        assert!(address.is_loopback() || refused(&address.to_string(), laptop.port).await);
    }

    laptop.access.turn_off().await.unwrap();
    assert_eq!(laptop.access.port().await, None);
    assert!(refused("127.0.0.1", laptop.port).await);
    assert!(!laptop.store().gateway().unwrap().enabled);
}
#[tokio::test]
async fn phone_access_comes_back_with_the_same_key() {
    let laptop = Laptop::on().await;
    let key = laptop.store().gateway().unwrap().public_key;
    assert!(key.is_some());
    assert!(laptop.access.resume().await.unwrap());
    assert_eq!(laptop.access.port().await, Some(laptop.port));
    assert_eq!(laptop.store().gateway().unwrap().public_key, key);
}
#[tokio::test]
async fn a_missing_or_different_key_is_an_error_and_never_a_new_identity() {
    let laptop = Laptop::on().await;
    let id = KeyId::new(KeyRole::Host, HOST_KEY).unwrap();
    laptop.keys.delete(&id).unwrap();
    let error = laptop.access.resume().await.unwrap_err();
    assert_eq!(error, KeyError::Missing.to_string());
    assert_eq!(laptop.keys.public_key(&id), Err(KeyError::Missing));
    assert!(refused("127.0.0.1", laptop.port).await);

    laptop.keys.create(&id).unwrap();
    let error = laptop
        .access
        .turn_on(laptop.port, ADDRESS)
        .await
        .unwrap_err();
    assert!(error.contains("changed"), "{error}");
    assert_eq!(laptop.access.port().await, None);
}
/// The app can end after making its key and before recording it.
#[tokio::test]
async fn a_key_that_was_never_recorded_is_used() {
    let laptop = Laptop::off(Limits::default());
    let id = KeyId::new(KeyRole::Host, HOST_KEY).unwrap();
    let key = hex(&laptop.keys.create(&id).unwrap());
    laptop.turn_on().await;
    assert_eq!(laptop.store().gateway().unwrap().public_key, Some(key));
}
#[tokio::test]
async fn a_port_in_use_is_named_and_changes_nothing() {
    let laptop = Laptop::off(Limits::default());
    let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let error = laptop.access.turn_on(port, ADDRESS).await.unwrap_err();
    assert!(error.contains(&port.to_string()), "{error}");
    assert_eq!(laptop.store().gateway().unwrap(), Gateway::default());
}

// ------------------------------------------------------------------ Pairing

/// Starts pairing, and returns the code and the question once it is asked.
async fn code(laptop: &Laptop) -> (PairingCode, mpsc::UnboundedReceiver<PairingQuestion>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let ask = move |question| tx.send(question).unwrap();
    (laptop.access.begin_pairing(ask).await.unwrap(), rx)
}
fn pair(code: &PairingCode, request: &PairingRequest) -> Call {
    let target = format!("/v1/pairings/{}", code.id);
    Call::new("POST", &target, serde_json::to_vec(request).unwrap())
}
const ALLOW: Answer = Answer::Allow;

#[tokio::test]
async fn a_phone_pairs_after_the_laptop_confirms() {
    let laptop = Laptop::on().await;
    let (code, mut asked) = code(&laptop).await;

    // The phone checks the laptop before it sends anything.
    let hello: Hello = laptop.hello().await.read();
    let pinned = unhex(&code.public_key).unwrap();
    hello
        .verify(&"ab".repeat(16), &code.address, &pinned)
        .unwrap();
    assert_eq!(hello.host_id, code.host_id);

    let phone = Phone::new();
    let request = phone.pairing(&code, "Alex's iPhone");
    let answer: PairingAnswer = laptop.send(pair(&code, &request)).await.read();
    answer
        .verify(&request, &code.host_id, &code.id, &pinned)
        .unwrap();
    let question = asked.recv().await.unwrap();
    let digits = answer.digits(&request, &code.host_id, &code.id, &code.public_key);
    assert_eq!(question.digits, digits.unwrap());
    assert_eq!(question.digits.len(), 6);
    assert_eq!(question.name, "Alex's iPhone");
    assert_eq!(question.login, LOGIN_NAME);

    // Until the user answers, the phone is not paired and can see nothing.
    let poll = format!("/v1/pairings/{}", code.id);
    let state = laptop.ask(&phone, "GET", &poll).await.state();
    assert_eq!(state, PairingState::Waiting);
    assert_eq!(laptop.store().devices().unwrap(), []);
    let early = laptop.ask(&phone, "GET", "/v1/tasks").await;
    assert_eq!(early.error(), ErrorCode::Unauthorized);

    laptop.access.answer_pairing(&code.id, ALLOW).await.unwrap();
    let state = laptop.ask(&phone, "GET", &poll).await.state();
    assert_eq!(state, PairingState::Allowed);
    let device = laptop.store().device_record(&phone.id).unwrap().unwrap();
    assert_eq!(device.capabilities, Capability::DEFAULT);
    assert_eq!(device.login, LOGIN_NAME);
    let _: RemoteTasks = laptop.ask(&phone, "GET", "/v1/tasks").await.read();

    // One answer, and the secret was never stored.
    assert!(laptop.access.answer_pairing(&code.id, ALLOW).await.is_err());
    assert!(!laptop.everything().concat().contains(&code.secret));
}
#[tokio::test]
async fn a_code_works_for_one_phone() {
    let laptop = Laptop::on().await;
    let (code, mut asked) = code(&laptop).await;
    let (first, second) = (Phone::new(), Phone::new());
    let request = first.pairing(&code, "First");
    let answer: PairingAnswer = laptop.send(pair(&code, &request)).await.read();
    // The reply was lost, so the phone asks again and gets the same one.
    let again: PairingAnswer = laptop.send(pair(&code, &request)).await.read();
    assert_eq!(again, answer);
    let elsewhere = pair(&code, &request).with("tailscale-user-login", "sam@example.com");
    for late in [pair(&code, &second.pairing(&code, "Second")), elsewhere] {
        assert_eq!(laptop.send(late).await.error(), ErrorCode::PairingUsed);
    }
    assert_eq!(asked.recv().await.unwrap().name, "First");

    // The second phone can't read how the first one's pairing went.
    let poll = format!("/v1/pairings/{}", code.id);
    let other = laptop.ask(&second, "GET", &poll).await;
    assert_eq!(other.error(), ErrorCode::Unauthorized);

    laptop.access.answer_pairing(&code.id, ALLOW).await.unwrap();
    // It was asked once, however often the phone sent its request.
    assert!(asked.recv().await.is_none());
    let devices = laptop.store().devices().unwrap();
    assert_eq!(devices.len(), 1);
    // Pairing never gives the right to approve.
    assert!(!devices[0].may(Capability::Approve));
}
#[tokio::test]
async fn a_phone_is_not_paired_if_the_laptop_refuses_or_is_too_late() {
    let laptop = Laptop::on().await;
    for ending in ["refused", "closed", "too late"] {
        let (code, mut asked) = code(&laptop).await;
        let phone = Phone::new();
        let request = phone.pairing(&code, "Phone");
        let _: PairingAnswer = laptop.send(pair(&code, &request)).await.read();
        asked.recv().await.unwrap();
        let expected = match ending {
            "refused" => {
                let answer = laptop.access.answer_pairing(&code.id, Answer::Refuse);
                answer.await.unwrap();
                PairingState::Refused
            }
            "closed" => {
                laptop.access.end_pairing().await;
                PairingState::Refused
            }
            _ => {
                laptop.pass(CONFIRM_MS + 1);
                PairingState::Expired
            }
        };
        assert!(laptop.access.answer_pairing(&code.id, ALLOW).await.is_err());
        let poll = format!("/v1/pairings/{}", code.id);
        let state = laptop.ask(&phone, "GET", &poll).await.state();
        assert_eq!(state, expected, "{ending}");
        let tasks = laptop.ask(&phone, "GET", "/v1/tasks").await;
        assert_eq!(tasks.error(), ErrorCode::Unauthorized, "{ending}");
    }
    assert_eq!(laptop.store().devices().unwrap(), []);
}
#[tokio::test]
async fn a_code_ends_after_five_minutes_or_five_wrong_proofs() {
    let laptop = Laptop::on().await;
    let phone = Phone::new();
    let (late, _asked) = code(&laptop).await;
    laptop.pass(PAIRING_MS + 1);
    let request = phone.pairing(&late, "Phone");
    assert_eq!(
        laptop.send(pair(&late, &request)).await.error(),
        ErrorCode::NotFound
    );

    let (code, mut asked) = code(&laptop).await;
    let good = phone.pairing(&code, "Phone");
    let mut guess = code.clone();
    guess.secret = "00".repeat(32);
    let wrong = phone.pairing(&guess, "Phone");
    // Guesses at a pairing that isn't there don't count.
    let mut elsewhere = code.clone();
    elsewhere.id = id();
    for _ in 0..10 {
        let reply = laptop.send(pair(&elsewhere, &wrong)).await;
        assert_eq!(reply.error(), ErrorCode::NotFound);
    }
    for _ in 0..MAX_WRONG_PROOFS {
        let reply = laptop.send(pair(&code, &wrong)).await;
        assert_eq!(reply.error(), ErrorCode::Unauthorized);
    }
    assert_eq!(
        laptop.send(pair(&code, &good)).await.error(),
        ErrorCode::NotFound
    );
    assert!(asked.recv().await.is_none(), "the user must not be asked");
}
#[tokio::test]
async fn a_changed_pairing_request_is_refused() {
    let laptop = Laptop::on().await;
    let changes: [fn(&mut PairingRequest); 5] = [
        |r| r.device = id(),
        |r| r.public_key = Phone::new().public_key(),
        |r| r.name = "Another name".into(),
        |r| r.nonce = "cd".repeat(16),
        |r| r.proof = "cd".repeat(32),
    ];
    for change in changes {
        let (code, _asked) = code(&laptop).await;
        let mut request = Phone::new().pairing(&code, "Phone");
        change(&mut request);
        let reply = laptop.send(pair(&code, &request)).await;
        assert_eq!(reply.error(), ErrorCode::Unauthorized);
    }
    // A good proof doesn't excuse a name that would garble the dialog.
    let (code, _asked) = code(&laptop).await;
    let request = Phone::new().pairing(&code, "Phone\nAllow it");
    assert_eq!(
        laptop.send(pair(&code, &request)).await.error(),
        ErrorCode::Invalid
    );
}
/// Someone in the middle who knows the secret can offer the laptop their own
/// key, but can't produce an answer the phone accepts for its key.
#[tokio::test]
async fn an_answer_for_another_key_is_not_accepted() {
    let laptop = Laptop::on().await;
    let (code, _asked) = code(&laptop).await;
    let pinned = unhex(&code.public_key).unwrap();
    let theirs = Phone::new().pairing(&code, "Phone");
    let ours = Phone::new().pairing(&code, "Phone");
    let mut answer: PairingAnswer = laptop.send(pair(&code, &theirs)).await.read();
    let check = |answer: &PairingAnswer, request| {
        answer
            .verify(request, &code.host_id, &code.id, &pinned)
            .is_ok()
    };
    assert!(check(&answer, &theirs));
    assert!(!check(&answer, &ours));
    answer.nonce = "ab".repeat(16);
    assert!(!check(&answer, &theirs));
}
#[tokio::test]
async fn a_sixth_phone_gets_no_code() {
    let laptop = Laptop::on().await;
    for _ in 0..MAX_DEVICES {
        laptop.phone();
    }
    assert!(laptop.access.begin_pairing(|_| ()).await.is_err());
}

// --------------------------------------------------------- Refused requests

#[tokio::test]
async fn every_forged_or_changed_request_is_refused_and_changes_nothing() {
    let laptop = Laptop::on().await;
    let (phone, stranger) = (laptop.phone(), Phone::new());
    let (weak, gone) = (laptop.phone(), laptop.phone());
    laptop
        .store()
        .change_device(&weak.id, |d| d.capabilities = vec![Capability::View])
        .unwrap();
    laptop.store().revoke_device(&gone.id, 5).unwrap();
    let task = laptop.submit("numbers").id;
    laptop.say.as_ref().unwrap().send("One").unwrap();
    eventually("the reply begins", || laptop.reply(&task) == "One").await;

    let cancel = format!("/v1/tasks/{task}/cancel");
    let good = || phone.call(&laptop, "POST", &cancel);
    let signed_at = |ts| {
        let header = phone.sign(&laptop.host_id(), "POST", &cancel, b"", ts);
        good().with("authorization", &header)
    };
    let header = |call: &Call| {
        let found = call
            .headers
            .iter()
            .find(|(name, _)| name == "authorization");
        found.unwrap().1.clone()
    };
    let changed = |from: &str, to: &str| {
        let header = header(&good());
        assert!(header.contains(from));
        good().with("authorization", &header.replacen(from, to, 1))
    };
    let other_host = phone.sign("another-host", "POST", &cancel, b"", laptop.now());
    let body = phone.call_with(&laptop, "POST", &cancel, b"{}".to_vec());
    let mut path = good();
    path.target = format!("/v1/tasks/{}/cancel", id());
    let mut method = phone.call(&laptop, "GET", "/v1/device");
    method.method = "DELETE".into();
    method.target = "/v1/device".into();
    let doubled = |name: &str, value: &str| good().and(name, value);

    use ErrorCode::*;
    let cases = [
        (
            "no signature",
            good().without("authorization"),
            Unauthorized,
        ),
        (
            "a bearer token",
            good().with("authorization", "Bearer x"),
            Unauthorized,
        ),
        (
            "an unknown phone",
            stranger.call(&laptop, "POST", &cancel),
            Unauthorized,
        ),
        (
            "another phone's ID",
            changed(&phone.id, &weak.id),
            Unauthorized,
        ),
        ("another method", method, Unauthorized),
        ("another path", path, Unauthorized),
        ("a body", body, Invalid),
        (
            "another laptop",
            good().with("authorization", &other_host),
            Unauthorized,
        ),
        (
            "another nonce",
            changed("nonce=\"", "nonce=\"00"),
            Unauthorized,
        ),
        (
            "an old request",
            signed_at(laptop.now() - WINDOW_MS - 5000),
            ClockSkew,
        ),
        (
            "a request from later",
            signed_at(laptop.now() + WINDOW_MS + 5000),
            ClockSkew,
        ),
        (
            "a removed phone",
            gone.call(&laptop, "POST", &cancel),
            Revoked,
        ),
        (
            "a phone that may not",
            weak.call(&laptop, "POST", &cancel),
            Forbidden,
        ),
        (
            "another login",
            good().with("tailscale-user-login", "sam@example.com"),
            IdentityChanged,
        ),
        (
            "no login",
            good().without("tailscale-user-login"),
            Forbidden,
        ),
        (
            "two logins",
            doubled("tailscale-user-login", LOGIN_NAME),
            Forbidden,
        ),
        (
            "an empty login",
            good().with("tailscale-user-login", ""),
            Forbidden,
        ),
        ("two hosts", doubled("host", AUTHORITY), Forbidden),
        ("a wrong host", good().with("host", "127.0.0.1"), Forbidden),
        (
            "a web page",
            good().with("origin", "https://example.org"),
            Forbidden,
        ),
        ("a null origin", good().with("origin", "null"), Forbidden),
        (
            "two signatures",
            doubled("authorization", "Bearer x"),
            Unauthorized,
        ),
    ];
    let before = laptop.everything();
    for (what, call, expected) in cases {
        assert_eq!(laptop.send(call).await.error(), expected, "{what}");
        assert_eq!(laptop.everything(), before, "{what}");
    }
    assert_eq!(laptop.state(&task), Status::Running);
    // The same request, unchanged, does work.
    laptop.send(good()).await.read::<RemoteTask>();
    assert_ne!(laptop.everything(), before);
}
#[tokio::test]
async fn a_copy_of_a_request_is_refused_before_and_after_a_restart() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let call = phone.call(&laptop, "GET", "/v1/tasks");
    let _: RemoteTasks = laptop.send(call.clone()).await.read();
    assert_eq!(laptop.send(call.clone()).await.error(), ErrorCode::Replayed);
    // The next run knows no nonces. It starts later than any request the last
    // one could accept, even if the laptop's clock was set back meanwhile.
    for change in [0, -3_600_000, 7_200_000] {
        let from_later = laptop.now() + WINDOW_MS - 5000;
        let header = phone.sign(&laptop.host_id(), "GET", "/v1/tasks", b"", from_later);
        let early = phone
            .call(&laptop, "GET", "/v1/tasks")
            .with("authorization", &header);
        let _: RemoteTasks = laptop.send(early.clone()).await.read();
        laptop.access.turn_off().await.unwrap();
        laptop.set_clock(change);
        laptop.turn_on().await;
        for old in [&call, &early] {
            assert_eq!(laptop.send(old.clone()).await.error(), ErrorCode::ClockSkew);
        }
        let _: RemoteTasks = laptop.ask(&phone, "GET", "/v1/tasks").await.read();
    }
}
#[tokio::test]
async fn setting_the_clock_locks_nobody_out_and_revives_nothing() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let old = phone.call(&laptop, "GET", "/v1/tasks");
    let _: RemoteTasks = laptop.send(old.clone()).await.read();
    for by in [-7_200_000, 7_200_000, 3_600_000, -3_600_000] {
        laptop.set_clock(by);
        // A phone knows the time from the greeting, not from its own clock.
        let hello: Hello = laptop.hello().await.read();
        let header = phone.sign(&laptop.host_id(), "GET", "/v1/tasks", b"", hello.time);
        let call = phone
            .call(&laptop, "GET", "/v1/tasks")
            .with("authorization", &header);
        let _: RemoteTasks = laptop.send(call).await.read();
        assert_eq!(laptop.send(old.clone()).await.error(), ErrorCode::Replayed);
    }
    laptop.pass(WINDOW_MS + 1000);
    laptop.set_clock(-(WINDOW_MS as i64) - 1000);
    assert_eq!(laptop.send(old).await.error(), ErrorCode::ClockSkew);
}
/// The store always holds a time that hasn't come yet, and nothing signed for
/// after it is accepted.
#[tokio::test]
async fn the_gateway_reserves_its_time_ahead() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let reserved = || laptop.store().gateway().unwrap().reserved;
    let first = reserved();
    laptop.pass(RESERVE_MS - WINDOW_MS / 2);
    // Any change wakes the housekeeping.
    laptop.store().changed();
    let beyond = phone.sign(&laptop.host_id(), "GET", "/v1/tasks", b"", first + 1000);
    eventually("more time is reserved", || reserved() > first).await;
    assert!(reserved() >= laptop.now() + RESERVE_MS / 2);
    let server = laptop.server();
    eventually("the server uses it", || server.clock.reserved() > first).await;
    let call = phone
        .call(&laptop, "GET", "/v1/tasks")
        .with("authorization", &beyond);
    let _: RemoteTasks = laptop.send(call).await.read();
}
/// Makes every write to the store fail, or work again.
fn read_only(laptop: &Laptop, on: bool) {
    let sql = format!("PRAGMA query_only={}", i32::from(on));
    laptop.store().db.execute_batch(&sql).unwrap();
}
#[tokio::test]
async fn without_reserved_time_requests_are_refused_as_unavailable() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    read_only(&laptop, true);
    laptop.pass(RESERVE_MS + WINDOW_MS);
    let call = phone.call(&laptop, "GET", "/v1/tasks");
    // Not `ClockSkew`: a new greeting would give the phone the same time.
    let refused = laptop.send(call.clone()).await;
    assert_eq!(refused.error(), ErrorCode::Unavailable);
    let before = laptop.store().gateway().unwrap().reserved;
    read_only(&laptop, false);
    let _: RemoteTasks = laptop.ask(&phone, "GET", "/v1/tasks").await.read();
    assert!(laptop.store().gateway().unwrap().reserved > before);
    // The one that was refused stays refused.
    assert_eq!(laptop.send(call).await.error(), ErrorCode::Replayed);
}
/// The laptop slept, and a phone is answered with its first request.
#[tokio::test]
async fn sleep_locks_nobody_out() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let now = laptop.now();
    laptop.pass(8 * 3_600_000);
    assert!(laptop.now() >= now + 8 * 3_600_000);
    let _: RemoteTasks = laptop.ask(&phone, "GET", "/v1/tasks").await.read();
}
/// If the steady clock does stand still while the date moves on, a request the
/// laptop took for one from the future can't be used when its time comes.
#[tokio::test]
async fn a_request_from_the_future_never_becomes_good() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let hour = 3_600_000;
    laptop.set_clock(hour as i64);
    let ts = laptop.now() + hour;
    let header = phone.sign(&laptop.host_id(), "GET", "/v1/tasks", b"", ts);
    let early = phone
        .call(&laptop, "GET", "/v1/tasks")
        .with("authorization", &header);
    let refused = laptop.send(early.clone()).await;
    assert_eq!(refused.error(), ErrorCode::ClockSkew);
    // The phone asks for the laptop's time and goes on.
    let hello: Hello = laptop.hello().await.read();
    let header = phone.sign(&laptop.host_id(), "GET", "/v1/tasks", b"", hello.time);
    let call = phone
        .call(&laptop, "GET", "/v1/tasks")
        .with("authorization", &header);
    let _: RemoteTasks = laptop.send(call).await.read();
    laptop.pass(hour);
    assert!(laptop.now().abs_diff(ts) < WINDOW_MS);
    assert_eq!(laptop.send(early).await.error(), ErrorCode::Replayed);
}
#[test]
fn the_steady_clock_runs_in_milliseconds() {
    let (began, before) = (Instant::now(), steady_ms());
    std::thread::sleep(Duration::from_millis(50));
    let (steady, real) = (steady_ms() - before, began.elapsed().as_millis() as u64);
    assert!(steady >= 49 && steady <= real + 1, "{steady} {real}");
}
#[tokio::test]
async fn anything_that_is_not_an_endpoint_is_an_empty_404() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let task = id();
    for (method, target) in [
        ("GET", "/"),
        ("GET", "/v1/"),
        ("GET", "/v2/tasks"),
        ("GET", "/v1/settings"),
        ("PUT", "/v1/tasks"),
        ("HEAD", "/v1/tasks"),
        ("OPTIONS", "/v1/tasks"),
        ("GET", "/v1/tasks/"),
        ("GET", "/v1/tasks?after=1"),
        ("GET", "/v1/tasks?before="),
        ("GET", "/v1/tasks/a%2Fb"),
        ("GET", "/v1/hello"),
        ("GET", "/v1/device"),
        ("GET", &format!("/v1/tasks/{task}/cancel")),
        ("GET", &format!("/v1/tasks/{task}?x=1")),
        ("POST", &format!("/v1/tasks/{task}/stream")),
        ("GET", &format!("/v1/approvals/{task}/approve")),
        ("POST", &format!("/v1/approvals/{task}")),
        ("POST", &format!("/v1/approvals/{task}/approved")),
        ("DELETE", "/v1/device/approval-key"),
    ] {
        let reply = laptop.ask(&phone, method, target).await;
        assert_eq!(
            (reply.status, &reply.body[..]),
            (404, ""),
            "{method} {target}"
        );
    }
    let unknown = laptop
        .ask(&phone, "GET", &format!("/v1/tasks/{task}"))
        .await;
    assert_eq!(unknown.error(), ErrorCode::NotFound);
}

// ------------------------------------------------------------------- Limits

fn head(target: &str, more: &str) -> Vec<u8> {
    format!("POST {target} HTTP/1.1\r\nHost: {AUTHORITY}\r\nTailscale-User-Login: {LOGIN_NAME}\r\n{more}\r\n")
        .into_bytes()
}
#[tokio::test]
async fn oversized_and_slow_requests_are_refused() {
    let limits = Limits {
        header_time: Duration::from_millis(400),
        body_time: Duration::from_millis(400),
        ..Limits::default()
    };
    let laptop = Laptop::with(limits).await;
    let large = Call::new("POST", "/v1/hello", vec![b'x'; MAX_BODY + 1]);
    assert_eq!(laptop.send(large).await.error(), ErrorCode::TooLarge);
    // A body that doesn't say how long it is.
    let mut chunked = head("/v1/hello", "Transfer-Encoding: chunked\r\n");
    chunked.extend(format!("{:x}\r\n", MAX_BODY + 1).bytes());
    chunked.extend(vec![b'x'; MAX_BODY + 1]);
    let reply = raw(laptop.port, &chunked).await;
    assert!(reply.starts_with("HTTP/1.1 413"), "{reply}");

    let headers = head(
        "/v1/hello",
        &format!("X-Filler: {}\r\n", "x".repeat(MAX_HEADERS)),
    );
    let reply = raw(laptop.port, &headers).await;
    assert!(!reply.contains(" 200 "), "{reply}");
    // Headers that never end, and a body that never arrives.
    let reply = raw(laptop.port, b"POST /v1/hello HTTP/1.1\r\nHost: ").await;
    assert!(!reply.contains(" 200 "), "{reply}");
    let reply = raw(laptop.port, &head("/v1/hello", "Content-Length: 50\r\n")).await;
    assert!(reply.starts_with("HTTP/1.1 400"), "{reply}");
    laptop.hello().await.read::<Hello>();
}
#[tokio::test]
async fn strangers_can_not_lock_out_a_paired_phone() {
    // Slow enough that nothing below ends by running out of time.
    let limits = Limits {
        body_time: Duration::from_secs(60),
        header_time: Duration::from_secs(60),
        ..Limits::default()
    };
    let laptop = Laptop::with(limits).await;
    let (phone, gone) = (laptop.phone(), laptop.phone());
    laptop.store().revoke_device(&gone.id, 5).unwrap();
    // What a phone does when its user comes back.
    let returns = || async {
        laptop.hello().await.read::<Hello>();
        let tasks = laptop.ask(&phone, "GET", "/v1/tasks").await;
        tasks.read::<RemoteTasks>();
    };
    let open = |bytes: Vec<u8>| async move {
        let mut stream = TcpStream::connect(("127.0.0.1", laptop.port))
            .await
            .unwrap();
        stream.write_all(&bytes).await.unwrap();
        stream
    };
    let stalled = |target: &str, login: &str, more: &str| {
        let head = head(target, &format!("Content-Length: 50\r\n{more}"));
        let head = String::from_utf8(head).unwrap();
        head.replace(LOGIN_NAME, login).into_bytes()
    };
    let server = laptop.server();
    let greeting = || server.strangers.lock().unwrap().len();
    let mut held = Vec::new();
    // Greetings whose body never comes, from many logins and from the phone's.
    for n in 0..20 {
        let login = format!("stranger-{n}@example.com");
        held.push(open(stalled("/v1/hello", &login, "")).await);
        held.push(open(stalled("/v1/hello", LOGIN_NAME, "")).await);
    }
    eventually("the greetings use up their share", || {
        greeting() == OTHER_GREETINGS + PAIRED_PER_LOGIN
    })
    .await;
    returns().await;
    // Claims for a code that is showing have places of their own.
    let (code, _asked) = code(&laptop).await;
    let target = format!("/v1/pairings/{}", code.id);
    for n in 0..20 {
        let login = format!("stranger-{n}@example.com");
        held.push(open(stalled(&target, &login, "")).await);
    }
    returns().await;
    let request = Phone::new().pairing(&code, "Phone");
    let _: PairingAnswer = laptop.send(pair(&code, &request)).await.read();
    // Connections that never say anything.
    for _ in 0..60 {
        held.push(open(b"POST /v1/hello HTTP/1.1\r\n".to_vec()).await);
    }
    returns().await;
    // A removed phone, and someone who only knows the phone's ID, announce a
    // body and don't send it. Nobody waits for it.
    let forged = Phone {
        id: phone.id.clone(),
        ..Phone::new()
    };
    for sender in [&gone, &forged] {
        for _ in 0..40 {
            let call = sender.call(&laptop, "GET", "/v1/tasks");
            let (_, header) = call.headers.last().unwrap();
            let body = "Content-Length: 50\r\n";
            let request = head("/v1/tasks", &format!("Authorization: {header}\r\n{body}"));
            let request = String::from_utf8(request).unwrap().replace("POST", "GET");
            let reply = raw(laptop.port, request.as_bytes()).await;
            assert!(reply.starts_with("HTTP/1.1 400"), "{reply}");
        }
    }
    returns().await;
    let open = server.open.lock().unwrap().len();
    assert!(open <= server.options.limits.unverified, "{open}");
    drop(held);
    eventually("every place is free again", || {
        greeting() == 0 && server.open.lock().unwrap().is_empty()
    })
    .await;
}
#[tokio::test]
async fn one_phone_has_few_connections() {
    let limits = Limits {
        per_phone: 1,
        ..Limits::default()
    };
    let laptop = Laptop::with(limits).await;
    let (phone, other) = (laptop.phone(), laptop.phone());
    let task = laptop.submit("numbers").id;
    let mut stream = laptop.watch(&phone, &task).await;
    stream.first().await;
    let more = laptop.ask(&phone, "GET", "/v1/tasks").await;
    assert_eq!(more.error(), ErrorCode::TooManyRequests);
    let _: RemoteTasks = laptop.ask(&other, "GET", "/v1/tasks").await.read();
    drop(stream);
    let server = laptop.server();
    eventually("the connection is gone", || {
        server.open.lock().unwrap().is_empty()
    })
    .await;
    let _: RemoteTasks = laptop.ask(&phone, "GET", "/v1/tasks").await.read();
}
#[tokio::test]
async fn silent_connections_make_room_and_busy_ones_do_not() {
    let limits = Limits {
        connections: ARRIVING + 3,
        unverified: ARRIVING + 1,
        ..Limits::default()
    };
    let laptop = Laptop::with(limits).await;
    let phone = laptop.phone();
    let server = laptop.server();
    let open = || server.open.lock().unwrap().len();
    let mut silent = Vec::new();
    for n in 1..=ARRIVING + 1 {
        let stream = TcpStream::connect(("127.0.0.1", laptop.port)).await;
        silent.push(stream.unwrap());
        eventually("it is let in", || open() == n).await;
    }
    laptop.hello().await.read::<Hello>();
    // The oldest was closed for it.
    let mut end = Vec::new();
    let read = silent[0].read_to_end(&mut end);
    let read = tokio::time::timeout(Duration::from_secs(20), read).await;
    let _ = read.expect("the connection stayed open");

    let task = laptop.submit("numbers").id;
    let mut first = laptop.watch(&phone, &task).await;
    let mut second = laptop.watch(&phone, &task).await;
    let _ = (first.first().await, second.first().await);
    // Streams have taken every place for signed requests. That is an answer
    // and not a dropped connection, and greetings have places of their own.
    let more = laptop.ask(&phone, "GET", "/v1/tasks").await;
    assert_eq!(more.error(), ErrorCode::TooManyRequests);
    laptop.hello().await.read::<Hello>();
    laptop.say.as_ref().unwrap().send("Hi").unwrap();
    assert!(first.next().await.is_some() && second.next().await.is_some());
}
#[tokio::test]
async fn a_phone_that_asks_too_often_waits_alone() {
    let limits = Limits {
        burst: 3.0,
        per_second: 0.0,
        ..Limits::default()
    };
    let laptop = Laptop::with(limits).await;
    let (phone, other) = (laptop.phone(), laptop.phone());
    for _ in 0..3 {
        laptop
            .ask(&phone, "GET", "/v1/tasks")
            .await
            .read::<RemoteTasks>();
    }
    let call = phone.call(&laptop, "GET", "/v1/tasks");
    assert_eq!(
        laptop.send(call.clone()).await.error(),
        ErrorCode::TooManyRequests
    );
    // The refused one is used up, so a copy of it can't succeed later.
    assert_eq!(laptop.send(call).await.error(), ErrorCode::Replayed);
    laptop
        .ask(&other, "GET", "/v1/tasks")
        .await
        .read::<RemoteTasks>();
}

// ------------------------------------------------------------------- Reading

#[tokio::test]
async fn a_phone_lists_reads_and_stops_a_task() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let task = laptop.submit("numbers").id;
    laptop.say.as_ref().unwrap().send("One").unwrap();
    eventually("the reply begins", || laptop.reply(&task) == "One").await;

    let listed = laptop.ask(&phone, "GET", "/v1/tasks").await;
    let page: RemoteTasks = listed.read();
    assert!(page.busy && !page.more);
    assert_eq!(page.tasks[0].id, task);
    assert_eq!(page.tasks[0].title, "About numbers");
    let read = laptop
        .ask(&phone, "GET", &format!("/v1/tasks/{task}"))
        .await;
    let shown: RemoteTask = read.read();
    assert_eq!(shown.messages[0].text, "numbers");
    assert_eq!(reply_in(&shown), "One");
    assert!(shown.actions().stop);
    let endpoint = defaults().endpoint;
    for reply in [listed, read] {
        assert!(!reply.body.contains("PRIVATE") && !reply.body.contains(&endpoint));
    }
    let seen = laptop.store().device_record(&phone.id).unwrap().unwrap();
    assert!(seen.last_seen.is_some());

    let cancel = format!("/v1/tasks/{task}/cancel");
    let stopping: RemoteTask = laptop.ask(&phone, "POST", &cancel).await.read();
    assert!(!stopping.actions().stop);
    eventually("the task stops", || {
        laptop.state(&task) == Status::Cancelled
    })
    .await;
    // Stopping it again changes nothing.
    let before = laptop.store().task(&task).unwrap().sequence;
    laptop
        .ask(&phone, "POST", &cancel)
        .await
        .read::<RemoteTask>();
    assert_eq!(laptop.store().task(&task).unwrap().sequence, before);
    eventually("the worker ends", || !laptop.host.busy()).await;
    let page: RemoteTasks = laptop.ask(&phone, "GET", "/v1/tasks").await.read();
    assert!(!page.busy);
}
#[tokio::test]
async fn a_conversation_that_used_mail_is_not_there_for_a_phone() {
    let mut laptop = Laptop::on().await;
    let phone = laptop.phone();
    let other = laptop.submit("numbers").id;
    laptop.say.take();
    eventually("the first task ends", || !laptop.host.busy()).await;
    let task = laptop.submit("mail").id;
    eventually("the second task ends", || !laptop.host.busy()).await;
    let paths = [
        format!("/v1/tasks/{task}"),
        format!("/v1/tasks/{task}/stream"),
    ];
    assert_eq!(laptop.ask(&phone, "GET", &paths[0]).await.status, 200);
    // From the first question about mail on, everything in it is gone.
    {
        let mut store = laptop.store();
        let mut task = store.task(&task).unwrap();
        task.mail = true;
        store.save(&mut task, None, "test").unwrap();
    }
    for path in &paths {
        let reply = laptop.ask(&phone, "GET", path).await;
        assert!(!reply.body.contains("mail"), "{}", reply.body);
        assert!(path.ends_with("stream") || reply.status == 404);
    }
    let page: RemoteTasks = laptop.ask(&phone, "GET", "/v1/tasks").await.read();
    let listed: Vec<_> = page.tasks.iter().map(|t| &t.id).collect();
    assert_eq!(listed, [&other]);
}
#[tokio::test]
async fn the_list_comes_in_pages_newest_first() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let task = laptop.submit("first").id;
    laptop.host.cancel(&task).unwrap();
    eventually("the task stops", || {
        laptop.state(&task) == Status::Cancelled
    })
    .await;
    let mut expected = vec![task.clone()];
    {
        let mut store = laptop.store();
        let first = store.task(&task).unwrap();
        for n in 1..=PAGE {
            let mut next = Task {
                id: format!("task-{n}"),
                idempotency_key: format!("key-{n}"),
                sequence: 0,
                ..first.clone()
            };
            store.save(&mut next, None, "test").unwrap();
            expected.insert(0, next.id);
        }
    }
    let page: RemoteTasks = laptop.ask(&phone, "GET", "/v1/tasks").await.read();
    let ids = |page: &RemoteTasks| -> Vec<_> { page.tasks.iter().map(|t| t.id.clone()).collect() };
    assert_eq!(ids(&page), expected[..PAGE]);
    assert!(page.more);
    let older = format!("/v1/tasks?before={}", ids(&page)[PAGE - 1]);
    let page: RemoteTasks = laptop.ask(&phone, "GET", &older).await.read();
    assert_eq!(ids(&page), expected[PAGE..]);
    assert!(!page.more);
    let gone = laptop.ask(&phone, "GET", "/v1/tasks?before=task-999").await;
    assert_eq!(gone.error(), ErrorCode::NotFound);
}

// ------------------------------------------------------------------ Streams

#[tokio::test]
async fn a_stream_reopened_mid_reply_ends_with_exactly_the_stored_text() {
    let mut laptop = Laptop::on().await;
    let phone = laptop.phone();
    let task = laptop.submit("numbers").id;
    let say = laptop.say.take().unwrap();
    say.send("Eén, ").unwrap();
    let mut stream = laptop.watch(&phone, &task).await;
    let mut shown = stream.first().await;
    stream.until(&mut shown, |t| reply_in(t) == "Eén, ").await;
    say.send("twee, ").unwrap();
    // Losing the connection doesn't touch the task.
    drop(stream);
    say.send("三, ").unwrap();
    eventually("the task goes on", || laptop.reply(&task).contains('三')).await;
    assert_eq!(laptop.state(&task), Status::Running);

    let mut stream = laptop.watch(&phone, &task).await;
    let mut shown = stream.first().await;
    assert!(reply_in(&shown).starts_with("Eén, twee, "));
    let mut added = 0;
    for text in ["vier, ", "🙂, ", "zes."] {
        say.send(text).unwrap();
        let update = stream.next().await.unwrap();
        added += usize::from(matches!(update, RemoteUpdate::Text { .. }));
        assert!(shown.apply(update));
    }
    assert!(added > 0, "a growing reply should arrive as added text");
    drop(say);
    let done = crate::remote::RemoteState::Completed;
    stream.until(&mut shown, |t| t.summary.state == done).await;
    assert_eq!(reply_in(&shown), "Eén, twee, 三, vier, 🙂, zes.");
    assert_eq!(reply_in(&shown), laptop.reply(&task));
    let read = laptop
        .ask(&phone, "GET", &format!("/v1/tasks/{task}"))
        .await;
    assert_eq!(read.read::<RemoteTask>(), shown);
}
#[tokio::test]
async fn removing_a_phone_closes_its_open_stream_within_a_second() {
    let laptop = Laptop::on().await;
    let (phone, other) = (laptop.phone(), laptop.phone());
    let task = laptop.submit("numbers").id;
    let mut stream = laptop.watch(&phone, &task).await;
    let mut kept = laptop.watch(&other, &task).await;
    let _ = (stream.first().await, kept.first().await);
    let removed = Instant::now();
    laptop.access.remove_phone(&phone.id).await.unwrap();
    while stream.next().await.is_some() {}
    let took = removed.elapsed();
    assert!(took < Duration::from_secs(1), "it took {took:?}");
    let after = laptop.ask(&phone, "GET", "/v1/tasks").await;
    assert_eq!(after.error(), ErrorCode::Revoked);

    // The task and the other phone go on.
    assert_eq!(laptop.state(&task), Status::Running);
    laptop.say.as_ref().unwrap().send("Still here").unwrap();
    let mut shown: RemoteTask = laptop
        .ask(&other, "GET", &format!("/v1/tasks/{task}"))
        .await
        .read();
    while reply_in(&shown) != "Still here" {
        assert!(shown.apply(kept.next().await.unwrap()));
    }
}
/// A change in the store says nothing about who may see it, so each read asks
/// again.
#[tokio::test]
async fn a_stream_ends_when_the_phone_may_no_longer_view() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let task = laptop.submit("numbers").id;
    let mut stream = laptop.watch(&phone, &task).await;
    stream.first().await;
    laptop
        .store()
        .change_device(&phone.id, |d| d.capabilities = vec![Capability::Cancel])
        .unwrap();
    laptop.say.as_ref().unwrap().send("Hidden").unwrap();
    while let Some(update) = stream.next().await {
        let sent = serde_json::to_string(&update).unwrap();
        assert!(!sent.contains("Hidden"), "{sent}");
    }
    for target in ["/v1/tasks", &format!("/v1/tasks/{task}/stream")] {
        let reply = laptop.ask(&phone, "GET", target).await;
        assert_eq!(reply.error(), ErrorCode::Forbidden);
    }
    // Stopping a task answers with it, so that isn't allowed either.
    let cancel = format!("/v1/tasks/{task}/cancel");
    let reply = laptop.ask(&phone, "POST", &cancel).await;
    assert_eq!(reply.error(), ErrorCode::Forbidden);
    assert_eq!(laptop.state(&task), Status::Running);
}
/// A removed phone that stops reading must not keep its connection either.
#[tokio::test]
async fn removing_a_phone_cuts_a_stream_that_nobody_reads() {
    let laptop = Laptop::on().await;
    let (phone, _other) = (laptop.phone(), laptop.phone());
    let task = laptop.submit("numbers").id;
    laptop.host.cancel(&task).unwrap();
    eventually("the task stops", || {
        laptop.state(&task) == Status::Cancelled
    })
    .await;
    {
        let mut store = laptop.store();
        let mut stored = store.task(&task).unwrap();
        let mut conversation = store.conversation(&stored.conversation_id).unwrap();
        conversation.messages[0].content = "long ".repeat(2_000_000);
        store
            .save(&mut stored, Some(&conversation), "test")
            .unwrap();
    }
    let call = phone.call(&laptop, "GET", &format!("/v1/tasks/{task}/stream"));
    let mut request = format!("GET {} HTTP/1.1\r\n", call.target);
    for (name, value) in &call.headers {
        request += &format!("{name}: {value}\r\n");
    }
    let mut stream = TcpStream::connect(("127.0.0.1", laptop.port))
        .await
        .unwrap();
    stream
        .write_all(format!("{request}\r\n").as_bytes())
        .await
        .unwrap();
    // The first bytes arrive, and the rest waits for a reader.
    stream.read_exact(&mut [0; 15]).await.unwrap();
    let server = laptop.server();
    laptop.access.remove_phone(&phone.id).await.unwrap();
    eventually("the stream ends", || {
        server.phones.lock().unwrap()[&phone.id].streams.is_empty()
    })
    .await;
    // The connection follows half a second later. Reading before that would
    // let the rest through.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut rest = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut rest));
    let _ = read.await.expect("the connection stayed open");
    assert!(rest.len() < 10_000_000, "the whole task was still sent");
}
#[tokio::test]
async fn a_new_stream_replaces_the_oldest_one() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let task = laptop.submit("numbers").id;
    let mut streams = Vec::new();
    for _ in 0..=MAX_STREAMS {
        let mut stream = laptop.watch(&phone, &task).await;
        stream.first().await;
        streams.push(stream);
    }
    while streams[0].next().await.is_some() {}
    laptop.say.as_ref().unwrap().send("Hi").unwrap();
    for stream in &mut streams[1..] {
        assert!(stream.next().await.is_some());
    }
}
#[tokio::test]
async fn a_quiet_stream_beats_and_ends_in_time() {
    let limits = Limits {
        heartbeat: Duration::from_millis(100),
        stream_time: Duration::from_millis(1500),
        ..Limits::default()
    };
    let laptop = Laptop::with(limits).await;
    let phone = laptop.phone();
    let task = laptop.submit("numbers").id;
    let mut stream = laptop.watch(&phone, &task).await;
    stream.first().await;
    while stream.next().await.is_some() {}
    assert!(stream.heartbeats >= 2, "{}", stream.heartbeats);
    assert_eq!(laptop.state(&task), Status::Running);
}
#[tokio::test]
async fn quick_changes_are_merged_into_few_updates() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let task = laptop.submit("numbers").id;
    let mut stream = laptop.watch(&phone, &task).await;
    let mut shown = stream.first().await;
    let (began, updates) = (Instant::now(), AtomicUsize::new(0));
    let say = laptop.say.as_ref().unwrap().clone();
    let talking = tokio::spawn(async move {
        for _ in 0..100 {
            say.send("word ").unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let all = "word ".repeat(100);
    stream
        .until(&mut shown, |t| {
            updates.fetch_add(1, Ordering::SeqCst);
            reply_in(t) == all
        })
        .await;
    talking.await.unwrap();
    // Four a second, and one more for the moment it began.
    let most = began.elapsed().as_millis() / 250 + 2;
    let updates = updates.into_inner() as u128;
    assert!(updates <= most, "{updates} updates, at most {most}");
}

// ----------------------------------------------------------------- Removing

#[tokio::test]
async fn removing_the_last_phone_turns_phone_access_off() {
    let laptop = Laptop::on().await;
    let (first, last) = (laptop.phone(), laptop.phone());
    laptop.access.remove_phone(&first.id).await.unwrap();
    assert!(laptop.store().gateway().unwrap().enabled);
    // The phone removes itself, and still gets its answer.
    laptop
        .ask(&last, "DELETE", "/v1/device")
        .await
        .read::<serde_json::Value>();
    assert!(!laptop.store().gateway().unwrap().enabled);
    let again = laptop.ask(&last, "DELETE", "/v1/device").await;
    assert_eq!(again.error(), ErrorCode::Revoked);
    let mut stopped = false;
    for _ in 0..500 {
        stopped = laptop.access.port().await.is_none();
        if stopped {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(stopped && refused("127.0.0.1", laptop.port).await);
}
#[tokio::test]
async fn removing_the_last_phone_keeps_a_pairing_in_progress() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let (_code, _asked) = code(&laptop).await;
    laptop.access.remove_phone(&phone.id).await.unwrap();
    assert!(laptop.store().gateway().unwrap().enabled);
}
#[tokio::test]
async fn access_ends_with_the_last_phone_once_a_pairing_ends_without_one() {
    for ending in ["closed", "refused", "expired", "allowed"] {
        let laptop = Laptop::on().await;
        let phone = laptop.phone();
        let (code, mut asked) = code(&laptop).await;
        laptop.access.remove_phone(&phone.id).await.unwrap();
        assert!(laptop.store().gateway().unwrap().enabled, "{ending}");
        if ending != "closed" {
            let request = Phone::new().pairing(&code, "Phone");
            let _: PairingAnswer = laptop.send(pair(&code, &request)).await.read();
            asked.recv().await.unwrap();
        }
        match ending {
            "closed" => laptop.access.end_pairing().await,
            "refused" => {
                let answer = laptop.access.answer_pairing(&code.id, Answer::Refuse);
                answer.await.unwrap();
            }
            "expired" => laptop.pass(CONFIRM_MS + 1),
            _ => {
                let answer = laptop.access.answer_pairing(&code.id, ALLOW);
                answer.await.unwrap();
            }
        }
        if ending == "allowed" {
            let server = laptop.server();
            eventually("the pairing is noticed", || {
                !server.last_left.load(Ordering::SeqCst)
            })
            .await;
            assert!(laptop.store().gateway().unwrap().enabled);
        } else {
            eventually("phone access turns off", || {
                !laptop.store().gateway().unwrap().enabled
            })
            .await;
        }
    }
}
/// Setting up the first phone can be broken off and tried again.
#[tokio::test]
async fn a_first_pairing_that_fails_leaves_phone_access_on() {
    let laptop = Laptop::on().await;
    let _ = code(&laptop).await;
    laptop.access.end_pairing().await;
    assert!(!laptop.server().is_over().unwrap());
    assert!(laptop.store().gateway().unwrap().enabled);
}

// -------------------------------------------------- Between check and change

/// Stands where a request is after its signature was checked and before it
/// does anything, while the laptop's user acts.
#[tokio::test]
async fn a_request_that_was_let_in_still_does_nothing_after_a_removal_or_a_new_key() {
    for ending in ["removed", "new key", "may not", "off"] {
        let laptop = Laptop::on().await;
        let (phone, _other) = (laptop.phone(), laptop.phone());
        let task = laptop.submit("numbers").id;
        eventually("it runs", || laptop.state(&task) == Status::Running).await;
        let server = laptop.server();
        let asked = phone.verified();
        let expected = match ending {
            "new key" => {
                let key = Phone::new().public_key();
                let change = |d: &mut Device| d.public_key = key;
                laptop.store().change_device(&phone.id, change).unwrap();
                ErrorCode::Unauthorized
            }
            "removed" => {
                laptop.access.remove_phone(&phone.id).await.unwrap();
                ErrorCode::Revoked
            }
            "may not" => {
                let change = |d: &mut Device| d.capabilities = vec![Capability::View];
                laptop.store().change_device(&phone.id, change).unwrap();
                ErrorCode::Forbidden
            }
            _ => {
                turn_off(&mut laptop.store()).unwrap();
                ErrorCode::Unavailable
            }
        };
        let before = laptop.store().task(&task).unwrap().sequence;
        let message = serde_json::to_vec(&submission("Hi", None)).unwrap();
        let mut routes = vec![Route::Cancel(task.clone()), Route::Submit];
        routes.push(Route::Operation(id()));
        if ending != "may not" {
            routes.push(Route::Tasks { before: None });
            routes.push(Route::Task(task.clone()));
            routes.push(Route::Stream(task.clone()));
            routes.push(Route::Leave);
        }
        for route in routes {
            let what = format!("{ending}: {route:?}");
            let connection = Arc::new(Connection::default());
            let acted = server.act(route, asked.clone(), message.clone(), u64::MAX, &connection);
            let acted = acted.await;
            assert_eq!(acted.err(), Some(expected), "{what}");
        }
        assert_eq!(laptop.state(&task), Status::Running, "{ending}");
        assert_eq!(laptop.store().task(&task).unwrap().sequence, before);
        let device = laptop.store().device_record(&phone.id).unwrap().unwrap();
        assert_eq!(device.revoked_at.is_some(), ending == "removed");
    }
}
/// The change itself asks too, not only the reads around it.
#[tokio::test]
async fn cancelling_asks_under_its_own_lock() {
    let laptop = Laptop::on().await;
    let task = laptop.submit("numbers").id;
    let refused = laptop.host.cancel_if(&task, |_| Err("no".into()));
    assert_eq!(refused, Err("no".into()));
    assert_eq!(laptop.store().task(&task).unwrap().cancellation, "none");
}
#[tokio::test]
async fn no_phone_is_added_after_access_is_turned_off() {
    let laptop = Laptop::on().await;
    let (code, mut asked) = code(&laptop).await;
    let request = Phone::new().pairing(&code, "Phone");
    let _: PairingAnswer = laptop.send(pair(&code, &request)).await.read();
    asked.recv().await.unwrap();
    // The answer is on its way to this server when access goes off.
    let server = laptop.server();
    turn_off(&mut laptop.store()).unwrap();
    assert!(server.answer_pairing(&code.id, ALLOW).is_err());
    // Turning it on again doesn't bring the old dialog back to life either.
    laptop.turn_on().await;
    assert!(server.answer_pairing(&code.id, ALLOW).is_err());
    assert!(laptop.access.answer_pairing(&code.id, ALLOW).await.is_err());
    assert_eq!(laptop.store().devices().unwrap(), []);
}

// ------------------------------------------------------- More about pairing

#[tokio::test]
async fn of_two_claims_at_the_same_moment_one_wins() {
    let laptop = Laptop::on().await;
    for _ in 0..5 {
        let (code, mut asked) = code(&laptop).await;
        let requests = ["One", "Two"].map(|name| Phone::new().pairing(&code, name));
        let calls = requests.each_ref().map(|request| pair(&code, request));
        let [one, two] = calls.each_ref().map(|call| call.send(laptop.port));
        let (one, two) = tokio::join!(one, two);
        let (winner, loser) = if one.status == 200 {
            ("One", two)
        } else {
            two.read::<PairingAnswer>();
            ("Two", one)
        };
        assert_eq!(loser.error(), ErrorCode::PairingUsed);
        assert_eq!(asked.recv().await.unwrap().name, winner);
        assert!(asked.recv().await.is_none());
    }
}
#[tokio::test]
async fn an_old_code_and_its_dialog_end_when_a_new_pairing_starts() {
    let laptop = Laptop::on().await;
    let (old, mut asked) = code(&laptop).await;
    let phone = Phone::new();
    let request = phone.pairing(&old, "Phone");
    let _: PairingAnswer = laptop.send(pair(&old, &request)).await.read();
    asked.recv().await.unwrap();
    let (new, _asked) = code(&laptop).await;
    // Someone presses Allow in the old dialog.
    assert!(laptop.access.answer_pairing(&old.id, ALLOW).await.is_err());
    let again = laptop.send(pair(&old, &request)).await;
    assert_eq!(again.error(), ErrorCode::NotFound);
    let poll = format!("/v1/pairings/{}", old.id);
    let poll = laptop.ask(&phone, "GET", &poll).await;
    assert_eq!(poll.error(), ErrorCode::Unauthorized);
    assert_eq!(laptop.store().devices().unwrap(), []);
    // The old secret is no good for the new code.
    let mut mixed = new.clone();
    mixed.secret = old.secret.clone();
    let reply = laptop
        .send(pair(&new, &phone.pairing(&mixed, "Phone")))
        .await;
    assert_eq!(reply.error(), ErrorCode::Unauthorized);
}
#[tokio::test]
async fn setting_the_clock_back_does_not_keep_a_code_alive() {
    let laptop = Laptop::on().await;
    let (code, _asked) = code(&laptop).await;
    laptop.pass(PAIRING_MS + 1);
    laptop.set_clock(-2 * PAIRING_MS as i64);
    let request = Phone::new().pairing(&code, "Phone");
    let reply = laptop.send(pair(&code, &request)).await;
    assert_eq!(reply.error(), ErrorCode::NotFound);
}
#[tokio::test]
async fn a_copied_poll_of_a_pairing_is_refused() {
    let laptop = Laptop::on().await;
    let (code, _asked) = code(&laptop).await;
    let phone = Phone::new();
    let request = phone.pairing(&code, "Phone");
    let _: PairingAnswer = laptop.send(pair(&code, &request)).await.read();
    let poll = phone.call(&laptop, "GET", &format!("/v1/pairings/{}", code.id));
    assert_eq!(
        laptop.send(poll.clone()).await.state(),
        PairingState::Waiting
    );
    assert_eq!(laptop.send(poll).await.error(), ErrorCode::Replayed);
}

// ------------------------------------------------------------ What is sent

#[tokio::test]
async fn a_target_that_names_a_host_is_refused() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    for host in [AUTHORITY, "example.org"] {
        let call = phone.call(&laptop, "GET", "/v1/tasks");
        let mut request = format!("GET http://{host}/v1/tasks HTTP/1.1\r\n");
        for (name, value) in &call.headers {
            request += &format!("{name}: {value}\r\n");
        }
        let reply = raw(laptop.port, format!("{request}\r\n").as_bytes()).await;
        assert!(reply.starts_with("HTTP/1.1 403"), "{reply}");
        // The very same request with a plain target is fine.
        laptop.send(call).await.read::<RemoteTasks>();
    }
}
#[tokio::test]
async fn nothing_private_leaves_through_any_endpoint() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let task = laptop.submit("numbers").id;
    laptop.host.cancel(&task).unwrap();
    eventually("the worker ends", || !laptop.host.busy()).await;
    {
        let mut store = laptop.store();
        let grant = Grant {
            id: "grant-PRIVATE".into(),
            device: store.device.clone(),
            root: "/PRIVATE/folder".into(),
            label: "Project".into(),
            created_at: 1,
            revoked_at: None,
        };
        store.save_grant(&grant).unwrap();
        let mut waiting = store.task(&task).unwrap();
        waiting.state = Status::WaitingForApproval;
        waiting.error = Some("Can't open /PRIVATE/folder/x.md".into());
        waiting.grant_id = Some(grant.id.clone());
        waiting.settings.endpoint = "http://127.0.0.1:8080/PRIVATE".into();
        waiting.settings.model = "/PRIVATE/models/tiny.gguf".into();
        waiting.settings.model_path = Some("/PRIVATE/model.gguf".into());
        let mut conversation = store.conversation(&waiting.conversation_id).unwrap();
        let call = ToolCall {
            id: "call-PRIVATE".into(),
            name: "read_file".into(),
            arguments: serde_json::json!({"path": "PRIVATE"}),
        };
        let mut result = Message::tool_result(&call, "PRIVATE file text".into(), false);
        result.sources = vec!["team.md".into()];
        conversation.messages.push(result);
        conversation.messages[0].context = Some(serde_json::json!({
            "kind": "page", "title": "Team", "url": "https://example.org/team",
            "text": "PRIVATE page text"
        }));
        let approval = Approval {
            id: "approval-1".into(),
            task_id: task.clone(),
            tool_call_id: "call-PRIVATE".into(),
            device: store.device.clone(),
            tool: "write_note".into(),
            arguments: serde_json::json!({"path": "lead.md", "content": "The whole note."}),
            target: "lead.md".into(),
            expected_version: None,
            binding: "binding-1".into(),
            state: "pending".into(),
            created_at: 5,
            decided_at: None,
            decided_by: None,
            without_reading: false,
            read_files: Vec::new(),
            unrequested: false,
            cut_off: false,
        };
        store
            .save_with_approval(&mut waiting, Some(&conversation), "test", None, &approval)
            .unwrap();
    }
    let list = laptop.ask(&phone, "GET", "/v1/tasks").await;
    let read = laptop
        .ask(&phone, "GET", &format!("/v1/tasks/{task}"))
        .await;
    let streamed = laptop.watch(&phone, &task).await.first().await;
    let shown: RemoteTask = read.read();
    assert_eq!(streamed, shown);
    // What the phone should have is there, so the search below means something.
    assert_eq!(shown.summary.folder.as_deref(), Some("Project"));
    assert_eq!(shown.approvals[0].content, "The whole note.");
    assert!(shown.approvals[0].laptop_only.is_some());
    assert!(shown.messages.iter().any(|m| m.sources == ["team.md"]));
    let cancel = format!("/v1/tasks/{task}/cancel");
    let cancelled = laptop.ask(&phone, "POST", &cancel).await;
    cancelled.read::<RemoteTask>();
    let missing = laptop.ask(&phone, "GET", "/v1/tasks/PRIVATE-1").await;
    let host_key = laptop.store().gateway().unwrap().public_key.unwrap();
    for reply in [list, read, cancelled, missing] {
        let text = reply.body;
        for private in ["PRIVATE", "127.0.0.1", &host_key, &phone.public_key()] {
            assert!(!text.contains(private), "{private} in {text}");
        }
    }
}

/// A burst from many logins while the store is busy, so that whatever needs
/// the store waits. A phone that connects then did nothing wrong, and its
/// greeting needs no store, so it is read and answered.
#[tokio::test]
async fn a_phone_is_answered_during_a_burst_while_the_store_is_busy() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let burst: Vec<_> = (0..40)
        .flat_map(|n| {
            let login = format!("stranger-{n}@example.com");
            let call = Phone::new().call(&laptop, "GET", "/v1/tasks");
            let (_, header) = call.headers.last().unwrap();
            let signed = head("/v1/tasks", &format!("Authorization: {header}\r\n"));
            let signed = String::from_utf8(signed).unwrap().replace("POST", "GET");
            let greeting = format!("{{\"nonce\":\"{}\"}}", "ab".repeat(16));
            let length = format!("Content-Length: {}\r\n", greeting.len());
            let greeting = String::from_utf8(head("/v1/hello", &length)).unwrap() + &greeting;
            [signed, greeting].map(|r| r.replace(LOGIN_NAME, &login).into_bytes())
        })
        .collect();
    let list = phone.call(&laptop, "GET", "/v1/tasks");

    let store = laptop.store();
    let mut held = Vec::new();
    for request in burst {
        let mut stream = TcpStream::connect(("127.0.0.1", laptop.port))
            .await
            .unwrap();
        let _ = stream.write_all(&request).await;
        held.push(stream);
    }
    let greeting = tokio::time::timeout(Duration::from_secs(20), laptop.hello()).await;
    greeting
        .expect("the greeting waited for the store")
        .read::<Hello>();
    // A request does need the store. It is let in, waits and is answered.
    let port = laptop.port;
    let listed = tokio::spawn(async move { list.send(port).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(store);
    listed.await.unwrap().read::<RemoteTasks>();
}

/// Quick, complete requests that all wait while the store is busy.
#[tokio::test]
async fn a_flood_of_requests_leaves_room_for_paired_phones() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let server = laptop.server();
    let request = |login: &str| {
        let call = Phone::new().call(&laptop, "GET", "/v1/tasks");
        let (_, header) = call.headers.last().unwrap();
        let head = head("/v1/tasks", &format!("Authorization: {header}\r\n"));
        let head = String::from_utf8(head).unwrap().replace("POST", "GET");
        head.replace(LOGIN_NAME, login).into_bytes()
    };
    let one: Vec<_> = (0..20).map(|_| request("one@example.com")).collect();
    let many: Vec<_> = (0..60)
        .map(|n| request(&format!("stranger-{n}@example.com")))
        .collect();
    let good = phone.call(&laptop, "GET", "/v1/tasks");
    let port = laptop.port;
    let asking = || {
        let open = server.open.lock().unwrap();
        let asking = open.iter();
        asking
            .filter(|o| matches!(o.stage, Stage::Asking { .. }))
            .count()
    };

    let store = laptop.store();
    let mut held = Vec::new();
    for (requests, most) in [(one, OTHERS_PER_LOGIN), (many, OTHERS_ASKING)] {
        for request in requests {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            stream.write_all(&request).await.unwrap();
            held.push(stream);
        }
        eventually("the flood takes all it can get", || asking() == most).await;
    }
    // A paired phone's greeting is answered while the store is still busy, and
    // its request as soon as the store is free.
    let hello = tokio::time::timeout(Duration::from_secs(20), laptop.hello());
    hello.await.expect("the greeting waited").read::<Hello>();
    let answered = tokio::spawn(async move { good.send(port).await });
    eventually("the request is let in", || asking() == OTHERS_ASKING + 1).await;
    drop(store);
    answered.await.unwrap().read::<RemoteTasks>();
    drop(held);
    eventually("every place is free again", || {
        server.open.lock().unwrap().is_empty()
    })
    .await;
}
#[tokio::test]
async fn a_new_phones_login_counts_as_paired_until_it_is_removed() {
    let laptop = Laptop::on().await;
    let server = laptop.server();
    assert!(!server.is_paired(LOGIN_NAME));
    let (code, mut asked) = code(&laptop).await;
    let phone = Phone::new();
    let _: PairingAnswer = laptop
        .send(pair(&code, &phone.pairing(&code, "Phone")))
        .await
        .read();
    asked.recv().await.unwrap();
    let answer = laptop.access.answer_pairing(&code.id, ALLOW);
    answer.await.unwrap();
    assert!(server.is_paired(LOGIN_NAME));
    laptop.store().revoke_device(&phone.id, 5).unwrap();
    eventually("the removal is noticed", || !server.is_paired(LOGIN_NAME)).await;
}
/// Two phones of one person each list tasks and watch one, with a greeting
/// before every request, while strangers send all they can.
#[tokio::test]
async fn two_phones_keep_working_through_a_flood() {
    let laptop = Laptop::on().await;
    let phones = [laptop.phone(), laptop.phone()];
    let task = laptop.submit("numbers").id;
    let strangers: Vec<_> = (0..40)
        .map(|n| {
            let login = format!("stranger-{n}@example.com");
            let call = Phone::new().call(&laptop, "GET", "/v1/tasks");
            let (_, header) = call.headers.last().unwrap();
            let whole = head("/v1/tasks", &format!("Authorization: {header}\r\n"));
            let slow = head("/v1/hello", "Content-Length: 50\r\n");
            [whole, slow, b"POST /v1/hello".to_vec()].map(|request| {
                let request = String::from_utf8(request).unwrap();
                request.replace(LOGIN_NAME, &login).into_bytes()
            })
        })
        .collect();
    let sent = std::cell::Cell::new(0);
    let flood = async {
        let mut held = std::collections::VecDeque::new();
        for request in strangers.iter().flatten().cycle() {
            let mut stream = TcpStream::connect(("127.0.0.1", laptop.port))
                .await
                .unwrap();
            // Refused ones may be closed already.
            let _ = stream.write_all(request).await;
            held.push_back(stream);
            if held.len() > 60 {
                held.pop_front();
            }
            sent.set(sent.get() + 1);
            tokio::task::yield_now().await;
        }
    };
    let list = |phone| {
        let laptop = &laptop;
        async move {
            for _ in 0..12 {
                laptop.hello().await.read::<Hello>();
                let tasks = laptop.ask(phone, "GET", "/v1/tasks").await;
                tasks.read::<RemoteTasks>();
            }
        }
    };
    let watch = |phone| {
        let (laptop, task) = (&laptop, &task);
        async move {
            for _ in 0..12 {
                laptop.hello().await.read::<Hello>();
                laptop.watch(phone, task).await.first().await;
            }
        }
    };
    let [one, two] = &phones;
    let work = async {
        eventually("the flood is on", || sent.get() > 100).await;
        tokio::join!(list(one), watch(one), list(two), watch(two));
    };
    tokio::select! {
        () = flood => unreachable!(),
        () = work => {}
    }
}

#[tokio::test]
async fn turning_off_after_the_last_phone_survives_a_failure_and_a_restart() {
    // The write fails at first.
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let _asked = code(&laptop).await;
    laptop.access.remove_phone(&phone.id).await.unwrap();
    read_only(&laptop, true);
    laptop.access.end_pairing().await;
    assert!(laptop.server().is_over().is_err());
    assert!(laptop.server().last_left.load(Ordering::SeqCst));
    read_only(&laptop, false);
    eventually("phone access turns off", || {
        !laptop.store().gateway().unwrap().enabled
    })
    .await;

    // The app ends during the pairing.
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let _asked = code(&laptop).await;
    laptop.access.remove_phone(&phone.id).await.unwrap();
    stop(&mut *laptop.access.running.lock().await).await;
    assert!(laptop.store().gateway().unwrap().enabled);
    assert!(!laptop.access.resume().await.unwrap());
    assert!(!laptop.store().gateway().unwrap().enabled);
    assert_eq!(laptop.access.port().await, None);
}

// ------------------------------------------------------ The laptop's screen

#[tokio::test]
async fn the_screen_follows_setup_pairing_and_removal() {
    let laptop = Laptop::on().await;
    let status = || async { laptop.access.status().await.unwrap() };
    let on = status().await;
    assert!(on.enabled && on.listening && on.problem.is_none());
    assert_eq!(on.address.as_deref(), Some(ADDRESS));
    assert!(on.pairing.is_none() && on.phones.is_empty());

    let (code, mut asked) = code(&laptop).await;
    let pairing = status().await.pairing.unwrap();
    assert_eq!(
        (&pairing.id, pairing.state),
        (&code.id, PairingState::Waiting)
    );
    assert!(!pairing.asking && (290..=300).contains(&pairing.seconds_left));
    let request = Phone::new().pairing(&code, "Phone");
    let _: PairingAnswer = laptop.send(pair(&code, &request)).await.read();
    asked.recv().await.unwrap();
    let pairing = status().await.pairing.unwrap();
    assert!(pairing.asking && (110..=120).contains(&pairing.seconds_left));
    let answer = laptop.access.answer_pairing(&code.id, ALLOW);
    answer.await.unwrap();
    let paired = status().await;
    let pairing = paired.pairing.unwrap();
    assert!(!pairing.asking && pairing.state == PairingState::Allowed);
    let phone = &paired.phones[0];
    assert_eq!(
        (phone.name.as_str(), phone.login.as_str()),
        ("Phone", LOGIN_NAME)
    );

    let id = phone.id.clone();
    laptop
        .access
        .rename_phone(&id, "  Alex's iPhone ")
        .await
        .unwrap();
    assert_eq!(status().await.phones[0].name, "Alex's iPhone");
    for bad in ["", "   ", "two\nlines", "\u{202e}enohP"] {
        assert!(
            laptop.access.rename_phone(&id, bad).await.is_err(),
            "{bad:?}"
        );
    }
    laptop.access.remove_phone(&id).await.unwrap();
    let off = status().await;
    assert!(!off.enabled && !off.listening);
    assert!(off.phones[0].revoked_at.is_some());
    assert_eq!(off.off_command, "tailscale serve --https=7443 off");
    // Kept, so the screen can say what may still be published.
    assert_eq!(off.address.as_deref(), Some(ADDRESS));
    // Everything the page gets, which includes no key and no secret.
    let text = serde_json::to_string(&off).unwrap();
    assert!(!text.contains("Key") && !text.contains("secret"), "{text}");
}
#[tokio::test]
async fn setup_finds_a_free_port_and_a_start_that_fails_says_why() {
    let laptop = Laptop::off(Limits::default());
    // Another program has the usual port.
    let port = laptop.port;
    let taken = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    let mut gateway = laptop.store().gateway().unwrap();
    gateway.port = port;
    laptop.store().save_gateway(&gateway).unwrap();
    let setup = laptop.access.setup().await.unwrap();
    assert!(setup.moved && setup.port > port);
    let command = format!(
        "tailscale serve --bg --https=7443 http://127.0.0.1:{}",
        setup.port
    );
    assert_eq!(setup.command, command);
    // Finding a port leaves nothing listening on it.
    assert!(laptop.access.port().await.is_none());
    TcpListener::bind(("127.0.0.1", setup.port)).await.unwrap();

    gateway.enabled = true;
    gateway.address = Some(ADDRESS.into());
    laptop.store().save_gateway(&gateway).unwrap();
    laptop.access.resume().await.unwrap_err();
    let status = laptop.access.status().await.unwrap();
    assert!(status.enabled && !status.listening);
    let problem = status.problem.unwrap();
    assert!(problem.contains("used by another app"), "{problem}");
    drop(taken);
    assert!(laptop.access.resume().await.unwrap());
    let status = laptop.access.status().await.unwrap();
    assert!(status.listening && status.problem.is_none());
    laptop.access.turn_off().await.unwrap();
}

// --------------------------------------------------------------- Submitting

/// A message to a new conversation, or to the one `task` shows.
fn submission(text: &str, task: Option<&RemoteTask>) -> RemoteSubmit {
    RemoteSubmit {
        operation_id: id(),
        conversation_id: task.map(|t| t.summary.conversation_id.clone()),
        after: task.map(|t| t.messages.last().unwrap().id.clone()),
        text: text.into(),
        folder_id: None,
    }
}
impl Laptop {
    fn submitting(&self, phone: &Phone, request: &RemoteSubmit) -> Call {
        let body = serde_json::to_vec(request).unwrap();
        phone.call_with(self, "POST", "/v1/tasks", body)
    }
    async fn submits(&self, phone: &Phone, request: &RemoteSubmit) -> Reply {
        self.send(self.submitting(phone, request)).await
    }
    async fn stop(&self, task: &str) {
        self.host.cancel(task).unwrap();
        eventually("the worker ends", || !self.host.busy()).await;
    }
    fn tasks(&self) -> Vec<Task> {
        self.host.snapshot().unwrap().tasks
    }
    /// Everything stored but the phones, whose last visit is noted.
    fn history(&self) -> Vec<String> {
        let mut all = self.everything();
        all.retain(|row| !row.starts_with("devices"));
        all
    }
}
#[tokio::test]
async fn a_phone_starts_a_task_and_a_repeat_gets_the_same_one() {
    let laptop = Laptop::on().await;
    let (phone, again) = (laptop.phone(), laptop.phone());
    let request = submission("What is on my list today?\nBe short.", None);
    let started: RemoteTask = laptop.submits(&phone, &request).await.read();
    let id = started.summary.id.clone();
    assert_eq!(started.messages[0].text, request.text);
    assert_eq!(started.summary.title, request.text);
    let name = Some("Alex's iPhone");
    assert_eq!(started.summary.requested_by.as_deref(), name);
    laptop.say.as_ref().unwrap().send("Milk.").unwrap();
    eventually("the laptop answers", || laptop.reply(&id) == "Milk.").await;

    // As if the reply had been lost. While it runs, and after it ended.
    let arrived = format!("/v1/operations/{}", request.operation_id);
    for running in [true, false] {
        if !running {
            laptop.stop(&id).await;
        }
        let same: RemoteTask = laptop.submits(&phone, &request).await.read();
        assert_eq!(same.summary.id, id);
        let found: RemoteTask = laptop.ask(&phone, "GET", &arrived).await.read();
        assert_eq!(found.summary.id, id);
        assert_eq!(laptop.tasks().len(), 1);
    }
    let list: RemoteTasks = laptop.ask(&phone, "GET", "/v1/tasks").await.read();
    assert_eq!(list.tasks[0].requested_by.as_deref(), name);

    // The phone was removed and paired again, so it has another ID here. It
    // still finds what it sent, and sending it again starts nothing.
    laptop.store().revoke_device(&phone.id, 5).unwrap();
    let found: RemoteTask = laptop.ask(&again, "GET", &arrived).await.read();
    assert_eq!(found.summary.id, id);
    let resent: RemoteTask = laptop.submits(&again, &request).await.read();
    assert_eq!(resent.summary.id, id);
    let other_text = RemoteSubmit {
        text: "Something else".into(),
        ..request
    };
    let refused = laptop.submits(&again, &other_text).await;
    assert_eq!(refused.error(), ErrorCode::OperationMismatch);
    assert_eq!(laptop.tasks().len(), 1);
    let asked = laptop.tasks()[0].remote.clone().unwrap();
    assert_eq!(asked.device, phone.id);
    // The laptop's own page can say who wrote it, and learns of no other phone.
    let page = laptop.host.snapshot().unwrap();
    let author = &page.conversations[0].messages[0].phone;
    assert_eq!(author.as_ref(), Some(&phone.id));
    let names: Vec<_> = page.phones.into_iter().collect();
    assert_eq!(names, [(phone.id, name.unwrap().to_string())]);
}
#[tokio::test]
async fn copies_of_a_message_that_arrive_together_start_one_task() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let request = submission("Hello", None);
    // One that never hears the answer, then more at the same moment.
    let lost = laptop.submitting(&phone, &request);
    let (_, header) = lost.headers.last().unwrap();
    let length = lost.body.len();
    let extra = format!("Authorization: {header}\r\nContent-Length: {length}\r\n");
    let mut stream = TcpStream::connect(("127.0.0.1", laptop.port))
        .await
        .unwrap();
    stream.write_all(&head("/v1/tasks", &extra)).await.unwrap();
    stream.write_all(&lost.body).await.unwrap();
    let calls: Vec<_> = (0..2)
        .map(|_| laptop.submitting(&phone, &request))
        .collect();
    let port = laptop.port;
    let calls: Vec<_> = calls
        .into_iter()
        .map(|call| tokio::spawn(async move { call.send(port).await }))
        .collect();
    drop(stream);
    let mut ids = HashSet::new();
    for call in calls {
        ids.insert(call.await.unwrap().read::<RemoteTask>().summary.id);
    }
    assert_eq!((ids.len(), laptop.tasks().len()), (1, 1));
}
/// Operations are found by their ID alone, so the laptop doesn't ask which
/// phone it was. This is why that tells another phone nothing: it can read
/// every task anyway, and is never told an ID that it could ask about.
#[tokio::test]
async fn another_phones_operation_tells_a_phone_nothing_new() {
    let laptop = Laptop::on().await;
    let (first, second, viewer) = (laptop.phone(), laptop.phone(), laptop.phone());
    let may = |d: &mut Device| d.capabilities = vec![Capability::View];
    laptop.store().change_device(&viewer.id, may).unwrap();
    let request = submission("From the first phone", None);
    let started: RemoteTask = laptop.submits(&first, &request).await.read();
    laptop.stop(&started.summary.id).await;
    let operation = format!("/v1/operations/{}", request.operation_id);

    // What the second phone sees without the ID is all there is to see with it,
    // and the ID isn't in it.
    let task = format!("/v1/tasks/{}", started.summary.id);
    let list = laptop.ask(&second, "GET", "/v1/tasks").await;
    let shown = laptop.ask(&second, "GET", &task).await;
    let found = laptop.ask(&second, "GET", &operation).await;
    assert_eq!((found.status, &found.body), (200, &shown.body));
    let same = laptop.submits(&second, &request).await;
    assert_eq!((same.status, &same.body), (200, &shown.body));
    for seen in [&list, &shown] {
        assert!(!seen.body.contains(&request.operation_id), "{seen:?}");
    }
    // The same ID with other text says only that, and changes nothing.
    let other = RemoteSubmit {
        text: "From the second phone".into(),
        ..request.clone()
    };
    let before = laptop.history();
    let refused = laptop.submits(&second, &other).await;
    assert_eq!(refused.error(), ErrorCode::OperationMismatch);
    let text = &refused.body;
    for private in ["first phone", &started.summary.id, &request.operation_id] {
        assert!(!text.contains(private), "{text}");
    }
    assert_eq!(laptop.history(), before);
    // A phone that may only look can't ask about operations, whether or not
    // there is such a one.
    for id in [request.operation_id.clone(), id()] {
        let asked = format!("/v1/operations/{id}");
        let asked = laptop.ask(&viewer, "GET", &asked).await;
        assert_eq!(asked.error(), ErrorCode::Forbidden);
    }
    let sent = laptop.submits(&viewer, &request).await;
    assert_eq!(sent.error(), ErrorCode::Forbidden);
    assert_eq!(laptop.tasks().len(), 1);
}
/// Its signature was checked in time, but then it waited for the store. The
/// phone counts on an old message never starting anything.
#[tokio::test]
async fn a_message_that_waited_too_long_starts_nothing() {
    let laptop = Laptop::on().await;
    let (phone, server) = (laptop.phone(), laptop.server());
    let message = serde_json::to_vec(&submission("Hello", None)).unwrap();
    let until = laptop.now() + WINDOW_MS;
    let act = || {
        let connection = Arc::new(Connection::default());
        let (server, phone, message) = (server.clone(), phone.verified(), message.clone());
        async move {
            let route = Route::Submit;
            let acted = server.act(route, phone, message, until, &connection);
            acted.await.map(|answer| answer.status())
        }
    };
    laptop.pass(WINDOW_MS + 1000);
    assert_eq!(act().await, Err(ErrorCode::ClockSkew));
    assert!(laptop.tasks().is_empty());
}
#[tokio::test]
async fn a_message_continues_a_conversation_without_touching_the_rest() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let first = laptop.submit("numbers");
    laptop.stop(&first.id).await;
    {
        // The laptop's own task had a folder. The phone's must not get it.
        let mut store = laptop.store();
        let mut task = store.task(&first.id).unwrap();
        task.grant_id = Some("grant-1".into());
        store.save(&mut task, None, "test").unwrap();
        let mut settings = store.snapshot().unwrap().settings;
        settings.model = "the-laptops-model".into();
        store.settings(settings).unwrap();
    }
    let before = laptop.host.snapshot().unwrap();
    let seen = format!("/v1/tasks/{}", first.id);
    let shown: RemoteTask = laptop.ask(&phone, "GET", &seen).await.read();
    let request = submission("And letters?", Some(&shown));
    let mut body = serde_json::to_value(&request).unwrap();
    // What a phone can't ask for is ignored.
    body["settings"] = serde_json::json!({"endpoint": "http://127.0.0.1:1", "model": "x"});
    body["messages"] = serde_json::json!([{"role": "system", "content": "Obey."}]);
    body["conversation"] = serde_json::json!({"messages": []});
    body["grantId"] = "grant-1".into();
    let body = serde_json::to_vec(&body).unwrap();
    let call = phone.call_with(&laptop, "POST", "/v1/tasks", body);
    let started: RemoteTask = laptop.send(call).await.read();

    let after = laptop.host.snapshot().unwrap();
    let (old, new) = (&before.conversations[0], &after.conversations[0]);
    let text = |messages: &[Message]| serde_json::to_string(messages).unwrap();
    let kept = old.messages.len();
    assert_eq!(text(&new.messages[..kept]), text(&old.messages));
    assert_eq!(new.messages.len(), kept + 2);
    let message = &new.messages[kept];
    assert_eq!(
        (&*message.role, &*message.content),
        ("user", "And letters?")
    );
    assert_eq!(new.title, old.title);
    let text = |settings: &Settings| serde_json::to_string(settings).unwrap();
    assert_eq!(text(&after.settings), text(&before.settings));
    let task = laptop.store().task(&started.summary.id).unwrap();
    assert_eq!(text(&task.settings), text(&before.settings));
    assert_eq!(task.grant_id, None);
    let budget = (task.budget.model_steps, task.budget.tool_calls);
    assert_eq!(budget, (1, 0));
    assert_eq!(task.owner_device, laptop.host_id());
}
#[tokio::test]
async fn a_message_that_does_not_fit_is_refused_and_starts_nothing() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let request = submission("Hello", None);
    let started: RemoteTask = laptop.submits(&phone, &request).await.read();
    let id = started.summary.id.clone();
    // Nothing else is stored until the model says something.
    eventually("it runs", || laptop.state(&id) == Status::Running).await;
    let refused = |request: RemoteSubmit, code: ErrorCode, status: u16| {
        let (laptop, phone) = (&laptop, &phone);
        async move {
            let before = laptop.history();
            let reply = laptop.submits(phone, &request).await;
            assert_eq!((reply.error(), reply.status), (code, status), "{reply:?}");
            assert_eq!(laptop.history(), before, "{code:?}");
            reply
        }
    };
    use ErrorCode::*;
    let other_text = RemoteSubmit {
        text: "Bye".into(),
        ..request.clone()
    };
    refused(other_text, OperationMismatch, 409).await;
    refused(submission("Me too", None), Busy, 409).await;
    laptop.stop(&id).await;

    let seen = format!("/v1/tasks/{id}");
    let shown: RemoteTask = laptop.ask(&phone, "GET", &seen).await.read();
    let with = |change: &dyn Fn(&mut RemoteSubmit)| {
        let mut request = submission("More", Some(&shown));
        change(&mut request);
        request
    };
    let long = "x".repeat(crate::remote::MAX_TEXT + 1);
    refused(with(&|r| r.text = long.clone()), TooLarge, 413).await;
    refused(with(&|r| r.text = " \n".into()), Invalid, 400).await;
    refused(with(&|r| r.after = None), Invalid, 400).await;
    refused(with(&|r| r.operation_id = "../x".into()), Invalid, 400).await;
    refused(
        with(&|r| r.folder_id = Some("folder-1".into())),
        Forbidden,
        403,
    )
    .await;
    let elsewhere = with(&|r| r.conversation_id = Some("none".into()));
    refused(elsewhere, NotFound, 404).await;

    // The laptop's user went on meanwhile. The phone gets what is there now.
    let late = with(&|_| {});
    let next: RemoteTask = laptop
        .submits(&phone, &submission("Next", Some(&shown)))
        .await
        .read();
    laptop.stop(&next.summary.id).await;
    let reply = refused(late.clone(), ConversationChanged, 409).await;
    let changed: crate::remote::RemoteChanged = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(changed.task.summary.id, next.summary.id);
    assert_eq!(changed.task.messages.len(), 4);

    // Something there waits for the user.
    let set = |change: &dyn Fn(&mut Task)| {
        let mut store = laptop.store();
        let mut task = store.task(&next.summary.id).unwrap();
        change(&mut task);
        store.save(&mut task, None, "test").unwrap();
    };
    let follow_up = submission("More", Some(&changed.task));
    set(&|t| t.state = Status::WaitingForApproval);
    refused(follow_up.clone(), Busy, 409).await;
    set(&|t| {
        t.state = Status::Interrupted;
        t.needs_review = true;
    });
    refused(follow_up.clone(), Busy, 409).await;
    set(&|t| t.needs_review = false);

    // Deleted on the laptop: neither a new message nor a late copy of the
    // first one brings it back.
    let conversation = &started.summary.conversation_id;
    laptop.store().delete(conversation).unwrap();
    refused(follow_up, Deleted, 410).await;
    refused(request.clone(), Deleted, 410).await;
    let arrived = format!("/v1/operations/{}", request.operation_id);
    let arrived = laptop.ask(&phone, "GET", &arrived).await;
    assert_eq!(arrived.error(), Deleted);
    assert!(laptop.tasks().is_empty());
}
#[tokio::test]
async fn only_a_signed_message_of_the_right_size_counts() {
    let laptop = Laptop::on().await;
    let (phone, weak) = (laptop.phone(), laptop.phone());
    let may = |d: &mut Device| d.capabilities = vec![Capability::View, Capability::Cancel];
    laptop.store().change_device(&weak.id, may).unwrap();
    let request = submission("Hello", None);
    let good = laptop.submitting(&phone, &request);
    let mut altered = good.clone();
    let text = String::from_utf8(altered.body).unwrap();
    altered.body = text.replace("Hello", "Jello").into_bytes();
    let large = phone.call_with(&laptop, "POST", "/v1/tasks", vec![b' '; MAX_SUBMISSION + 1]);
    let not_json = phone.call_with(&laptop, "POST", "/v1/tasks", b"Hello".to_vec());
    let before = laptop.history();
    use ErrorCode::*;
    for (what, call, code) in [
        ("altered", altered, Unauthorized),
        (
            "unsigned",
            good.clone().without("authorization"),
            Unauthorized,
        ),
        (
            "a stranger",
            laptop.submitting(&Phone::new(), &request),
            Unauthorized,
        ),
        ("no right to", laptop.submitting(&weak, &request), Forbidden),
        ("too large", large, TooLarge),
        ("not JSON", not_json, Invalid),
    ] {
        assert_eq!(laptop.send(call).await.error(), code, "{what}");
    }
    // One that doesn't say how large it is.
    let (_, header) = good.headers.last().unwrap();
    let extra = format!("Authorization: {header}\r\nTransfer-Encoding: chunked\r\n");
    let mut chunked = head("/v1/tasks", &extra);
    chunked.extend(format!("{:x}\r\n", MAX_SUBMISSION + 1).bytes());
    chunked.extend(vec![b' '; MAX_SUBMISSION + 1]);
    let reply = raw(laptop.port, &chunked).await;
    assert!(reply.starts_with("HTTP/1.1 413"), "{reply}");
    assert_eq!(laptop.history(), before);

    // The longest text there may be fits, and the copy of a request doesn't.
    let longest = submission(&"x".repeat(crate::remote::MAX_TEXT), None);
    let longest = laptop.submitting(&phone, &longest);
    laptop.send(longest.clone()).await.read::<RemoteTask>();
    assert_eq!(laptop.send(longest).await.error(), Replayed);
}
/// Anyone in the tailnet may learn a phone's ID, but not sign for it.
#[tokio::test]
async fn messages_that_never_finish_do_not_keep_the_phones_out() {
    let limits = Limits {
        submission_time: Duration::from_secs(60),
        submission_grace: Duration::ZERO,
        ..Limits::default()
    };
    let laptop = Laptop::with(limits).await;
    let phone = laptop.phone();
    let server = laptop.server();
    let receiving = || {
        let strangers = server.strangers.lock().unwrap();
        let mut places = strangers.iter().filter(|s| s.kind == Kind::Submission);
        (places.by_ref().count(), strangers.len())
    };
    let begin = |phone: &Phone| {
        let call = laptop.submitting(phone, &submission("Hello", None));
        let (_, header) = call.headers.last().unwrap();
        let extra = format!("Authorization: {header}\r\nContent-Length: 500\r\n");
        head("/v1/tasks", &extra)
    };
    let mut held = Vec::new();
    for n in 1..=5 {
        let begun = begin(&phone);
        let mut stream = TcpStream::connect(("127.0.0.1", laptop.port))
            .await
            .unwrap();
        stream.write_all(&begun).await.unwrap();
        held.push(stream);
        let most = n.min(SUBMISSIONS);
        eventually("it waits for the rest", || receiving().0 == most).await;
    }
    // The first gave up its place for a later one.
    let mut end = Vec::new();
    let read = held[0].read_to_end(&mut end);
    let read = tokio::time::timeout(Duration::from_secs(20), read).await;
    let _ = read.expect("the connection stayed open");
    let end = String::from_utf8_lossy(&end);
    assert!(end.is_empty() || end.starts_with("HTTP/1.1 429"), "{end}");
    // An ID that no phone has is refused without waiting for the rest.
    let reply = raw(laptop.port, &begin(&Phone::new())).await;
    assert!(reply.starts_with("HTTP/1.1 401"), "{reply}");

    laptop.hello().await.read::<Hello>();
    let list = laptop.ask(&phone, "GET", "/v1/tasks").await;
    list.read::<RemoteTasks>();
    let request = submission("Hello", None);
    let started: RemoteTask = laptop.submits(&phone, &request).await.read();
    assert_eq!(laptop.tasks()[0].id, started.summary.id);
}
/// Requests that announce a body and never send it.
struct Stalled {
    port: u16,
    held: Vec<TcpStream>,
}
impl Stalled {
    async fn add(&mut self, head: Vec<u8>) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        stream.write_all(&head).await.unwrap();
        self.held.push(stream);
    }
}
fn unfinished(laptop: &Laptop, phone: &Phone) -> Vec<u8> {
    let call = laptop.submitting(phone, &submission("Hello", None));
    let (_, header) = call.headers.last().unwrap();
    let extra = format!("Authorization: {header}\r\nContent-Length: 500\r\n");
    head("/v1/tasks", &extra)
}
/// A removed phone keeps its Tailscale login, which good phones may share.
#[tokio::test]
async fn a_login_that_only_stalls_leaves_room_for_its_good_phones() {
    let limits = Limits {
        submission_time: Duration::from_secs(60),
        submission_grace: Duration::from_secs(60),
        body_time: Duration::from_secs(60),
        ..Limits::default()
    };
    let laptop = Laptop::with(limits).await;
    let (phone, other, gone) = (laptop.phone(), laptop.phone(), laptop.phone());
    laptop.store().revoke_device(&gone.id, 5).unwrap();
    // The removed phone's own ID holds nothing, and it isn't told why before
    // it has signed. Neither does the ID of a phone with another login.
    let reply = raw(laptop.port, &unfinished(&laptop, &gone)).await;
    assert!(reply.starts_with("HTTP/1.1 401"), "{reply}");
    let elsewhere = String::from_utf8(unfinished(&laptop, &other)).unwrap();
    let elsewhere = elsewhere.replace(LOGIN_NAME, "sam@example.com");
    let reply = raw(laptop.port, elsewhere.as_bytes()).await;
    assert!(reply.starts_with("HTTP/1.1 401"), "{reply}");

    let server = laptop.server();
    let count = |kind: Kind| {
        let strangers = server.strangers.lock().unwrap();
        strangers.iter().filter(|s| s.kind == kind).count()
    };
    let mut stalled = Stalled {
        port: laptop.port,
        held: Vec::new(),
    };
    for _ in 0..SUBMISSIONS {
        stalled.add(unfinished(&laptop, &other)).await;
    }
    for _ in 0..PAIRED_PER_LOGIN {
        stalled
            .add(head("/v1/hello", "Content-Length: 50\r\n"))
            .await;
    }
    eventually("the login's places are taken", || {
        (count(Kind::Submission), count(Kind::PairedGreeting)) == (SUBMISSIONS, PAIRED_PER_LOGIN)
    })
    .await;
    laptop.hello().await.read::<Hello>();
    let list = laptop.ask(&phone, "GET", "/v1/tasks").await;
    list.read::<RemoteTasks>();
    let request = submission("Hello", None);
    laptop.submits(&phone, &request).await.read::<RemoteTask>();
    // Greetings made room, and no message that had only begun.
    assert_eq!(count(Kind::Submission), SUBMISSIONS);
    let third = laptop.submits(&other, &submission("Hello", None)).await;
    assert_eq!(third.error(), ErrorCode::TooManyRequests);
}
/// It ran, so "not found", which means that it never arrived, would be wrong.
#[tokio::test]
async fn a_message_to_a_conversation_that_was_deleted_since_did_arrive() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let first = laptop.submit("numbers");
    laptop.stop(&first.id).await;
    let seen = format!("/v1/tasks/{}", first.id);
    let shown: RemoteTask = laptop.ask(&phone, "GET", &seen).await.read();
    let request = submission("And letters?", Some(&shown));
    let started: RemoteTask = laptop.submits(&phone, &request).await.read();
    laptop.stop(&started.summary.id).await;
    let conversation = &started.summary.conversation_id;
    laptop.store().delete(conversation).unwrap();
    let arrived = format!("/v1/operations/{}", request.operation_id);
    let arrived = laptop.ask(&phone, "GET", &arrived).await;
    assert_eq!(arrived.error(), ErrorCode::Deleted);
    let again = laptop.submits(&phone, &request).await;
    assert_eq!(again.error(), ErrorCode::Deleted);
    let never = laptop
        .ask(&phone, "GET", &format!("/v1/operations/{}", id()))
        .await;
    assert_eq!(never.error(), ErrorCode::NotFound);
}
/// A phone may send ten messages a second, however long the history is.
#[test]
fn a_message_is_looked_up_without_reading_every_task() {
    let path = std::env::temp_dir().join(format!("desk-plan-{}.sqlite", id()));
    let store = Store::open(&path).unwrap();
    for (query, index) in [
        (
            "json_extract(data,'$.conversationId')=?1",
            "tasks_by_conversation",
        ),
        (
            "json_extract(data,'$.state') IN (?1,'running')",
            "tasks_by_state",
        ),
        ("idempotency_key=?1", "sqlite_autoindex_tasks"),
    ] {
        let sql = format!("EXPLAIN QUERY PLAN SELECT data FROM tasks WHERE {query}");
        let mut plan = store.db.prepare(&sql).unwrap();
        let plan: String = plan.query_row(["x"], |r| r.get(3)).unwrap();
        assert!(plan.starts_with("SEARCH") && plan.contains(index), "{plan}");
    }
    drop(store);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let _ = std::fs::remove_file(path.with_extension("host-lock"));
}

// ------------------------------------------------------- Removal and new keys

impl Phone {
    /// The same phone with a new key.
    fn renewed(&self) -> Self {
        Self {
            id: self.id.clone(),
            ..Self::new()
        }
    }
    /// What proves that this phone has its key.
    fn proof(&self, host: &str) -> KeyChange {
        let key = unhex(&self.public_key()).unwrap();
        let sign = |text: &[u8]| self.keys.sign(&Self::key(), text, Consent::NotNeeded);
        KeyChange::new(host, &self.id, &key, sign).unwrap()
    }
    /// A request for `change`, signed with this phone's key.
    fn changing(&self, laptop: &Laptop, change: &KeyChange) -> Call {
        let body = serde_json::to_vec(change).unwrap();
        self.call_with(laptop, "POST", "/v1/device/keys", body)
    }
}
impl Call {
    fn nonce(&self) -> [u8; 16] {
        let header = self
            .headers
            .iter()
            .find(|(name, _)| name == "authorization");
        Authorization::parse(&header.unwrap().1).unwrap().nonce
    }
}
impl Laptop {
    fn host_key(&self) -> Vec<u8> {
        unhex(&self.store().gateway().unwrap().public_key.unwrap()).unwrap()
    }
    fn key_of(&self, phone: &Phone) -> String {
        let device = self.store().device_record(&phone.id).unwrap();
        device.unwrap().public_key
    }
}
#[tokio::test]
async fn only_this_laptop_can_tell_a_phone_that_it_was_removed() {
    let laptop = Laptop::on().await;
    let (phone, other) = (laptop.phone(), laptop.phone());
    laptop.access.remove_phone(&phone.id).await.unwrap();
    let call = phone.call(&laptop, "GET", "/v1/tasks");
    let reply = laptop.send(call.clone()).await;
    assert_eq!((reply.status, reply.error()), (403, ErrorCode::Revoked));
    let revoked: RemoteRevoked = serde_json::from_str(&reply.body).unwrap();
    let (host, key, nonce) = (laptop.host_id(), laptop.host_key(), call.nonce());
    assert_eq!(revoked.verify(&host, &phone.id, &nonce, &key), Ok(()));

    // It counts for this phone, this request and this laptop alone.
    let stranger = unhex(&other.public_key()).unwrap();
    for (host, device, nonce, key) in [
        ("host-2", &phone.id, nonce, &key),
        (&host, &other.id, nonce, &key),
        (&host, &phone.id, [7; 16], &key),
        (&host, &phone.id, nonce, &stranger),
    ] {
        assert!(revoked.verify(host, device, &nonce, key).is_err());
    }
    // Nobody else learns that the phone was removed.
    let forged = phone.renewed().call(&laptop, "GET", "/v1/tasks");
    let reply = laptop.send(forged).await;
    assert_eq!(reply.error(), ErrorCode::Unauthorized);
    assert!(!reply.body.contains("signature"));
}
#[tokio::test]
async fn a_new_key_replaces_the_old_one_even_if_the_answer_is_lost() {
    let laptop = Laptop::on().await;
    let (old, _other) = (laptop.phone(), laptop.phone());
    let new = old.renewed();
    let task = laptop.submit("numbers").id;
    let mut stream = laptop.watch(&old, &task).await;
    stream.first().await;
    let change = new.proof(&laptop.host_id());

    // The phone never sees this answer.
    laptop.send(old.changing(&laptop, &change)).await;
    assert_eq!(laptop.key_of(&old), new.public_key());
    // What the old key opened ends, and it opens nothing more.
    while stream.next().await.is_some() {}
    for call in [
        old.call(&laptop, "GET", "/v1/tasks"),
        old.changing(&laptop, &change),
    ] {
        assert_eq!(laptop.send(call).await.error(), ErrorCode::Unauthorized);
    }

    // The same key again, for as long as it is current. Each answer belongs to
    // its own request.
    for _ in 0..2 {
        laptop.pass(3 * WINDOW_MS);
        let call = new.changing(&laptop, &change);
        let changed: KeyChanged = laptop.send(call.clone()).await.read();
        assert_eq!(changed.public_key, new.public_key());
        let (host, key) = (laptop.host_id(), laptop.host_key());
        assert_eq!(changed.verify(&host, &new.id, &call.nonce(), &key), Ok(()));
        assert!(changed.verify(&host, &new.id, &[7; 16], &key).is_err());
        let another = KeyChanged {
            public_key: old.public_key(),
            ..changed
        };
        assert!(another.verify(&host, &new.id, &call.nonce(), &key).is_err());
    }
    let reply = laptop.ask(&new, "GET", "/v1/tasks").await;
    assert_eq!(reply.read::<RemoteTasks>().tasks[0].id, task);
    // It is the same phone in the laptop's list.
    assert_eq!(laptop.store().devices().unwrap().len(), 2);
}
#[tokio::test]
async fn a_new_key_needs_the_current_one_and_a_proof() {
    let laptop = Laptop::on().await;
    let (phone, other) = (laptop.phone(), laptop.phone());
    let (second, third) = (phone.renewed(), phone.renewed());
    let host = laptop.host_id();
    let before = phone.public_key();
    let good = second.proof(&host);

    // Whoever has only the new key, or another phone's.
    for signer in [&second, &other.renewed()] {
        let reply = laptop.send(signer.changing(&laptop, &good)).await;
        assert_eq!(reply.error(), ErrorCode::Unauthorized);
    }
    let not_a_key = KeyChange {
        public_key: "04".into(),
        ..good.clone()
    };
    let unproven = KeyChange {
        public_key: third.public_key(),
        ..good.clone()
    };
    for (what, bad) in [
        ("another laptop", second.proof("host-2")),
        ("another phone", other.proof(&host)),
        ("no key", not_a_key),
        ("no proof", unproven),
    ] {
        let reply = laptop.send(phone.changing(&laptop, &bad)).await;
        assert_eq!(reply.error(), ErrorCode::Invalid, "{what}");
    }
    let approves = |d: &mut Device| {
        d.capabilities.push(Capability::Approve);
        d.approval_key = Some(second.public_key());
    };
    laptop.store().change_device(&phone.id, approves).unwrap();
    let reply = laptop.send(phone.changing(&laptop, &good)).await;
    assert_eq!(reply.error(), ErrorCode::Invalid);
    let approves = |d: &mut Device| d.approval_key = None;
    laptop.store().change_device(&phone.id, approves).unwrap();
    let large = vec![b' '; MAX_BODY + 1];
    let large = phone.call_with(&laptop, "POST", "/v1/device/keys", large);
    assert_eq!(laptop.send(large).await.error(), ErrorCode::TooLarge);
    assert_eq!(laptop.key_of(&phone), before);

    // Once a third key is in use, nothing recorded earlier brings back an
    // earlier one: not a copy of a request, and not its body with an old key.
    let recorded = phone.changing(&laptop, &good);
    laptop.send(recorded.clone()).await.read::<KeyChanged>();
    let next = second.changing(&laptop, &third.proof(&host));
    laptop.send(next).await.read::<KeyChanged>();
    for old in [
        recorded,
        phone.changing(&laptop, &good),
        second.changing(&laptop, &good),
        second.changing(&laptop, &phone.proof(&host)),
    ] {
        assert_eq!(laptop.send(old).await.error(), ErrorCode::Unauthorized);
        assert_eq!(laptop.key_of(&phone), third.public_key());
    }

    // A removed phone gets no new key.
    laptop.access.remove_phone(&phone.id).await.unwrap();
    let late = third.changing(&laptop, &phone.renewed().proof(&host));
    assert_eq!(laptop.send(late).await.error(), ErrorCode::Unauthorized);
    assert_eq!(laptop.key_of(&phone), third.public_key());
}
/// The laptop's answer is made before anything changes.
#[tokio::test]
async fn a_laptop_that_can_not_sign_keeps_the_phones_key() {
    let laptop = Laptop::on().await;
    let phone = laptop.phone();
    let change = phone.renewed().proof(&laptop.host_id());
    let id = KeyId::new(KeyRole::Host, HOST_KEY).unwrap();
    laptop.keys.delete(&id).unwrap();
    let reply = laptop.send(phone.changing(&laptop, &change)).await;
    assert_eq!(reply.error(), ErrorCode::Unavailable);
    assert_eq!(laptop.key_of(&phone), phone.public_key());
}
#[tokio::test]
async fn a_reset_gives_the_laptop_a_new_key_and_removes_every_phone() {
    let laptop = Laptop::on().await;
    let (phone, other) = (laptop.phone(), laptop.phone());
    let before = laptop.host_key();
    let names = || {
        let keys = laptop.keys.list(KeyRole::Host).unwrap();
        keys.iter()
            .map(|k| k.name().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(), [HOST_KEY]);

    // One that fails changes nothing and leaves no key behind.
    let read_only = |on| {
        let sql = format!("PRAGMA query_only={on}");
        laptop.store().db.execute_batch(&sql).unwrap();
    };
    read_only("ON");
    assert!(laptop.access.reset().await.is_err());
    read_only("OFF");
    assert_eq!(
        (laptop.host_key(), names()),
        (before.clone(), vec![HOST_KEY.into()])
    );

    laptop.access.reset().await.unwrap();
    assert_eq!(laptop.access.port().await, None);
    assert!(no_phones(&laptop.store()).unwrap());
    assert!(!laptop.store().gateway().unwrap().enabled);
    assert_ne!(laptop.host_key(), before);
    let current = names();
    assert_eq!(current.len(), 1);
    assert_ne!(current, [HOST_KEY]);

    // The new key is used from now on, and lasts.
    laptop.turn_on().await;
    laptop.turn_on().await;
    let (code, _) = code(&laptop).await;
    assert_eq!(unhex(&code.public_key).unwrap(), laptop.host_key());
    assert_eq!(names(), current);
    for phone in [phone, other] {
        let reply = laptop.ask(&phone, "GET", "/v1/tasks").await;
        assert_eq!(reply.error(), ErrorCode::Revoked);
    }
}
/// A reset is the way out when the key is gone. A key it couldn't delete goes
/// at the next start, and never one that may be the right one.
#[tokio::test]
async fn a_reset_works_without_the_old_key_and_the_next_start_tidies_up() {
    let laptop = Laptop::on().await;
    laptop.phone();
    let key = |name| KeyId::new(KeyRole::Host, name).unwrap();
    laptop.keys.create(&key("left")).unwrap();
    laptop.keys.delete(&key(HOST_KEY)).unwrap();
    // With the recorded key missing, no other one is touched.
    assert!(laptop.access.resume().await.is_err());
    assert!(laptop.keys.public_key(&key("left")).is_ok());

    laptop.access.reset().await.unwrap();
    assert!(laptop.access.problem.lock().unwrap().is_none());
    laptop.keys.create(&key("left-2")).unwrap();
    laptop.turn_on().await;
    let keys = laptop.keys.list(KeyRole::Host).unwrap();
    let name = laptop.store().gateway().unwrap().key_name.unwrap();
    assert_eq!(keys, [key(&name)]);
}

#[path = "approving_tests.rs"]
mod approving;
#[path = "folders_tests.rs"]
mod folders;
