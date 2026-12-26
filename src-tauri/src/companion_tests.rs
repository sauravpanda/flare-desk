use super::*;
use crate::{
    contract::*,
    gateway::{Answer, PhoneAccess},
    keys::InMemory,
    remote::{
        ApprovalKey, ApprovalKeyState, ApprovalKeyStatus, RemoteApprovalState, RemoteApprove,
        RemoteDeny,
    },
    runtime::{FakeRuntime, Runtime, RuntimeFuture},
    store::defaults,
};
use std::{collections::VecDeque, path::PathBuf, sync::atomic::AtomicBool};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tokio_rustls::{rustls, server::TlsStream, TlsAcceptor};

const NAME: &str = "studio.example-name.ts.net";
const PHONE: &str = "Alex's iPhone";
const TASK: &str = "task-1";

// ------------------------------------------------------------------- HTTPS

struct Certificate {
    der: rustls::pki_types::CertificateDer<'static>,
    acceptor: TlsAcceptor,
}
impl Certificate {
    fn new(name: &str, expired: bool) -> Self {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(vec![name.to_string()]).unwrap();
        if expired {
            params.not_before = rcgen::date_time_ymd(2020, 1, 1);
            params.not_after = rcgen::date_time_ymd(2021, 1, 1);
        }
        let der = params.self_signed(&key).unwrap().der().clone();
        let key = rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der()).unwrap();
        #[allow(deprecated)] // The replacement asks for a cipher library we don't have.
        let config = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![der.clone()], key)
            .unwrap();
        Self {
            der,
            acceptor: TlsAcceptor::from(Arc::new(config)),
        }
    }
}
/// Reads up to the end of the headers, and returns what came after them too.
async fn head(stream: &mut TlsStream<TcpStream>) -> Option<(String, Vec<u8>)> {
    let mut read = Vec::new();
    loop {
        if let Some(end) = read.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = read.split_off(end + 4);
            return Some((String::from_utf8(read).unwrap(), rest));
        }
        if stream.read_buf(&mut read).await.ok()? == 0 {
            return None;
        }
    }
}

fn address_at(port: u16) -> String {
    format!("https://{NAME}:{port}")
}

// ----------------------------------------------------------- A laptop to order

