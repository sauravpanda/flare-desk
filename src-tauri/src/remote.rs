//! What a paired phone and its laptop say to each other: the reduced views a
//! phone may see, and the text both sides sign. The design is in
//! docs/device-pairing.md. Nothing here opens a connection or keeps state.
//!
//! A host type (`Task`, `Settings`, `Snapshot`, …) is never serialized to the
//! phone. Every field is copied here by name, so one added to a host type later
//! stays on the laptop until somebody decides otherwise.
use crate::contract::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The protocol versions this build speaks.
pub const PROTOCOL: ProtocolRange = ProtocolRange { min: 1, max: 1 };
/// The longest message a phone may submit, in bytes.
pub const MAX_TEXT: usize = 32 * 1024;

// ---------------------------------------------------------------- Versions

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolRange {
    pub min: u32,
    pub max: u32,
}
/// Which app has to be updated before the two can talk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateNeeded {
    Ours,
    Theirs,
}
impl ProtocolRange {
    /// The highest version both sides speak.
    pub fn shared(self, theirs: Self) -> Result<u32, UpdateNeeded> {
        if theirs.min > self.max {
            Err(UpdateNeeded::Ours)
        } else if theirs.max < self.min || theirs.min > theirs.max {
            Err(UpdateNeeded::Theirs)
        } else {
            Ok(self.max.min(theirs.max))
        }
    }
}

// ------------------------------------------------------------------- Views
//
// Unknown fields are ignored, and each enum has an `Unknown` for a value a
// newer laptop sends. An unknown value never enables an action.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RemoteState {
    Queued,
    Running,
    WaitingForApproval,
    Cancelling,
    Cancelled,
    Completed,
    Failed,
    Interrupted,
    #[serde(other)]
    Unknown,
}
impl From<Status> for RemoteState {
    fn from(state: Status) -> Self {
        match state {
            Status::Queued => Self::Queued,
            Status::Running => Self::Running,
            Status::WaitingForApproval => Self::WaitingForApproval,
            Status::Cancelling => Self::Cancelling,
            Status::Cancelled => Self::Cancelled,
            Status::Completed => Self::Completed,
            Status::Failed => Self::Failed,
            Status::Interrupted => Self::Interrupted,
        }
    }
}
/// A task as the phone's list shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSummary {
    pub id: String,
    pub conversation_id: String,
    pub title: String,
    pub state: RemoteState,
    pub sequence: u64,
    pub error: Option<String>,
    pub cancellation: String,
    pub needs_review: bool,
    pub model: String,
    /// The shared folder's name, never its path.
    pub folder: Option<String>,
    /// The paired device that asked for the task; none means the laptop.
    pub requested_by: Option<String>,
}
/// One task with its conversation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTask {
    #[serde(flatten)]
    pub summary: RemoteSummary,
    pub messages: Vec<RemoteMessage>,
    pub approvals: Vec<RemoteApproval>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RemoteRole {
    User,
    Assistant,
    /// A tool ran. Its result stays on the laptop.
    Tool,
    /// A user-role message the host wrote, not the user.
    HostNote,
    #[serde(other)]
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMessage {
    pub id: String,
    pub role: RemoteRole,
    /// Empty for a tool result: file contents stay on the laptop.
    pub text: String,
    pub interrupted: bool,
    /// Tool results only: the tool's name, whether it failed, and the files it
    /// read, relative to the shared folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// An attached web page, without its text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<RemotePage>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemotePage {
    pub title: String,
    pub url: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RemoteApprovalState {
    Pending,
    Approved,
    Applied,
    Failed,
    Denied,
    Expired,
    #[serde(other)]
    Unknown,
}
/// The kinds of action a phone knows how to show in full.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RemoteApprovalKind {
    WriteNote,
    #[serde(other)]
    Unknown,
}
/// Why an approval has to be given on the laptop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LaptopOnly {
    /// The laptop did not allow this phone to approve.
    NotAllowed,
    /// The note would replace a file, which the phone can't show.
    ReplacesFile,
    /// The folder is no longer shared.
    FolderNotShared,
    /// Not an action a phone may approve, or already settled.
    NotOffered,
    #[serde(other)]
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteApproval {
    pub id: String,
    pub kind: RemoteApprovalKind,
    pub state: RemoteApprovalState,
    /// The file, relative to the shared folder, and the note's whole text.
    /// Both are empty for a kind this version can't describe.
    pub target: String,
    pub content: String,
    pub replaces_file: bool,
    pub without_reading: bool,
    /// Repeated by the phone when it decides, so it decides what it showed.
    pub binding: String,
    pub created_at: u64,
    /// None: this phone may approve it.
    pub laptop_only: Option<LaptopOnly>,
}
/// What the phone may offer for a task. The laptop checks every request again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Actions {
    pub stop: bool,
    /// Approvals to offer **Approve** for, and those to offer **Deny** for.
    pub approve: Vec<String>,
    pub deny: Vec<String>,
}
impl RemoteTask {
    pub fn actions(&self) -> Actions {
        let mut actions = Actions::default();
        // An action whose outcome is unknown is settled on the laptop.
        if self.summary.needs_review {
            return actions;
        }
        let waiting = self.summary.state == RemoteState::WaitingForApproval;
        let open: Vec<_> = self
            .approvals
            .iter()
            .filter(|a| a.state == RemoteApprovalState::Pending)
            .collect();
        // Stopping a waiting task decides its approvals too, so one the phone
        // can't describe, or a state it doesn't know, offers nothing at all.
        if self
            .approvals
            .iter()
            .any(|a| a.state == RemoteApprovalState::Unknown)
            || open.iter().any(|a| a.kind == RemoteApprovalKind::Unknown)
        {
            return actions;
        }
        actions.stop = waiting
            || matches!(
                self.summary.state,
                RemoteState::Queued | RemoteState::Running
            );
        if waiting {
            for approval in open {
                actions.deny.push(approval.id.clone());
                if approval.laptop_only.is_none() {
                    actions.approve.push(approval.id.clone());
                }
            }
        }
        actions
    }
}

