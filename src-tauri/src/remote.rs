//! What a paired phone and its laptop say to each other: the reduced views a
//! phone may see, and the text both sides sign. The design is in
//! docs/device-pairing.md. Nothing here opens a connection or keeps state.
//!
//! A host type (`Task`, `Settings`, `Snapshot`, …) is never serialized to the
//! phone. Every field is copied here by name, so one added to a host type later
//! stays on the laptop until somebody decides otherwise.
use crate::contract::*;
use crate::devices::shows_as_it_is;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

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
    /// The name of the paired phone that asked for the task; none means the
    /// laptop.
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
    /// Something the host wrote or did, not the user and not the model: its note
    /// to the model, a note the user saved from an answer, or a file it opened
    /// because the user named it.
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
    /// Answers only: a file the user named, when the task read and searched
    /// nothing, relative to the shared folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread_file: Option<String>,
    /// Answers only: the model did not get the contents of earlier files and
    /// pages, because a phone asked. It may not know what they say.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub withheld: bool,
    /// Answers only: the reply stopped at its length limit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut_off: bool,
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
    /// The laptop has not allowed this phone to approve with a key of its own.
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
    /// Files the model had read, newest first, and whether the user's message
    /// did not ask for a note: the lines on the laptop's card.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_files: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unrequested: bool,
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

// ------------------------------------------------------- Lists and updates

/// A page of the phone's list, newest first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteTasks {
    pub tasks: Vec<RemoteSummary>,
    /// There are older ones: ask again with the last one's ID.
    pub more: bool,
    /// The laptop is working, so it would refuse a new task.
    pub busy: bool,
}
/// One event of a task's stream. The first is always a whole task, and they
/// arrive in order, so applying each to the last gives what the laptop has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RemoteUpdate {
    /// Replaces everything shown.
    Task(RemoteTask),
    /// Adds text to one message.
    Text {
        sequence: u64,
        message: String,
        /// How many bytes of UTF-8 the message must already have.
        offset: usize,
        text: String,
    },
    #[serde(other)]
    Unknown,
}
impl RemoteTask {
    /// What to send a phone that shows `self` once the task is `next`. Nothing
    /// when only the sequence moved.
    pub fn update_to(&self, next: &Self) -> Option<RemoteUpdate> {
        let whole = || Some(RemoteUpdate::Task(next.clone()));
        let mut summary = self.summary.clone();
        summary.sequence = next.summary.sequence;
        if summary != next.summary
            || self.approvals != next.approvals
            || self.messages.len() != next.messages.len()
        {
            return whole();
        }
        let both = self.messages.iter().zip(&next.messages);
        let mut changed = both.filter(|(old, new)| old != new);
        let (old, new) = changed.next()?;
        let grown = RemoteMessage {
            text: new.text.clone(),
            ..old.clone()
        };
        match new.text.strip_prefix(old.text.as_str()) {
            Some(added) if grown == *new && changed.next().is_none() => Some(RemoteUpdate::Text {
                sequence: next.summary.sequence,
                message: new.id.clone(),
                offset: old.text.len(),
                text: added.into(),
            }),
            _ => whole(),
        }
    }
    /// Applies an update on the phone. False means that this view and the
    /// laptop's no longer match, so the phone has to open the stream again.
    pub fn apply(&mut self, update: RemoteUpdate) -> bool {
        match update {
            RemoteUpdate::Task(task) => {
                if task.summary.id != self.summary.id {
                    return false;
                }
                *self = task;
            }
            RemoteUpdate::Text {
                sequence,
                message,
                offset,
                text,
            } => {
                let shown = self.messages.iter_mut().find(|m| m.id == message);
                let Some(shown) = shown.filter(|m| m.text.len() == offset) else {
                    return false;
                };
                shown.text.push_str(&text);
                self.summary.sequence = sequence;
            }
            RemoteUpdate::Unknown => {}
        }
        true
    }
}