#[derive(Clone)]
enum Reply {
    Json(u16, String),
    /// A greeting for the phone's own nonce that is wrong in one way.
    Hello(Wrong),
    /// A reply to the pairing proof that is wrong in one way.
    Answer(WrongAnswer),
    /// Says that the phone was removed, signed in this way.
    Revoked(WrongAnswer),
    /// Says that no approval key counts, signed for another request.
    ForgedKeyStatus,
    /// Changes the phone's key, but the answer is signed in this way.
    Changed(WrongAnswer),
    /// Sent as it is, and then the connection closes.
    Raw(Vec<u8>),
    /// Reads the request and closes without a word.
    Cut,
    /// Does what was asked, but the reply is lost.
    DoneThenCut,
    /// Says nothing and keeps the connection.
    Silence,
    /// Events, and whether the stream ends properly or stays open.
    Stream(Vec<String>, End),
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Wrong {
    Nothing,
    Nonce,
    Address,
    Host,
    Key,
    /// Changed after it was signed.
    Time,
    /// The protocol versions, properly signed.
    Protocol(u32, u32),
}
#[derive(Clone, Copy, Debug)]
enum WrongAnswer {
    Right,
    Key,
    /// Properly signed, but it names another key.
    Other,
    /// Changed after it was signed.
    Nonce,
    /// The signature is empty, or not there at all.
    Empty,
    Missing,
}
#[derive(Clone, Copy, PartialEq)]
enum End {
    Close,
    /// Without the end that HTTP promises.
    Cut,
    Open,
    /// Stays open, with heartbeats.
    Beat,
}
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    target: String,
    body: Vec<u8>,
}
impl Seen {
    fn line(&self) -> String {
        format!("{} {}", self.method, self.target)
    }
}
/// Follows docs/device-pairing.md, unless the test orders something else.
struct Laptop {
    /// As in its pairing code. The port is the real one: only the name lookup
    /// is replaced for the phone.
    address: String,
    certificate: Certificate,
    keys: InMemory,
    host_id: String,
    state: Mutex<State>,
    /// Added to the time in its greeting.
    clock: Arc<AtomicU64>,
}
#[derive(Default)]
struct State {
    seen: Vec<Seen>,
    /// Replies for the next requests of this kind, before the usual ones.
    ordered: Vec<(String, VecDeque<Reply>)>,
    /// The phones it knows, by ID.
    phones: std::collections::HashMap<String, String>,
    pairing: Option<PairingState>,
    code: Option<PairingCode>,
    claim: Option<PairingRequest>,
    digits: Option<String>,
    tasks: Vec<RemoteTask>,
    /// The tasks that messages from phones started, by operation.
    operations: std::collections::HashMap<String, String>,
    problem: Option<ErrorCode>,
    /// The approval key a phone offered, what became of it, and the key that
    /// counts.
    offered: Option<(String, ApprovalKeyState)>,
    approval_key: Option<String>,
    /// Called with each request, before it is answered.
    peek: Option<Box<dyn FnMut(&Seen) + Send>>,
}
impl Laptop {
    async fn new() -> Arc<Self> {
        Self::with(Certificate::new(NAME, false)).await
    }
    async fn with(certificate: Certificate) -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let laptop = Arc::new(Self {
            address: address_at(listener.local_addr().unwrap().port()),
            certificate,
            keys: InMemory::default(),
            host_id: id(),
            state: Mutex::default(),
            clock: Arc::default(),
        });
        laptop.keys.create(&Self::key()).unwrap();
        laptop.lock().tasks = vec![task(TASK, RemoteState::Running, "Hel")];
        let server = Arc::downgrade(&laptop);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let Some(laptop) = server.upgrade() else {
                    return;
                };
                tokio::spawn(async move {
                    let acceptor = laptop.certificate.acceptor.clone();
                    if let Ok(stream) = acceptor.accept(stream).await {
                        laptop.serve(stream).await;
                    }
                });
            }
        });
        laptop
    }
    fn key() -> KeyId {
        KeyId::new(KeyRole::Host, "main").unwrap()
    }
    fn public_key(&self) -> String {
        hex(&self.keys.public_key(&Self::key()).unwrap())
    }
    fn sign(&self, text: &[u8]) -> Result<Vec<u8>, KeyError> {
        self.keys.sign(&Self::key(), text, Consent::NotNeeded)
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }
    fn code(&self) -> PairingCode {
        let code = PairingCode {
            version: 1,
            address: self.address.clone(),
            host_id: self.host_id.clone(),
            public_key: self.public_key(),
            id: id(),
            secret: "5a".repeat(32),
        };
        let mut state = self.lock();
        state.code = Some(code.clone());
        state.pairing = Some(PairingState::Waiting);
        code
    }
    /// The next replies to requests that start with this.
    fn order(&self, line: &str, replies: impl IntoIterator<Item = Reply>) {
        let replies = replies.into_iter().collect();
        self.lock().ordered.push((line.into(), replies));
    }
    fn seen(&self, line: &str) -> usize {
        let state = self.lock();
        state.seen.iter().filter(|s| s.line() == line).count()
    }
    fn lines(&self) -> Vec<String> {
        self.lock().seen.iter().map(Seen::line).collect()
    }
    fn hello(&self, body: &[u8], wrong: Wrong) -> Hello {
        let request: HelloRequest = serde_json::from_slice(body).unwrap();
        let time = now().wrapping_add(self.clock.load(Ordering::SeqCst));
        let (min, max) = match wrong {
            Wrong::Protocol(min, max) => (min, max),
            _ => (1, 1),
        };
        let host_id = match wrong {
            Wrong::Host => id(),
            _ => self.host_id.clone(),
        };
        let nonce = match wrong {
            Wrong::Nonce => "ab".repeat(16),
            _ => request.nonce,
        };
        let address = match wrong {
            Wrong::Address => address_at(1),
            _ => self.address.clone(),
        };
        // Written out as in the document, rather than with the shared code.
        let text = format!(
            "flare-desk-hello-v1\n{nonce}\n{address}\n{host_id}\n{time}\n0.1.0\n{min}\n{max}"
        );
        let signature = if wrong == Wrong::Key {
            let other = InMemory::default();
            other.create(&Self::key()).unwrap();
            other.sign(&Self::key(), text.as_bytes(), Consent::NotNeeded)
        } else {
            self.sign(text.as_bytes())
        };
        Hello {
            host_id,
            time: time + u64::from(wrong == Wrong::Time),
            app_version: "0.1.0".into(),
            protocol: crate::remote::ProtocolRange { min, max },
            signature: hex(&signature.unwrap()),
        }
    }
    async fn serve(&self, mut stream: TlsStream<TcpStream>) {
        let Some((head, mut body)) = head(&mut stream).await else {
            return;
        };
        let mut lines = head.lines();
        let mut first = lines.next().unwrap().split(' ');
        let (method, target) = (first.next().unwrap(), first.next().unwrap());
        let headers: Vec<_> = lines.filter_map(|line| line.split_once(": ")).collect();
        let header = |name: &str| {
            let mut found = headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name));
            let value = found.next().map(|(_, value)| value.to_string());
            assert!(found.next().is_none(), "{name} twice");
            value
        };
        assert_eq!(
            header("host").as_deref(),
            self.address.strip_prefix("https://")
        );
        assert_eq!(header("origin"), None);
        assert_eq!(header("transfer-encoding"), None);
        let takes_body = ["pairings", "approvals", "approval-key"]
            .iter()
            .any(|part| target.contains(part))
            || ["/v1/tasks", "/v1/device/keys"].contains(&target);
        if target != "/v1/hello" && !(method == "POST" && takes_body) {
            // The gateway refuses any other request that has a body.
            assert_eq!(header("content-length"), None);
            assert_eq!(header("content-type"), None);
        }
        let length = header("content-length").map_or(0, |n| n.parse().unwrap());
        while body.len() < length {
            if stream.read_buf(&mut body).await.unwrap_or(0) == 0 {
                return;
            }
        }
        let seen = Seen {
            method: method.into(),
            target: target.into(),
            body,
        };
        let usual = {
            let mut state = self.lock();
            state.seen.push(seen.clone());
            if let Some(peek) = &mut state.peek {
                peek(&seen);
            }
            let line = seen.line();
            let ordered = state.ordered.iter_mut();
            let mut ordered = ordered.filter(|(start, _)| line.starts_with(start.as_str()));
            ordered.find_map(|(_, replies)| replies.pop_front())
        };
        let reply = match usual {
            Some(Reply::DoneThenCut) => {
                self.usual(&seen, header("authorization"));
                Reply::Cut
            }
            Some(Reply::Hello(wrong)) => ok(&self.hello(&seen.body, wrong)),
            Some(Reply::Answer(wrong)) => self.answered(&seen, wrong),
            Some(Reply::Revoked(wrong)) => self.revoked(&header("authorization").unwrap(), wrong),
            Some(Reply::ForgedKeyStatus) => {
                let to = Authorization::parse(&header("authorization").unwrap()).unwrap();
                self.key_status(&State::default(), &to, WrongAnswer::Nonce)
            }
            Some(Reply::Changed(wrong)) => {
                self.usual(&seen, header("authorization"));
                self.changed(&seen, &header("authorization").unwrap(), wrong)
            }
            Some(reply) => reply,
            None => self.usual(&seen, header("authorization")),
        };
        send(&mut stream, reply).await;
    }
    fn usual(&self, seen: &Seen, authorization: Option<String>) -> Reply {
        let (method, target) = (seen.method.as_str(), seen.target.as_str());
        if (method, target) == ("POST", "/v1/hello") {
            return ok(&self.hello(&seen.body, Wrong::Nothing));
        }
        let parts: Vec<_> = target.strip_prefix("/v1/").unwrap().split('/').collect();
        if let ("POST", ["pairings", pairing]) = (method, &parts[..]) {
            return self.claimed(pairing, &seen.body);
        }
        let authorization = Authorization::parse(&authorization.unwrap()).unwrap();
        let mut state = self.lock();
        let claimed = state.claim.as_ref();
        let claimed =
            claimed.filter(|c| c.device == authorization.device && parts[0] == "pairings");
        let key = claimed.map(|c| &c.public_key);
        let Some(key) = key.or(state.phones.get(&authorization.device)) else {
            return refuse(401, ErrorCode::Unauthorized);
        };
        let request = Request {
            host: &self.host_id,
            method,
            target,
            body: &seen.body,
        };
        // Signed with another key than the phone's, as after a change of it.
        if authorization
            .verify(&request, &unhex(key).unwrap())
            .is_err()
        {
            return refuse(401, ErrorCode::Unauthorized);
        }
        let time = now().wrapping_add(self.clock.load(Ordering::SeqCst));
        if authorization.ts.abs_diff(time) > 60_000 {
            return refuse(401, ErrorCode::ClockSkew);
        }
        match state.problem {
            // As the gateway does, without reading what a removed phone sends.
            Some(ErrorCode::Revoked) if !seen.body.is_empty() => {
                return refuse(401, ErrorCode::Unauthorized);
            }
            Some(ErrorCode::Revoked) => {
                return self.revoked(&authorization.header(), WrongAnswer::Right);
            }
            Some(problem) => return refuse(403, problem),
            None => {}
        }
        match (method, &parts[..]) {
            ("GET", ["pairings", _]) => {
                let pairing = state.pairing.unwrap();
                if pairing == PairingState::Allowed {
                    let claim = state.claim.clone().unwrap();
                    state.phones.insert(claim.device, claim.public_key);
                }
                ok(&PairingStatus { state: pairing })
            }
            ("POST", ["tasks"]) => {
                let message: RemoteSubmit = serde_json::from_slice(&seen.body).unwrap();
                message.validate().unwrap();
                let known = state.operations.get(&message.operation_id).cloned();
                let id = known.unwrap_or_else(|| format!("for-{}", message.operation_id));
                if !state.tasks.iter().any(|t| t.summary.id == id) {
                    let mut new = task(&id, RemoteState::Running, "");
                    new.messages[0].text = message.text;
                    state.tasks.insert(0, new);
                }
                state.operations.insert(message.operation_id, id.clone());
                ok(state.tasks.iter().find(|t| t.summary.id == id).unwrap())
            }
            ("GET", ["operations", operation]) => match state.operations.get(*operation) {
                None => refuse(404, ErrorCode::NotFound),
                Some(id) => match state.tasks.iter().find(|t| t.summary.id == *id) {
                    None => refuse(410, ErrorCode::Deleted),
                    Some(task) => ok(task),
                },
            },
            ("GET", [list]) if list.starts_with("tasks") => {
                let before = list.strip_prefix("tasks?before=");
                let from = before.map_or(0, |id| {
                    let at = state.tasks.iter().position(|t| t.summary.id == id);
                    at.unwrap() + 1
                });
                let page = state.tasks[from..].iter().take(2);
                ok(&RemoteTasks {
                    tasks: page.map(|t| t.summary.clone()).collect(),
                    more: state.tasks.len() > from + 2,
                    busy: true,
                })
            }
            ("POST", ["device", "keys"]) => {
                let change: KeyChange = serde_json::from_slice(&seen.body).unwrap();
                change.verify(&self.host_id, &authorization.device).unwrap();
                state
                    .phones
                    .insert(authorization.device.clone(), change.public_key);
                self.changed(seen, &authorization.header(), WrongAnswer::Right)
            }
            (_, ["device", "approval-key"]) => {
                if method == "POST" {
                    let offer: ApprovalKey = serde_json::from_slice(&seen.body).unwrap();
                    offer.verify(&self.host_id, &authorization.device).unwrap();
                    state.offered = Some((offer.public_key, ApprovalKeyState::Waiting));
                }
                self.key_status(&state, &authorization, WrongAnswer::Right)
            }
            ("POST", ["approvals", approval, word]) => {
                let key = state.approval_key.clone();
                let held = |t: &&mut RemoteTask| t.approvals.iter().any(|a| a.id == *approval);
                let task = state.tasks.iter_mut().find(held).unwrap();
                let folder = task.summary.folder.clone().unwrap();
                let held = task.approvals.iter_mut().find(|a| a.id == *approval);
                let held = held.unwrap();
                held.state = if *word == "approve" {
                    let approve: RemoteApprove = serde_json::from_slice(&seen.body).unwrap();
                    let key = unhex(&key.unwrap()).unwrap();
                    approve
                        .verify(&self.host_id, &authorization.device, &folder, held, &key)
                        .unwrap();
                    assert!(approve.time.abs_diff(time) < 60_000);
                    RemoteApprovalState::Approved
                } else {
                    let deny: RemoteDeny = serde_json::from_slice(&seen.body).unwrap();
                    assert_eq!(deny.binding, held.binding);
                    RemoteApprovalState::Denied
                };
                task.summary.state = RemoteState::Running;
                ok(task)
            }
            ("DELETE", ["device"]) => {
                state.phones.remove(&authorization.device);
                Reply::Json(200, "{}".into())
            }
            (_, ["tasks", id, rest @ ..]) => {
                let task = state.tasks.iter_mut().find(|t| t.summary.id == *id);
                let Some(task) = task else {
                    return refuse(404, ErrorCode::NotFound);
                };
                match (method, rest) {
                    ("GET", []) => ok(task),
                    ("GET", ["stream"]) => Reply::Stream(vec![whole(task)], End::Beat),
                    ("POST", ["cancel"]) => {
                        task.summary.state = RemoteState::Cancelled;
                        task.summary.sequence += 1;
                        ok(task)
                    }
                    _ => panic!("{target}"),
                }
            }
            _ => panic!("{method} {target}"),
        }
    }
    fn key_status(&self, state: &State, to: &Authorization, wrong: WrongAnswer) -> Reply {
        let (key, said) = match &state.offered {
            Some((key, said)) => (Some(key.clone()), *said),
            None if state.approval_key.is_some() => {
                (state.approval_key.clone(), ApprovalKeyState::Allowed)
            }
            None => (None, ApprovalKeyState::None),
        };
        let status = ApprovalKeyStatus {
            state: said,
            public_key: key,
            challenge: (said == ApprovalKeyState::Waiting).then(|| "5a".repeat(16)),
            allowed_key: state.approval_key.clone(),
            signature: String::new(),
        };
        let nonce = match wrong {
            WrongAnswer::Nonce => [7; 16],
            _ => to.nonce,
        };
        let signed = status.signed(&self.host_id, &to.device, &nonce, |t| self.sign(t));
        ok(&signed.unwrap())
    }
    /// The signature for an answer to this request, wrong if the test wants so.
    fn signed(
        &self,
        authorization: &str,
        wrong: WrongAnswer,
        text: impl Fn(&str) -> String,
    ) -> String {
        let authorization = Authorization::parse(authorization).unwrap();
        let nonce = match wrong {
            WrongAnswer::Nonce => "ab".repeat(16),
            _ => hex(&authorization.nonce),
        };
        let nonce = format!("{}\n{}\n{nonce}", self.host_id, authorization.device);
        let other = InMemory::default();
        other.create(&Self::key()).unwrap();
        let keys = match wrong {
            WrongAnswer::Key => &other,
            _ => &self.keys,
        };
        let signature = keys.sign(&Self::key(), text(&nonce).as_bytes(), Consent::NotNeeded);
        match wrong {
            WrongAnswer::Empty => String::new(),
            _ => hex(&signature.unwrap()),
        }
    }
    /// Written out as in the document, like the greeting.
    fn revoked(&self, authorization: &str, wrong: WrongAnswer) -> Reply {
        if matches!(wrong, WrongAnswer::Missing) {
            return refuse(403, ErrorCode::Revoked);
        }
        let text = |fields: &str| format!("flare-desk-revoked-v1\n{fields}");
        let signature = self.signed(authorization, wrong, text);
        let answer = serde_json::json!({
            "code": "revoked", "message": "PRIVATE words", "signature": signature,
        });
        Reply::Json(403, answer.to_string())
    }
    fn changed(&self, seen: &Seen, authorization: &str, wrong: WrongAnswer) -> Reply {
        let change: KeyChange = serde_json::from_slice(&seen.body).unwrap();
        let key = match wrong {
            WrongAnswer::Other => self.public_key(),
            _ => change.public_key,
        };
        let text = |fields: &str| format!("flare-desk-key-changed-v1\n{fields}\n{key}");
        let signature = self.signed(authorization, wrong, text);
        let mut answer = serde_json::json!({ "publicKey": key, "signature": signature });
        if matches!(wrong, WrongAnswer::Missing) {
            answer.as_object_mut().unwrap().remove("signature");
        }
        ok(&answer)
    }
    fn answered(&self, seen: &Seen, wrong: WrongAnswer) -> Reply {
        let request: PairingRequest = serde_json::from_slice(&seen.body).unwrap();
        let pairing = seen.target.rsplit('/').next().unwrap();
        let other = InMemory::default();
        other.create(&Self::key()).unwrap();
        let keys = match wrong {
            WrongAnswer::Key => &other,
            _ => &self.keys,
        };
        let sign = |t: &[u8]| keys.sign(&Self::key(), t, Consent::NotNeeded);
        let answer = PairingAnswer::sign(&request, &self.host_id, pairing, [7; 16], sign);
        let mut answer = serde_json::to_value(answer.unwrap()).unwrap();
        match wrong {
            WrongAnswer::Key | WrongAnswer::Right | WrongAnswer::Other => {}
            WrongAnswer::Nonce => answer["nonce"] = "08".repeat(16).into(),
            WrongAnswer::Empty => answer["signature"] = "".into(),
            WrongAnswer::Missing => {
                answer.as_object_mut().unwrap().remove("signature");
            }
        }
        ok(&answer)
    }
    fn claimed(&self, pairing: &str, body: &[u8]) -> Reply {
        let request: PairingRequest = serde_json::from_slice(body).unwrap();
        let mut state = self.lock();
        let code = state.code.clone().unwrap();
        assert_eq!(code.id, pairing);
        let secret = unhex(&code.secret).unwrap();
        request.verify(&secret, &self.host_id, pairing).unwrap();
        // The same nonce every time, like the same answer every time.
        let answer =
            PairingAnswer::sign(&request, &self.host_id, pairing, [7; 16], |t| self.sign(t))
                .unwrap();
        let digits = answer.digits(&request, &self.host_id, pairing, &self.public_key());
        state.digits = Some(digits.unwrap());
        state.claim = Some(request);
        ok(&answer)
    }
}
async fn send(stream: &mut TlsStream<TcpStream>, reply: Reply) {
    let _ = match reply {
        Reply::Json(status, body) => {
            let length = body.len();
            let head = format!("HTTP/1.1 {status} X\r\ncontent-length: {length}\r\n\r\n");
            stream.write_all((head + &body).as_bytes()).await
        }
        Reply::Raw(bytes) => stream.write_all(&bytes).await,
        Reply::Cut
        | Reply::DoneThenCut
        | Reply::Hello(_)
        | Reply::Answer(_)
        | Reply::Revoked(_)
        | Reply::ForgedKeyStatus
        | Reply::Changed(_) => Ok(()),
        Reply::Silence => {
            tokio::time::sleep(Duration::from_secs(600)).await;
            Ok(())
        }
        Reply::Stream(events, end) => {
            let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
            let _ = stream.write_all(head.as_bytes()).await;
            for event in events {
                let event = format!("data: {event}\n\n");
                let _ = stream.write_all(chunk(&event).as_bytes()).await;
                let _ = stream.flush().await;
            }
            while end == End::Beat || end == End::Open {
                if end == End::Beat && stream.write_all(chunk(":\n\n").as_bytes()).await.is_err() {
                    return;
                }
                let _ = stream.flush().await;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            if end == End::Close {
                stream.write_all(b"0\r\n\r\n").await
            } else {
                Ok(())
            }
        }
    };
    let _ = stream.shutdown().await;
}
fn chunk(text: &str) -> String {
    format!("{:x}\r\n{text}\r\n", text.len())
}
fn ok(value: &impl Serialize) -> Reply {
    Reply::Json(200, serde_json::to_string(value).unwrap())
}
fn refuse(status: u16, code: ErrorCode) -> Reply {
    let message = "PRIVATE words".into();
    Reply::Json(
        status,
        serde_json::to_string(&RemoteError { code, message }).unwrap(),
    )
}
fn whole(task: &RemoteTask) -> String {
    serde_json::to_string(&RemoteUpdate::Task(task.clone())).unwrap()
}
fn text(offset: usize, text: &str) -> String {
    let update = RemoteUpdate::Text {
        sequence: 9,
        message: "reply".into(),
        offset,
        text: text.into(),
    };
    serde_json::to_string(&update).unwrap()
}
fn task(id: &str, state: RemoteState, reply: &str) -> RemoteTask {
    let message = |id: &str, role, text: &str| serde_json::json!({ "id": id, "role": role, "text": text, "interrupted": false });
    let task = serde_json::json!({
        "id": id, "conversationId": "c", "title": "Title", "state": state, "sequence": 3,
        "error": null, "cancellation": "none", "needsReview": false, "model": "m",
        "folder": null, "requestedBy": null, "approvals": [],
        "messages": [message("ask", "user", "Hi"), message("reply", "assistant", reply)],
    });
    serde_json::from_value(task).unwrap()
}

// -------------------------------------------------------------------- A phone

struct Files(PathBuf);
impl Files {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("desk-companion-{}.sqlite", id())))
    }
}
impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.with_extension("host-lock"));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
        }
    }
}
/// Remembers which keys were ever made.
#[derive(Default)]
struct Keys {
    keys: InMemory,
    made: Mutex<Vec<KeyId>>,
}
impl KeyStore for Keys {
    fn protection(&self) -> crate::keys::Protection {
        self.keys.protection()
    }
    fn create(&self, id: &KeyId) -> Result<crate::keys::PublicKey, KeyError> {
        self.made.lock().unwrap().push(id.clone());
        self.keys.create(id)
    }
    fn public_key(&self, id: &KeyId) -> Result<crate::keys::PublicKey, KeyError> {
        self.keys.public_key(id)
    }
    fn sign(&self, id: &KeyId, text: &[u8], consent: Consent) -> Result<Vec<u8>, KeyError> {
        self.keys.sign(id, text, consent)
    }
    fn delete(&self, id: &KeyId) -> Result<(), KeyError> {
        self.keys.delete(id)
    }
    fn list(&self, role: KeyRole) -> Result<Vec<KeyId>, KeyError> {
        self.keys.list(role)
    }
}
struct Phone {
    host: Arc<Host>,
    keys: Arc<Keys>,
    options: Options,
    // Last, so that the database is closed before its files go.
    _files: Files,
}
fn quick() -> Limits {
    Limits {
        first_pause: Duration::from_millis(20),
        last_pause: Duration::from_millis(80),
        ask_every: Duration::from_millis(20),
        ..Limits::default()
    }
}
impl Phone {
    fn new(laptop: &Laptop) -> Self {
        Self::with(&laptop.certificate)
    }
    fn with(certificate: &Certificate) -> Self {
        let files = Files::new();
        let fake = FakeRuntime {
            events: vec![],
            delay_ms: 0,
            confirmed_cancel: true,
            error: None,
        };
        let host = Host::new(Store::open(&files.0).unwrap(), Arc::new(fake)).unwrap();
        let authority = reqwest::Certificate::from_der(&certificate.der).unwrap();
        Self {
            host,
            keys: Arc::default(),
            options: Options {
                limits: quick(),
                stand_in: Some(authority),
                loopback: None,
            },
            _files: files,
        }
    }
    /// Paired without the ceremony.
    fn paired(laptop: &Laptop) -> Self {
        let phone = Self::new(laptop);
        let record = Laptop_ {
            id: laptop.host_id.clone(),
            public_key: laptop.public_key(),
            name: "studio".into(),
            address: laptop.address.clone(),
            device_id: "phone-1".into(),
            key_name: "key-1".into(),
            next_key_name: None,
            approval_key_names: Vec::new(),
            approval_key_offer: None,
            unanswered: None,
        };
        let key = phone
            .keys
            .create(&key_named(&record.key_name).unwrap())
            .unwrap();
        laptop.lock().phones.insert("phone-1".into(), hex(&key));
        phone
            .host
            .store
            .lock()
            .unwrap()
            .save_laptop(&record)
            .unwrap();
        phone
    }
    async fn begin(&self, code: &PairingCode) -> Result<Pairing, Problem> {
        let code = serde_json::to_string(code).unwrap();
        self.begin_with(&code, PHONE).await
    }
    async fn begin_with(&self, code: &str, name: &str) -> Result<Pairing, Problem> {
        let (host, keys) = (self.host.clone(), self.keys.clone());
        Pairing::begin(host, keys, self.options.clone(), code, name).await
    }
    async fn open(&self, laptop: &str) -> Companion {
        let (host, keys) = (self.host.clone(), self.keys.clone());
        let opened = Companion::open(host, keys, self.options.clone(), laptop).await;
        opened.unwrap_or_else(|problem| panic!("{problem:?}"))
    }
    fn records(&self) -> Vec<Laptop_> {
        self.host.store.lock().unwrap().laptops().unwrap()
    }
    fn unanswered(&self) -> Option<Operation> {
        self.records().first()?.unanswered.clone()
    }
    /// How many keys were made, and how many of them are left.
    fn keys(&self) -> (usize, usize) {
        let made = self.keys.made.lock().unwrap();
        let left = made.iter().filter(|id| self.keys.public_key(id).is_ok());
        (made.len(), left.count())
    }
    fn has_key(&self, name: &str) -> bool {
        let id = KeyId::new(KeyRole::Device, name).unwrap();
        self.keys.public_key(&id).is_ok()
    }
}
use crate::devices::Laptop as Laptop_;