// -------------------------------------------------------------- Projection

/// What the projection needs besides the task itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct ViewContext<'a> {
    /// The task's folder grant, revoked or not.
    pub grant: Option<&'a Grant>,
    pub requested_by: Option<&'a str>,
    /// The phone was given the right to approve.
    pub may_approve: bool,
}
pub fn summary(task: &Task, conversation: &Conversation, context: ViewContext) -> RemoteSummary {
    RemoteSummary {
        id: task.id.clone(),
        conversation_id: task.conversation_id.clone(),
        title: conversation.title.clone(),
        state: task.state.into(),
        sequence: task.sequence,
        error: task
            .error
            .as_deref()
            .map(|error| shareable_error(error, task, context.grant)),
        cancellation: task.cancellation.clone(),
        needs_review: task.needs_review,
        model: model_name(&task.settings.model),
        folder: context.grant.map(|grant| grant.label.clone()),
        requested_by: context.requested_by.map(Into::into),
    }
}
pub fn view(
    task: &Task,
    conversation: &Conversation,
    approvals: &[Approval],
    context: ViewContext,
) -> RemoteTask {
    RemoteTask {
        summary: summary(task, conversation, context),
        messages: conversation.messages.iter().map(message).collect(),
        approvals: approvals
            .iter()
            .filter(|approval| approval.task_id == task.id)
            .map(|approval| approval_view(approval, task, context))
            .collect(),
    }
}
fn message(m: &Message) -> RemoteMessage {
    let role = match m.role.as_str() {
        "user" if m.is_host_note() => RemoteRole::HostNote,
        "user" => RemoteRole::User,
        "assistant" => RemoteRole::Assistant,
        "tool" => RemoteRole::Tool,
        _ => RemoteRole::Unknown,
    };
    let tool = role == RemoteRole::Tool;
    let shown = !tool && role != RemoteRole::Unknown;
    let field = |key: &str| Some(m.context.as_ref()?[key].as_str()?.to_string());
    RemoteMessage {
        id: m.id.clone(),
        role,
        text: if shown {
            m.content.clone()
        } else {
            String::new()
        },
        interrupted: m.interrupted,
        tool: m.name.clone().filter(|_| tool),
        failed: tool && m.is_error,
        sources: if tool { m.sources.clone() } else { Vec::new() },
        page: field("url").map(|url| RemotePage {
            title: field("title").unwrap_or_default(),
            url,
        }),
    }
}
fn approval_view(approval: &Approval, task: &Task, context: ViewContext) -> RemoteApproval {
    let kind = match approval.tool.as_str() {
        "write_note" => RemoteApprovalKind::WriteNote,
        _ => RemoteApprovalKind::Unknown,
    };
    let state = match approval.state.as_str() {
        "pending" => RemoteApprovalState::Pending,
        "approved" => RemoteApprovalState::Approved,
        "applied" => RemoteApprovalState::Applied,
        "failed" => RemoteApprovalState::Failed,
        "denied" => RemoteApprovalState::Denied,
        "expired" => RemoteApprovalState::Expired,
        _ => RemoteApprovalState::Unknown,
    };
    let content = approval.arguments["content"].as_str();
    let known = kind == RemoteApprovalKind::WriteNote && content.is_some();
    let replaces_file = approval.expected_version.is_some();
    let laptop_only = if !known
        || state != RemoteApprovalState::Pending
        || task.state != Status::WaitingForApproval
        || task.needs_review
    {
        Some(LaptopOnly::NotOffered)
    } else if replaces_file {
        Some(LaptopOnly::ReplacesFile)
    } else if !context.grant.is_some_and(|g| g.revoked_at.is_none()) {
        Some(LaptopOnly::FolderNotShared)
    } else if !context.may_approve {
        Some(LaptopOnly::NotAllowed)
    } else {
        None
    };
    RemoteApproval {
        id: approval.id.clone(),
        kind: if known {
            kind
        } else {
            RemoteApprovalKind::Unknown
        },
        state,
        target: if known {
            approval.target.clone()
        } else {
            String::new()
        },
        content: content.filter(|_| known).unwrap_or_default().into(),
        replaces_file,
        without_reading: approval.without_reading,
        binding: approval.binding.clone(),
        created_at: approval.created_at,
        laptop_only,
    }
}
const ERROR_ON_LAPTOP: &str = "The task failed. The details are on your laptop.";
/// The host's own error messages are written for the user. One that quotes the
/// model server, or holds a path or address, stays on the laptop.
fn shareable_error(error: &str, task: &Task, grant: Option<&Grant>) -> String {
    let settings = &task.settings;
    let private = [
        Some(settings.endpoint.as_str()),
        Some(settings.system_prompt.as_str()),
        settings.model_path.as_deref(),
        settings.tokenizer_path.as_deref(),
        grant.map(|g| g.root.as_str()),
    ];
    let quotes_private = private
        .into_iter()
        .flatten()
        .any(|value| !value.is_empty() && error.contains(value));
    if error.starts_with("Flare: ") || quotes_private || holds_location(error) {
        ERROR_ON_LAPTOP.into()
    } else {
        error.into()
    }
}
/// An absolute path or a URL anywhere in the text.
fn holds_location(text: &str) -> bool {
    text.contains("://")
        || text.contains(":\\")
        || text.contains("\\\\")
        || text.contains("~/")
        || text.char_indices().any(|(at, c)| {
            c == '/'
                && !text[..at]
                    .chars()
                    .next_back()
                    .is_some_and(|before| before.is_alphanumeric() || "._-".contains(before))
        })
}
/// Some servers name a model by its file. Only the file's name is shown.
fn model_name(model: &str) -> String {
    if holds_location(model) {
        let name = model.rsplit(['/', '\\']).next().unwrap_or_default();
        name.into()
    } else {
        model.into()
    }
}