// -------------------------------------------------------------- Projection

/// What the projection needs besides the task itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct ViewContext<'a> {
    /// The task's folder grant, revoked or not.
    pub grant: Option<&'a Grant>,
    pub requested_by: Option<&'a str>,
    /// The name to show for that folder: `folder_label`.
    pub folder: Option<&'a str>,
    /// The user allowed the phone to approve, with a key that the laptop holds.
    pub may_approve: bool,
}
pub fn summary(task: &Task, title: &str, context: ViewContext) -> RemoteSummary {
    RemoteSummary {
        id: task.id.clone(),
        conversation_id: task.conversation_id.clone(),
        title: title.into(),
        state: task.state.into(),
        sequence: task.sequence,
        error: task
            .error
            .as_deref()
            .map(|error| shareable_error(error, task, context.grant)),
        cancellation: task.cancellation.clone(),
        needs_review: task.needs_review,
        model: model_name(&task.settings.model),
        folder: context.folder.map(Into::into),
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
        summary: summary(task, &conversation.title, context),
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
        // "Save as note", or a file it opened: the host's doing, no reply.
        "assistant" if m.name.as_deref() == Some(HOST_NOTE) => RemoteRole::HostNote,
        "user" => RemoteRole::User,
        "assistant" => RemoteRole::Assistant,
        "tool" => RemoteRole::Tool,
        _ => RemoteRole::Unknown,
    };
    let tool = role == RemoteRole::Tool;
    let shown = !tool && role != RemoteRole::Unknown;
    RemoteMessage {
        id: m.id.clone(),
        role,
        text: if m.text_check.as_ref().is_some_and(|check| check.quotes) {
            unmarked(&m.content)
        } else if shown {
            m.content.clone()
        } else {
            String::new()
        },
        interrupted: m.interrupted,
        tool: m.name.clone().filter(|_| tool),
        failed: tool && m.is_error,
        sources: if tool { m.sources.clone() } else { Vec::new() },
        unread_file: m
            .unread_file
            .clone()
            .filter(|_| role == RemoteRole::Assistant),
        withheld: m.withheld && role == RemoteRole::Assistant,
        cut_off: m.cut_off && role == RemoteRole::Assistant,
        page: page(m),
    }
}
/// A list of quotes that shows as it is when it is read as Markdown, which could
/// hide where a link goes.
fn unmarked(quotes: &str) -> String {
    let line = |line: &str| {
        let marks = ["- ", "  - "].into_iter();
        let (item, text) = marks
            .filter_map(|mark| Some((mark, line.strip_prefix(mark)?)))
            .next()
            .unwrap_or(("", line));
        let mut shown = String::from(item);
        for c in text.chars() {
            if c.is_ascii_punctuation() {
                shown.push('\\');
            }
            shown.push(c);
        }
        shown
    };
    quotes.lines().map(line).collect::<Vec<_>>().join("\n")
}
fn page(m: &Message) -> Option<RemotePage> {
    let field = |key: &str| Some(m.context.as_ref()?[key].as_str()?.to_string());
    Some(RemotePage {
        url: field("url")?,
        title: field("title").unwrap_or_default(),
    })
}
/// Takes out of a conversation what `message` doesn't show a phone, before a
/// model works on it for one. Otherwise the phone could have the model repeat
/// it. Says whether there was anything.
pub(crate) fn withhold(messages: &mut Vec<Message>) -> bool {
    let before = messages.len();
    messages.retain(|m| matches!(m.role.as_str(), "user" | "assistant"));
    let mut withheld = messages.len() < before;
    for m in messages {
        // A call holds what the model wrote into a note.
        withheld |= m.tool_calls.take().is_some_and(|calls| !calls.is_empty());
        if m.context.is_some() {
            withheld = true;
            let page = page(m).map(|p| serde_json::json!({"title": p.title, "url": p.url}));
            m.context = page;
        }
    }
    withheld
}
/// What the model is told then. Short, because a small context has to hold it.
pub(crate) const WITHHELD: &str = "The contents of files and web pages from earlier in this conversation are not available for this message. If the answer needs them, say so. Never guess what they contain.";
/// The approval as a phone may see it. `laptop_only` is also what decides whether
/// the phone may approve it, so what it offers and what the laptop accepts can't
/// drift apart.
pub(crate) fn approval_view(
    approval: &Approval,
    task: &Task,
    context: ViewContext,
) -> RemoteApproval {
    // A tool added later isn't a phone's to approve until it is named here.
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
        // "Save as note" was asked for on the laptop, and only approving it stays
        // there. A phone may refuse it like any other note: nothing is written.
        || task.direct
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
        read_files: if known {
            approval.read_files.clone()
        } else {
            Vec::new()
        },
        unrequested: approval.unrequested,
        binding: approval.binding.clone(),
        created_at: approval.created_at,
        laptop_only,
    }
}
/// The name a phone shows, and signs, for a shared folder. Two folders never have
/// the same one: folders with the same name get the name of the folder they are
/// in, and a number if that isn't enough. Never a whole path. `grants` are all
/// that were ever shared, in that order, so a name doesn't change when another
/// folder stops being shared.
pub(crate) fn folder_label(grants: &[Grant], of: &Grant) -> String {
    label_beside(grants, of, home())
}
/// Its real path, as shared folders are stored with theirs.
pub(crate) fn home() -> Option<&'static Path> {
    static HOME: OnceLock<Option<PathBuf>> = OnceLock::new();
    let home = HOME.get_or_init(|| {
        let home = std::env::home_dir()?;
        Some(home.canonicalize().unwrap_or(home))
    });
    home.as_deref()
}
/// Whether two paths lead to the same folder. `canonicalize` doesn't tell: on
/// macOS, everything in `/Users` is also in `/System/Volumes/Data/Users`.
pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    let identity = |path: &Path| {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
    };
    #[cfg(not(unix))]
    let identity = |_: &Path| None::<(u64, u64)>;
    a == b || identity(a).is_some_and(|a| Some(a) == identity(b))
}
/// The home folder's own name is the account's, which a phone doesn't get: not
/// for a folder in it, and not if the home folder itself is shared.
pub(crate) fn label_beside(grants: &[Grant], of: &Grant, home: Option<&Path>) -> String {
    let clean = |text: &str| {
        let visible = |c: char| {
            if shows_as_it_is(c.encode_utf8(&mut [0; 4])) {
                c
            } else {
                '\u{fffd}'
            }
        };
        text.chars()
            .map(visible)
            .collect::<String>()
            .trim()
            .to_string()
    };
    let alike = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    let mut folders: Vec<&Grant> = Vec::new();
    for grant in grants.iter().filter(|g| g.device == of.device).chain([of]) {
        // Shared again: the same folder, so the same name.
        if !folders.iter().any(|known| known.root == grant.root) {
            folders.push(grant);
        }
    }
    // Only a folder with the account's name can give it away. The others aren't
    // looked at on the disk: this runs for every update that a phone gets.
    let is_home = |path: &Path| {
        home.is_some_and(|home| path.file_name() == home.file_name() && same_folder(path, home))
    };
    let name = |grant: &&Grant| match is_home(Path::new(&grant.root)) {
        true => "Home folder".into(),
        false => clean(&grant.label),
    };
    let names: Vec<String> = folders.iter().map(name).collect();
    let mut taken: Vec<String> = Vec::new();
    for (folder, name) in folders.iter().zip(&names) {
        let shared = names.iter().filter(|other| alike(other, name)).count() > 1;
        let parent = Path::new(&folder.root).parent();
        let parent = match parent {
            Some(parent) if is_home(parent) => Some("the home folder".into()),
            _ => parent
                .and_then(Path::file_name)
                .map(|parent| clean(&parent.to_string_lossy())),
        };
        let name = match parent.filter(|_| shared) {
            Some(parent) => format!("{name} (in {parent})"),
            None => name.clone(),
        };
        let numbered = (2..).map(|n| format!("{name} {n}"));
        let free = [name.clone()].into_iter().chain(numbered);
        let label = free
            .into_iter()
            .find(|label| !taken.iter().any(|other| alike(other, label)))
            .expect("there is always another number");
        if folder.root == of.root {
            return label;
        }
        taken.push(label);
    }
    unreachable!("the folder is in the list")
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

/// The folders that the user allowed for this phone, by the ID that
/// `RemoteSubmit::folder_id` takes and a name that isn't a path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteFolders {
    pub folders: Vec<RemoteFolder>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteFolder {
    pub id: String,
    pub label: String,
}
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
    /// One of `RemoteFolders`, for this message only.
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
    /// The same for two requests only if they ask for the same.
    pub(crate) fn hash(&self) -> String {
        let text = serde_json::to_vec(self).expect("strings always serialize");
        hex(&Sha256::digest(text))
    }
}
/// The phone approves a new note. Its approval key signs what the phone showed,
/// not only the approval's ID: a forged view could show one note and carry the
/// ID and the binding of another.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteApprove {
    pub operation_id: String,
    pub binding: String,
    /// The laptop's time, as requests carry it. The signature is too old to
    /// decide anything once a request from then would be.
    pub time: u64,
    pub signature: String,
}
impl RemoteApprove {
    /// `folder` and `shown` are what is on the phone's screen. They must not be
    /// asked for again between showing and signing.
    pub fn sign<E: From<AuthError>>(
        host: &str,
        device: &str,
        operation: &str,
        time: u64,
        folder: &str,
        shown: &RemoteApproval,
        sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, E>,
    ) -> Result<Self, E> {
        let text = approval_text(host, device, operation, time, folder, shown)?;
        Ok(Self {
            operation_id: operation.into(),
            binding: shown.binding.clone(),
            time,
            signature: hex(&sign(text.as_bytes())?),
        })
    }
    /// The same for two requests only if they are the same, signature included.
    pub(crate) fn hash(&self) -> String {
        let text = serde_json::to_vec(self).expect("strings always serialize");
        hex(&Sha256::digest(text))
    }
    /// `folder` and `stored` are what the laptop holds.
    pub fn verify(
        &self,
        host: &str,
        device: &str,
        folder: &str,
        stored: &RemoteApproval,
        approval_key: &[u8],
    ) -> Result<(), AuthError> {
        let signature = unhex(&self.signature).ok_or(AuthError::Malformed)?;
        let text = approval_text(host, device, &self.operation_id, self.time, folder, stored)?;
        verify(&text, &signature, approval_key)
    }
}
/// Everything about the note that the user sees before approving it. Text of any
/// kind goes in as a hash, so that no field can run into the next one.
fn approval_text(
    host: &str,
    device: &str,
    operation: &str,
    time: u64,
    folder: &str,
    shown: &RemoteApproval,
) -> Result<String, AuthError> {
    if shown.kind != RemoteApprovalKind::WriteNote || !is_id(operation) || !is_id(&shown.id) {
        return Err(AuthError::Malformed);
    }
    let hash = |text: &str| hex(&Sha256::digest(text));
    let files: Vec<_> = shown.read_files.iter().map(|file| hash(file)).collect();
    let yes = |yes: bool| if yes { "yes" } else { "no" };
    signed_text(
        APPROVE,
        &[
            host,
            device,
            operation,
            &time.to_string(),
            &shown.id,
            &shown.binding,
            "write-note",
            &hash(folder),
            &hash(&shown.target),
            &hash(&shown.content),
            yes(shown.replaces_file),
            yes(shown.without_reading),
            yes(shown.unrequested),
            &hash(&files.join("\n")),
        ],
    )
}
/// The phone refuses an action. It needs no approval key: nothing is written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteDeny {
    pub operation_id: String,
    pub binding: String,
}
/// The laptop's key for a phone's operation. The phone's ID isn't part of it:
/// a phone that pairs again gets a new one, and has to find what it sent
/// before. Operation IDs are random, and the request's hash tells two apart.
pub(crate) fn operation_key(operation: &str) -> String {
    format!("{REMOTE_KEY}{operation}")
}
/// What the keys of all tasks from phones begin with.
pub(crate) const REMOTE_KEY: &str = "remote:";
/// The ID of the conversation that an operation starts. It comes from the
/// operation, so a repeat after the conversation was deleted meets the record
/// of that and can't start it again.
pub(crate) fn conversation_of(key: &str) -> String {
    let hash = Sha256::digest(format!("flare-desk-conversation-v1\n{key}"));
    hex(&hash[..16])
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
    /// The approval was decided, by someone else or in another way.
    AlreadyDecided,
    /// The phone decided about something other than what the laptop holds.
    ApprovalChanged,
    /// The approval key signed this too long ago.
    SignatureExpired,
    /// Another approval key from this phone waits for the laptop's user.
    KeyWaiting,
    /// The laptop's model can't use tools, so no folder either. It doesn't say
    /// which model that is.
    FoldersUnavailable,
    /// Another phone used this pairing code first.
    PairingUsed,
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
/// The refusal of a message to a conversation that has changed since the phone
/// saw it. It has the fields of a `RemoteError` too.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteChanged {
    pub code: ErrorCode,
    pub message: String,
    /// The conversation as it is now, with its newest task.
    pub task: RemoteTask,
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
const PAIRING: &str = "flare-desk-pairing-v1";
const PAIRING_ANSWER: &str = "flare-desk-pairing-answer-v1";
const PAIRING_DIGITS: &str = "flare-desk-pairing-digits-v1";
const REVOKED: &str = "flare-desk-revoked-v1";
const NEW_KEY: &str = "flare-desk-new-key-v1";
const KEY_CHANGED: &str = "flare-desk-key-changed-v1";
const APPROVAL_KEY: &str = "flare-desk-approval-key-v1";
const APPROVAL_KEY_STATUS: &str = "flare-desk-approval-key-status-v1";
const APPROVAL_DIGITS: &str = "flare-desk-approval-digits-v1";
const APPROVE: &str = "flare-desk-approve-v1";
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
pub(crate) fn verify(text: &str, signature: &[u8], public_key: &[u8]) -> Result<(), AuthError> {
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

// -------------------------------------------------- Removal and a new key

/// The answer to a phone that was removed. It has the fields of a
/// `RemoteError` too. A phone deletes nothing before it has verified this:
/// whatever else answers at the laptop's address could say the same.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteRevoked {
    pub code: ErrorCode,
    pub message: String,
    pub signature: String,
}
impl RemoteRevoked {
    /// `nonce` is the one of the request that is refused, so that the answer
    /// counts for no other.
    pub fn sign<E: From<AuthError>>(
        message: &str,
        host: &str,
        device: &str,
        nonce: &[u8; 16],
        sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, E>,
    ) -> Result<Self, E> {
        let text = signed_text(REVOKED, &[host, device, &hex(nonce)])?;
        Ok(Self {
            code: ErrorCode::Revoked,
            message: message.into(),
            signature: hex(&sign(text.as_bytes())?),
        })
    }
    /// Checks it against the request that was sent and the laptop's pinned key.
    pub fn verify(
        &self,
        host: &str,
        device: &str,
        nonce: &[u8; 16],
        host_key: &[u8],
    ) -> Result<(), AuthError> {
        if self.code != ErrorCode::Revoked {
            return Err(AuthError::Malformed);
        }
        let signature = unhex(&self.signature).ok_or(AuthError::Malformed)?;
        let text = signed_text(REVOKED, &[host, device, &hex(nonce)])?;
        verify(&text, &signature, host_key)
    }
}
/// A phone's new device key. The request that brings it is signed with the
/// current key, and `proof` shows that the phone has the new one too.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeyChange {
    pub public_key: String,
    pub proof: String,
}
impl KeyChange {
    /// `sign` uses the new key.
    pub fn new<E: From<AuthError>>(
        host: &str,
        device: &str,
        public_key: &[u8],
        sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, E>,
    ) -> Result<Self, E> {
        let public_key = hex(public_key);
        let text = signed_text(NEW_KEY, &[host, device, &public_key])?;
        let proof = hex(&sign(text.as_bytes())?);
        Ok(Self { public_key, proof })
    }
    pub fn verify(&self, host: &str, device: &str) -> Result<(), AuthError> {
        let key = unhex(&self.public_key).ok_or(AuthError::Malformed)?;
        let proof = unhex(&self.proof).ok_or(AuthError::Malformed)?;
        let text = signed_text(NEW_KEY, &[host, device, &self.public_key])?;
        verify(&text, &proof, &key)
    }
}
/// The laptop's word that this is the phone's key now. The phone keeps its old
/// key until it has verified this.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyChanged {
    pub public_key: String,
    pub signature: String,
}
impl KeyChanged {
    /// `nonce` is the one of the request that is answered.
    pub fn sign<E: From<AuthError>>(
        public_key: &str,
        host: &str,
        device: &str,
        nonce: &[u8; 16],
        sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, E>,
    ) -> Result<Self, E> {
        let text = signed_text(KEY_CHANGED, &[host, device, &hex(nonce), public_key])?;
        Ok(Self {
            public_key: public_key.into(),
            signature: hex(&sign(text.as_bytes())?),
        })
    }
    /// The caller also compares `public_key` with the key it sent.
    pub fn verify(
        &self,
        host: &str,
        device: &str,
        nonce: &[u8; 16],
        host_key: &[u8],
    ) -> Result<(), AuthError> {
        let signature = unhex(&self.signature).ok_or(AuthError::Malformed)?;
        let fields = [host, device, &hex(nonce), &self.public_key];
        verify(&signed_text(KEY_CHANGED, &fields)?, &signature, host_key)
    }
}