fn allowed(laptop: &str, listed_twice: bool) -> Paired {
    let laptop = laptop.into();
    Paired::Allowed {
        laptop,
        listed_twice,
    }
}
/// Every try to greet the laptop fails.
fn unreachable() -> [Reply; BUSY_TRIES] {
    [(); BUSY_TRIES].map(|()| Reply::Cut)
}
/// Waits for something that no view shows.
async fn eventually(what: &str, test: impl Fn() -> bool) {
    let wait = async {
        while !test() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let found = timeout(Duration::from_secs(30), wait).await;
    found.unwrap_or_else(|_| panic!("never {what}"));
}
fn delivery(companion: &Companion) -> Option<Delivery> {
    let view = companion.view().borrow().clone();
    view.unanswered.map(|u| u.delivery)
}
/// Longer than a request can be held up.
const LATER: u64 = 80_000;
/// Waits until the view is as described.
async fn until(companion: &Companion, what: &str, test: impl Fn(&View) -> bool) -> View {
    let mut view = companion.view();
    let found = timeout(Duration::from_secs(30), view.wait_for(|v| test(v))).await;
    match found {
        Ok(found) => found.unwrap().clone(),
        Err(_) => panic!("never {what}: {:?}", companion.view().borrow()),
    }
}
fn reply(view: &View) -> &str {
    view.task
        .as_ref()
        .map_or("", |t| t.messages[1].text.as_str())
}
const CANCEL: &str = "POST /v1/tasks/task-1/cancel";
const STREAM: &str = "GET /v1/tasks/task-1/stream";

// ------------------------------------------------------------------ Addresses

#[tokio::test]
async fn a_code_is_accepted_only_in_its_one_form() {
    let laptop = Laptop::new().await;
    let phone = Phone::new(&laptop);
    let bad = |change: &dyn Fn(&mut PairingCode)| {
        let mut code = laptop.code();
        change(&mut code);
        serde_json::to_string(&code).unwrap()
    };
    let mut codes = vec![
        String::new(),
        "https://studio.example-name.ts.net:7443".into(),
        " ".repeat(5000) + "x",
        format!("{{\"a\":\"{}\"}}", "x".repeat(MAX_CODE)),
        bad(&|c| c.version = 2),
        bad(&|c| c.host_id = "a/b".into()),
        bad(&|c| c.id = "../hello".into()),
        bad(&|c| c.public_key = "04".into()),
        bad(&|c| c.secret = "5a".into()),
    ];
    for address in [
        "http://studio.example-name.ts.net:7443",
        "http://127.0.0.1:47615",
        "https://127.0.0.1:7443",
        "https://localhost:7443",
        "https://example.com",
        "https://ts.net",
        "https://studio.example-name.ts.net.example.com:7443",
        "https://studio.example-name.ts.net:7443/",
        "https://studio.example-name.ts.net:7443/path",
        "https://studio.example-name.ts.net:443",
        "https://Studio.example-name.ts.net:7443",
        "https://me@studio.example-name.ts.net:7443",
        "https://studio.example-name.ts.net:7443?x=1",
        "https://studio.example-name.ts.net:7443#x",
        "https://example.com#.a.ts.net",
        " https://studio.example-name.ts.net:7443",
    ] {
        codes.push(bad(&|c| c.address = address.into()));
    }
    for code in codes {
        let problem = phone.begin_with(&code, PHONE).await.err();
        assert_eq!(problem, Some(Problem::BadCode), "{code}");
    }
    let code = serde_json::to_string(&laptop.code()).unwrap();
    for name in ["", "two\nlines", "\u{202e}reversed"] {
        let problem = phone.begin_with(&code, name).await.err();
        assert_eq!(problem, Some(Problem::BadName));
    }
    assert!(laptop.lines().is_empty());
    // Pasted text often brings a line break along.
    assert!(phone
        .begin_with(&format!("\n{code}\n"), PHONE)
        .await
        .is_ok());
}
#[tokio::test]
async fn a_bad_certificate_is_never_accepted() {
    let trusted = Certificate::new(NAME, false);
    for (certificate, trust_it) in [
        (Certificate::new(NAME, false), false),
        (Certificate::new("other.example-name.ts.net", false), true),
        (Certificate::new(NAME, true), true),
    ] {
        let laptop = Laptop::with(certificate).await;
        let trust = if trust_it {
            &laptop.certificate
        } else {
            &trusted
        };
        let phone = Phone::with(trust);
        let problem = phone.begin(&laptop.code()).await.err();
        assert_eq!(problem, Some(Problem::Unreachable));
        assert!(laptop.lines().is_empty());
    }
    // The same with the right one, to show what made the difference.
    let laptop = Laptop::with(trusted).await;
    let phone = Phone::new(&laptop);
    assert!(phone.begin(&laptop.code()).await.is_ok());
}
#[tokio::test]
async fn a_redirect_is_not_followed() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let away = |to: &str| {
        let head = format!("HTTP/1.1 307 X\r\nlocation: {to}\r\ncontent-length: 0\r\n\r\n");
        Reply::Raw(head.into_bytes())
    };
    for to in [
        "/v1/other",
        "https://studio.example-name.ts.net:7443/v1/other",
        "http://127.0.0.1/",
    ] {
        laptop.order("POST /v1/hello", [away(to)]);
        assert_eq!(companion.refresh().await, Err(Problem::Unreachable));
        laptop.order("GET /v1/tasks", [away(to)]);
        assert_eq!(companion.refresh().await, Err(Problem::Unanswered));
    }
    let lines = laptop.lines();
    assert!(lines
        .iter()
        .all(|l| l == "POST /v1/hello" || l == "GET /v1/tasks"));
    assert_eq!(lines.len(), 9);
}

// ------------------------------------------------------------------- Greeting

#[tokio::test]
async fn nothing_is_sent_after_a_greeting_that_is_wrong_in_any_way() {
    use Wrong::*;
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let (ours, theirs) = (UpdateNeeded::Ours, UpdateNeeded::Theirs);
    for (wrong, problem, connection) in [
        (Nonce, Problem::NotTheLaptop, Connection::NotTheLaptop),
        (Address, Problem::NotTheLaptop, Connection::NotTheLaptop),
        (Host, Problem::NotTheLaptop, Connection::NotTheLaptop),
        (Key, Problem::NotTheLaptop, Connection::NotTheLaptop),
        (Time, Problem::NotTheLaptop, Connection::NotTheLaptop),
        (
            Protocol(2, 3),
            Problem::UpdateNeeded(ours),
            Connection::UpdatePhone,
        ),
        (
            Protocol(0, 0),
            Problem::UpdateNeeded(theirs),
            Connection::UpdateLaptop,
        ),
    ] {
        laptop.order("POST /v1/hello", [Reply::Hello(wrong)]);
        assert_eq!(companion.refresh().await, Err(problem), "{wrong:?}");
        assert_eq!(companion.view().borrow().connection, connection);
        laptop.order("POST /v1/hello", [Reply::Hello(wrong)]);
        assert_eq!(companion.cancel(TASK).await, Err(problem), "{wrong:?}");
        laptop.order("POST /v1/hello", [Reply::Hello(wrong)]);
        assert_eq!(phone.begin(&laptop.code()).await.err(), Some(problem));
        // Watching stops too, rather than ask again and again.
        laptop.order("POST /v1/hello", [Reply::Hello(wrong)]);
        let sent = laptop.lines().len();
        companion.watch(TASK).unwrap();
        eventually("asked", || laptop.lines().len() > sent).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        companion.unwatch();
    }
    let lines = laptop.lines();
    assert!(lines.iter().all(|line| line == "POST /v1/hello"));
    assert_eq!(lines.len(), 28);
    assert_eq!(phone.unanswered(), None);
    // A newer laptop that still speaks this version is fine.
    laptop.order("POST /v1/hello", [Reply::Hello(Protocol(1, 9))]);
    companion.refresh().await.unwrap();
}
#[tokio::test]
async fn every_request_follows_its_own_greeting() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    companion.refresh().await.unwrap();
    companion.cancel(TASK).await.unwrap();
    companion.watch(TASK).unwrap();
    until(&companion, "shown", |v| v.task.is_some()).await;
    let lines = laptop.lines();
    assert_eq!(lines.len(), 6);
    for (at, line) in lines.iter().enumerate() {
        assert_eq!(line == "POST /v1/hello", at % 2 == 0, "{lines:?}");
    }
}

#[tokio::test]
async fn a_cancel_behind_a_silent_greeting_goes_out_after_its_short_limit() {
    let laptop = Laptop::new().await;
    let mut phone = Phone::paired(&laptop);
    assert_eq!(phone.options.limits.greeting, Duration::from_secs(10));
    phone.options.limits.greeting = Duration::from_millis(500);
    let companion = phone.open(&laptop.host_id).await;
    laptop.order("POST /v1/hello", [Reply::Silence]);
    let started = Instant::now();
    let second = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(laptop.lines().len(), 1, "the first still waits");
    };
    let (first, other, ()) = tokio::join!(companion.refresh(), companion.cancel(TASK), second);
    // The first got no greeting, and the other had its turn after that.
    assert_eq!(first, Err(Problem::Unreachable));
    assert_eq!(other.unwrap().state, RemoteState::Cancelled);
    assert!(started.elapsed() < phone.options.limits.answer / 2);
    let hello = "POST /v1/hello";
    assert_eq!(laptop.lines(), [hello, hello, CANCEL]);
}

const YEARS: u64 = 10 * 365 * 86_400_000;
#[tokio::test]
async fn the_gateways_clock_may_be_years_away() {
    for clock in [YEARS, YEARS.wrapping_neg()] {
        let laptop = Laptop::new().await;
        laptop.clock.store(clock, Ordering::SeqCst);
        let phone = Phone::paired(&laptop);
        let companion = phone.open(&laptop.host_id).await;
        let before = now();
        companion.refresh().await.unwrap();
        // What the phone shows is by its own clock.
        let shown = companion.view().borrow().updated_at.unwrap();
        assert!((before..=now()).contains(&shown));
        companion.watch(TASK).unwrap();
        until(&companion, "shown", |v| v.task.is_some()).await;
        companion.cancel(TASK).await.unwrap();
        let mut pairing = phone.begin(&laptop.code()).await.unwrap();
        laptop.lock().pairing = Some(PairingState::Allowed);
        assert!(matches!(pairing.wait().await, Ok(Paired::Allowed { .. })));
        // No request had to be sent twice.
        assert_eq!(laptop.seen("GET /v1/tasks"), 1);
        assert_eq!(laptop.seen(CANCEL), 1);
    }
}
#[tokio::test]
async fn a_request_that_aged_after_its_greeting_is_repeated_only_if_it_reads() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    // The laptop's clock moves on between greeting and request, as it does
    // when the phone sleeps there.
    let sleep_before = |line: &'static str| {
        let (clock, mut slept) = (laptop.clock.clone(), false);
        laptop.lock().peek = Some(Box::new(move |seen| {
            if seen.line() == line && !std::mem::replace(&mut slept, true) {
                clock.fetch_add(300_000, Ordering::SeqCst);
            }
        }));
    };
    sleep_before("GET /v1/tasks");
    companion.refresh().await.unwrap();
    let hello = "POST /v1/hello";
    let again = [hello, "GET /v1/tasks", hello, "GET /v1/tasks"];
    assert_eq!(laptop.lines(), again);

    sleep_before(STREAM);
    companion.watch(TASK).unwrap();
    until(&companion, "shown", |v| v.task.is_some()).await;
    assert_eq!(laptop.seen(STREAM), 2);
    companion.unwatch();

    sleep_before(CANCEL);
    let refused = Err(Problem::Refused(ErrorCode::ClockSkew));
    assert_eq!(companion.cancel(TASK).await, refused);
    assert_eq!(laptop.seen(CANCEL), 1);
    // The laptop said no, so nothing is left to ask about.
    assert_eq!(phone.unanswered(), None);
    let view = companion.view().borrow().clone();
    assert_eq!(
        (view.unanswered, view.connection),
        (None, Connection::Connected)
    );
    assert_eq!(laptop.lock().tasks[0].summary.state, RemoteState::Running);

    // A laptop that always says so isn't asked for ever.
    let always = [(); 2].map(|()| refuse(401, ErrorCode::ClockSkew));
    laptop.order("GET /v1/tasks", always);
    let before = laptop.seen("GET /v1/tasks");
    assert_eq!(
        companion.refresh().await,
        Err(Problem::Refused(ErrorCode::ClockSkew))
    );
    assert_eq!(laptop.seen("GET /v1/tasks"), before + 2);
}
#[tokio::test]
async fn a_busy_laptop_is_asked_again_before_it_counts_as_unreachable() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let busy = || refuse(429, ErrorCode::TooManyRequests);
    laptop.order("POST /v1/hello", [busy(), busy()]);
    companion.cancel(TASK).await.unwrap();
    assert_eq!(laptop.seen("POST /v1/hello"), 3);
    assert_eq!(laptop.seen(CANCEL), 1);
    // Each time with a nonce of its own.
    let nonces: std::collections::HashSet<_> = {
        let state = laptop.lock();
        let hellos = state.seen.iter().filter(|s| s.target == "/v1/hello");
        hellos.map(|s| s.body.clone()).collect()
    };
    assert_eq!(nonces.len(), 3);
    // Closing without a word says the same, and so does Serve's error for it.
    let before = laptop.seen("POST /v1/hello");
    let gone = Reply::Json(502, String::new());
    laptop.order("POST /v1/hello", [Reply::Cut, gone]);
    companion.refresh().await.unwrap();
    assert_eq!(laptop.seen("POST /v1/hello"), before + 3);
    laptop.order("POST /v1/hello", unreachable());
    assert_eq!(companion.refresh().await, Err(Problem::Unreachable));
    assert_eq!(laptop.seen("POST /v1/hello"), before + 6);
    // But a request that was cut off isn't sent again.
    let before = laptop.seen("GET /v1/tasks");
    laptop.order("GET /v1/tasks", [Reply::Cut]);
    assert_eq!(companion.refresh().await, Err(Problem::Unanswered));
    assert_eq!(laptop.seen("GET /v1/tasks"), before + 1);
    laptop.order("POST /v1/hello", [busy(), busy(), busy()]);
    assert_eq!(companion.refresh().await, Err(Problem::Unreachable));
    // A read is repeated, and a change is not.
    laptop.order("GET /v1/tasks", [busy()]);
    companion.refresh().await.unwrap();
    laptop.order(CANCEL, [busy()]);
    let refused = Err(Problem::Refused(ErrorCode::TooManyRequests));
    assert_eq!(companion.cancel(TASK).await, refused);
    assert_eq!(laptop.seen(CANCEL), 2);
}