// ---------------------------------------------------------------- Requests

/// A new message from the phone. It carries no history and no settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSubmit {
    pub operation_id: String,
    /// None starts a new conversation.
    pub conversation_id: Option<String>,
    /// The last message the phone saw, so it can't answer one it didn't.
    pub after: Option<String>,
    pub text: String,
    pub folder_id: Option<String>,
}
impl RemoteSubmit {
    pub fn validate(&self) -> Result<(), ErrorCode> {
        if self.text.len() > MAX_TEXT {
            return Err(ErrorCode::TooLarge);
        }
        let ids = [&self.conversation_id, &self.after, &self.folder_id];
        if self.text.trim().is_empty()
            || !is_id(&self.operation_id)
            || ids.into_iter().flatten().any(|id| !is_id(id))
            || self.conversation_id.is_some() != self.after.is_some()
        {
            return Err(ErrorCode::Invalid);
        }
        Ok(())
    }
}
/// Every reason the laptop gives for refusing a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorCode {
    Unauthorized,
    Revoked,
    IdentityChanged,
    ClockSkew,
    Replayed,
    Forbidden,
    Invalid,
    TooLarge,
    TooManyRequests,
    NotFound,
    Deleted,
    Busy,
    ConversationChanged,
    OperationMismatch,
    AlreadyDecided,
    VersionUnsupported,
    Unavailable,
    #[serde(other)]
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteError {
    pub code: ErrorCode,
    pub message: String,
}