/// The key a phone wants to approve with. Sending it gives no rights: the user
/// compares six digits first. The request that brings it is signed with the
/// device key, and `proof` with this one. Both have forms and texts of their own,
/// so neither key can be passed off as the other.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalKey {
    pub public_key: String,
    pub proof: String,
}
impl ApprovalKey {
    /// `sign` uses the approval key.
    pub fn new<E: From<AuthError>>(
        host: &str,
        device: &str,
        public_key: &[u8],
        sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, E>,
    ) -> Result<Self, E> {
        let public_key = hex(public_key);
        let text = signed_text(APPROVAL_KEY, &[host, device, &public_key])?;
        let proof = hex(&sign(text.as_bytes())?);
        Ok(Self { public_key, proof })
    }
    pub fn verify(&self, host: &str, device: &str) -> Result<(), AuthError> {
        let key = unhex(&self.public_key).ok_or(AuthError::Malformed)?;
        let proof = unhex(&self.proof).ok_or(AuthError::Malformed)?;
        let text = signed_text(APPROVAL_KEY, &[host, device, &self.public_key])?;
        verify(&text, &proof, &key)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalKeyState {
    /// No key was sent, or nobody answered in time.
    None,
    /// The user has to compare the digits on the laptop.
    Waiting,
    /// Approvals signed with this key count.
    Allowed,
    Refused,
    #[serde(other)]
    Unknown,
}
impl ApprovalKeyState {
    fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Waiting => "waiting",
            Self::Allowed => "allowed",
            Self::Refused => "refused",
            Self::Unknown => "unknown",
        }
    }
}
/// The laptop's word on a phone's approval key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalKeyStatus {
    pub state: ApprovalKeyState,
    /// The key it is about: the last one sent, while the laptop remembers it, or
    /// else the one that counts. None for `none`.
    pub public_key: Option<String>,
    /// While it waits: random, and chosen after the laptop had the key. So
    /// nobody can look for a key that gives certain digits.
    pub challenge: Option<String>,
    /// The key whose approvals count now, also while another one waits or after
    /// it was refused. Without one, the phone can delete a key it had before.
    pub allowed_key: Option<String>,
    pub signature: String,
}
impl ApprovalKeyStatus {
    /// `nonce` is the one of the request that is answered.
    pub fn signed<E: From<AuthError>>(
        mut self,
        host: &str,
        device: &str,
        nonce: &[u8; 16],
        sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, E>,
    ) -> Result<Self, E> {
        let text = self.text(host, device, nonce)?;
        self.signature = hex(&sign(text.as_bytes())?);
        Ok(self)
    }
    pub fn verify(
        &self,
        host: &str,
        device: &str,
        nonce: &[u8; 16],
        host_key: &[u8],
    ) -> Result<(), AuthError> {
        let signature = unhex(&self.signature).ok_or(AuthError::Malformed)?;
        verify(&self.text(host, device, nonce)?, &signature, host_key)
    }
    /// The six digits that both devices show while the key waits. Fails unless it
    /// is `own`, the key that this phone sent. `host_key` is the laptop's; both
    /// are in hex.
    pub fn digits(
        &self,
        host: &str,
        device: &str,
        own: &str,
        host_key: &str,
    ) -> Result<String, AuthError> {
        match (self.state, &self.public_key, &self.challenge) {
            (ApprovalKeyState::Waiting, Some(key), Some(challenge)) if key == own => {
                approval_digits(host, device, key, challenge, host_key)
            }
            _ => Err(AuthError::Malformed),
        }
    }
    fn text(&self, host: &str, device: &str, nonce: &[u8; 16]) -> Result<String, AuthError> {
        let fields = [
            host,
            device,
            &hex(nonce),
            self.state.name(),
            self.public_key.as_deref().unwrap_or("-"),
            self.challenge.as_deref().unwrap_or("-"),
            self.allowed_key.as_deref().unwrap_or("-"),
        ];
        signed_text(APPROVAL_KEY_STATUS, &fields)
    }
}
pub(crate) fn approval_digits(
    host: &str,
    device: &str,
    public_key: &str,
    challenge: &str,
    host_key: &str,
) -> Result<String, AuthError> {
    let fields = [host, device, public_key, challenge, host_key];
    Ok(six_digits(&signed_text(APPROVAL_DIGITS, &fields)?))
}
fn six_digits(text: &str) -> String {
    let hash = Sha256::digest(text);
    let number = hash[..8].iter().fold(0, |n, b| n << 8 | u64::from(*b));
    format!("{:06}", number % 1_000_000)
}