#[tokio::test]
async fn waiting_adds_little_time_to_a_signed_request() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    for (waited, added) in [(4, 4000..9000), (40, 10_000..10_001)] {
        let at = Instant::now() - Duration::from_secs(waited);
        let greeting = Greeting { time: 1000, at };
        let call = Call::get("/v1/tasks");
        let header = companion
            .link
            .client
            .sign(greeting, &call, &companion.link.client.key())
            .await
            .unwrap();
        let ts = header.ts;
        assert!(added.contains(&(ts - 1000)), "{ts}");
    }
    let (limits, gateway) = (Limits::default(), Duration::from_secs(60));
    assert!(limits.valid > gateway + MAX_AGE);
}

// -------------------------------------------------------------------- Pairing

#[tokio::test]
async fn pairing_shows_the_laptops_digits_and_records_it() {
    let laptop = Laptop::new().await;
    let phone = Phone::new(&laptop);
    let code = laptop.code();
    // The reply to the proof is lost once. The same proof is sent again.
    laptop.order("POST /v1/pairings", [Reply::DoneThenCut]);
    let mut pairing = phone.begin(&code).await.unwrap();
    assert_eq!(Some(&pairing.digits), laptop.lock().digits.as_ref());
    let line = format!("POST /v1/pairings/{}", code.id);
    let proofs: Vec<_> = {
        let state = laptop.lock();
        let proofs = state.seen.iter().filter(|s| s.line() == line);
        proofs.map(|s| s.body.clone()).collect()
    };
    assert_eq!(proofs.len(), 2);
    assert_eq!(proofs[0], proofs[1]);
    assert!(!String::from_utf8_lossy(&proofs[0]).contains(&code.secret));
    assert!(phone.records().is_empty(), "the laptop hasn't answered");
    laptop.order("GET /v1/pairings", [Reply::Cut]);
    let answer = async {
        while laptop
            .lines()
            .iter()
            .filter(|l| l.starts_with("GET"))
            .count()
            < 3
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        laptop.lock().pairing = Some(PairingState::Allowed);
    };
    let (paired, ()) = tokio::join!(pairing.wait(), answer);
    assert_eq!(paired, Ok(allowed(&laptop.host_id, false)));
    drop(pairing);
    let first = phone.records().remove(0);
    assert_eq!(first.name, "studio");
    assert_eq!(first.public_key, laptop.public_key());
    phone.open(&laptop.host_id).await.refresh().await.unwrap();

    // Pairing again replaces the record and removes the key from before.
    let mut again = phone.begin(&laptop.code()).await.unwrap();
    laptop.lock().pairing = Some(PairingState::Allowed);
    assert!(matches!(again.wait().await, Ok(Paired::Allowed { .. })));
    let second = phone.records().remove(0);
    assert_ne!(first.device_id, second.device_id);
    assert!(!phone.has_key(&first.key_name) && phone.has_key(&second.key_name));
}
#[tokio::test]
async fn pairing_again_removes_the_old_entry_on_the_laptop_or_says_so() {
    let leave = "DELETE /v1/device";
    for (reply, listed_twice) in [(None, false), (Some(Reply::Cut), true)] {
        let laptop = Laptop::new().await;
        let phone = Phone::paired(&laptop);
        // A request from before is still unanswered.
        let companion = phone.open(&laptop.host_id).await;
        laptop.order(CANCEL, [Reply::Cut]);
        companion.cancel(TASK).await.unwrap_err();
        let unanswered = phone.unanswered();
        assert!(unanswered.is_some());
        drop(companion);

        laptop.order(leave, reply);
        let mut pairing = phone.begin(&laptop.code()).await.unwrap();
        laptop.lock().pairing = Some(PairingState::Allowed);
        let paired = pairing.wait().await;
        assert_eq!(paired, Ok(allowed(&laptop.host_id, listed_twice)));
        assert_eq!(laptop.seen(leave), 1);
        assert_eq!(laptop.lock().phones.contains_key("phone-1"), listed_twice);
        assert_eq!(phone.keys(), (2, 1));
        assert!(!phone.has_key("key-1"));
        // The new pairing still knows of it and can settle it.
        assert_eq!(phone.unanswered(), unanswered);
        laptop.lock().tasks[0].summary.state = RemoteState::Cancelled;
        phone.open(&laptop.host_id).await.refresh().await.unwrap();
        assert_eq!(phone.unanswered(), None);
    }
}
#[tokio::test]
async fn giving_up_while_the_pairing_is_saved_keeps_its_key() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let mut pairing = phone.begin(&laptop.code()).await.unwrap();
    laptop.lock().pairing = Some(PairingState::Allowed);
    let key = Arc::downgrade(&pairing.key);
    // The database is busy, so that saving takes a while.
    let store = phone.host.store.lock().unwrap();
    tokio::select! {
        _ = pairing.wait() => panic!("it can't be saved yet"),
        () = eventually("saving", || key.strong_count() > 1) => {}
    }
    drop(pairing);
    drop(store);
    eventually("saved", || phone.records()[0].key_name != "key-1").await;
    eventually("finished", || key.strong_count() == 0).await;
    assert!(phone.has_key(&phone.records()[0].key_name));
    phone.open(&laptop.host_id).await.refresh().await.unwrap();
}
#[tokio::test]
async fn a_pairing_the_laptop_allowed_and_then_forgot_is_finished() {
    let laptop = Laptop::new().await;
    let phone = Phone::new(&laptop);
    let gone = || [refuse(401, ErrorCode::Unauthorized)];
    // The user allowed it, and then the laptop was restarted.
    let mut pairing = phone.begin(&laptop.code()).await.unwrap();
    let claim = laptop.lock().claim.take().unwrap();
    let phones = [(claim.device, claim.public_key)];
    laptop.lock().phones.extend(phones);
    laptop.order("GET /v1/pairings", gone());
    let paired = pairing.wait().await;
    assert_eq!(paired, Ok(allowed(&laptop.host_id, false)));
    assert_eq!(phone.records().len(), 1);
    // Restarted before that.
    let other = Phone::new(&laptop);
    let mut pairing = other.begin(&laptop.code()).await.unwrap();
    laptop.lock().claim = None;
    laptop.order("GET /v1/pairings", gone());
    assert_eq!(pairing.wait().await, Ok(Paired::Expired));
    assert_eq!(laptop.seen("GET /v1/tasks"), 2);
    drop(pairing);
    assert_eq!((other.records().len(), other.keys()), (0, (1, 0)));
}
#[tokio::test]
async fn a_pairing_that_fails_leaves_nothing() {
    let laptop = Laptop::new().await;
    let phone = Phone::new(&laptop);
    for (state, paired) in [
        (PairingState::Refused, Paired::Refused),
        (PairingState::Expired, Paired::Expired),
    ] {
        let mut pairing = phone.begin(&laptop.code()).await.unwrap();
        laptop.lock().pairing = Some(state);
        assert_eq!(pairing.wait().await, Ok(paired));
        let key = pairing.laptop.key_name.clone();
        assert!(phone.has_key(&key));
        drop(pairing);
        assert!(!phone.has_key(&key));
    }
    // Another phone was first.
    laptop.order("POST /v1/pairings", [refuse(409, ErrorCode::PairingUsed)]);
    let problem = phone.begin(&laptop.code()).await.err();
    assert_eq!(problem, Some(Problem::Refused(ErrorCode::PairingUsed)));
    assert!(phone.records().is_empty());
    assert_eq!(phone.keys(), (3, 0));
}
#[tokio::test]
async fn no_digits_are_shown_for_a_reply_the_laptop_did_not_sign() {
    let laptop = Laptop::new().await;
    let phone = Phone::new(&laptop);
    for (wrong, problem) in [
        (WrongAnswer::Key, Problem::NotTheLaptop),
        (WrongAnswer::Nonce, Problem::NotTheLaptop),
        (WrongAnswer::Empty, Problem::NotTheLaptop),
        (WrongAnswer::Missing, Problem::Unanswered),
    ] {
        let replies = (0..CLAIM_TRIES).map(|_| Reply::Answer(wrong));
        laptop.order("POST /v1/pairings", replies);
        // Digits exist only in the value that isn't returned here.
        let begun = phone.begin(&laptop.code()).await;
        assert_eq!(begun.err(), Some(problem), "{wrong:?}");
        laptop.lock().ordered.clear();
    }
    assert!(phone.records().is_empty());
    assert_eq!(phone.keys(), (4, 0));
    assert!(phone.begin(&laptop.code()).await.is_ok());
}
#[tokio::test]
async fn waiting_for_the_laptops_answer_ends() {
    let laptop = Laptop::new().await;
    let mut phone = Phone::new(&laptop);
    phone.options.limits.ask_for = Duration::from_millis(100);
    let mut pairing = phone.begin(&laptop.code()).await.unwrap();
    assert_eq!(pairing.wait().await, Err(Problem::Unanswered));
    // The phone may ask once more.
    laptop.lock().pairing = Some(PairingState::Allowed);
    assert!(matches!(pairing.wait().await, Ok(Paired::Allowed { .. })));
}

// ----------------------------------------------------------- Lists and limits

#[tokio::test]
async fn tasks_are_listed_in_pages() {
    let laptop = Laptop::new().await;
    let ids = ["t5", "t4", "t3", "t2", "t1"];
    laptop.lock().tasks = ids.map(|id| task(id, RemoteState::Completed, "")).into();
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let shown = || {
        let view = companion.view().borrow().clone();
        let ids: Vec<_> = view.tasks.iter().map(|t| t.id.clone()).collect();
        (ids.join(" "), view.more, view.busy, view.connection)
    };
    assert_eq!(shown().3, Connection::Connecting);
    companion.refresh().await.unwrap();
    assert_eq!(shown(), ("t5 t4".into(), true, true, Connection::Connected));
    companion.older().await.unwrap();
    companion.older().await.unwrap();
    assert_eq!(shown().0, "t5 t4 t3 t2 t1");
    assert!(!shown().1);
}
#[tokio::test]
async fn answers_have_a_size_and_a_time_limit() {
    let laptop = Laptop::new().await;
    let mut phone = Phone::paired(&laptop);
    phone.options.limits.answer = Duration::from_secs(2);
    phone.options.limits.greeting = Duration::from_secs(2);
    let companion = phone.open(&laptop.host_id).await;
    let head = "HTTP/1.1 200 OK\r\n";
    let endless = |size: usize| {
        let mut reply = format!("{head}transfer-encoding: chunked\r\n\r\n").into_bytes();
        reply.extend(chunk(&" ".repeat(size + 1)).as_bytes());
        Reply::Raw(reply)
    };
    let promised = |size: usize| {
        let size = size + 1;
        Reply::Raw(format!("{head}content-length: {size}\r\n\r\n").into_bytes())
    };
    for reply in [endless(MAX_SMALL), promised(MAX_SMALL)] {
        laptop.order("POST /v1/hello", [reply]);
        assert_eq!(companion.refresh().await, Err(Problem::NotTheLaptop));
    }
    for reply in [endless(MAX_LIST), promised(MAX_LIST)] {
        laptop.order("GET /v1/tasks", [reply]);
        assert_eq!(companion.resume().await, Err(Problem::TooLarge));
        let connection = companion.view().borrow().connection;
        assert_eq!(connection, Connection::Connected, "it did answer");
    }
    laptop.order("GET /v1/tasks", [Reply::Silence]);
    assert_eq!(companion.refresh().await, Err(Problem::Unanswered));
    let started = format!("{head}content-length: 10\r\n\r\n[");
    laptop.order("GET /v1/tasks", [Reply::Raw(started.into_bytes())]);
    assert_eq!(companion.refresh().await, Err(Problem::Unanswered));
    laptop.order("POST /v1/hello", [Reply::Silence]);
    assert_eq!(companion.refresh().await, Err(Problem::Unreachable));
    let view = companion.view().borrow().clone();
    assert_eq!(view.connection, Connection::Unreachable);
    companion.refresh().await.unwrap();
}
#[test]
fn events_are_read_however_they_are_cut() {
    let sent = ":\n\ndata: {\"a\":1}\n\nevent: x\r\ndata:b\r\ndata: c\r\n\r\n: beat\n\ndata: é\n\n";
    let expected: Vec<Vec<u8>> = ["{\"a\":1}", "b\nc", "é"].map(|e| e.into()).into();
    for size in 1..=sent.len() {
        let mut events = Events::default();
        let read = sent.as_bytes().chunks(size);
        let read: Vec<_> = read.flat_map(|c| events.push(c).unwrap()).collect();
        assert_eq!(read, expected, "{size}");
    }
    let mut events = Events::default();
    let mut lines = (0..20).map(|_| events.push(&[b'x'; MAX_TASK / 16]));
    assert!(lines.any(|line| line == Err(Problem::TooLarge)));
}

