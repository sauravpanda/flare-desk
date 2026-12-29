use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const VERSION: u32 = 1;
pub fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub endpoint: String,
    pub model: String,
    pub system_prompt: String,
    /// Where generation runs. Settings saved before this field existed get the
    /// platform default.
    #[serde(default)]
    pub runtime: RuntimeKind,
    /// On-device runtime only: a GGUF model and its `tokenizer.json`.
    #[serde(default)]
    pub model_path: Option<String>,
    #[serde(default)]
    pub tokenizer_path: Option<String>,
    /// Light, dark, or follow the system. Older settings follow the system.
    #[serde(default)]
    pub appearance: Appearance,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeKind {
    /// A Flare server on this device's loopback interface.
    Http,
    /// The flarellm engine running inside this process.
    Native,
}
impl Default for RuntimeKind {
    // Phones have no local server to talk to, so they run models in-process.
    fn default() -> Self {
        if cfg!(mobile) {
            Self::Native
        } else {
            Self::Http
        }
    }
}
/// One tool invocation the model asked for. The id ties the request to the
/// `tool` message that carries its result (or its rejection).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}
/// The `name` of a user-role message the host wrote, not the user.
pub const HOST_NOTE: &str = "host";
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    /// `user`, `assistant`, or `tool` (a tool result, always answering one of
    /// the preceding assistant message's `tool_calls`).
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub interrupted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    /// Assistant only: the calls the host validated and acted on (or rejected).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    /// Tool results only: which call this answers, and the tool's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Tool results only: the call was rejected or failed; `content` says why.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_error: bool,
    /// Tool results only: the files this result really read or matched
    /// (a `read_file` path, a search's matching paths); a listing or an empty
    /// search has none. Recorded by the host, never taken from the text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// Results of a write only: whether the host knows it wrote the file.
    /// Absent when it can't know, and in results from older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written: Option<bool>,
    /// Assistant only: a file the user named, when the task finished without
    /// reading or searching any file. Recorded by the host, never taken from
    /// the reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread_file: Option<String>,
    /// Assistant only: a phone asked, so the model did not get the contents of
    /// the files and pages that came before in this conversation. Recorded by
    /// the host.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub withheld: bool,
    /// User only: the ID of the paired phone that wrote this message, as the
    /// host recorded it. Empty once exported, which keeps that a phone wrote
    /// it, but not which.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    /// Assistant only: a file the host opened for this answer, when it was too
    /// long and only its first part was read. Recorded by the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partly_read: Option<String>,
    /// Assistant only: the user's text was too long to read at once, so this
    /// answer was made from it part by part. Recorded by the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parts: Option<TextParts>,
    /// Assistant only: the reply reached its length limit, so it may stop in
    /// the middle. Reported by the runtime, never guessed from the text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut_off: bool,
    /// Assistant only: what the host found out about the user's text for this
    /// answer. Absent in answers from older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_check: Option<TextCheck>,
    /// The host's own notes only: the emails whose text the model got for the
    /// answer that follows. Recorded by the host. Their text isn't stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail: Option<Vec<MailSource>>,
}
/// How far a text was read that is worked through in parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextParts {
    /// The part being read, or the last one that was.
    pub part: u32,
    pub of: u32,
}
/// What the host found out about a text that the user attached, without a model.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TextCheck {
    /// The answer is a list of quotes, so it is never read as Markdown: a
    /// stranger wrote it.
    pub quotes: bool,
    /// The host has put the text's own sentences in the place of all quotes.
    /// False until the whole answer is there.
    pub exact: bool,
    /// A paragraph seemed to give orders to an AI, so the model didn't get it.
    pub left_out: bool,
    /// The text that the model did get still seems to give such orders.
    pub suspicious: bool,
    /// The text's own sentences with a number or a weekday. Those of a list follow
    /// the line that introduces them, each as "\n  - " and the sentence.
    pub facts: Vec<String>,
}
/// An email that the model read, as Gmail names it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailSource {
    pub id: String,
    pub thread: String,
    pub name: String,
    pub address: String,
    /// The sender may be posing as someone else.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub suspicious: bool,
    pub subject: String,
    /// When Gmail got it, in milliseconds. 0 if Google didn't say.
    pub date: u64,
    /// The model didn't get all of its text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// Something that looks like an earlier mail was left out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quoted: bool,
}
impl Message {
    pub fn new(role: &str, content: String) -> Self {
        Self {
            id: id(),
            role: role.into(),
            content,
            interrupted: false,
            context: None,
            tool_calls: None,
            sources: Vec::new(),
            written: None,
            unread_file: None,
            withheld: false,
            phone: None,
            partly_read: None,
            parts: None,
            cut_off: false,
            text_check: None,
            mail: None,
            tool_call_id: None,
            name: None,
            is_error: false,
        }
    }
    /// A short instruction from the host to the model, shown in the transcript
    /// as a note rather than as something the user said. It is a user turn to
    /// the model, never a system or assistant one.
    pub fn host_note(content: &str) -> Self {
        Self {
            name: Some(HOST_NOTE.into()),
            ..Self::new("user", content.into())
        }
    }
    pub fn is_host_note(&self) -> bool {
        self.role == "user" && self.name.as_deref() == Some(HOST_NOTE)
    }
    /// The result of a write the host carried out, refused or never started.
    pub fn write_result(call: &ToolCall, content: String, written: bool) -> Self {
        Self {
            written: Some(written),
            ..Self::tool_result(call, content, !written)
        }
    }
    pub fn tool_result(call: &ToolCall, content: String, is_error: bool) -> Self {
        Self {
            tool_call_id: Some(call.id.clone()),
            name: Some(call.name.clone()),
            is_error,
            ..Self::new("tool", content)
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub messages: Vec<Message>,
    pub updated_at: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Queued,
    Running,
    WaitingForApproval,
    Cancelling,
    Cancelled,
    Completed,
    Failed,
    Interrupted,
}
impl Status {
    pub fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::Cancelling)
    }
    pub fn allows(self, next: Self) -> bool {
        use Status::*;
        matches!(
            (self, next),
            (Queued, Running | Interrupted | Cancelling)
                | (
                    Running,
                    Completed | Failed | Cancelling | Interrupted | WaitingForApproval
                )
                | (Cancelling, Cancelled | Interrupted)
                // Approved: the worker resumes. Denied or stopped: cancelled.
                | (WaitingForApproval, Running | Cancelled)
        )
    }
}
/// Hard ceilings a task budget may never exceed, whatever the caller asks.
pub const MAX_MODEL_STEPS: u32 = 8;
pub const MAX_TOOL_CALLS: u32 = 12;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    /// Generation steps the task may take. Each tool round trip costs one.
    pub model_steps: u32,
    /// Tool calls the host will validate; rejected calls count too.
    pub tool_calls: u32,
    /// Deadline for one generation step, and for one tool execution.
    pub timeout_ms: u64,
    /// Bytes of generated text per assistant message.
    pub output_bytes: usize,
    pub input_bytes: usize,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            model_steps: 1,
            tool_calls: 0,
            timeout_ms: 180_000,
            output_bytes: 65_536,
            input_bytes: 262_144,
        }
    }
}
impl Budget {
    /// The budget a task gets when a folder grant enables tools.
    pub fn with_tools() -> Self {
        Self {
            model_steps: 6,
            tool_calls: 8,
            ..Self::default()
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub version: u32,
    pub id: String,
    pub owner_device: String,
    pub conversation_id: String,
    pub assistant_id: String,
    pub idempotency_key: String,
    pub retry_of: Option<String>,
    pub attempt: u32,
    pub state: Status,
    pub step_id: String,
    pub sequence: u64,
    pub budget: Budget,
    pub cancellation: String,
    pub needs_review: bool,
    pub error: Option<String>,
    pub settings: Settings,
    /// The folder grant that enables tools for this task, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_id: Option<String>,
    #[serde(default)]
    pub model_steps_used: u32,
    #[serde(default)]
    pub tool_calls_used: u32,
    /// The one extra step a tool task gets when the model describes a call
    /// instead of making one has been spent.
    #[serde(default)]
    pub nudged: bool,
    /// The one refusal of a note proposed before any read has been spent; the
    /// next such proposal reaches the user, marked.
    #[serde(default)]
    pub note_refused: bool,
    /// A host-prepared action the user asked for ("Save as note"): the task
    /// ends when the action is applied, with no model step before or after.
    #[serde(default)]
    pub direct: bool,
    /// The user's answer for an action whose outcome was unknown after a
    /// restart (`needs_review`). Absent until they give one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
    /// The paired phone that asked for this task; none means this device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteOrigin>,
    /// It answers a message that a phone wrote, also when it was retried on
    /// this device. So the model gets nothing that the phone may not see, and
    /// no folder but the one that the phone may use and asked for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub limited: bool,
    /// The user asked for their mail. The conversation is then never shown to
    /// a phone, never gets a folder, and loses its answers on a disconnect.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mail: bool,
    /// The messages of the conversation whose text was taken away, as this task
    /// lost its folder or the user disconnected Gmail. A page that is behind
    /// must not bring them back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cleared: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOrigin {
    /// The phone's ID in this device's list of paired phones.
    pub device: String,
    /// SHA-256 of what it asked for, so that a repeated request is recognized
    /// and another one under the same ID is refused.
    pub request_hash: String,
}
/// What the user said about an action the host could not account for. The host
/// never fills this in from its own look at the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub outcome: ReviewOutcome,
    pub decided_at: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewOutcome {
    Saved,
    NotSaved,
}
/// What the host finds when it looks at the file of an uncertain write, to
/// help the user decide. It changes nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionCheck {
    pub status: CheckStatus,
    /// The finding in plain words, for the user.
    pub message: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckStatus {
    /// The file holds exactly the approved text.
    Matches,
    /// The file is still the version the note was going to replace.
    Unchanged,
    /// The file holds neither the approved text nor the earlier version.
    Different,
    Missing,
    /// The host could not look, or was not allowed to.
    Unavailable,
}
/// The user's request to save a finished answer as a note in the shared
/// folder. The host prepares the note; the model is not involved.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveNote {
    pub idempotency_key: String,
    pub conversation_id: String,
    /// The assistant message whose answer the note holds.
    pub message_id: String,
    pub grant_id: String,
    /// The file to write, relative to the folder, as the user set it.
    pub path: String,
    /// The note's text, as the user left it after editing the draft.
    pub content: String,
}
/// What the host proposes to save for an answer, for the user to edit.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteDraft {
    /// The folder the note goes to: the one the answer's task read from when
    /// it read anything, else the one the user picked.
    pub grant_id: String,
    pub folder: String,
    pub path: String,
    pub content: String,
    /// The files the answer's task really read or matched, from the recorded
    /// tool results.
    pub sources: Vec<String>,
    /// The default path already names a file in the folder.
    pub exists: bool,
    /// The answer stopped at its length limit; the dialog says so. The note's
    /// text never does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut_off: bool,
}
/// Permission to use the file tools inside one folder, on one device. A grant
/// is revoked, never deleted, so the activity record stays explainable.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub id: String,
    pub device: String,
    /// The folder's canonical path. Every tool path resolves inside it.
    pub root: String,
    /// The folder name, for display.
    pub label: String,
    pub created_at: u64,
    pub revoked_at: Option<u64>,
}
/// One action the user must approve before it runs. It binds the exact tool,
/// arguments, target device, and the target's current content; if any of them
/// change, applying it fails and the model must ask again.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    pub id: String,
    pub task_id: String,
    pub tool_call_id: String,
    pub device: String,
    pub tool: String,
    pub arguments: Value,
    /// The file the action writes, relative to the grant root.
    pub target: String,
    /// SHA-256 of the target as it is now; `None` means it does not exist yet.
    pub expected_version: Option<String>,
    /// SHA-256 over device, tool, arguments and expected version.
    pub binding: String,
    /// `pending`, `approved`, `applied`, `failed`, `denied`, or `expired`.
    pub state: String,
    pub created_at: u64,
    pub decided_at: Option<u64>,
    /// The paired phone that decided; none means this device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<DecidedBy>,
    /// The model proposed this note without any read tool having returned a
    /// result in the conversation; the card says so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub without_reading: bool,
    /// Files whose text the model had read or matched when it proposed this
    /// note, newest first. From the recorded results, never from the model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_files: Vec<String>,
    /// The user's latest message does not ask for a note (note_request.rs).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unrequested: bool,
    /// "Save as note" for an answer that stopped at its length limit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut_off: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecidedBy {
    /// The phone's ID in this device's list of paired phones.
    pub device: String,
    /// The phone's ID for this decision, so that a repeat is recognized.
    pub operation: String,
    /// The hash of the request that approved it, as it was accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub id: String,
    pub task_id: String,
    pub sequence: u64,
    pub state: Status,
    pub kind: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub version: u32,
    pub device_id: String,
    pub conversations: Vec<Conversation>,
    pub tasks: Vec<Task>,
    pub settings: Settings,
    #[serde(default)]
    pub grants: Vec<Grant>,
    #[serde(default)]
    pub approvals: Vec<Approval>,
    /// The names of the phones that wrote a message or decided about an action
    /// here, by ID, also of those that were removed.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub phones: std::collections::BTreeMap<String, String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Submit {
    pub idempotency_key: String,
    pub conversation: Conversation,
    pub settings: Settings,
    pub retry_of: Option<String>,
    /// A live folder grant on this device enables the file tools.
    #[serde(default)]
    pub grant_id: Option<String>,
}
/// A tool the model may call, as the runtime describes it to the model.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema for the arguments object.
    pub parameters: Value,
    /// `read` runs at once inside the grant; `write` waits for approval.
    pub scope: ToolScope,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolScope {
    Read,
    Write,
}
/// What a runtime tells the model about the tools a task may use.
#[derive(Clone, Debug)]
pub struct ToolContext {
    /// The shared folder's name, so the prompt can say what the tools reach.
    pub folder: String,
    pub tools: Vec<ToolSpec>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub version: u32,
    pub provider: String,
    pub incremental: bool,
    pub cancellation: String,
    pub context_tokens: Option<u32>,
    /// About how many tokens of the user's own text fit, beside the system
    /// prompt and a reply of useful length. To be compared with
    /// `tools::estimate_tokens`. `None` when the context isn't known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u32>,
    pub tools: bool,
    /// Why `tools` is false for a runtime that has them, when the reason is
    /// the selected model (its context is too small for the instructions, one
    /// result and a reply). Shown in the interface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools_note: Option<String>,
}
#[derive(Clone, Debug)]
pub enum GenerationEvent {
    Text(String),
    /// A complete call. Runtimes assemble streamed fragments before sending
    /// one; a call they could not parse arrives with an empty name.
    ToolRequest(ToolCall),
    /// The reply ended at its length limit. Sent last, after any text.
    CutOff,
}