// ----------------------------------------------------------------- Pairing

/// What the laptop's QR code holds. It has no `Debug`, because of the secret.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingCode {
    pub version: u32,
    pub address: String,
    pub host_id: String,
    /// The laptop's key, which the phone pins.
    pub public_key: String,
    /// The pairing's own ID, and 32 random bytes that prove the phone saw this.
    pub id: String,
    pub secret: String,
}
/// The phone's answer to the code. It holds a proof made with the secret, not
/// the secret itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingRequest {
    /// The ID the phone chose for itself, so that it can still ask how the
    /// pairing went if the reply is lost.
    pub device: String,
    pub public_key: String,
    pub name: String,
    pub nonce: String,
    pub proof: String,
}
impl PairingRequest {
    pub fn new(
        code: &PairingCode,
        device: &str,
        public_key: &[u8],
        name: &str,
        nonce: [u8; 16],
    ) -> Result<Self, AuthError> {
        let mut request = Self {
            device: device.into(),
            public_key: hex(public_key),
            name: name.into(),
            nonce: hex(&nonce),
            proof: String::new(),
        };
        let secret = unhex(&code.secret).ok_or(AuthError::Malformed)?;
        let text = request.text(&code.host_id, &code.id)?;
        request.proof = hex(ring::hmac::sign(&Self::key(&secret), text.as_bytes()).as_ref());
        Ok(request)
    }
    /// Checks that the sender had the secret and nothing was changed on the way.
    pub fn verify(&self, secret: &[u8], host: &str, pairing: &str) -> Result<(), AuthError> {
        let proof = unhex(&self.proof).ok_or(AuthError::Malformed)?;
        let text = self.text(host, pairing)?;
        ring::hmac::verify(&Self::key(secret), text.as_bytes(), &proof)
            .map_err(|_| AuthError::BadSignature)
    }
    fn key(secret: &[u8]) -> ring::hmac::Key {
        ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret)
    }
    fn text(&self, host: &str, pairing: &str) -> Result<String, AuthError> {
        if !is_id(&self.device) || unhex(&self.nonce).is_none_or(|bytes| bytes.len() != 16) {
            return Err(AuthError::Malformed);
        }
        // A name can hold spaces and any script, so it is signed as hex.
        let name = hex(self.name.as_bytes());
        let fields = [
            host,
            pairing,
            &self.device,
            &self.public_key,
            &name,
            &self.nonce,
        ];
        signed_text(PAIRING, &fields)
    }
}
/// The laptop's reply. It is signed over the key the laptop received: whoever
/// passes messages between the two could otherwise pair a key of their own and
/// search for a nonce that makes both devices show the same digits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairingAnswer {
    pub nonce: String,
    pub signature: String,
}
impl PairingAnswer {
    pub fn sign<E: From<AuthError>>(
        request: &PairingRequest,
        host: &str,
        pairing: &str,
        nonce: [u8; 16],
        sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, E>,
    ) -> Result<Self, E> {
        let mut answer = Self {
            nonce: hex(&nonce),
            signature: String::new(),
        };
        let text = answer.text(PAIRING_ANSWER, request, host, pairing)?;
        answer.signature = hex(&sign(text.as_bytes())?);
        Ok(answer)
    }
    /// Checks the laptop's reply to `request` against its pinned key.
    pub fn verify(
        &self,
        request: &PairingRequest,
        host: &str,
        pairing: &str,
        public_key: &[u8],
    ) -> Result<(), AuthError> {
        let signature = unhex(&self.signature).ok_or(AuthError::Malformed)?;
        let text = self.text(PAIRING_ANSWER, request, host, pairing)?;
        verify(&text, &signature, public_key)
    }
    /// The six digits both devices show. `host_key` is the laptop's, in hex.
    pub fn digits(
        &self,
        request: &PairingRequest,
        host: &str,
        pairing: &str,
        host_key: &str,
    ) -> Result<String, AuthError> {
        let text = self.text(PAIRING_DIGITS, request, host, pairing)?;
        Ok(six_digits(&format!("{text}\n{host_key}")))
    }
    fn text(
        &self,
        purpose: &str,
        request: &PairingRequest,
        host: &str,
        pairing: &str,
    ) -> Result<String, AuthError> {
        let fields = [
            host,
            pairing,
            &request.device,
            &request.public_key,
            &request.nonce,
            &self.nonce,
        ];
        signed_text(purpose, &fields)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PairingState {
    /// The user hasn't answered on the laptop yet.
    Waiting,
    Allowed,
    Refused,
    Expired,
    #[serde(other)]
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingStatus {
    pub state: PairingState,
}
/// Accepts only what Tailscale Serve prints, in its one spelling, because the
/// phone and the laptop both sign it.
pub(crate) fn serve_address(input: &str) -> Result<String, String> {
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
/// Letters, digits and dashes, as in the UUIDs both apps make.
pub(crate) fn is_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
pub(crate) fn hex(bytes: &[u8]) -> String {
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