// ------------------------------------------------------------------- Watching

#[tokio::test]
async fn a_watched_task_grows_and_survives_cuts() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    companion.refresh().await.unwrap();
    let first = task(TASK, RemoteState::Running, "Hé");
    let later = task(TASK, RemoteState::Running, "Hé there");
    laptop.order(
        STREAM,
        [
            Reply::Stream(vec![whole(&first), text(3, "llo"), text(6, "!")], End::Cut),
            Reply::Cut,
            // An offset that doesn't fit: open another.
            Reply::Stream(vec![whole(&later), text(99, "lost")], End::Open),
            // What a newer laptop might add is ignored.
            Reply::Stream(
                vec![whole(&later), "{\"kind\":\"new\"}".into(), text(9, ", you")],
                End::Close,
            ),
        ],
    );
    companion.watch(TASK).unwrap();
    until(&companion, "grown", |v| reply(v) == "Héllo!").await;
    let lost = until(&companion, "lost", |v| {
        v.connection == Connection::Unreachable
    })
    .await;
    assert_eq!(reply(&lost), "Héllo!", "what was loaded stays");
    assert!(lost.updated_at.is_some());
    assert!(!lost.actions().stop, "it couldn't be delivered");
    let back = until(&companion, "back", |v| reply(v) == "Hé there, you").await;
    assert_eq!(back.connection, Connection::Connected);
    // The last one is the laptop's usual stream, which stays.
    let usual = until(&companion, "usual", |v| reply(v) == "Hel").await;
    assert!(usual.actions().stop);
    assert_eq!(laptop.seen(STREAM), 5);
    assert!(laptop.seen("GET /v1/tasks") > 1, "the list is loaded again");
    companion.unwatch();
    assert_eq!(companion.view().borrow().task, None);
}
#[tokio::test]
async fn a_silent_stream_counts_as_lost_and_a_heartbeat_does_not() {
    let laptop = Laptop::new().await;
    let mut phone = Phone::paired(&laptop);
    phone.options.limits.silence = Duration::from_millis(1500);
    let companion = phone.open(&laptop.host_id).await;
    let event = whole(&task(TASK, RemoteState::Running, "Hel"));
    laptop.order(STREAM, [Reply::Stream(vec![event], End::Open)]);
    companion.watch(TASK).unwrap();
    until(&companion, "shown", |v| v.task.is_some()).await;
    until(&companion, "lost", |v| {
        v.connection == Connection::Unreachable
    })
    .await;
    until(&companion, "back", |v| {
        v.connection == Connection::Connected
    })
    .await;
    timeout(Duration::from_secs(30), async {
        while laptop.seen(STREAM) < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    // Twice as long as silence may last.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(laptop.seen(STREAM), 2);
}
#[tokio::test]
async fn a_stream_ends_after_its_time_even_with_heartbeats() {
    let laptop = Laptop::new().await;
    let mut phone = Phone::paired(&laptop);
    phone.options.limits.stream = Duration::from_millis(200);
    let companion = phone.open(&laptop.host_id).await;
    companion.watch(TASK).unwrap();
    timeout(Duration::from_secs(30), async {
        while laptop.seen(STREAM) < 3 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn a_task_that_cannot_be_shown_says_why() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let huge = format!("data: {}\n", " ".repeat(MAX_TASK));
    let mut raw = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n".to_vec();
    raw.extend(chunk(&huge).as_bytes());
    for (reply, why) in [
        (refuse(404, ErrorCode::NotFound), NotShown::Deleted),
        (refuse(403, ErrorCode::Forbidden), NotShown::Refused),
        (Reply::Raw(raw), NotShown::TooLong),
    ] {
        laptop.order(STREAM, [reply]);
        companion.watch(TASK).unwrap();
        until(&companion, "explained", |v| v.not_shown == Some(why)).await;
    }
    // Another task than the one that was asked for is not shown.
    let other = whole(&task("task-2", RemoteState::Running, "Not this"));
    laptop.order(STREAM, [Reply::Stream(vec![other], End::Open)]);
    companion.watch(TASK).unwrap();
    until(&companion, "shown", |v| {
        assert_ne!(reply(v), "Not this");
        reply(v) == "Hel"
    })
    .await;
}
#[tokio::test]
async fn suspending_drops_the_stream_and_resuming_opens_it_again() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    companion.watch(TASK).unwrap();
    until(&companion, "shown", |v| v.task.is_some()).await;
    companion.suspend();
    let before = laptop.lines().len();
    // Choosing another task meanwhile waits too.
    companion.watch(TASK).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(laptop.lines().len(), before);
    laptop.lock().tasks[0] = task(TASK, RemoteState::Completed, "Hello");
    companion.resume().await.unwrap();
    until(&companion, "current", |v| reply(v) == "Hello").await;
    let after = laptop.lines().split_off(before);
    let hello = "POST /v1/hello";
    assert_eq!(after, [hello, "GET /v1/tasks", hello, STREAM]);
    assert_eq!(laptop.seen(STREAM), 2);
}

#[tokio::test]
async fn a_replaced_stream_can_change_nothing() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    companion.watch("task-2").unwrap();
    let old = companion.link.stream.load(Ordering::SeqCst);
    companion.watch(TASK).unwrap();
    let late = task("task-2", RemoteState::Running, "Too late");
    let show = |number| {
        let late = late.clone();
        companion
            .link
            .show(number, |view| view.task = Some(Arc::new(late)));
        let view = companion.view().borrow().clone();
        view.task.is_some_and(|t| t.summary.id == "task-2")
    };
    assert!(!show(old));
    let before = companion.view().borrow().connection;
    let lost: Result<(), _> = Err(Problem::Unreachable);
    let _ = companion.link.learn_from(Some(old), lost).await;
    companion.link.beat(old);
    assert_eq!(companion.view().borrow().connection, before);
    companion.suspend();
    assert!(!show(old + 1));
    assert!(show(companion.link.stream.load(Ordering::SeqCst)));
}

#[tokio::test]
async fn watching_starts_again_once_the_laptop_proves_itself() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let event = whole(&task(TASK, RemoteState::Running, "Old"));
    laptop.order(STREAM, [Reply::Stream(vec![event], End::Close)]);
    let greetings = [Wrong::Nothing, Wrong::Key];
    laptop.order("POST /v1/hello", greetings.map(Reply::Hello));
    companion.watch(TASK).unwrap();
    let view = until(&companion, "another laptop", |v| {
        v.connection == Connection::NotTheLaptop
    })
    .await;
    assert_eq!((reply(&view), view.live), ("Old", false));
    // It doesn't try by itself.
    let sent = laptop.lines().len();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(laptop.lines().len(), sent);

    companion.refresh().await.unwrap();
    let view = until(&companion, "current", |v| {
        assert!(!v.actions().stop || reply(v) == "Hel", "Old isn't live");
        v.live
    })
    .await;
    assert!(view.actions().stop);
    assert_eq!(laptop.seen(STREAM), 2);
}
#[tokio::test]
async fn a_heartbeat_copies_nothing_and_rarely_wakes_readers() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let news = "{\"kind\":\"new\"}".to_string();
    let mut events = vec![whole(&task(TASK, RemoteState::Running, "Hel"))];
    events.extend(vec![news; 20]);
    laptop.order(STREAM, [Reply::Stream(events, End::Beat)]);
    companion.watch(TASK).unwrap();
    let first = until(&companion, "live", |v| v.live).await;
    let mut view = companion.view();
    let mut woken = 0;
    let _ = timeout(Duration::from_millis(2500), async {
        loop {
            view.changed().await.unwrap();
            woken += 1;
        }
    })
    .await;
    // About 50 heartbeats came.
    assert!((1..=4).contains(&woken), "{woken}");
    let last = companion.view().borrow().clone();
    assert!(last.updated_at > first.updated_at);
    assert!(Arc::ptr_eq(&first.task.unwrap(), &last.task.unwrap()));
}
#[tokio::test]
async fn watching_can_start_on_any_thread() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    std::thread::scope(|scope| {
        let watch = scope.spawn(|| companion.watch(TASK));
        watch.join().unwrap().unwrap();
    });
    until(&companion, "shown", |v| v.live).await;
}

// ------------------------------------------------------- Unanswered operations

#[tokio::test]
async fn a_cancel_is_saved_before_it_is_sent() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let saved = Arc::new(AtomicBool::new(false));
    let (host, found) = (phone.host.clone(), saved.clone());
    laptop.lock().peek = Some(Box::new(move |seen| {
        if seen.line() == CANCEL {
            let laptop = host.store.lock().unwrap().laptops().unwrap().remove(0);
            let target = laptop.unanswered.map(|o| o.target);
            let same = target.as_deref() == Some(&seen.target);
            found.store(same, Ordering::SeqCst);
        }
    }));
    let task = companion.cancel(TASK).await.unwrap();
    assert_eq!(task.state, RemoteState::Cancelled);
    assert!(saved.load(Ordering::SeqCst));
    assert_eq!(phone.unanswered(), None);
    assert_eq!(companion.view().borrow().unanswered, None);
    // With no laptop there, nothing was sent, so there is nothing to ask about.
    laptop.order("POST /v1/hello", unreachable());
    assert_eq!(companion.cancel(TASK).await, Err(Problem::Unreachable));
    assert_eq!(phone.unanswered(), None);
    assert_eq!(laptop.seen(CANCEL), 1);
}
#[tokio::test]
async fn a_lost_reply_is_asked_about_and_not_sent_again() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    laptop.order(CANCEL, [Reply::DoneThenCut]);
    let task = companion.cancel(TASK).await.unwrap();
    assert_eq!(task.state, RemoteState::Cancelled);
    assert_eq!(phone.unanswered(), None);
    assert_eq!(laptop.seen(CANCEL), 1);
}
#[tokio::test]
async fn an_unanswered_cancel_is_sent_again_only_by_the_user() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    laptop
        .lock()
        .tasks
        .push(task("task-2", RemoteState::Queued, ""));
    let get = format!("GET /v1/tasks/{TASK}");
    // The request is lost, and so is the question about it.
    laptop.order(CANCEL, [Reply::Cut]);
    laptop.order(&get, [Reply::Cut]);
    assert_eq!(companion.cancel(TASK).await, Err(Problem::Unanswered));
    let shown = companion.view().borrow().unanswered.clone().unwrap();
    assert_eq!(shown.delivery, Delivery::Checking);
    assert_eq!(shown.task.as_deref(), Some(TASK));
    let stored = phone.unanswered().unwrap();
    assert_eq!(stored.id, shown.id);
    // Not until it is known what became of it.
    assert_eq!(
        companion.send_again(&shown.id).await,
        Err(Problem::Unsettled)
    );
    assert_eq!(companion.cancel("task-2").await, Err(Problem::Unsettled));
    drop(companion);

    // The app starts again. It asks, and sends nothing by itself.
    let companion = phone.open(&laptop.host_id).await;
    assert_eq!(delivery(&companion), Some(Delivery::Checking));
    companion.refresh().await.unwrap();
    // It could still arrive, so the user can't send it again yet.
    assert_eq!(delivery(&companion), Some(Delivery::Checking));
    assert_eq!(
        companion.send_again(&shown.id).await,
        Err(Problem::Unsettled)
    );
    laptop.clock.fetch_add(LATER, Ordering::SeqCst);
    companion.refresh().await.unwrap();
    assert_eq!(delivery(&companion), Some(Delivery::NotSent));
    companion.watch(TASK).unwrap();
    until(&companion, "shown", |v| v.task.is_some()).await;
    companion.suspend();
    companion.resume().await.unwrap();
    assert_eq!(phone.unanswered(), Some(stored));
    assert_eq!(laptop.seen(CANCEL), 1);

    assert_eq!(companion.send_again("other").await, Err(Problem::Unsettled));
    companion.send_again(&shown.id).await.unwrap();
    assert_eq!(laptop.seen(CANCEL), 2);
    assert_eq!((phone.unanswered(), delivery(&companion)), (None, None));

    // Or the user lets it go.
    laptop.order("POST /v1/tasks/task-2/cancel", [Reply::Cut]);
    assert_eq!(companion.cancel("task-2").await, Err(Problem::Unanswered));
    let shown = companion.view().borrow().unanswered.clone().unwrap();
    assert_eq!(shown.delivery, Delivery::Checking);
    companion.dismiss(&shown.id).await.unwrap();
    assert_eq!((phone.unanswered(), delivery(&companion)), (None, None));
    assert_eq!(laptop.seen("POST /v1/tasks/task-2/cancel"), 1);
}
#[tokio::test]
async fn only_a_clear_no_settles_a_request() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    laptop.order(CANCEL, [refuse(403, ErrorCode::Forbidden)]);
    let refused = Err(Problem::Refused(ErrorCode::Forbidden));
    assert_eq!(companion.cancel(TASK).await, refused);
    assert_eq!(phone.unanswered(), None);
    for reply in [
        refuse(503, ErrorCode::Unavailable),
        refuse(401, ErrorCode::Replayed),
        Reply::Json(400, "{\"code\":\"newer\",\"message\":\"\"}".into()),
        // Serve's own answer when the app closes in between.
        Reply::Json(502, String::new()),
        Reply::Json(200, "<html>".into()),
        ok(&task("task-2", RemoteState::Cancelled, "")),
    ] {
        laptop.order(CANCEL, [reply]);
        companion.cancel(TASK).await.unwrap_err();
        assert_eq!(delivery(&companion), Some(Delivery::Checking));
        laptop.clock.fetch_add(LATER, Ordering::SeqCst);
        companion.refresh().await.unwrap();
        let shown = companion.view().borrow().unanswered.clone().unwrap();
        assert_eq!(shown.delivery, Delivery::NotSent);
        companion.dismiss(&shown.id).await.unwrap();
    }
    assert_eq!(laptop.seen(CANCEL), 7);
    // The task is gone, so there is nothing left to stop.
    laptop.order(CANCEL, [Reply::Cut]);
    laptop.lock().tasks.clear();
    companion.cancel(TASK).await.unwrap_err();
    assert_eq!(phone.unanswered(), None);
}