// ----------------------------------------------------------------- Signing
//
// Signatures are ECDSA over P-256 with SHA-256 in ASN.1 DER, which is what the
// Secure Enclave produces. Public keys are 65-byte uncompressed points. Bytes
// travel as lowercase hex.
//
// An ECDSA signature can be turned into a second valid one for the same text
// without the key. Replays must therefore be recognized by the nonce, which is
// part of the text, and never by comparing signatures.

const REQUEST: &str = "flare-desk-request-v1";
const HELLO: &str = "flare-desk-hello-v1";
const SCHEME: &str = "FlareDesk ";
/// Longest single field of a signed text, which bounds a request's path.
const MAX_FIELD: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthError {
    /// A field can't be signed, or the header isn't in its one exact form.
    Malformed,
    BadSignature,
}
/// Joins the fields, one per line. Each must be plain visible ASCII, so no
/// field can contain a line break and two different lists of fields can't give
/// the same text.
fn signed_text(purpose: &str, fields: &[&str]) -> Result<String, AuthError> {
    let mut text = purpose.to_string();
    for field in fields {
        if field.is_empty()
            || field.len() > MAX_FIELD
            || !field.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(AuthError::Malformed);
        }
        text.push('\n');
        text.push_str(field);
    }
    Ok(text)
}
/// Verifies a signature over `text`. The key is an uncompressed P-256 point.
fn verify(text: &str, signature: &[u8], public_key: &[u8]) -> Result<(), AuthError> {
    use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1};
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, public_key)
        .verify(text.as_bytes(), signature)
        .map_err(|_| AuthError::BadSignature)
}
/// The request as received or about to be sent, apart from its header.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    pub host: &'a str,
    pub method: &'a str,
    /// The path and query exactly as they are on the wire, never decoded.
    pub target: &'a str,
    pub body: &'a [u8],
}
/// The `Authorization` header of a signed request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authorization {
    pub device: String,
    pub ts: u64,
    pub nonce: [u8; 16],
    pub signature: Vec<u8>,
}
impl Authorization {
    /// Signs a request with the device's key, wherever `sign` keeps it. `sign`
    /// gets the text itself and does the SHA-256.
    pub fn sign<E: From<AuthError>>(
        request: &Request,
        device: &str,
        ts: u64,
        nonce: [u8; 16],
        sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, E>,
    ) -> Result<Self, E> {
        let mut authorization = Self {
            device: device.into(),
            ts,
            nonce,
            signature: Vec::new(),
        };
        authorization.signature = sign(authorization.text(request)?.as_bytes())?;
        Ok(authorization)
    }
    /// Checks the signature only. The caller still has to check that the
    /// device isn't revoked, the time, the nonce and the device's rights.
    pub fn verify(&self, request: &Request, public_key: &[u8]) -> Result<(), AuthError> {
        verify(&self.text(request)?, &self.signature, public_key)
    }
    fn text(&self, request: &Request) -> Result<String, AuthError> {
        if !is_id(&self.device)
            || !request.method.bytes().all(|b| b.is_ascii_uppercase())
            || !request.target.starts_with('/')
        {
            return Err(AuthError::Malformed);
        }
        signed_text(
            REQUEST,
            &[
                request.host,
                &self.device,
                request.method,
                request.target,
                &hex(&Sha256::digest(request.body)),
                &self.ts.to_string(),
                &hex(&self.nonce),
            ],
        )
    }
    pub fn header(&self) -> String {
        format!(
            "{SCHEME}device=\"{}\", ts=\"{}\", nonce=\"{}\", sig=\"{}\"",
            self.device,
            self.ts,
            hex(&self.nonce),
            hex(&self.signature)
        )
    }
    /// Reads the header. Only the exact text `header` writes is accepted, so
    /// there is one spelling of each value and nothing is left unread.
    pub fn parse(header: &str) -> Result<Self, AuthError> {
        let parse = || {
            let mut parts = header.strip_prefix(SCHEME)?.split(", ");
            let mut value = |key: &str| {
                parts
                    .next()?
                    .strip_prefix(key)?
                    .strip_prefix("=\"")?
                    .strip_suffix('"')
            };
            Some(Self {
                device: value("device").filter(|device| is_id(device))?.into(),
                ts: value("ts")?.parse().ok()?,
                nonce: unhex(value("nonce")?)?.try_into().ok()?,
                signature: unhex(value("sig")?)?,
            })
        };
        // An ID, a time, a nonce and a DER signature are far below this.
        if header.len() > 512 {
            return Err(AuthError::Malformed);
        }
        parse()
            .filter(|parsed: &Self| parsed.header() == header)
            .ok_or(AuthError::Malformed)
    }
}
/// The phone's first request, sent before it trusts the laptop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HelloRequest {
    /// 16 random bytes in hex.
    pub nonce: String,
}
/// The laptop's signed greeting. The phone checks it against the key from the
/// pairing code before sending anything else.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    pub host_id: String,
    pub time: u64,
    pub app_version: String,
    pub protocol: ProtocolRange,
    pub signature: String,
}
impl Hello {
    /// `address` is the one the laptop was given, such as
    /// `https://laptop.example.ts.net:7443`.
    pub fn sign<E: From<AuthError>>(
        nonce: &str,
        address: &str,
        host_id: &str,
        time: u64,
        app_version: &str,
        sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, E>,
    ) -> Result<Self, E> {
        let mut hello = Self {
            host_id: host_id.into(),
            time,
            app_version: app_version.into(),
            protocol: PROTOCOL,
            signature: String::new(),
        };
        hello.signature = hex(&sign(hello.text(nonce, address)?.as_bytes())?);
        Ok(hello)
    }
    /// Checks the greeting against the nonce the phone sent, the address it
    /// used and the laptop's pinned key.
    pub fn verify(&self, nonce: &str, address: &str, public_key: &[u8]) -> Result<(), AuthError> {
        let signature = unhex(&self.signature).ok_or(AuthError::Malformed)?;
        verify(&self.text(nonce, address)?, &signature, public_key)
    }
    fn text(&self, nonce: &str, address: &str) -> Result<String, AuthError> {
        if unhex(nonce).is_none_or(|bytes| bytes.len() != 16) {
            return Err(AuthError::Malformed);
        }
        signed_text(
            HELLO,
            &[
                nonce,
                address,
                &self.host_id,
                &self.time.to_string(),
                &self.app_version,
                &self.protocol.min.to_string(),
                &self.protocol.max.to_string(),
            ],
        )
    }
}
/// Letters, digits and dashes, as in the UUIDs both apps make.
fn is_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
/// Lowercase only, so bytes have one spelling.
pub(crate) fn unhex(text: &str) -> Option<Vec<u8>> {
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let bytes = text.as_bytes();
    if bytes.len() % 2 != 0 {
        return None;
    }
    bytes
        .chunks(2)
        .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
        .collect()
}
#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