#[tokio::test]
async fn a_request_is_asked_about_again_when_it_cannot_arrive_any_more() {
    for arrives in [true, false] {
        let laptop = Laptop::new().await;
        let mut phone = Phone::paired(&laptop);
        phone.options.limits.valid = Duration::from_secs(1);
        let companion = phone.open(&laptop.host_id).await;
        laptop.order(CANCEL, [Reply::Cut]);
        assert_eq!(companion.cancel(TASK).await, Err(Problem::Unanswered));
        assert_eq!(delivery(&companion), Some(Delivery::Checking));
        if arrives {
            laptop.lock().tasks[0].summary.state = RemoteState::Cancelled;
        }
        let expected = (!arrives).then_some(Delivery::NotSent);
        until(&companion, "settled", |v| {
            v.unanswered.as_ref().map(|u| u.delivery) == expected
        })
        .await;
        assert_eq!(phone.unanswered().is_none(), arrives);
        assert_eq!(laptop.seen(CANCEL), 1);
    }
}

// ---------------------------------------------------------------- Messages

const SEND: &str = "POST /v1/tasks";
const LOOKUP: &str = "GET /v1/operations/";
fn said_by_phone() -> String {
    "Write a plan".into()
}
/// A phone whose message went out, with no usable answer to it or to the first
/// question about it. `reply` says whether it arrived.
async fn lost(laptop: &Laptop, phone: &Phone, reply: Reply) -> (Companion, String) {
    let companion = phone.open(&laptop.host_id).await;
    laptop.order(SEND, [reply]);
    laptop.order(LOOKUP, [Reply::Cut]);
    let sent = companion.send(said_by_phone(), None, None).await;
    assert_eq!(sent, Err(Problem::Unanswered));
    let shown = companion.view().borrow().unanswered.clone().unwrap();
    assert_eq!(shown.delivery, Delivery::Checking);
    assert_eq!(shown.text, Some(said_by_phone()));
    (companion, shown.id)
}
fn refusals() -> [Reply; 3] {
    [
        refuse(403, ErrorCode::Forbidden),
        refuse(401, ErrorCode::ClockSkew),
        refuse(429, ErrorCode::TooManyRequests),
    ]
}

#[tokio::test]
async fn a_message_is_saved_before_it_is_sent_and_starts_one_task() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let saved = Arc::new(AtomicBool::new(false));
    let (host, found, view) = (phone.host.clone(), saved.clone(), companion.view());
    laptop.lock().peek = Some(Box::new(move |seen| {
        if seen.line() == SEND {
            let laptop = host.store.lock().unwrap().laptops().unwrap().remove(0);
            let same = laptop.unanswered.unwrap().body.as_bytes() == seen.body;
            let sending = view.borrow().unanswered.as_ref().unwrap().delivery;
            found.store(same && sending == Delivery::Sending, Ordering::SeqCst);
        }
    }));
    let after = Some(("c".to_string(), "reply".to_string()));
    let sent = companion.send(said_by_phone(), after, None).await.unwrap();
    assert!(saved.load(Ordering::SeqCst));
    assert!(!sent.changed);
    assert_eq!((phone.unanswered(), delivery(&companion)), (None, None));
    assert_eq!(companion.view().borrow().tasks[0].id, sent.task.unwrap());
    let body = laptop.lock().seen.last().unwrap().body.clone();
    let message: RemoteSubmit = serde_json::from_slice(&body).unwrap();
    assert_eq!(message.conversation_id.as_deref(), Some("c"));
    assert_eq!(message.after.as_deref(), Some("reply"));
    assert_eq!((message.text, message.folder_id), (said_by_phone(), None));

    // Nothing is sent, or kept, without a laptop or for an unusable message.
    laptop.order("POST /v1/hello", unreachable());
    let sent = companion.send(said_by_phone(), None, None).await;
    assert_eq!(sent, Err(Problem::Unreachable));
    let long = companion.send("x".repeat(33 * 1024), None, None).await;
    assert_eq!(long, Err(Problem::Refused(ErrorCode::TooLarge)));
    assert!(companion.send("  ".into(), None, None).await.is_err());
    assert_eq!(phone.unanswered(), None);
    assert_eq!(laptop.seen(SEND), 1);
}
#[tokio::test]
async fn a_message_whose_answer_is_lost_is_found_and_not_sent_again() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    for reply in [
        Reply::DoneThenCut,
        // It may be a copy of the message that was refused, or a late failure.
        refuse(401, ErrorCode::Replayed),
        refuse(503, ErrorCode::Unavailable),
    ] {
        let done = matches!(reply, Reply::DoneThenCut);
        laptop.order(SEND, [reply]);
        let sent = companion.send(said_by_phone(), None, None).await;
        if done {
            let task = sent.unwrap().task.unwrap();
            assert_eq!(companion.view().borrow().tasks[0].id, task);
            assert_eq!(phone.unanswered(), None);
        } else {
            assert_eq!(sent, Err(Problem::Unanswered));
            assert_eq!(delivery(&companion), Some(Delivery::Checking));
            let id = phone.unanswered().unwrap().id;
            companion.dismiss(&id).await.unwrap();
        }
    }
    assert_eq!(laptop.seen(SEND), 3);
}
#[tokio::test]
async fn an_app_killed_while_sending_never_sends_again_by_itself() {
    for arrived in [true, false] {
        let laptop = Laptop::new().await;
        let phone = Phone::paired(&laptop);
        let companion = Arc::new(phone.open(&laptop.host_id).await);
        let done = if arrived {
            Reply::DoneThenCut
        } else {
            Reply::Cut
        };
        // The app ends while it asks what became of the message.
        laptop.order(SEND, [done]);
        laptop.order(LOOKUP, [Reply::Silence]);
        let sending = companion.clone();
        let sending = tokio::spawn(async move { sending.send(said_by_phone(), None, None).await });
        eventually("asked", || {
            laptop.lines().iter().any(|line| line.starts_with(LOOKUP))
        })
        .await;
        sending.abort();
        let _ = sending.await;
        drop(companion);
        let stored = phone.unanswered().unwrap();

        let companion = phone.open(&laptop.host_id).await;
        assert_eq!(delivery(&companion), Some(Delivery::Checking));
        companion.resume().await.unwrap();
        laptop.clock.fetch_add(LATER, Ordering::SeqCst);
        companion.refresh().await.unwrap();
        assert_eq!(laptop.seen(SEND), 1);
        if arrived {
            assert_eq!((phone.unanswered(), delivery(&companion)), (None, None));
            continue;
        }
        assert_eq!(delivery(&companion), Some(Delivery::NotSent));
        // The user sends the very same message again.
        let sent = companion.send_again(&stored.id).await.unwrap();
        assert!(sent.task.is_some());
        let sends = laptop.lock().seen.clone().into_iter();
        let sends: Vec<_> = sends.filter(|seen| seen.line() == SEND).collect();
        assert_eq!(sends.len(), 2);
        assert_eq!(sends[0].body, sends[1].body);
        assert_eq!(phone.unanswered(), None);
    }
}
#[tokio::test]
async fn a_refusal_after_a_lost_answer_never_counts_as_not_sent() {
    // The question about the message is refused.
    for refusal in refusals() {
        let laptop = Laptop::new().await;
        let phone = Phone::paired(&laptop);
        let (companion, operation) = lost(&laptop, &phone, Reply::DoneThenCut).await;
        laptop.clock.fetch_add(LATER, Ordering::SeqCst);
        laptop.order(LOOKUP, vec![refusal; BUSY_TRIES]);
        companion.refresh().await.ok();
        assert_eq!(delivery(&companion), Some(Delivery::Checking));
        let again = companion.send_again(&operation).await;
        assert_eq!(again, Err(Problem::Unsettled));
        // Once it answers, there is one task and nothing to send.
        let waiting = |laptop: &Laptop| {
            let state = laptop.lock();
            state
                .ordered
                .iter()
                .any(|(line, replies)| line == LOOKUP && !replies.is_empty())
        };
        while waiting(&laptop) {
            companion.refresh().await.ok();
        }
        companion.refresh().await.unwrap();
        assert_eq!((phone.unanswered(), delivery(&companion)), (None, None));
        assert_eq!(laptop.seen(SEND), 1);
    }
    // The laptop had no trace of it, so the user sends it again. That is
    // refused, and what is known about the first one can't be told apart.
    for refusal in refusals() {
        let laptop = Laptop::new().await;
        let phone = Phone::paired(&laptop);
        let (companion, operation) = lost(&laptop, &phone, Reply::Cut).await;
        laptop.clock.fetch_add(LATER, Ordering::SeqCst);
        companion.refresh().await.unwrap();
        assert_eq!(delivery(&companion), Some(Delivery::NotSent));
        laptop.order(SEND, [refusal]);
        laptop.order(LOOKUP, [Reply::Cut]);
        let again = companion.send_again(&operation).await;
        assert!(matches!(again, Err(Problem::Refused(_))), "{again:?}");
        assert_eq!(delivery(&companion), Some(Delivery::Checking));
        assert_eq!(phone.unanswered().unwrap().id, operation);
        // The laptop's own word about the message settles it, without a wait:
        // the refused copy can't arrive any more.
        companion.refresh().await.unwrap();
        assert_eq!(delivery(&companion), Some(Delivery::NotSent));
        assert_eq!(laptop.seen(SEND), 2);
    }
}
#[tokio::test]
async fn a_first_message_that_is_refused_is_not_kept() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    for (status, code) in [
        (409, ErrorCode::Busy),
        (403, ErrorCode::Forbidden),
        (401, ErrorCode::ClockSkew),
        (429, ErrorCode::TooManyRequests),
        (413, ErrorCode::TooLarge),
        (410, ErrorCode::Deleted),
    ] {
        laptop.order(SEND, [refuse(status, code)]);
        let sent = companion.send(said_by_phone(), None, None).await;
        assert_eq!(sent, Err(Problem::Refused(code)));
        assert_eq!((phone.unanswered(), delivery(&companion)), (None, None));
        let connection = companion.view().borrow().connection;
        assert_eq!(connection, Connection::Connected, "{code:?}");
    }
    assert!(laptop.lines().iter().all(|line| !line.starts_with(LOOKUP)));
}
#[tokio::test]
async fn a_changed_conversation_comes_back_whole_and_nothing_is_sent() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    // Much more than any other error.
    let newer = task("task-2", RemoteState::Completed, &"word ".repeat(20_000));
    let changed = |task: &RemoteTask| {
        let changed = RemoteChanged {
            code: ErrorCode::ConversationChanged,
            message: "Read it".into(),
            task: task.clone(),
        };
        Reply::Json(409, serde_json::to_string(&changed).unwrap())
    };
    let after = Some(("c".to_string(), "reply".to_string()));
    laptop.order(SEND, [changed(&newer)]);
    let sent = companion.send(said_by_phone(), after.clone(), None).await;
    let expected = Sent {
        task: Some("task-2".into()),
        changed: true,
    };
    assert_eq!(sent, Ok(expected));
    assert_eq!(companion.view().borrow().tasks[0].id, "task-2");
    assert_eq!((phone.unanswered(), delivery(&companion)), (None, None));
    // Another conversation is no answer to this.
    let mut other = newer;
    other.summary.conversation_id = "d".into();
    laptop.order(SEND, [changed(&other)]);
    let refused = Problem::Refused(ErrorCode::ConversationChanged);
    assert_eq!(
        companion.send(said_by_phone(), after, None).await,
        Err(refused)
    );
    assert_eq!(phone.unanswered(), None);
}
#[tokio::test]
async fn a_message_deleted_on_the_laptop_is_not_offered_again() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let (companion, operation) = lost(&laptop, &phone, Reply::DoneThenCut).await;
    laptop.lock().tasks.clear();
    laptop.clock.fetch_add(LATER, Ordering::SeqCst);
    companion.refresh().await.unwrap();
    assert_eq!(delivery(&companion), Some(Delivery::Deleted));
    let again = companion.send_again(&operation).await;
    assert_eq!(again, Err(Problem::Unsettled));
    companion.dismiss(&operation).await.unwrap();
    assert_eq!((phone.unanswered(), delivery(&companion)), (None, None));
    assert_eq!(laptop.seen(SEND), 1);
}
#[tokio::test]
async fn a_removed_phone_learns_it_from_the_list_and_not_from_its_message() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    // The laptop says no more than this while the list works.
    let unauthorized = || [refuse(401, ErrorCode::Unauthorized)];
    laptop.order(SEND, unauthorized());
    let sent = companion.send(said_by_phone(), None, None).await;
    assert_eq!(sent, Err(Problem::Refused(ErrorCode::Unauthorized)));
    assert_eq!(companion.view().borrow().connection, Connection::Connected);
    laptop.order(SEND, unauthorized());
    laptop.lock().problem = Some(ErrorCode::Revoked);
    let sent = companion.send(said_by_phone(), None, None).await;
    assert_eq!(sent, Err(Problem::Refused(ErrorCode::Revoked)));
    assert_eq!(companion.view().borrow().connection, Connection::Removed);
    assert!(phone.records().is_empty());
}
#[tokio::test]
async fn a_task_too_long_to_show_can_be_stopped_and_blocks_nothing() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let others = ["task-2", "task-3"].map(|id| task(id, RemoteState::Running, "Hel"));
    laptop.lock().tasks.splice(0..0, others);
    let size = MAX_TASK + 1;
    let long = format!("HTTP/1.1 200 OK\r\ncontent-length: {size}\r\n\r\n").into_bytes();
    let long = || Reply::Raw(long.clone());
    let get = format!("GET /v1/tasks/{TASK}");
    // It arrives, but the answer is too long. The task is on the second page.
    laptop.order(&get, (0..100).map(|_| long()));
    laptop.order(CANCEL, [Reply::DoneThenCut]);
    let stopped = companion.cancel(TASK).await.unwrap();
    assert_eq!(stopped.state, RemoteState::Cancelled);
    assert_eq!((phone.unanswered(), delivery(&companion)), (None, None));

    // Nothing says what became of it. Another task is watched all the same,
    // through a lost connection too.
    laptop.lock().tasks[2].summary.state = RemoteState::Running;
    laptop.order(CANCEL, [Reply::Cut]);
    assert_eq!(companion.cancel(TASK).await, Err(Problem::Unanswered));
    laptop.lock().tasks.pop();
    assert_eq!(companion.refresh().await, Ok(()), "the list is here");
    assert_eq!(delivery(&companion), Some(Delivery::Checking));
    let event = whole(&task("task-2", RemoteState::Running, "First"));
    let stream = "GET /v1/tasks/task-2/stream";
    laptop.order(stream, [Reply::Stream(vec![event], End::Cut)]);
    companion.watch("task-2").unwrap();
    let view = until(&companion, "back", |v| v.live && reply(v) == "Hel").await;
    assert_eq!(
        (view.not_shown, view.connection),
        (None, Connection::Connected)
    );
    assert!(view.actions().stop);
    assert_eq!(laptop.seen(stream), 2);
}

// ----------------------------------------------------------- The pairing's end

#[tokio::test]
async fn a_removed_phone_deletes_its_key_and_views() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    companion.refresh().await.unwrap();
    let event = whole(&laptop.lock().tasks[0]);
    laptop.order(STREAM, [Reply::Stream(vec![event], End::Close)]);
    laptop.lock().problem = Some(ErrorCode::Revoked);
    companion.watch(TASK).unwrap();
    let view = until(&companion, "removed", |v| {
        v.connection == Connection::Removed
    })
    .await;
    assert_eq!(
        (view.tasks.len(), view.task, view.updated_at),
        (0, None, None)
    );
    timeout(Duration::from_secs(30), async {
        while !phone.records().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(!phone.has_key("key-1"));
    let sent = laptop.lines().len();
    laptop.lock().problem = None;
    assert_eq!(companion.refresh().await, Err(Problem::NotPaired));
    assert_eq!(companion.cancel(TASK).await, Err(Problem::NotPaired));
    let _ = companion.resume().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(laptop.lines().len(), sent);
    let view = companion.view().borrow().clone();
    assert_eq!(view.connection, Connection::Removed);
}
#[tokio::test]
async fn other_refusals_are_shown_and_delete_nothing() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    companion.refresh().await.unwrap();
    for (code, connection) in [
        (ErrorCode::IdentityChanged, Connection::OtherAccount),
        (ErrorCode::Unauthorized, Connection::PairAgain),
        (ErrorCode::TooManyRequests, Connection::Unreachable),
    ] {
        laptop.lock().problem = Some(code);
        assert_eq!(companion.refresh().await, Err(Problem::Refused(code)));
        let view = companion.view().borrow().clone();
        assert_eq!((view.connection, view.tasks.len()), (connection, 1));
    }
    laptop.lock().problem = None;
    // An error before the greeting comes from nobody in particular.
    laptop.order("POST /v1/hello", [refuse(403, ErrorCode::Revoked)]);
    assert_eq!(companion.refresh().await, Err(Problem::Unreachable));
    assert_eq!(phone.records().len(), 1);
    companion.refresh().await.unwrap();
    // The phone's own key is gone.
    phone
        .keys
        .delete(&KeyId::new(KeyRole::Device, "key-1").unwrap())
        .unwrap();
    let missing = Err(Problem::Key(KeyError::Missing));
    assert_eq!(companion.refresh().await, missing);
    let view = companion.view().borrow().clone();
    assert_eq!(view.connection, Connection::PairAgain);
}
#[tokio::test]
async fn forgetting_says_whether_the_laptop_was_told() {
    let leave = "DELETE /v1/device";
    let hello = "POST /v1/hello";
    let no = || refuse(429, ErrorCode::TooManyRequests);
    for (line, replies, told) in [
        (leave, vec![], Told::Yes),
        (leave, vec![Reply::Revoked(WrongAnswer::Right)], Told::Yes),
        (leave, vec![refuse(403, ErrorCode::Revoked)], Told::Unknown),
        (
            leave,
            vec![refuse(401, ErrorCode::Unauthorized)],
            Told::Unknown,
        ),
        (leave, vec![no()], Told::No),
        (hello, unreachable().into(), Told::No),
        (hello, vec![Reply::Silence], Told::No),
        (leave, vec![Reply::Cut], Told::Unknown),
        (leave, vec![Reply::DoneThenCut], Told::Unknown),
        (leave, vec![Reply::Silence], Told::Unknown),
    ] {
        let laptop = Laptop::new().await;
        let mut phone = Phone::paired(&laptop);
        phone.options.limits.goodbye = Duration::from_secs(1);
        let companion = phone.open(&laptop.host_id).await;
        laptop.order(line, replies);
        let started = Instant::now();
        assert_eq!(companion.forget().await, Ok(told));
        assert!(started.elapsed() < Duration::from_secs(8));
        assert_eq!(laptop.seen(leave), usize::from(line == leave));
        assert!(phone.records().is_empty() && !phone.has_key("key-1"));
        let view = companion.view().borrow().clone();
        assert_eq!(view.connection, Connection::Forgotten);
    }
}
#[tokio::test]
async fn forgetting_is_finished_even_if_nobody_waits() {
    let laptop = Laptop::new().await;
    let mut phone = Phone::paired(&laptop);
    phone.options.limits.goodbye = Duration::from_millis(500);
    let companion = phone.open(&laptop.host_id).await;
    laptop.order("DELETE /v1/device", [Reply::Silence]);
    tokio::select! {
        _ = companion.forget() => panic!("the laptop is silent"),
        () = eventually("asked", || laptop.seen("DELETE /v1/device") == 1) => {}
    }
    drop(companion);
    eventually("deleted", || phone.records().is_empty()).await;
    assert!(!phone.has_key("key-1"));
}
#[tokio::test]
async fn a_removal_the_laptop_did_not_sign_deletes_nothing() {
    use WrongAnswer::*;
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    companion.refresh().await.unwrap();
    for wrong in [Key, Nonce, Empty, Missing] {
        laptop.order("GET /v1/tasks", [Reply::Revoked(wrong)]);
        assert_eq!(companion.refresh().await, Err(Problem::Unanswered));
        let view = companion.view().borrow().clone();
        let shown = (view.connection, view.tasks.len());
        assert_eq!(shown, (Connection::Unreachable, 1), "{wrong:?}");
        assert!(phone.records().len() == 1 && phone.has_key("key-1"));
        // It says nothing about a message either.
        laptop.order(SEND, [Reply::Revoked(wrong)]);
        laptop.order("GET /v1/operations", [refuse(403, ErrorCode::Forbidden)]);
        let sent = companion.send(said_by_phone(), None, None).await;
        assert_eq!(sent, Err(Problem::Unanswered));
        assert_eq!(delivery(&companion), Some(Delivery::Checking));
        companion.link.record(None).await.unwrap();
    }
    laptop.order("GET /v1/tasks", [Reply::Revoked(Right)]);
    let removed = Err(Problem::Refused(ErrorCode::Revoked));
    assert_eq!(companion.refresh().await, removed);
    assert!(phone.records().is_empty() && !phone.has_key("key-1"));
}

// ------------------------------------------------------------------ A new key

const KEYS: &str = "POST /v1/device/keys";
/// The keys in the record: the one from before, and the next one.
fn names(phone: &Phone) -> (String, Option<String>) {
    let record = phone.records().remove(0);
    (record.key_name, record.next_key_name)
}
#[tokio::test]
async fn a_new_key_is_saved_before_it_is_offered_and_replaces_the_old_one() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    let before = laptop.lock().phones["phone-1"].clone();
    let saved = Arc::new(Mutex::new(None));
    let (host, found) = (phone.host.clone(), saved.clone());
    laptop.lock().peek = Some(Box::new(move |seen| {
        if seen.line() == KEYS {
            let record = host.store.lock().unwrap().laptops().unwrap().remove(0);
            *found.lock().unwrap() = record.next_key_name;
        }
    }));
    companion.renew().await.unwrap();
    let (key, next) = names(&phone);
    assert_eq!(
        (saved.lock().unwrap().clone(), next),
        (Some(key.clone()), None)
    );
    assert!(phone.has_key(&key) && !phone.has_key("key-1"));
    assert_ne!(laptop.lock().phones["phone-1"], before);
    assert!(!companion.view().borrow().renewing);
    // Everything goes on with it, also after a restart.
    companion.refresh().await.unwrap();
    companion.cancel(TASK).await.unwrap();
    phone.open(&laptop.host_id).await.refresh().await.unwrap();
    assert_eq!((laptop.seen(KEYS), phone.keys()), (1, (2, 1)));

    // A laptop that isn't there leads to no key.
    laptop.order("POST /v1/hello", unreachable());
    assert_eq!(companion.renew().await, Err(Problem::Unreachable));
    assert_eq!((phone.keys(), names(&phone)), ((2, 1), (key, None)));
}
#[tokio::test]
async fn a_lost_answer_about_the_key_leaves_the_phone_working() {
    // Whether the laptop took the key, and whether the app is restarted.
    for (reply, taken) in [(Reply::Cut, false), (Reply::DoneThenCut, true)] {
        for restart in [false, true] {
            let laptop = Laptop::new().await;
            let phone = Phone::paired(&laptop);
            let mut companion = phone.open(&laptop.host_id).await;
            let before = laptop.lock().phones["phone-1"].clone();
            laptop.order(KEYS, [reply.clone()]);
            assert_eq!(companion.renew().await, Err(Problem::Unanswered));
            assert_eq!(laptop.lock().phones["phone-1"] != before, taken);
            assert!(companion.view().borrow().renewing);
            let (key, next) = names(&phone);
            let next = next.unwrap();
            assert!(key == "key-1" && phone.has_key(&key) && phone.has_key(&next));
            if restart {
                companion = phone.open(&laptop.host_id).await;
                assert!(companion.view().borrow().renewing);
            }
            // A message comes first. It arrives once, and settles the key.
            companion.send(said_by_phone(), None, None).await.unwrap();
            assert_eq!(
                (laptop.seen(SEND), names(&phone)),
                (1, (next.clone(), None))
            );
            assert!(!phone.has_key("key-1") && phone.has_key(&next));
            let view = companion.view().borrow().clone();
            assert_eq!(
                (view.renewing, view.connection),
                (false, Connection::Connected)
            );
            assert_eq!(phone.keys(), (2, 1), "never a third key");
            // With the old key, and once more with the new one if it was taken.
            assert_eq!(laptop.seen(KEYS), if taken { 3 } else { 2 });
        }
    }
}
#[tokio::test]
async fn while_the_key_is_unanswered_reading_works_and_nobody_has_to_pair_again() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    // The laptop has the new key, but none of its answers arrives.
    laptop.order(KEYS, (0..100).map(|_| Reply::DoneThenCut));
    assert_eq!(companion.renew().await, Err(Problem::Unanswered));
    for _ in 0..2 {
        companion.refresh().await.unwrap();
        assert_eq!(companion.view().borrow().connection, Connection::Connected);
    }
    companion.watch(TASK).unwrap();
    until(&companion, "watched", |v| v.live).await;
    let again = companion.renew().await;
    assert_eq!((again, phone.keys()), (Err(Problem::Unanswered), (2, 2)));
    // Nothing is sent that could count as unanswered itself.
    let sent = companion.send(said_by_phone(), None, None).await;
    assert_eq!((sent, laptop.seen(SEND)), (Err(Problem::Unreachable), 0));
    assert_eq!(phone.unanswered(), None);
}
#[tokio::test]
async fn an_answer_about_the_key_counts_only_with_the_right_signature() {
    use WrongAnswer::*;
    for wrong in [Key, Nonce, Empty, Missing, Other] {
        let laptop = Laptop::new().await;
        let phone = Phone::paired(&laptop);
        let companion = phone.open(&laptop.host_id).await;
        laptop.order(KEYS, [Reply::Changed(wrong)]);
        assert_eq!(
            companion.renew().await,
            Err(Problem::Unanswered),
            "{wrong:?}"
        );
        assert_eq!((phone.keys(), names(&phone).0), ((2, 2), "key-1".into()));
        companion.refresh().await.unwrap();
        assert_eq!((phone.keys(), names(&phone).1), ((2, 1), None));
    }
}
#[tokio::test]
async fn a_refused_key_is_offered_again_and_no_other_one() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let companion = phone.open(&laptop.host_id).await;
    laptop.order(KEYS, [(); 2].map(|()| refuse(503, ErrorCode::Unavailable)));
    let unavailable = Err(Problem::Refused(ErrorCode::Unavailable));
    assert_eq!(companion.renew().await, unavailable);
    let kept = names(&phone);
    // The rest works with the old one meanwhile.
    companion.refresh().await.unwrap();
    assert_eq!((names(&phone), phone.keys()), (kept.clone(), (2, 2)));
    companion.renew().await.unwrap();
    assert_eq!((Some(names(&phone).0), phone.keys()), (kept.1, (2, 1)));
}
#[tokio::test]
async fn a_removed_phone_learns_it_when_it_asks_for_a_new_key() {
    let laptop = Laptop::new().await;
    // Removed, or not known at all, which proves nothing.
    for removed in [true, false] {
        let phone = Phone::paired(&laptop);
        let companion = phone.open(&laptop.host_id).await;
        laptop.lock().problem = None;
        // So that the new key is the first thing it asks about.
        companion.approving().await.unwrap();
        laptop.lock().problem = removed.then_some(ErrorCode::Revoked);
        if !removed {
            laptop.lock().phones.clear();
        }
        let (code, connection, left) = match removed {
            true => (ErrorCode::Revoked, Connection::Removed, 0),
            false => (ErrorCode::Unauthorized, Connection::PairAgain, 2),
        };
        assert_eq!(companion.renew().await, Err(Problem::Refused(code)));
        assert_eq!(companion.view().borrow().connection, connection);
        assert_eq!(
            (phone.keys(), phone.records().is_empty()),
            ((2, left), removed)
        );
    }
}
#[tokio::test]
async fn leaving_during_an_unanswered_change_tries_both_keys_and_deletes_both() {
    for reply in [Reply::Cut, Reply::DoneThenCut] {
        for again in [false, true] {
            let laptop = Laptop::new().await;
            let phone = Phone::paired(&laptop);
            let companion = phone.open(&laptop.host_id).await;
            laptop.order(KEYS, [reply.clone()]);
            companion.renew().await.unwrap_err();
            if again {
                drop(companion);
                let mut pairing = phone.begin(&laptop.code()).await.unwrap();
                laptop.lock().pairing = Some(PairingState::Allowed);
                let paired = pairing.wait().await;
                assert_eq!(paired, Ok(allowed(&laptop.host_id, false)));
                assert_eq!(phone.keys(), (3, 1));
                assert!(phone.has_key(&names(&phone).0));
            } else {
                assert_eq!(companion.forget().await, Ok(Told::Yes));
                assert_eq!((phone.keys(), phone.records().len()), ((2, 0), 0));
            }
            assert!(!laptop.lock().phones.contains_key("phone-1"));
        }
    }
}
#[tokio::test]
async fn an_old_pairing_cannot_touch_a_newer_one() {
    let laptop = Laptop::new().await;
    let phone = Phone::paired(&laptop);
    let old = phone.open(&laptop.host_id).await;
    let mut pairing = phone.begin(&laptop.code()).await.unwrap();
    laptop.lock().pairing = Some(PairingState::Allowed);
    pairing.wait().await.unwrap();
    let record = phone.records();
    assert_eq!(old.cancel(TASK).await, Err(Problem::NotPaired));
    assert_eq!(old.renew().await, Err(Problem::NotPaired));
    let _ = old.forget().await;
    assert_eq!(phone.records(), record);
    assert!(phone.has_key(&record[0].key_name));
}

// ------------------------------------------------------------ The real gateway

/// Says what the test tells it to, and ends when the test lets go.
/// Says what it is told to. "read" and a path reads a file, and `END` ends a step.
const END: &str = "end";
struct Dictated(Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<&'static str>>>);
impl Runtime for Dictated {
    fn capabilities(&self) -> Capabilities {
        let fake = FakeRuntime {
            events: vec![],
            delay_ms: 0,
            confirmed_cancel: true,
            error: None,
        };
        Capabilities {
            tools: true,
            ..fake.capabilities()
        }
    }
    fn generate(
        &self,
        _: Settings,
        _: Vec<Message>,
        _: Option<ToolContext>,
        tx: mpsc::Sender<GenerationEvent>,
    ) -> RuntimeFuture {
        let words = self.0.clone();
        Box::pin(async move {
            while let Some(text) = words.lock().await.recv().await {
                if text == END {
                    break;
                }
                let event = match text.strip_prefix("read ") {
                    None => GenerationEvent::Text(text.into()),
                    Some(path) => GenerationEvent::ToolRequest(ToolCall {
                        id: id(),
                        name: "read_file".into(),
                        arguments: serde_json::json!({ "path": path }),
                    }),
                };
                tx.send(event).await.map_err(|_| "Host gone")?;
            }
            Ok(())
        })
    }
}
/// Stands in for Tailscale Serve: ends HTTPS and adds who is asking. Notified,
/// it cuts every connection.
fn serve(listener: TcpListener, certificate: &Certificate, port: u16) -> watch::Sender<()> {
    let acceptor = certificate.acceptor.clone();
    let (cut, cuts) = watch::channel(());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (acceptor, mut cuts) = (acceptor.clone(), cuts.clone());
            cuts.mark_unchanged();
            tokio::spawn(async move {
                let mut phone = acceptor.accept(stream).await.ok()?;
                let (head, rest) = head(&mut phone).await?;
                let mut laptop = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
                let login = "\r\nTailscale-User-Login: alex@example.com\r\n";
                let head = head.replacen("\r\n", login, 1);
                laptop.write_all(head.as_bytes()).await.ok()?;
                laptop.write_all(&rest).await.ok()?;
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut phone, &mut laptop) => {}
                    _ = cuts.changed() => {}
                }
                Some(())
            });
        }
    });
    cut
}
/// A laptop with the real gateway, behind the stand-in for Serve.
struct Real {
    host: Arc<Host>,
    access: PhoneAccess,
    port: u16,
    address: String,
    certificate: Certificate,
    say: mpsc::UnboundedSender<&'static str>,
    cut: watch::Sender<()>,
    // Last, so that the database is closed before its files go.
    _files: Files,
}
impl Real {
    async fn new() -> Self {
        let files = Files::new();
        let (say, words) = mpsc::unbounded_channel();
        let runtime = Arc::new(Dictated(Arc::new(tokio::sync::Mutex::new(words))));
        let host = Host::new(Store::open(&files.0).unwrap(), runtime).unwrap();
        let options = crate::gateway::Options::default();
        let access = PhoneAccess::new(host.clone(), Arc::new(InMemory::default()), options);
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = address_at(listener.local_addr().unwrap().port());
        let certificate = Certificate::new(NAME, false);
        let cut = serve(listener, &certificate, port);
        let real = Self {
            host,
            access,
            port,
            address,
            certificate,
            say,
            cut,
            _files: files,
        };
        real.turn_on().await;
        real
    }
    /// The keychain tests start programs, and a new process holds a copy of a
    /// closed socket for a moment. So the port may take a few tries.
    async fn turn_on(&self) {
        timeout(Duration::from_secs(10), async {
            while self.access.turn_on(self.port, &self.address).await.is_err() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }
    /// The laptop's user allowed it, but the phone hasn't asked yet.
    async fn allowed(&self, phone: &Phone) -> Pairing {
        let (ask, asked) = std::sync::mpsc::channel();
        let code = self.access.begin_pairing(move |q| ask.send(q).unwrap());
        let pairing = phone.begin(&code.await.unwrap()).await.unwrap();
        let question = blocking(move || asked.recv().unwrap()).await.unwrap();
        assert_eq!(question.digits, pairing.digits);
        assert_eq!(question.name, PHONE);
        let allow = Answer::Allow;
        let answered = self.access.answer_pairing(&question.pairing, allow);
        answered.await.unwrap();
        pairing
    }
    async fn pair(&self) -> (Phone, Companion) {
        let phone = Phone::with(&self.certificate);
        let paired = self.allowed(&phone).await.wait().await;
        let laptop = phone.records().remove(0).id;
        assert_eq!(paired, Ok(allowed(&laptop, false)));
        let companion = phone.open(&laptop).await;
        (phone, companion)
    }
    fn submit(&self, text: &str) -> String {
        let input = Submit {
            idempotency_key: id(),
            retry_of: None,
            grant_id: None,
            settings: defaults(),
            conversation: Conversation {
                id: id(),
                title: text.into(),
                updated_at: 1,
                messages: vec![Message::new("user", text.into())],
            },
        };
        self.host.submit(input).unwrap().id
    }
}
fn said(view: &View) -> String {
    let messages = view.task.iter().flat_map(|t| &t.messages);
    let mut replies = messages.filter(|m| m.role == crate::remote::RemoteRole::Assistant);
    replies
        .next_back()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}
#[tokio::test]
async fn a_phone_pairs_watches_and_stops_a_task_through_the_real_gateway() {
    let laptop = Real::new().await;
    let (phone, companion) = laptop.pair().await;
    let task = laptop.submit("Hi");
    companion.refresh().await.unwrap();
    assert_eq!(companion.view().borrow().tasks[0].id, task);
    companion.watch(&task).unwrap();
    laptop.say.send("Héllo").unwrap();
    until(&companion, "started", |v| said(v) == "Héllo").await;
    laptop.say.send(" there").unwrap();
    until(&companion, "grown", |v| said(v) == "Héllo there").await;
    laptop.cut.send(()).unwrap();
    until(&companion, "lost", |v| {
        v.connection == Connection::Unreachable
    })
    .await;
    laptop.say.send(", again").unwrap();
    until(&companion, "back", |v| said(v) == "Héllo there, again").await;

    let stopped = companion.cancel(&task).await.unwrap();
    assert_ne!(stopped.state, RemoteState::Running);
    until(&companion, "stopped", |v| {
        let task = v.task.as_ref();
        task.is_some_and(|t| t.summary.state == RemoteState::Cancelled)
    })
    .await;
    assert_eq!(phone.unanswered(), None);

    let device = phone.records()[0].device_id.clone();
    laptop.access.remove_phone(&device).await.unwrap();
    // With its last phone gone the laptop stops listening, which may come
    // before the phone asks. Then it learns of it when the laptop is back.
    laptop.turn_on().await;
    until(&companion, "removed", |v| {
        v.connection == Connection::Removed
    })
    .await;
    laptop.access.turn_off().await.unwrap();
}
#[tokio::test]
async fn a_message_starts_and_continues_a_task_through_the_real_gateway() {
    let laptop = Real::new().await;
    let (phone, companion) = laptop.pair().await;
    let ended = |view: &View| {
        let task = view.task.as_ref();
        task.is_some_and(|t| t.summary.state == RemoteState::Cancelled)
    };
    let mut after = None;
    let mut first = None;
    for text in ["Hello", "And more"] {
        let sent = companion
            .send(text.into(), after.take(), None)
            .await
            .unwrap();
        let id = sent.task.unwrap();
        assert!(!sent.changed);
        companion.watch(&id).unwrap();
        laptop.say.send("Words").unwrap();
        until(&companion, "answered", |v| said(v) == "Words").await;
        // The laptop works on one thing at a time.
        let busy = companion.send("Now".into(), None, None).await;
        assert_eq!(busy, Err(Problem::Refused(ErrorCode::Busy)));
        companion.cancel(&id).await.unwrap();
        let task = until(&companion, "stopped", ended).await.task.unwrap();
        eventually("the worker ends", || !laptop.host.busy()).await;
        let last = task.messages.last().unwrap().id.clone();
        after = Some((task.summary.conversation_id.clone(), last));
        first.get_or_insert(after.clone().unwrap());
    }
    let snapshot = laptop.host.snapshot().unwrap();
    assert_eq!(snapshot.tasks.len(), 2);
    assert_eq!(snapshot.conversations[0].messages.len(), 4);
    // An answer to what was there before the second message.
    let newest = companion.view().borrow().tasks[0].id.clone();
    let sent = companion.send("Late".into(), first, None).await.unwrap();
    assert_eq!((sent.task, sent.changed), (Some(newest), true));
    assert_eq!(phone.unanswered(), None);
    assert_eq!(laptop.host.snapshot().unwrap().tasks.len(), 2);
    laptop.access.turn_off().await.unwrap();
}
#[tokio::test]
async fn a_phone_changes_its_key_and_is_removed_through_the_real_gateway() {
    let real = Real::new().await;
    let (phone, companion) = real.pair().await;
    let (first, _) = names(&phone);
    companion.renew().await.unwrap();
    let (second, next) = names(&phone);
    assert!(second != first && next.is_none() && !phone.has_key(&first));
    companion.refresh().await.unwrap();

    // The laptop took a key, and the phone never heard of it.
    let old = phone.records().remove(0);
    companion.renew().await.unwrap();
    let new = names(&phone).0;
    phone
        .keys
        .create(&key_named(&old.key_name).unwrap())
        .unwrap();
    let lost = Laptop_ {
        next_key_name: Some(new.clone()),
        approval_key_names: Vec::new(),
        approval_key_offer: None,
        ..old
    };
    phone.host.store.lock().unwrap().save_laptop(&lost).unwrap();
    let companion = phone.open(&lost.id).await;
    companion.refresh().await.unwrap();
    assert_eq!(names(&phone), (new.clone(), None));
    assert!(!companion.view().borrow().renewing && phone.has_key(&new));

    // Its removal is signed.
    let device = phone.records()[0].device_id.clone();
    real.host
        .store
        .lock()
        .unwrap()
        .revoke_device(&device, now())
        .unwrap();
    let removed = Err(Problem::Refused(ErrorCode::Revoked));
    assert_eq!(companion.refresh().await, removed);
    assert!(phone.records().is_empty() && !phone.has_key(&new));
}
#[tokio::test]
async fn two_phones_of_one_login_work_at_once_through_the_real_gateway() {
    let laptop = Real::new().await;
    let (one, first) = laptop.pair().await;
    let (two, second) = laptop.pair().await;
    let task = laptop.submit("Hi");
    for _ in 0..5 {
        first.watch(&task).unwrap();
        second.watch(&task).unwrap();
        let (a, b, c, d) = tokio::join!(
            first.refresh(),
            second.refresh(),
            first.refresh(),
            second.refresh()
        );
        assert_eq!([a, b, c, d], [Ok(()); 4]);
    }
    laptop.say.send("Hello both").unwrap();
    for companion in [&first, &second] {
        let view = until(companion, "shown", |v| said(v) == "Hello both").await;
        assert_eq!(view.connection, Connection::Connected);
        assert_eq!(view.tasks.len(), 1);
    }
    first.cancel(&task).await.unwrap();
    // One phone leaves, and the other stays.
    assert_eq!(first.forget().await, Ok(Told::Yes));
    assert!(one.records().is_empty());
    second.refresh().await.unwrap();
    assert_eq!(two.records().len(), 1);
    let devices = laptop.host.store.lock().unwrap().devices().unwrap();
    assert_eq!(devices.iter().filter(|d| d.revoked_at.is_some()).count(), 1);
    laptop.access.turn_off().await.unwrap();
}
#[tokio::test]
async fn pairing_again_and_a_restart_work_through_the_real_gateway() {
    let laptop = Real::new().await;
    let (phone, _) = laptop.pair().await;
    let host = phone.records().remove(0).id;
    // The laptop is restarted after its user allowed the phone.
    let mut again = laptop.allowed(&phone).await;
    laptop.access.turn_off().await.unwrap();
    laptop.turn_on().await;
    assert_eq!(again.wait().await, Ok(allowed(&host, false)));
    phone.open(&host).await.refresh().await.unwrap();
    // The entry from before is gone from both.
    let devices = laptop.host.store.lock().unwrap().devices().unwrap();
    let mut left = devices.iter().filter(|d| d.revoked_at.is_none());
    let record = phone.records().remove(0);
    assert_eq!(left.next().unwrap().id, record.device_id);
    assert!(left.next().is_none());
    assert_eq!(phone.keys(), (2, 1));
    laptop.access.turn_off().await.unwrap();
}

#[path = "companion_approving_tests.rs"]
mod approving_tests;
#[path = "companion_folders_tests.rs"]
mod folders_tests;
#[path = "laptop_tests.rs"]
mod laptop_tests;
