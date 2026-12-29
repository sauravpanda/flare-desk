use crate::{
    contract::*,
    devices::Capability,
    note_request::asks_for_note,
    phone_folders::stop_answer,
    remote::{
        approval_view, conversation_of, folder_label, is_id, operation_key, unhex, withhold,
        ErrorCode, RemoteApprove, RemoteDeny, RemoteSubmit, ViewContext, WITHHELD,
    },
    runtime::Runtime,
    store::{defaults, validate_conversation, Store, OUTCOME_UNKNOWN},
    text_actions::{self, TextAction},
    tools::{self, Action, Folder, Stop},
};
use std::{
    collections::HashSet,
    sync::{atomic::Ordering, Arc, Mutex},
};
use tokio::sync::{mpsc, watch};

pub struct Host {
    pub store: Mutex<Store>,
    runtime: Arc<dyn Runtime>,
    cancel: Mutex<Option<(String, watch::Sender<bool>)>>,
    fault: Mutex<Option<String>>,
    // Set when the host, not the user, stops work (e.g. a mobile app leaving the
    // foreground). The task then ends interrupted with this explanation.
    interrupt_reason: Mutex<Option<String>>,
    // Tasks whose write is on its way to the disk. A write that outlives its
    // time limit can't be stopped, so it stays here until it really ends.
    writing: Arc<Mutex<HashSet<String>>>,
    /// Holds the next write back until released, under a shorter time limit.
    #[cfg(test)]
    hold_write: Mutex<Option<(std::time::Duration, std::sync::mpsc::Receiver<()>)>>,
    #[cfg(all(target_os = "macos", any(test, debug_assertions)))]
    mail: std::sync::OnceLock<mail::Mailbox>,
}
/// Marks a task's write as under way until the write itself ends, however long
/// that takes and however it ends.
struct Writing(Arc<Mutex<HashSet<String>>>, String);
impl Writing {
    fn start(writes: &Arc<Mutex<HashSet<String>>>, task_id: &str) -> Self {
        writes.lock().unwrap().insert(task_id.into());
        Self(writes.clone(), task_id.into())
    }
}
impl Drop for Writing {
    fn drop(&mut self) {
        self.0.lock().unwrap().remove(&self.1);
    }
}
/// What a phone's decision finds.
#[derive(Clone, Copy, PartialEq)]
enum Open {
    Pending,
    /// This very decision was stored before.
    Repeated,
}
fn decided_by(device: &str, operation: &str) -> Result<DecidedBy, ErrorCode> {
    if !is_id(operation) {
        return Err(ErrorCode::Invalid);
    }
    Ok(DecidedBy {
        device: device.into(),
        operation: operation.into(),
        request: None,
    })
}
/// Why a task wasn't started: in words for the user here, and as a code for a
/// phone, which gets no words that could name something private.
#[derive(Debug)]
struct Refusal(ErrorCode, String);
impl Refusal {
    fn new(code: ErrorCode, message: &str) -> Self {
        Self(code, message.into())
    }
}
impl From<String> for Refusal {
    fn from(message: String) -> Self {
        Self(ErrorCode::Unavailable, message)
    }
}
impl From<&str> for Refusal {
    fn from(message: &str) -> Self {
        Self::new(ErrorCode::Unavailable, message)
    }
}
/// Whether a worker keeps going after a step, or the task has settled.
enum Flow {
    Continue,
    Done,
}
const TOOLS_DISABLED: &str = "Unknown or unauthorized tool rejected; tools are disabled for this task. Share a folder to enable them.";
const NO_ERROR_WITH_MAIL: &str = "The model couldn’t finish this answer. What it reported isn’t shown, because it may repeat your mail. Check the model in Settings, then retry.";
/// Told to the model.
const READ_ONLY: &str = "Notes can't be proposed for this message. Answer in plain text instead.";
const STILL_WRITING: &str = "Flare Desk is still trying to write a note. Try again in a moment. If this doesn't change, quit and reopen Flare Desk.";
const OVER_BUDGET: &str = "Task exceeds the supported input or step budget.";
const NEEDS_REVIEW: &str =
    "Say whether the last action was saved before continuing this conversation.";
const NO_TOOLS_WITH_MAIL: &str = "The model asked for a tool instead of answering. No tools are offered with your mail, and nothing was run.";
const MAIL_OR_FOLDER: &str = "This conversation has used your mail, so it can’t use a folder. Start a new conversation for the folder.";
const NO_TOOLS_WITH_TEXT: &str = "The model asked for a tool instead of answering. No tools are offered with your text, and nothing was run.";
const NO_ANSWER_ABOUT_TEXT: &str =
    "The model gave no answer about your text. Try again, or use another model.";
const NO_NOTE_OF_TEXT: &str = "Answers from a conversation about a text that somebody else may have written can’t be saved as notes.";
const TEXT_OR_FOLDER: &str = "This conversation is about a text that somebody else may have written, so it can’t use a folder. Start a new conversation for the folder.";
/// A model that an HTTP server runs doesn't say how much it can read.
const USUAL_TEXT_CONTEXT: usize = 2048;
const NO_NOTE_OF_MAIL: &str =
    "Answers from a conversation that used your mail can’t be saved as notes.";
const NO_TOOLS_OFFERED: &str = "The model asked for a tool instead of answering. Flare Desk had already read the file you named, so no tools were offered and nothing was run.";
/// Told to the model when it proposes a note before reading anything.
pub const NOTE_NEEDS_READ: &str = "No note was proposed: nothing has been read in this conversation. Read or search the files first, then write the note from what you read. If the user gave you the note's content themselves, propose it again as it is.";
/// The host's one nudge when a reply describes a call but makes none.
pub const NUDGE: &str = "You described using a tool but made no call. If you need it, reply with only its <tool_call> block now; otherwise answer the user from the tool results above.";
impl Host {
    pub fn new(mut store: Store, runtime: Arc<dyn Runtime>) -> Result<Arc<Self>, String> {
        store.recover()?;
        Ok(Arc::new(Self {
            store: Mutex::new(store),
            runtime,
            cancel: Mutex::new(None),
            fault: Mutex::new(None),
            interrupt_reason: Mutex::new(None),
            writing: Arc::default(),
            #[cfg(test)]
            hold_write: Mutex::new(None),
            #[cfg(all(target_os = "macos", any(test, debug_assertions)))]
            mail: Default::default(),
        }))
    }
    pub fn snapshot(&self) -> Result<Snapshot, String> {
        self.healthy()?;
        self.store.lock().unwrap().snapshot()
    }
    /// Fails once storage has failed: what it holds may then be behind what
    /// really happened.
    pub fn healthy(&self) -> Result<(), String> {
        self.fault.lock().unwrap().clone().map_or(Ok(()), Err)
    }
    /// Capabilities of the runtime the saved settings select.
    pub fn capabilities(&self) -> Result<Capabilities, String> {
        let settings = self.snapshot()?.settings;
        Ok(self.runtime.capabilities_for(&settings))
    }
    pub fn submit(self: &Arc<Self>, input: Submit) -> Result<Task, String> {
        let budget = if input.grant_id.is_some() {
            Budget::with_tools()
        } else {
            Budget::default()
        };
        self.submit_budget(input, budget)
    }
    fn submit_budget(self: &Arc<Self>, input: Submit, budget: Budget) -> Result<Task, String> {
        // Registration and durable submission are serialized; no duplicate worker.
        let mut cancel = self.cancel.lock().unwrap();
        let mut store = self.store.lock().unwrap();
        let snapshot = store.snapshot()?;
        if let Some(existing) = snapshot
            .tasks
            .iter()
            .find(|t| t.idempotency_key == input.idempotency_key)
        {
            return Ok(existing.clone());
        }
        self.start(
            &mut cancel,
            &mut store,
            &snapshot,
            input,
            budget,
            None,
            false,
        )
        .map_err(|Refusal(_, message)| message)
    }
    /// Starts the task a paired phone asked for, or returns the one it already
    /// started with this operation. The phone brings one message; the history
    /// and the settings are this device's own. A folder has to be allowed for it.
    /// `allowed` is asked under the locks that the task is stored under.
    #[cfg_attr(any(mobile, not(debug_assertions)), allow(dead_code))] // For the gateway.
    pub fn submit_remote(
        self: &Arc<Self>,
        device: &str,
        request: &RemoteSubmit,
        allowed: impl FnOnce(&Store) -> Result<(), ErrorCode>,
    ) -> Result<Task, ErrorCode> {
        let unavailable = |_: String| ErrorCode::Unavailable;
        request.validate()?;
        let mut cancel = self.cancel.lock().unwrap();
        let mut store = self.store.lock().unwrap();
        allowed(&store)?;
        let origin = RemoteOrigin {
            device: device.into(),
            request_hash: request.hash(),
        };
        let key = operation_key(&request.operation_id);
        // A phone may send many of these, so the whole history is never read,
        // and nothing of it before the answers that need only a look.
        if let Some(existing) = store.task_by_key(&key).map_err(unavailable)? {
            // The user has asked for their mail there since. To a phone, that is
            // the same as if they had deleted it.
            if store
                .used_mail(&existing.conversation_id)
                .map_err(unavailable)?
            {
                return Err(ErrorCode::Deleted);
            }
            // Whichever phone it is now: the one that asked may have paired again.
            let asked = existing.remote.as_ref().map(|r| &r.request_hash);
            return if asked == Some(&origin.request_hash) {
                Ok(existing)
            } else {
                Err(ErrorCode::OperationMismatch)
            };
        }
        let id = match &request.conversation_id {
            Some(id) => id.clone(),
            None => conversation_of(&key),
        };
        // One where the user asked for their mail looks the same to a phone, also
        // while the laptop is busy.
        if store.is_deleted(&id).map_err(unavailable)?
            || store.used_mail(&id).map_err(unavailable)?
        {
            return Err(ErrorCode::Deleted);
        }
        self.healthy().map_err(unavailable)?;
        if cancel.is_some() || store.has_active().map_err(unavailable)? {
            return Err(ErrorCode::Busy);
        }
        // Enough for `start`: no task of another conversation is active.
        let snapshot = store.snapshot_of(&id).map_err(unavailable)?;
        let stored = snapshot.conversations.iter().find(|c| c.id == id);
        let mut conversation = match (stored, &request.conversation_id) {
            (Some(stored), Some(_)) => stored.clone(),
            (None, Some(_)) => return Err(ErrorCode::NotFound),
            // Its task is gone, but this operation did start it.
            (Some(_), None) => return Err(ErrorCode::OperationMismatch),
            (None, None) => Conversation {
                id,
                title: request.text.trim().chars().take(48).collect(),
                messages: Vec::new(),
                updated_at: 0,
            },
        };
        if let Some(folder) = &request.folder_id {
            // One answer for every folder it may not use, so that it doesn't
            // learn which ones exist.
            let device = store.device_record(device).map_err(unavailable)?;
            let folders = device.map(|device| store.folders_of(&device)).transpose();
            let mut folders = folders.map_err(unavailable)?.unwrap_or_default();
            folders.retain(|grant| grant.id == *folder && Folder::open(grant).is_ok());
            if folders.is_empty() {
                return Err(ErrorCode::Forbidden);
            }
        }
        if conversation.messages.last().map(|m| &m.id) != request.after.as_ref() {
            return Err(ErrorCode::ConversationChanged);
        }
        let message = Message {
            phone: Some(device.into()),
            ..Message::new("user", request.text.clone())
        };
        conversation.messages.push(message);
        conversation.updated_at = now();
        let input = Submit {
            idempotency_key: key,
            conversation,
            settings: snapshot.settings.clone(),
            retry_of: None,
            grant_id: request.folder_id.clone(),
        };
        let budget = match input.grant_id {
            Some(_) => Budget::with_tools(),
            None => Budget::default(),
        };
        self.start(
            &mut cancel,
            &mut store,
            &snapshot,
            input,
            budget,
            Some(origin),
            false,
        )
        .map_err(|Refusal(code, _)| code)
    }
    /// The checks and the first commit of every task that a model works on,
    /// whoever asked for it. The caller holds both locks and has looked for a
    /// task with the same key.
    fn start(
        self: &Arc<Self>,
        cancel: &mut Option<(String, watch::Sender<bool>)>,
        store: &mut Store,
        snapshot: &Snapshot,
        mut input: Submit,
        mut budget: Budget,
        remote: Option<RemoteOrigin>,
        mail: bool,
    ) -> Result<Task, Refusal> {
        // Who wrote the question decides, not who clicked: retrying a phone's
        // message here still runs the phone's words.
        if remote.is_none() {
            keep_authors(&mut input.conversation, snapshot);
        }
        text_actions::show_all(&mut input.conversation);
        text_actions::check_again(&mut input.conversation, true);
        let asked = question(&input.conversation).map(|i| &input.conversation.messages[i]);
        let retried = snapshot
            .tasks
            .iter()
            .find(|t| Some(&t.id) == input.retry_of.as_ref());
        let limited = remote.is_some()
            || asked.is_some_and(|m| m.phone.is_some())
            || retried.is_some_and(|t| t.limited);
        // `submit_remote` has asked whether the phone may use its folder. A retry
        // on this device gets none.
        if limited && remote.is_none() {
            input.grant_id = None;
            budget = Budget::default();
        }
        let mail = mail && !limited;
        let used_mail = uses_mail(&snapshot.tasks, &input.conversation.id);
        // An answer from mail may repeat what a stranger wrote, and later
        // answers too. So a model that can see it never gets a folder's tools.
        if (mail || used_mail) && input.grant_id.is_some() {
            return Err(MAIL_OR_FOLDER.into());
        }
        if input.grant_id.is_some() && text_actions::latest(&input.conversation).is_some() {
            return Err(TEXT_OR_FOLDER.into());
        }
        if self.fault.lock().unwrap().is_some() {
            return Err(
                "Storage failed. Restart after repairing storage before submitting more work."
                    .into(),
            );
        }
        if cancel.is_some() || snapshot.tasks.iter().any(|t| t.state.active()) {
            return Err(Refusal::new(
                ErrorCode::Busy,
                "A task is already running on this device.",
            ));
        }
        validate_conversation(&input.conversation)?;
        crate::runtime::endpoint(&input.settings.endpoint)?;
        // Without a grant a task is one model step and no tools, as before.
        let plain = input.grant_id.is_none() && (budget.model_steps != 1 || budget.tool_calls != 0);
        if input.idempotency_key.is_empty()
            || plain
            || budget.model_steps == 0
            || budget.model_steps > MAX_MODEL_STEPS
            || budget.tool_calls > MAX_TOOL_CALLS
        {
            return Err(OVER_BUDGET.into());
        }
        let bytes = serde_json::to_vec(&input).map_err(|_| "Invalid input")?;
        if bytes.len() > budget.input_bytes {
            return Err(Refusal::new(ErrorCode::TooLarge, OVER_BUDGET));
        }
        if let Some(grant_id) = &input.grant_id {
            // The grant is checked here and again before every call: a
            // revocation between the two rejects the call, not just the task.
            let grant = store.grant(grant_id)?;
            if grant.device != store.device {
                return Err("That folder was shared on another device.".into());
            }
            Folder::open(&grant)?;
            let capabilities = self.runtime.capabilities_for(&input.settings);
            if !capabilities.tools {
                let note = capabilities
                    .tools_note
                    .unwrap_or_else(|| "The selected runtime does not support tools.".into());
                return Err(Refusal(ErrorCode::FoldersUnavailable, note));
            }
        }
        if snapshot
            .tasks
            .iter()
            .any(|t| t.conversation_id == input.conversation.id && t.needs_review)
        {
            return Err(Refusal::new(ErrorCode::Busy, NEEDS_REVIEW));
        }
        if snapshot.tasks.iter().any(|t| {
            t.conversation_id == input.conversation.id && t.state == Status::WaitingForApproval
        }) {
            return Err(Refusal::new(
                ErrorCode::Busy,
                "Approve or deny the pending action before continuing this conversation.",
            ));
        }
        let attempt = if let Some(previous) = &input.retry_of {
            let t = snapshot
                .tasks
                .iter()
                .find(|t| &t.id == previous)
                .ok_or("Retry task not found")?;
            if t.conversation_id != input.conversation.id
                || t.needs_review
                || !matches!(
                    t.state,
                    Status::Interrupted | Status::Failed | Status::Cancelled
                )
                || t.attempt >= 3
                || snapshot
                    .tasks
                    .iter()
                    .any(|child| child.retry_of.as_ref() == Some(previous))
            {
                return Err("This task cannot be retried; retry budget is three attempts.".into());
            }
            t.attempt + 1
        } else {
            1
        };
        let mut conversation = input.conversation;
        if conversation.messages.last().map(|m| m.role.as_str()) != Some("user") {
            return Err("A task must end with a user message.".into());
        }
        let assistant = Message {
            interrupted: true,
            ..Message::new("assistant", String::new())
        };
        let mut task = Task {
            version: VERSION,
            id: id(),
            owner_device: store.device.clone(),
            conversation_id: conversation.id.clone(),
            assistant_id: assistant.id.clone(),
            idempotency_key: input.idempotency_key,
            retry_of: input.retry_of,
            attempt,
            state: Status::Queued,
            step_id: id(),
            sequence: 0,
            budget,
            cancellation: "none".into(),
            needs_review: false,
            error: None,
            settings: input.settings,
            grant_id: input.grant_id,
            model_steps_used: 0,
            tool_calls_used: 0,
            nudged: false,
            note_refused: false,
            direct: false,
            review: None,
            remote,
            limited,
            mail,
            cleared: Vec::new(),
        };
        conversation.messages.push(assistant);
        store.save(&mut task, Some(&conversation), "submitted")?;
        let rx = self.register(cancel, &task.id);
        let output = task.clone();
        self.spawn(task, conversation, rx, None);
        Ok(output)
    }
    fn register(
        &self,
        cancel: &mut Option<(String, watch::Sender<bool>)>,
        task_id: &str,
    ) -> watch::Receiver<bool> {
        let (tx, rx) = watch::channel(false);
        *cancel = Some((task_id.to_string(), tx));
        *self.interrupt_reason.lock().unwrap() = None;
        rx
    }
    /// Worker is owned by the native host, not a webview promise/subscription.
    fn spawn(
        self: &Arc<Self>,
        task: Task,
        conversation: Conversation,
        rx: watch::Receiver<bool>,
        approval: Option<Approval>,
    ) {
        let host = self.clone();
        tauri::async_runtime::spawn(async move {
            let (id, worker) = (task.id.clone(), host.clone());
            // On its own, so that a crash of it ends here.
            let work = tauri::async_runtime::spawn(async move {
                worker.run(task, conversation, rx, approval).await
            });
            let ended = work.await.unwrap_or_else(|_| host.crashed(&id));
            if let Err(error) = ended {
                *host.fault.lock().unwrap() = Some(error);
            }
            *host.cancel.lock().unwrap() = None;
        });
    }
    /// Settles a task whose worker crashed, so that the next one can begin.
    fn crashed(&self, task_id: &str) -> Result<(), String> {
        // Each of these holds a whole value at any time, and the database takes
        // back what wasn't finished. Without this, every later use would crash.
        self.store.clear_poison();
        self.cancel.clear_poison();
        self.fault.clear_poison();
        self.interrupt_reason.clear_poison();
        self.writing.clear_poison();
        let mut store = self.store.lock().unwrap();
        let task = store.task(task_id)?;
        if !task.state.active() {
            return Ok(());
        }
        let why = "Something went wrong in Flare Desk, so there is no full answer. Try again.";
        store.abandon(task, "unknown-after-crash", why)
    }
    /// Whether a worker is carrying out a task, so another would be refused.
    #[cfg_attr(not(debug_assertions), allow(dead_code))] // For the gateway.
    pub fn busy(&self) -> bool {
        self.cancel.lock().unwrap().is_some()
    }
    pub fn cancel(&self, task_id: &str) -> Result<(), String> {
        self.cancel_if(task_id, |_| Ok(()))
    }
    /// Cancels if `allowed` agrees. It is asked under the lock that the change
    /// is made under, so its answer can't be out of date.
    pub fn cancel_if(
        &self,
        task_id: &str,
        allowed: impl FnOnce(&Store) -> Result<(), String>,
    ) -> Result<(), String> {
        let cancel = self.cancel.lock().unwrap();
        let mut store = self.store.lock().unwrap();
        allowed(&store)?;
        let mut task = store.task(task_id)?;
        if task.state == Status::WaitingForApproval && !task.needs_review {
            // Stopping a paused task expires what it was waiting for.
            let mut c = store.conversation(&task.conversation_id)?;
            transition(&mut task, Status::Cancelled)?;
            let mut expired = Vec::new();
            for mut approval in store.approvals_for(task_id)? {
                if approval.state == "pending" {
                    approval.state = "expired".into();
                    approval.decided_at = Some(now());
                    c.messages.push(Message::write_result(
                        &approval_call(&approval),
                        "The task was stopped before this action was approved; nothing was written.".into(),
                        false,
                    ));
                    expired.push(approval);
                }
            }
            return match expired.first() {
                Some(approval) => {
                    store.save_with_approval(&mut task, Some(&c), "cancelled", None, approval)
                }
                None => store.save(&mut task, Some(&c), "cancelled"),
            };
        }
        if !task.state.active() {
            return Ok(());
        }
        if task.state != Status::Cancelling {
            transition(&mut task, Status::Cancelling)?;
            task.cancellation = "requested".into();
            store.save(&mut task, None, "cancel-requested")?;
        }
        if let Some((id, tx)) = cancel.as_ref() {
            if id == task_id {
                let _ = tx.send(true);
            }
        }
        Ok(())
    }
    /// Stops the executing task without the user asking, e.g. when a mobile OS
    /// is about to suspend the app. Cancellation intent commits synchronously, so
    /// if the process is then killed, restart recovery still marks the task
    /// interrupted. Either way the partial output is kept and retry is explicit.
    #[cfg_attr(desktop, allow(dead_code))] // Desktop keeps working when closed.
    pub fn interrupt(&self, reason: &str) -> Result<(), String> {
        let executing = self
            .cancel
            .lock()
            .unwrap()
            .as_ref()
            .map(|(id, _)| id.clone());
        let Some(task_id) = executing else {
            return Ok(());
        };
        *self.interrupt_reason.lock().unwrap() = Some(reason.into());
        self.cancel(&task_id)
    }
    /// What "Save as note" would write for an answer: the answer's text and
    /// the files its task really read or matched, from the recorded tool
    /// results (never from the model's words), under a name taken from the
    /// question. The user edits both before anything is proposed.
    pub fn note_draft(
        &self,
        conversation_id: &str,
        message_id: &str,
        grant_id: &str,
    ) -> Result<NoteDraft, String> {
        let store = self.store.lock().unwrap();
        let c = store.conversation(conversation_id)?;
        if uses_mail(&store.snapshot_of(conversation_id)?.tasks, conversation_id) {
            return Err(NO_NOTE_OF_MAIL.into());
        }
        if text_actions::latest(&c).is_some() {
            return Err(NO_NOTE_OF_TEXT.into());
        }
        let (answer, question, sources) = answer_in(&c, message_id)?;
        let answered = c.messages.iter().find(|m| m.id == message_id);
        let partly = answered.and_then(|m| m.partly_read.as_deref());
        let grant = source_grant(&store, &c, message_id, grant_id, &sources)?;
        let folder = Folder::open(&grant)?;
        let path = default_note_path(&question);
        Ok(NoteDraft {
            exists: folder.version(&path)?.is_some(),
            grant_id: grant.id,
            folder: grant.label,
            path,
            content: note_text(&answer, &sources, partly),
            sources,
            cut_off: answered.is_some_and(|m| m.cut_off),
        })
    }
    /// Saves a finished answer as a note the user asked for. The host, not
    /// the model, prepares it; it then takes the one way files are written:
    /// an approval bound to the file's current version, and the same write.
    /// No model is needed, so it works with none loaded.
    pub fn save_note(self: &Arc<Self>, input: SaveNote) -> Result<Task, String> {
        let cancel = self.cancel.lock().unwrap();
        let mut store = self.store.lock().unwrap();
        let snapshot = store.snapshot()?;
        if let Some(existing) = snapshot
            .tasks
            .iter()
            .find(|t| t.idempotency_key == input.idempotency_key)
        {
            return Ok(existing.clone());
        }
        if self.fault.lock().unwrap().is_some() {
            return Err(
                "Storage failed. Restart after repairing storage before submitting more work."
                    .into(),
            );
        }
        if uses_mail(&snapshot.tasks, &input.conversation_id) {
            return Err(NO_NOTE_OF_MAIL.into());
        }
        if input.idempotency_key.is_empty() {
            return Err("Task exceeds the supported input or step budget.".into());
        }
        if cancel.is_some() || snapshot.tasks.iter().any(|t| t.state.active()) {
            return Err("A task is already running on this device.".into());
        }
        if snapshot
            .tasks
            .iter()
            .any(|t| t.conversation_id == input.conversation_id && t.needs_review)
        {
            return Err(NEEDS_REVIEW.into());
        }
        if snapshot.tasks.iter().any(|t| {
            t.conversation_id == input.conversation_id && t.state == Status::WaitingForApproval
        }) {
            return Err(
                "Approve or deny the pending action before continuing this conversation.".into(),
            );
        }
        let mut c = store.conversation(&input.conversation_id)?;
        if text_actions::latest(&c).is_some() {
            return Err(NO_NOTE_OF_TEXT.into());
        }
        let (_, _, sources) = answer_in(&c, &input.message_id)?;
        let grant = source_grant(&store, &c, &input.message_id, &input.grant_id, &sources)?;
        if grant.id != input.grant_id {
            return Err(format!(
                "This answer was read from \"{}\"; the note belongs there, beside its sources.",
                grant.label
            ));
        }
        if grant.device != store.device {
            return Err("That folder was shared on another device.".into());
        }
        let folder = Folder::open(&grant)?;
        if input.content.trim().is_empty() {
            return Err("The note is empty; nothing to save.".into());
        }
        // The same call a model would make, checked by the same rules (path,
        // extension, size) and recorded as the host's, so the approval, the
        // write and the transcript take their usual shape.
        let call = ToolCall {
            id: id(),
            name: "write_note".into(),
            arguments: serde_json::json!({
                "path": input.path.trim(),
                "content": input.content.trim_end(),
            }),
        };
        let Action::WriteNote { path, content } = tools::parse(&call)? else {
            unreachable!("write_note parses to a note");
        };
        let mut request = Message::new("assistant", format!("Save this answer as a note: {path}"));
        request.name = Some(HOST_NOTE.into());
        request.tool_calls = Some(vec![call.clone()]);
        let mut task = Task {
            version: VERSION,
            id: id(),
            owner_device: store.device.clone(),
            conversation_id: c.id.clone(),
            assistant_id: request.id.clone(),
            idempotency_key: input.idempotency_key,
            retry_of: None,
            attempt: 1,
            state: Status::Queued,
            step_id: id(),
            sequence: 0,
            budget: Budget::with_tools(),
            cancellation: "none".into(),
            needs_review: false,
            error: None,
            settings: snapshot.settings.clone(),
            grant_id: Some(grant.id.clone()),
            model_steps_used: 0,
            tool_calls_used: 1,
            nudged: false,
            note_refused: false,
            direct: true,
            review: None,
            remote: None,
            limited: false,
            mail: false,
            cleared: Vec::new(),
        };
        // Validated before anything is stored: a bad path or a changed file
        // is an error to the user, not a task.
        let approval = Approval {
            cut_off: c
                .messages
                .iter()
                .any(|m| m.id == input.message_id && m.cut_off),
            ..proposal(&task, &call, &grant, &folder, &path, &content)?
        };
        c.messages.push(request);
        store.save(&mut task, Some(&c), "submitted")?;
        transition(&mut task, Status::Running)?;
        transition(&mut task, Status::WaitingForApproval)?;
        store.save_with_approval(&mut task, Some(&c), "approval-requested", None, &approval)?;
        Ok(task)
    }
    /// Shares a folder with the file tools on this device.
    pub fn grant_folder(&self, path: &str) -> Result<Grant, String> {
        let (root, label) = tools::grant_root(path)?;
        let mut store = self.store.lock().unwrap();
        let root = root.to_string_lossy().into_owned();
        // Sharing a folder that is already shared is the same grant, not a
        // second one: tasks and notes keep pointing at one id.
        if let Some(existing) = active_grant_for(&store, &root)? {
            return Ok(existing);
        }
        let grant = Grant {
            id: id(),
            device: store.device.clone(),
            root,
            label,
            created_at: now(),
            revoked_at: None,
        };
        store.save_grant(&grant)?;
        Ok(grant)
    }
    /// Revokes a grant. Calls already queued against it are rejected when they
    /// reach the executor; a pending approval fails when applied.
    pub fn revoke_grant(&self, grant_id: &str) -> Result<(), String> {
        let mut store = self.store.lock().unwrap();
        let mut grant = store.grant(grant_id)?;
        if grant.device != store.device {
            return Err("That folder was shared on another device.".into());
        }
        if grant.revoked_at.is_none() {
            grant.revoked_at = Some(now());
            store.save_grant(&grant)?;
        }
        Ok(())
    }
    /// Takes a pending approval and its waiting task. The caller holds the host
    /// locks until the decision is stored, so
    /// a decision is made once, on the owning device, with no worker running.
    fn decide(store: &Store, approval_id: &str) -> Result<(Approval, Task, Conversation), String> {
        let approval = store.approval(approval_id)?;
        let task = store.task(&approval.task_id)?;
        if task.state != Status::WaitingForApproval || task.needs_review {
            return Err("This task is not waiting for approval.".into());
        }
        if approval.state != "pending" {
            return Err("This action was already decided.".into());
        }
        if approval.device != store.device {
            return Err("Approve this action on the device that proposed it.".into());
        }
        let c = store.conversation(&task.conversation_id)?;
        Ok((approval, task, c))
    }
    /// Approves the action and resumes the task. The approval and the state
    /// change commit together; the executor re-checks the binding before writing.
    pub fn approve(self: &Arc<Self>, approval_id: &str) -> Result<(), String> {
        let mut cancel = self.cancel.lock().unwrap();
        if cancel.is_some() {
            return Err("A task is already running on this device.".into());
        }
        // A late write could otherwise land on top of the one approved now.
        if !self.writing.lock().unwrap().is_empty() {
            return Err(STILL_WRITING.into());
        }
        let mut store = self.store.lock().unwrap();
        let decided = Self::decide(&store, approval_id)?;
        self.carry_out(&mut cancel, &mut store, decided, None)
    }
    fn carry_out(
        self: &Arc<Self>,
        cancel: &mut Option<(String, watch::Sender<bool>)>,
        store: &mut Store,
        (mut approval, mut task, c): (Approval, Task, Conversation),
        by: Option<DecidedBy>,
    ) -> Result<(), String> {
        approval.state = "approved".into();
        approval.decided_at = Some(now());
        approval.decided_by = by;
        transition(&mut task, Status::Running)?;
        store.save_with_approval(&mut task, None, "approved", None, &approval)?;
        let rx = self.register(cancel, &task.id);
        self.spawn(task, c, rx, Some(approval));
        Ok(())
    }
    /// Denies the action: nothing runs, the task ends cancelled, and the model
    /// is told why in the conversation record.
    pub fn deny(&self, approval_id: &str) -> Result<(), String> {
        let _cancel = self.cancel.lock().unwrap();
        let mut store = self.store.lock().unwrap();
        let decided = Self::decide(&store, approval_id)?;
        Self::turn_down(&mut store, decided, None)
    }
    fn turn_down(
        store: &mut Store,
        (mut approval, mut task, mut c): (Approval, Task, Conversation),
        by: Option<DecidedBy>,
    ) -> Result<(), String> {
        approval.state = "denied".into();
        approval.decided_at = Some(now());
        approval.decided_by = by;
        transition(&mut task, Status::Cancelled)?;
        c.messages.push(Message::write_result(
            &approval_call(&approval),
            "The user denied this action; nothing was written.".into(),
            false,
        ));
        store.save_with_approval(&mut task, Some(&c), "denied", None, &approval)
    }
    /// Approves a new note for a paired phone, and returns the task. Every rule
    /// about what a phone may approve is checked here, under the locks that the
    /// decision is stored under, so nothing it depends on can change in between.
    /// `allowed` is asked first, under the same locks. `recent` says whether
    /// something signed at a time still counts. An exact repeat of the request that
    /// was accepted needs only `allowed`: what changed since then can't make a
    /// note that was written look refused.
    #[cfg_attr(any(mobile, not(debug_assertions)), allow(dead_code))] // For the gateway.
    pub fn approve_remote(
        self: &Arc<Self>,
        device: &str,
        approval_id: &str,
        request: &RemoteApprove,
        allowed: impl FnOnce(&Store) -> Result<(), ErrorCode>,
        recent: impl FnOnce(u64) -> bool,
    ) -> Result<String, ErrorCode> {
        let unavailable = |_: String| ErrorCode::Unavailable;
        let mut by = decided_by(device, &request.operation_id)?;
        by.request = Some(request.hash());
        let mut cancel = self.cancel.lock().unwrap();
        let mut store = self.store.lock().unwrap();
        allowed(&store)?;
        let (open, approval, task) = Self::open_approval(&store, approval_id, &by, true)?;
        if open == Open::Repeated {
            return Ok(task.id);
        }
        let phone = store.device_record(device).map_err(unavailable)?;
        let phone = phone.filter(|phone| phone.may(Capability::Approve));
        let phone = phone.ok_or(ErrorCode::Forbidden)?;
        let grant = task.grant_id.as_ref().map(|id| store.grant(id));
        let grant = grant.transpose().map_err(unavailable)?;
        // There is no other key that could do instead.
        let key = phone.approval_key.as_deref().and_then(unhex);
        let context = ViewContext {
            grant: grant.as_ref(),
            may_approve: key.is_some(),
            ..ViewContext::default()
        };
        let stored = approval_view(&approval, &task, context);
        let (None, Some(key), Some(grant)) = (stored.laptop_only, key, &grant) else {
            return Err(ErrorCode::Forbidden);
        };
        if request.binding != approval.binding {
            return Err(ErrorCode::ApprovalChanged);
        }
        let folder = folder_label(&store.grants().map_err(unavailable)?, grant);
        request
            .verify(&store.device, device, &folder, &stored, &key)
            .map_err(|_| ErrorCode::Invalid)?;
        // Whoever kept a signature can't use it later.
        if !recent(request.time) {
            return Err(ErrorCode::SignatureExpired);
        }
        self.healthy().map_err(unavailable)?;
        if cancel.is_some() || !self.writing.lock().unwrap().is_empty() {
            return Err(ErrorCode::Busy);
        }
        let decided = Self::decide(&store, approval_id).map_err(|_| ErrorCode::Forbidden)?;
        self.carry_out(&mut cancel, &mut store, decided, Some(by))
            .map_err(unavailable)?;
        Ok(task.id)
    }
    /// Denies an action for a paired phone, and returns the task. Nothing is
    /// written, so any phone that may stop the task may do this.
    #[cfg_attr(any(mobile, not(debug_assertions)), allow(dead_code))] // For the gateway.
    pub fn deny_remote(
        &self,
        device: &str,
        approval_id: &str,
        request: &RemoteDeny,
        allowed: impl FnOnce(&Store) -> Result<(), ErrorCode>,
    ) -> Result<String, ErrorCode> {
        let unavailable = |_: String| ErrorCode::Unavailable;
        let by = decided_by(device, &request.operation_id)?;
        let _cancel = self.cancel.lock().unwrap();
        let mut store = self.store.lock().unwrap();
        allowed(&store)?;
        let (open, approval, task) = Self::open_approval(&store, approval_id, &by, false)?;
        if request.binding != approval.binding {
            return Err(ErrorCode::ApprovalChanged);
        }
        if open == Open::Repeated {
            return Ok(task.id);
        }
        let decided = Self::decide(&store, approval_id).map_err(|_| ErrorCode::Forbidden)?;
        Self::turn_down(&mut store, decided, Some(by)).map_err(unavailable)?;
        Ok(task.id)
    }
    /// The approval a phone wants to decide, unless it already did. A decision
    /// counts as repeated only from the same phone, with the same operation and
    /// the same answer, and an approval only if the whole request is the same.
    fn open_approval(
        store: &Store,
        id: &str,
        by: &DecidedBy,
        approve: bool,
    ) -> Result<(Open, Approval, Task), ErrorCode> {
        let unavailable = |_: String| ErrorCode::Unavailable;
        let approval = store.find_approval(id).map_err(unavailable)?;
        let approval = approval.ok_or(ErrorCode::NotFound)?;
        let task = store.task(&approval.task_id).map_err(unavailable)?;
        if store
            .used_mail(&task.conversation_id)
            .map_err(unavailable)?
        {
            return Err(ErrorCode::NotFound);
        }
        if approval.state == "pending" {
            return Ok((Open::Pending, approval, task));
        }
        let approved = matches!(&*approval.state, "approved" | "applied" | "failed");
        let same = if approve {
            approved
        } else {
            approval.state == "denied"
        };
        if same && approval.decided_by.as_ref() == Some(by) {
            Ok((Open::Repeated, approval, task))
        } else {
            Err(ErrorCode::AlreadyDecided)
        }
    }
    /// Looks at the file of an action whose outcome is unknown and says what is
    /// there. Reads only, and only inside a live grant, through the same path
    /// and symlink checks as the write. The user decides what it means.
    pub async fn check_action(&self, task_id: &str) -> Result<ActionCheck, String> {
        let unavailable = |message: String| ActionCheck {
            status: CheckStatus::Unavailable,
            message,
        };
        let (approval, grant) = {
            let store = self.store.lock().unwrap();
            let (task, approval) = uncertain(&store, task_id)?;
            let grant = task.grant_id.and_then(|id| store.grant(&id).ok());
            // Shared again since: the same folder under a new grant.
            let grant = match grant {
                Some(old) if old.revoked_at.is_some() => {
                    Some(active_grant_for(&store, &old.root)?.unwrap_or(old))
                }
                grant => grant,
            };
            (approval, grant)
        };
        let (Some(approval), Some(grant)) = (approval, grant) else {
            return Ok(unavailable(
                "Flare Desk has no record of the file, so it can't check. Look for it yourself before you choose.".into(),
            ));
        };
        if self.writing.lock().unwrap().contains(task_id) {
            return Ok(unavailable(STILL_WRITING.into()));
        }
        if grant.revoked_at.is_some() {
            return Ok(unavailable(format!(
                "\"{}\" is no longer shared, so Flare Desk did not look at the file. Share it again to check, or look in the folder yourself.",
                grant.label
            )));
        }
        let found = tokio::time::timeout(
            std::time::Duration::from_millis(tools::TOOL_TIMEOUT_MS),
            tokio::task::spawn_blocking(move || look(&approval, &grant)),
        )
        .await
        .map_err(|_| "It took too long to open.".to_string())
        .and_then(|joined| joined.map_err(|_| "The check stopped unexpectedly.".to_string()))
        .and_then(|found| found);
        Ok(found.unwrap_or_else(|reason| {
            unavailable(format!(
                "Flare Desk couldn't check the file: {reason} Look in the folder yourself before you choose."
            ))
        }))
    }
    /// Records the user's answer for an action whose outcome is unknown. The
    /// answer, the approval and the result the model will see commit together.
    /// Nothing is written to the folder and no worker starts: trying again is
    /// a new action with its own approval.
    pub fn settle_action(&self, task_id: &str, outcome: ReviewOutcome) -> Result<(), String> {
        let _cancel = self.cancel.lock().unwrap();
        let mut store = self.store.lock().unwrap();
        let (mut task, approval) = uncertain(&store, task_id)?;
        // An answer given now could be wrong a moment later.
        if self.writing.lock().unwrap().contains(task_id) {
            return Err(STILL_WRITING.into());
        }
        let saved = outcome == ReviewOutcome::Saved;
        let decided_at = now();
        task.review = Some(Review {
            outcome,
            decided_at,
        });
        task.needs_review = false;
        task.error = None;
        // Set directly, as recovery does: the state table has no such step for
        // an ordinary pending approval. A saved note leaves nothing to retry;
        // one that was not saved is an interrupted attempt.
        task.state = if saved {
            Status::Completed
        } else {
            Status::Interrupted
        };
        let result = if saved { "applied" } else { "failed" };
        let kind = if saved {
            "review-saved"
        } else {
            "review-not-saved"
        };
        let step = ("external-action", result);
        let Some(mut approval) = approval else {
            return store.save_step(&mut task, None, kind, step);
        };
        approval.state = result.into();
        let mut c = store.conversation(&task.conversation_id)?;
        let path = &approval.target;
        c.messages.push(Message::tool_result(
            &approval_call(&approval),
            if saved {
                format!("Flare Desk could not confirm this write. The user says {path} was saved.")
            } else {
                format!(
                    "Flare Desk could not confirm this write. The user says {path} was not saved."
                )
            },
            !saved,
        ));
        store.save_with_approval(&mut task, Some(&c), kind, Some(step), &approval)
    }
    fn persist(
        &self,
        task: &mut Task,
        c: &Conversation,
        state: Option<Status>,
        kind: &str,
    ) -> Result<(), String> {
        self.checkpoint(task, c, state, kind, None, None)
    }
    fn checkpoint(
        &self,
        task: &mut Task,
        c: &Conversation,
        state: Option<Status>,
        kind: &str,
        step: Option<(&str, &str)>,
        approval: Option<&Approval>,
    ) -> Result<(), String> {
        let mut store = self.store.lock().unwrap();
        // Cancellation wins over a stale chunk/completion already in flight.
        let current = store.task(&task.id)?;
        task.sequence = current.sequence;
        if current.state == Status::Cancelling && task.state != Status::Cancelling {
            task.state = Status::Cancelling;
            task.cancellation = "requested".into();
            return Ok(());
        }
        // So does a folder that was taken away from the phone. Nothing that the
        // model says or reads after that is stored: `settle_cancel` ends it.
        if store.has_lost_folder(task)? {
            task.state = Status::Cancelling;
            return Ok(());
        }
        if let Some(state) = state {
            transition(task, state)?;
        }
        match (step, approval) {
            (_, Some(approval)) => store.save_with_approval(task, Some(c), kind, step, approval),
            (Some(step), None) => store.save_step(task, Some(c), kind, step),
            (None, None) => store.save(task, Some(c), kind),
        }
    }
    /// Records how an action ended. Unlike `checkpoint` this is never skipped
    /// for a cancellation: the write has happened or failed either way.
    fn record_action(
        &self,
        task: &mut Task,
        c: &Conversation,
        outcome: &str,
        approval: &Approval,
    ) -> Result<(), String> {
        let mut store = self.store.lock().unwrap();
        let current = store.task(&task.id)?;
        task.sequence = current.sequence;
        task.state = current.state;
        task.cancellation = current.cancellation;
        let step = Some(("external-action", outcome));
        store.save_with_approval(task, Some(c), "action-finished", step, approval)
    }
    /// Holds a task for review because its write may or may not have happened,
    /// exactly as recovery does after a crash. The approval stays `approved`
    /// and the step `pending`, and a requested stop does not hide the doubt.
    fn hold_for_review(&self, task: &mut Task, c: &Conversation) -> Result<(), String> {
        let mut store = self.store.lock().unwrap();
        task.sequence = store.task(&task.id)?.sequence;
        task.state = Status::WaitingForApproval;
        task.needs_review = true;
        task.error = Some(OUTCOME_UNKNOWN.into());
        store.save(task, Some(c), "outcome-unknown")
    }
    /// Ends a task whose cancellation was requested, truthfully: `cancelled`
    /// only when the runtime confirms inference stopped.
    fn settle_cancel(&self, task: &mut Task, c: &mut Conversation) -> Result<(), String> {
        if task.state != Status::Cancelling {
            self.persist(task, c, Some(Status::Cancelling), "cancel-requested")?;
        }
        let confirmed = self.runtime.capabilities_for(&task.settings).cancellation == "confirmed";
        task.cancellation = if confirmed {
            "confirmed"
        } else {
            "client-disconnected-backend-unconfirmed"
        }
        .into();
        let reason = self.interrupt_reason.lock().unwrap().take();
        let interrupted = reason.is_some();
        task.error = reason;
        // Looked up and stored under one lock, so that the folder can't be taken
        // away in between.
        let mut store = self.store.lock().unwrap();
        task.sequence = store.task(&task.id)?.sequence;
        if store.has_lost_folder(task)? {
            // Without what was said or read since the last time it was stored.
            *c = store.conversation(&task.conversation_id)?;
            stop_answer(task, c);
        } else if let Some(last) = c.messages.last_mut() {
            if last.role == "assistant" {
                last.interrupted = true;
                text_actions::only_note(last);
            }
        }
        let ended = if confirmed && !interrupted {
            Status::Cancelled
        } else {
            Status::Interrupted
        };
        transition(task, ended)?;
        store.save(task, Some(c), "cancel-finished")
    }
    async fn run(
        &self,
        mut task: Task,
        mut c: Conversation,
        mut cancel: watch::Receiver<bool>,
        approval: Option<Approval>,
    ) -> Result<(), String> {
        match approval {
            None => {
                self.persist(&mut task, &c, Some(Status::Running), "started")?;
                let given = if task.mail {
                    let Some(given) = self.open_mail(&mut task, &mut c, &mut cancel).await? else {
                        return Ok(());
                    };
                    Some(given)
                } else {
                    if !self.may_repeat_mail(&mut task, &mut c, &mut cancel).await? {
                        return Ok(());
                    }
                    self.open_named_file(&mut task, &mut c).await?;
                    None
                };
                task.model_steps_used = 1;
                let flow = match self.text_steps(&task, &mut c) {
                    Some(steps) => {
                        self.read_text(&mut task, &mut c, &mut cancel, steps)
                            .await?
                    }
                    None => {
                        let given = given.map_or(Given::Nothing, Given::Mail);
                        self.step(&mut task, &mut c, &mut cancel, given).await?
                    }
                };
                if let Flow::Done = flow {
                    return Ok(());
                }
            }
            Some(approval) => {
                if let Flow::Done = self.apply(&mut task, &mut c, approval).await? {
                    return Ok(());
                }
                if task.direct && task.state != Status::Cancelling {
                    // The user's own action: no model step follows the write.
                    let failed = c.messages.last().is_some_and(|m| m.is_error);
                    if failed {
                        task.error = c.messages.last().map(|m| m.content.clone());
                    }
                    let state = if failed {
                        Status::Failed
                    } else {
                        Status::Completed
                    };
                    self.persist(&mut task, &c, Some(state), "finished")?;
                    if task.state != Status::Cancelling {
                        return Ok(());
                    }
                }
            }
        }
        loop {
            if *cancel.borrow() || task.state == Status::Cancelling {
                return self.settle_cancel(&mut task, &mut c);
            }
            let Some(call) = outstanding_calls(&c).into_iter().next() else {
                let unread = self.unread_file(&task, &c).await;
                let opened = opened_by_host(&c);
                let last = c.messages.last_mut().expect("conversation has messages");
                if last.role == "assistant" {
                    last.interrupted = false;
                    // Once per task, a reply that describes a call instead of
                    // making one gets one more step, within the step budget.
                    // Not a reply that ignores a file the user named: small
                    // models that were told to read it followed instructions
                    // planted in it (docs/quality-gates.md).
                    let nudge = task.grant_id.is_some()
                        && !opened
                        && !task.nudged
                        && task.model_steps_used < task.budget.model_steps
                        && narrates_call(&last.content);
                    if !nudge {
                        last.unread_file = unread;
                        self.persist(&mut task, &c, Some(Status::Completed), "finished")?;
                        if task.state == Status::Cancelling {
                            continue;
                        }
                        return Ok(());
                    }
                    task.nudged = true;
                    c.messages.push(Message::host_note(NUDGE));
                }
                // The model's calls are answered (or it was nudged): another step.
                task.model_steps_used += 1;
                if task.model_steps_used > task.budget.model_steps {
                    task.error = Some("Step budget exhausted before the model finished. Retry to start a new attempt.".into());
                    self.persist(&mut task, &c, Some(Status::Failed), "step-budget")?;
                    if task.state == Status::Cancelling {
                        continue;
                    }
                    return Ok(());
                }
                let assistant = Message {
                    interrupted: true,
                    ..Message::new("assistant", String::new())
                };
                task.assistant_id = assistant.id.clone();
                task.step_id = id();
                c.messages.push(assistant);
                self.persist(&mut task, &c, None, "step")?;
                if task.state == Status::Cancelling {
                    continue;
                }
                if let Flow::Done = self
                    .step(&mut task, &mut c, &mut cancel, Given::Nothing)
                    .await?
                {
                    return Ok(());
                }
                continue;
            };
            if let Flow::Done = self.handle_call(&mut task, &mut c, &call).await? {
                return Ok(());
            }
        }
    }
    /// The steps for a message in a conversation about a text that the user
    /// attached, or none if it has no such text. Marks the answer with how the
    /// text was read. The model never gets the rest of the conversation's
    /// attachments, nor any tools (`start` refuses a folder).
    fn text_steps(&self, task: &Task, c: &mut Conversation) -> Option<TextSteps> {
        // A paired phone never sees attached texts, and mail comes from the host.
        if task.limited || task.mail {
            return None;
        }
        let asked = question(c)?;
        let context = self
            .runtime
            .capabilities_for(&task.settings)
            .context_tokens
            .map_or(USUAL_TEXT_CONTEXT, |tokens| tokens as usize);
        let own = text_actions::attached(&c.messages[asked]).filter(|text| text.action.is_some());
        let about = match own {
            Some(text) => text,
            None => text_actions::Attached {
                action: None,
                ..text_actions::latest(c)?
            },
        };
        let action = about.action;
        let (read, check) = text_actions::check(about.text, action);
        let text = text_actions::Attached {
            text: &read.text,
            ..about
        };
        let (steps, cut) = if let Some(action) = action {
            let frame = text_actions::prompt(action, "", text.say);
            let plan = text_actions::plan(&text, context, &[text_actions::SYSTEM, &frame]);
            let step = |part: &&str| TextStep {
                system: text_actions::SYSTEM.into(),
                messages: vec![Message::new(
                    "user",
                    text_actions::prompt(action, part, text.say),
                )],
                part: read.place(part),
            };
            (plan.parts.iter().map(step).collect(), plan.cut)
        } else {
            let system = task.settings.system_prompt.clone();
            let content = c.messages[asked].content.as_str();
            let frame = text_actions::question("", content);
            let plan = text_actions::plan(&text, context, &[&system, &frame]);
            // The engine leaves out earlier messages if there is no room.
            let mut messages = c.messages[..asked].to_vec();
            messages.retain(|m| matches!(m.role.as_str(), "user" | "assistant"));
            for m in &mut messages {
                text_actions::only_note(m);
                m.context = None;
                m.tool_calls = None;
            }
            let part = plan.parts.first().copied().unwrap_or_default();
            let question = text_actions::question(part, content);
            messages.push(Message::new("user", question));
            let step = TextStep {
                system,
                messages,
                part: 0..part.len(),
            };
            (vec![step], plan.cut)
        };
        let steps: Vec<TextStep> = steps;
        let answer = c.messages.last_mut()?;
        answer.partly_read = cut.then(|| text_actions::THE_TEXT.into());
        answer.text_check = Some(check);
        Some(TextSteps {
            action,
            steps,
            read,
        })
    }
    /// Gives the model one part of the text after the other. Its replies follow
    /// each other in one answer.
    async fn read_text(
        &self,
        task: &mut Task,
        c: &mut Conversation,
        cancel: &mut watch::Receiver<bool>,
        TextSteps {
            action,
            steps,
            read,
        }: TextSteps,
    ) -> Result<Flow, String> {
        let whole = text_actions::latest(c).map_or(String::new(), |text| text.text.into());
        let mut finder =
            (action == Some(TextAction::Summary)).then(|| text_actions::Finder::new(read));
        let of = steps.len() as u32;
        fn answer_of(c: &mut Conversation) -> &mut Message {
            c.messages.last_mut().expect("the answer is there")
        }
        let (mut wrote, mut asked_for_tool) = (false, false);
        for (at, step) in steps.into_iter().enumerate() {
            let answer = answer_of(c);
            let before = answer.content.len();
            if of > 1 {
                answer.parts = Some(TextParts {
                    part: at as u32 + 1,
                    of,
                });
                self.persist(task, c, None, "part")?;
            }
            let was_cut = std::mem::take(&mut answer_of(c).cut_off);
            let part = step.part.clone();
            if let Flow::Done = self.step(task, c, cancel, Given::Text(step)).await? {
                return Ok(Flow::Done);
            }
            let answer = answer_of(c);
            // Nothing was offered, so a call is the model's mistake. What it
            // wrote besides is still an answer.
            let called = answer.tool_calls.take().is_some();
            let mut own = !answer.content[before..].trim().is_empty();
            if let Some(finder) = &mut finder {
                // More parts would mean too much of the text.
                let most = if of == 1 { 5 } else { 4 };
                own = finder.add(&answer.content[before..], &part, most);
                answer.content.truncate(before);
                answer.cut_off |= was_cut || !own;
                if let Some(check) = &mut answer.text_check {
                    check.highlights = Some(finder.highlights(&whole));
                }
                wrote |= own;
                asked_for_tool |= called;
                continue;
            }
            wrote |= own;
            asked_for_tool |= called;
            if of > 1 && (answer.cut_off || called || !own) {
                text_actions::mark_gap(&mut answer.content, before);
            }
            answer.cut_off |= was_cut;
            if action.is_some() {
                text_actions::tidy(&mut answer.content, before, at as u32 + 1 < of);
            }
        }
        if !wrote {
            answer_of(c).content.clear();
            let error = if asked_for_tool {
                NO_TOOLS_WITH_TEXT
            } else {
                NO_ANSWER_ABOUT_TEXT
            };
            task.error = Some(error.into());
            self.persist(task, c, Some(Status::Failed), "finished")?;
            if task.state != Status::Cancelling {
                return Ok(Flow::Done);
            }
        } else if finder.is_some() {
            text_actions::only_note(answer_of(c));
        }
        Ok(Flow::Continue)
    }
    /// When the user's message names one file in the shared folder and doesn't
    /// ask for a note, reads that file for the model, before its first step. The
    /// model then gets no tools: the user has said which file they mean, small
    /// models mostly didn't open it, and without tools nothing planted in the
    /// file can make it write a note or read another. Recorded as the host's own
    /// call, never as the model's.
    ///
    /// A document that isn't there is said to be missing, in the host's own
    /// words, and the task goes on as usual. So does every other task.
    async fn open_named_file(&self, task: &mut Task, c: &mut Conversation) -> Result<(), String> {
        // A phone's message names a file only in the folder that it may use. A
        // retry of one on this device has no folder.
        let typed = typed_question(c).filter(|_| !task.limited);
        let asked = question(c).map(|i| c.messages[i].content.as_str());
        let asked = typed.or(asked.filter(|_| task.limited));
        let (Some(grant_id), Some(asked)) = (&task.grant_id, asked) else {
            return Ok(());
        };
        if self.store.lock().unwrap().has_lost_folder(task)? {
            return Ok(());
        }
        let Ok(grant) = self.store.lock().unwrap().grant(grant_id) else {
            return Ok(());
        };
        let text = asked.to_string();
        let limited = task.limited;
        let named = in_time(move |stop| {
            let folder = Folder::open(&grant)?.for_phone(limited).until(stop);
            Ok(folder.named_files(&text))
        })
        .await
        .unwrap_or_default();
        let wanted = |file: &String| !asks_for_note(asked, file);
        let mut before = Vec::new();
        let mut partly = None;
        if let Some(missing) = named.missing.iter().find(|file| wanted(file)) {
            before.push(Message::host_note(&format!(
                "There is no file called \"{missing}\" in the shared folder."
            )));
        } else if let Some(file) = named.only().map(str::to_string).filter(wanted) {
            let limit = self.part_limit(task, c, &file);
            let grant = self.store.lock().unwrap().grant(grant_id)?;
            let path = file.clone();
            let said = typed.map(String::from);
            let read = in_time(move |stop| {
                let folder = Folder::open(&grant)?.asked(said.as_deref());
                let folder = folder.for_phone(limited).until(stop);
                folder.read(&path, 0, limit)
            })
            .await;
            // One that can't be read is left to the model's tools, as before.
            if let Ok(part) = read {
                if part["truncated"].as_bool() == Some(true) {
                    partly = Some(file.clone());
                }
                let call = ToolCall {
                    id: id(),
                    name: "read_file".into(),
                    arguments: serde_json::json!({ "path": file }),
                };
                let result = Ok(tools::without_next(part));
                let mut request = Message::new(
                    "assistant",
                    format!("Flare Desk read {file}, because your message names it. For this answer the model can't open or write any file."),
                );
                request.name = Some(HOST_NOTE.into());
                request.tool_calls = Some(vec![call.clone()]);
                let mut answer = Message::tool_result(&call, tools::render(&result).0, false);
                answer.sources = tools::sources(&result);
                before.extend([request, answer]);
            }
        }
        // A phone's next message starts without the text: `step` takes it out.
        if before.is_empty() && named.is_empty() && !task.limited {
            if let Some(file) = self.still_open(task, c).filter(wanted) {
                partly = earlier_turn(c).iter().find_map(|m| m.partly_read.clone());
                before.push(if self.still_fits(task, c) {
                    let mut kept = Message::new(
                        "assistant",
                        format!("The model still has the text of {file} from your last question. For this answer it can't open or write any file."),
                    );
                    kept.name = Some(HOST_NOTE.into());
                    kept.sources = vec![file];
                    kept
                } else {
                    partly = None;
                    Message::host_note(&format!("The text of {file} no longer fits in this conversation. If the answer needs it, say so or read the file again. Never guess what it says."))
                });
            }
        }
        if before.is_empty() {
            return Ok(());
        }
        // Between the question and the reply that is about to be written.
        let at = c.messages.len() - 1;
        c.messages[at].partly_read = partly;
        c.messages.splice(at..at, before);
        self.persist(task, c, None, "file-opened")
    }
    /// The file that the host opened for the question right before this one, if
    /// this task may use the same folder.
    fn still_open(&self, task: &Task, c: &Conversation) -> Option<String> {
        let earlier = earlier_turn(c);
        let file = earlier.iter().find_map(|m| {
            let calls = m.tool_calls.iter().flatten();
            let mut reads = calls.filter(|t| is_host(m) && t.name == "read_file");
            reads.next()?.arguments["path"].as_str().map(String::from)
        })?;
        let tasks = self.store.lock().unwrap().snapshot().ok()?.tasks;
        let same_folder = tasks.iter().any(|t| {
            !t.direct
                && t.grant_id == task.grant_id
                && earlier.iter().any(|m| m.id == t.assistant_id)
        });
        same_folder.then_some(file)
    }
    /// Whether the opened file's text can stay beside what came after it. The
    /// runtime would leave it out without a word.
    fn still_fits(&self, task: &Task, c: &Conversation) -> bool {
        let runtime = self.runtime.capabilities_for(&task.settings);
        let Some(context) = runtime.context_tokens else {
            return true;
        };
        let mut settings = task.settings.clone();
        settings.system_prompt.push('\n');
        settings.system_prompt.push_str(tools::STILL_OPEN);
        let earlier = earlier_turn(c);
        let from = c.messages.len() - this_turn(c).len() - earlier.len();
        let read = earlier.iter().position(|m| m.role == "tool").unwrap_or(0);
        let kept = c.messages[from + read..c.messages.len() - 1].to_vec();
        let turns = crate::runtime::render(&settings, kept, None);
        tools::fits_together(context as usize, turns.iter().map(|t| t.content.as_str()))
    }
    /// About how many tokens a file part may take, so that it fits beside the
    /// question, or the next step could not be asked. Without a known context
    /// (an HTTP server) only the byte limit applies.
    fn part_limit(&self, task: &Task, c: &Conversation, path: &str) -> Option<usize> {
        let context = self
            .runtime
            .capabilities_for(&task.settings)
            .context_tokens?;
        let asked = question(c).map(|i| &c.messages[i]);
        let text = asked.map_or("", |m| &m.content);
        let page = asked
            .and_then(|m| m.context.as_ref())
            .map(|page| page.to_string())
            .unwrap_or_default();
        let beside = [text, &page, path];
        let prompt = &task.settings.system_prompt;
        Some(tools::part_tokens(context as usize, prompt, &beside))
    }
    /// The file in the shared folder that the user's message names, when this
    /// task has neither read nor searched anything. `None` once a card was
    /// shown (the task was about a note), or when an earlier turn read the file.
    async fn unread_file(&self, task: &Task, c: &Conversation) -> Option<String> {
        // Only a finished reply needs the answer.
        c.messages.last().filter(|m| m.role == "assistant")?;
        let asked = question(c)?;
        let looked = c.messages[asked..].iter().any(|m| {
            m.role == "tool"
                && !m.is_error
                && matches!(m.name.as_deref(), Some("read_file" | "search_files"))
        });
        if looked {
            return None;
        }
        let grant = {
            let store = self.store.lock().unwrap();
            if !store.approvals_for(&task.id).ok()?.is_empty() {
                return None;
            }
            store.grant(task.grant_id.as_ref()?).ok()?
        };
        let text = c.messages[asked].content.clone();
        let limited = task.limited;
        let named = in_time(move |stop| {
            let folder = Folder::open(&grant)?.for_phone(limited).until(stop);
            Ok(folder.named_files(&text))
        });
        let file = named.await.ok()?.files.into_iter().next()?;
        let known = c.messages.iter().any(|m| m.sources.contains(&file));
        (!known).then_some(file)
    }
    /// Validates one call the model made and either answers it (read scope),
    /// pauses the task for approval (write scope), or records the rejection.
    async fn handle_call(
        &self,
        task: &mut Task,
        c: &mut Conversation,
        call: &ToolCall,
    ) -> Result<Flow, String> {
        let Some(grant_id) = task.grant_id.clone() else {
            let refused = if task.mail {
                NO_TOOLS_WITH_MAIL
            } else {
                TOOLS_DISABLED
            };
            task.error = Some(refused.into());
            self.persist(task, c, Some(Status::Failed), "tool-rejected")?;
            return Ok(Flow::Done);
        };
        if self.store.lock().unwrap().has_lost_folder(task)? {
            task.state = Status::Cancelling;
            return Ok(Flow::Continue);
        }
        if opened_by_host(c) {
            // None were offered, so none is carried out.
            task.error = Some(NO_TOOLS_OFFERED.into());
            self.persist(task, c, Some(Status::Failed), "tool-rejected")?;
            return Ok(Flow::Done);
        }
        task.tool_calls_used += 1;
        if task.tool_calls_used > task.budget.tool_calls {
            task.error = Some(
                "Tool budget exhausted before the model finished. Retry to start a new attempt."
                    .into(),
            );
            self.persist(task, c, Some(Status::Failed), "tool-budget")?;
            return Ok(Flow::Done);
        }
        let reject = |this: &Self, task: &mut Task, c: &mut Conversation, message: String| {
            c.messages.push(if call.name == "write_note" {
                Message::write_result(call, message, false)
            } else {
                Message::tool_result(call, message, true)
            });
            this.persist(task, c, None, "tool-rejected")
        };
        let action = match tools::parse(call) {
            Ok(action) => action,
            Err(message) => {
                reject(self, task, c, message)?;
                return Ok(Flow::Continue);
            }
        };
        // Grants are enforced by the host at call time, never by model output.
        let grant = self.store.lock().unwrap().grant(&grant_id)?;
        let folder = match Folder::open(&grant) {
            Ok(folder) => folder,
            Err(message) => {
                reject(self, task, c, message)?;
                return Ok(Flow::Continue);
            }
        };
        match action {
            // It wasn't offered either.
            Action::WriteNote { .. } if task.limited => {
                reject(self, task, c, READ_ONLY.into())?;
                Ok(Flow::Continue)
            }
            Action::WriteNote { path, content } => {
                // A note is written from what was read: every model size
                // tried proposing one first, with invented facts. The first
                // such proposal is refused, to the model, before anything is
                // shown to the user. Content the user dictated word for word
                // ("save a note saying ...") is not invented, so it goes to
                // the user at once. A second proposal may still be dictated
                // in other words, so it does too. Both are marked as written
                // without reading.
                let without_reading = !has_read(c);
                if without_reading && !task.note_refused && !is_dictated(&content, c) {
                    task.note_refused = true;
                    reject(self, task, c, NOTE_NEEDS_READ.into())?;
                    return Ok(Flow::Continue);
                }
                let approval = match proposal(task, call, &grant, &folder, &path, &content) {
                    Ok(approval) => Approval {
                        without_reading,
                        read_files: files_read(c),
                        unrequested: !typed_question(c)
                            .is_some_and(|said| asks_for_note(said, &approval.target)),
                        ..approval
                    },
                    Err(message) => {
                        reject(self, task, c, message)?;
                        return Ok(Flow::Continue);
                    }
                };
                self.checkpoint(
                    task,
                    c,
                    Some(Status::WaitingForApproval),
                    "approval-requested",
                    None,
                    Some(&approval),
                )?;
                // The worker ends here; `approve` starts a new one.
                Ok(if task.state == Status::Cancelling {
                    Flow::Continue
                } else {
                    Flow::Done
                })
            }
            read => {
                // A phone's words open no hidden file, and neither does a file.
                let typed = typed_question(c).filter(|_| !task.limited);
                let folder = folder.asked(typed).for_phone(task.limited);
                let limit = match &read {
                    Action::Read { path, .. } => self.part_limit(task, c, path),
                    _ => None,
                };
                let result = in_time(move |stop| {
                    let folder = folder.until(stop);
                    match read {
                        Action::List { path } => folder.list(&path),
                        Action::Search { query, path } => folder.search(&query, &path),
                        Action::Read { path, offset } => folder.read(&path, offset, limit),
                        Action::WriteNote { .. } => unreachable!("handled above"),
                    }
                })
                .await;
                let (text, is_error) = tools::render(&result);
                let mut message = Message::tool_result(call, text, is_error);
                message.sources = tools::sources(&result);
                c.messages.push(message);
                self.persist(task, c, None, "tool-result")?;
                Ok(Flow::Continue)
            }
        }
    }
    /// Runs an approved write. Intent (an `external-action` step, pending)
    /// commits before the write and its outcome right after, so a crash in
    /// between is recovered as "outcome unknown, review required" rather than
    /// replayed. A write that runs out of time or dies is held the same way: it
    /// can't be stopped and may still land.
    async fn apply(
        &self,
        task: &mut Task,
        c: &mut Conversation,
        mut approval: Approval,
    ) -> Result<Flow, String> {
        let call = approval_call(&approval);
        task.step_id = id();
        let prepared = (|| -> Result<(Folder, String, String), String> {
            let grant_id = task.grant_id.clone().ok_or(TOOLS_DISABLED)?;
            let grant = self.store.lock().unwrap().grant(&grant_id)?;
            if grant.device != approval.device {
                return Err("Approve this action on the device that proposed it.".into());
            }
            let folder = Folder::open(&grant)?;
            let Action::WriteNote { path, content } = tools::parse(&call)? else {
                return Err("Only notes can be approved.".into());
            };
            let binding = tools::binding(
                &approval.device,
                &approval.tool,
                &approval.arguments,
                approval.expected_version.as_deref(),
            );
            if binding != approval.binding || path != approval.target {
                return Err(
                    "The approval does not match the proposed action; nothing was written.".into(),
                );
            }
            Ok((folder, path, content))
        })();
        let (folder, path, content) = match prepared {
            Ok(prepared) => prepared,
            Err(message) => {
                approval.state = "failed".into();
                c.messages
                    .push(Message::write_result(&call, message, false));
                self.checkpoint(task, c, None, "action-failed", None, Some(&approval))?;
                return Ok(Flow::Continue);
            }
        };
        self.checkpoint(
            task,
            c,
            None,
            "action-started",
            Some(("external-action", "pending")),
            None,
        )?;
        if task.state == Status::Cancelling {
            // Nothing ran; the pending marker is cleared with the cancellation.
            self.checkpoint(
                task,
                c,
                None,
                "action-skipped",
                Some(("external-action", "skipped")),
                None,
            )?;
            return Ok(Flow::Continue);
        }
        let expected = approval.expected_version.clone();
        let writing = Writing::start(&self.writing, &task.id);
        let limit = std::time::Duration::from_millis(tools::TOOL_TIMEOUT_MS);
        #[cfg(test)]
        let held = self.hold_write.lock().unwrap().take();
        #[cfg(test)]
        let limit = held.as_ref().map_or(limit, |(limit, _)| *limit);
        let write = tokio::task::spawn_blocking(move || {
            let _writing = writing;
            #[cfg(test)]
            if let Some((_, release)) = held {
                release.recv().expect("the held write was dropped");
            }
            folder.write_note(&path, &content, expected.as_deref())
        });
        let Ok(Ok(result)) = tokio::time::timeout(limit, write).await else {
            self.hold_for_review(task, c)?;
            return Ok(Flow::Done);
        };
        let (text, is_error) = tools::render(&result);
        let outcome: &str = if is_error { "failed" } else { "applied" };
        approval.state = outcome.into();
        c.messages
            .push(Message::write_result(&call, text, !is_error));
        self.record_action(task, c, outcome, &approval)?;
        Ok(Flow::Continue)
    }
    /// One generation step into the task's current assistant message. Tool
    /// calls the model makes are recorded on that message for the loop to act on.
    async fn step(
        &self,
        task: &mut Task,
        c: &mut Conversation,
        cancel: &mut watch::Receiver<bool>,
        given: Given,
    ) -> Result<Flow, String> {
        let mut messages = c.messages[..c.messages.len() - 1].to_vec();
        // Also for a phone or a question about mail, and also if the app ended
        // while the model was still quoting.
        messages.iter_mut().for_each(text_actions::only_note);
        let mut settings = task.settings.clone();
        let asked = question(c).unwrap_or(0);
        let still_open = keeps_open(c);
        let kept = if still_open { earlier_turn(c).len() } else { 0 };
        forget_opened(&mut messages[..asked - kept]);
        if task.limited {
            // The phone reads the whole answer, so the model gets nothing that
            // the phone may not see: it could be asked to repeat it. That goes
            // for the user's own system prompt too.
            settings.system_prompt = defaults().system_prompt;
            // Only what this task has read itself stays: it is all from the
            // folder that the phone may use.
            let own = messages.split_off(question(c).map_or(messages.len(), |i| i + 1));
            let withheld = withhold(&mut messages);
            messages.extend(own);
            if withheld {
                settings.system_prompt.push('\n');
                settings.system_prompt.push_str(WITHHELD);
                c.messages.last_mut().unwrap().withheld = true;
            }
        }
        let opened = opened_by_host(c);
        if opened {
            settings.system_prompt.push('\n');
            settings.system_prompt.push_str(if still_open {
                tools::STILL_OPEN
            } else {
                tools::OPENED
            });
        }
        let tools = match &task.grant_id {
            Some(grant_id) if !opened => {
                let grant = self.store.lock().unwrap().grant(grant_id)?;
                Some(ToolContext {
                    folder: grant.label,
                    tools: tools::registry()
                        .into_iter()
                        .filter(|tool| !task.limited || tool.scope == ToolScope::Read)
                        .collect(),
                })
            }
            _ => None,
        };
        if let Given::Text(step) = given {
            // The text and what to do with it. Of the user's settings only the
            // model is used, unless they ask something about the text.
            settings.system_prompt = step.system;
            messages = step.messages;
        } else if let Given::Mail(given) = given {
            // What a stranger wrote and the user's files never meet in one step.
            messages.retain(|m| m.role != "tool");
            for m in &mut messages {
                m.tool_calls = None;
            }
            // Only here, for this one step. It is never stored.
            settings.system_prompt.push('\n');
            settings.system_prompt.push_str(&given.rules);
            messages.push(Message::new("tool", given.text));
        }
        let reads_for_phone = task.limited && task.grant_id.is_some();
        // First the subscription, then the look: a change is in one or the other.
        let mut changes = self.store.lock().unwrap().changes();
        if self.store.lock().unwrap().has_lost_folder(task)? {
            self.settle_cancel(task, c)?;
            return Ok(Flow::Done);
        }
        let (tx, mut rx) = mpsc::channel(8);
        let future = self.runtime.generate(settings, messages, tools, tx);
        tokio::pin!(future);
        let deadline = tokio::time::sleep(std::time::Duration::from_millis(task.budget.timeout_ms));
        tokio::pin!(deadline);
        let mut result = None;
        let mut channel_open = true;
        loop {
            if *cancel.borrow() || task.state == Status::Cancelling {
                self.settle_cancel(task, c)?;
                return Ok(Flow::Done);
            }
            if !channel_open {
                if let Some(result) = result.take() {
                    return match result {
                        Ok(()) => Ok(Flow::Continue),
                        Err(error) => {
                            // A server can repeat what it was sent, and the
                            // error is stored and exported.
                            let tasks = self.store.lock().unwrap().snapshot_of(&c.id)?.tasks;
                            task.error = Some(if uses_mail(&tasks, &c.id) {
                                NO_ERROR_WITH_MAIL.into()
                            } else {
                                error
                            });
                            text_actions::only_note(c.messages.last_mut().unwrap());
                            self.persist(task, c, Some(Status::Failed), "finished")?;
                            if task.state == Status::Cancelling {
                                c.messages.last_mut().unwrap().interrupted = true;
                                continue;
                            }
                            Ok(Flow::Done)
                        }
                    };
                }
            }
            tokio::select! {
                biased;
                _ = cancel.changed() => {},
                // At once, also while the model says nothing.
                Ok(()) = changes.changed(), if reads_for_phone => {
                    if self.store.lock().unwrap().has_lost_folder(task)? {
                        task.state = Status::Cancelling;
                    }
                },
                _ = &mut deadline => {
                    task.error = Some("Task deadline exceeded. Backend cancellation is unconfirmed.".into());
                    task.cancellation = "client-disconnected-backend-unconfirmed".into();
                    text_actions::only_note(c.messages.last_mut().unwrap());
                    self.persist(task, c, Some(Status::Interrupted), "timeout")?;
                    if task.state == Status::Cancelling { continue; }
                    return Ok(Flow::Done);
                },
                event = rx.recv(), if channel_open => match event {
                    Some(GenerationEvent::Text(text)) => {
                        let message = c.messages.last_mut().unwrap();
                        if message.content.len() + text.len() > task.budget.output_bytes {
                            task.error = Some("Output budget exceeded. Backend cancellation is unconfirmed.".into());
                            task.cancellation = "client-disconnected-backend-unconfirmed".into();
                            text_actions::only_note(message);
                            self.persist(task, c, Some(Status::Failed), "output-limit")?;
                            if task.state == Status::Cancelling { continue; }
                            return Ok(Flow::Done);
                        }
                        message.content.push_str(&text);
                        self.persist(task, c, None, "output")?;
                    },
                    Some(GenerationEvent::ToolRequest(call)) => {
                        // Recorded, not executed: the loop validates it afterwards.
                        let message = c.messages.last_mut().unwrap();
                        message.tool_calls.get_or_insert_with(Vec::new).push(call);
                        self.persist(task, c, None, "tool-requested")?;
                    },
                    Some(GenerationEvent::CutOff) => {
                        let message = c.messages.last_mut().unwrap();
                        message.cut_off = message.tool_calls.is_none();
                    },
                    None => channel_open = false,
                },
                value = &mut future, if result.is_none() => result = Some(value),
            }
        }
    }
}
/// What the host gives the model for one step, besides the conversation.
enum Given {
    Nothing,
    Mail(MailText),
    /// Instead of the conversation.
    Text(TextStep),
}
/// One step of working on a text that the user attached.
struct TextStep {
    system: String,
    messages: Vec<Message>,
    /// Where the part that the model reads is in the text.
    part: std::ops::Range<usize>,
}
/// All steps of working on a text.
struct TextSteps {
    action: Option<TextAction>,
    steps: Vec<TextStep>,
    /// What the parts are parts of: the text without what was left out.
    read: text_actions::Reading,
}
/// Text that the host looked up for one step of the model, and what the model is
/// told about it.
struct MailText {
    rules: String,
    text: String,
}
#[cfg(not(all(target_os = "macos", any(test, debug_assertions))))]
impl Host {
    /// This build can't read mail, and has no command that asks for it.
    async fn open_mail(
        &self,
        task: &mut Task,
        c: &mut Conversation,
        _: &mut watch::Receiver<bool>,
    ) -> Result<Option<MailText>, String> {
        self.persist(task, c, Some(Status::Failed), "mail")?;
        Ok(None)
    }
    /// Nor can it ask whether answers from mail may go to a model server.
    async fn may_repeat_mail(
        &self,
        task: &mut Task,
        c: &mut Conversation,
        _: &mut watch::Receiver<bool>,
    ) -> Result<bool, String> {
        let used = uses_mail(&self.store.lock().unwrap().snapshot_of(&c.id)?.tasks, &c.id);
        if !used || task.settings.runtime != RuntimeKind::Http {
            return Ok(true);
        }
        task.error = Some("This conversation has used your mail. Continue it with a model that runs in Flare Desk.".into());
        self.persist(task, c, Some(Status::Failed), "mail")?;
        Ok(false)
    }
}
/// Whether the user ever asked for their mail in this conversation.
pub fn uses_mail(tasks: &[Task], conversation: &str) -> bool {
    tasks
        .iter()
        .any(|t| t.mail && t.conversation_id == conversation)
}
/// Runs file work off the async threads, for as long as a tool may take. The work
/// gets a flag that is set when nobody waits for it any more.
async fn in_time<T: Send + 'static>(
    work: impl FnOnce(Stop) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    struct Waiting(Stop);
    impl Drop for Waiting {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let waiting = Waiting(Stop::default());
    let stop = waiting.0.clone();
    let work = move || work(stop);
    let limit = std::time::Duration::from_millis(tools::TOOL_TIMEOUT_MS);
    match tokio::time::timeout(limit, tokio::task::spawn_blocking(work)).await {
        Err(_) => Err("The tool took too long and was abandoned.".into()),
        Ok(Err(_)) => Err("The tool stopped unexpectedly.".into()),
        Ok(Ok(result)) => result,
    }
}
/// Whether the model has the text of a file that the host opened, for the
/// user's latest message or the one before. It never has tools then: together,
/// "OK, go ahead" was enough for two models to do what a file told them to.
fn opened_by_host(c: &Conversation) -> bool {
    let opened =
        |m: &Message| is_host(m) && m.tool_calls.iter().flatten().any(|t| t.name == "read_file");
    this_turn(c).iter().any(opened) || keeps_open(c)
}
/// Whether the host kept the text of the file it opened for the question before.
fn keeps_open(c: &Conversation) -> bool {
    this_turn(c)
        .iter()
        .any(|m| is_host(m) && !m.sources.is_empty())
}
/// Something the host did, recorded as its own message.
fn is_host(m: &Message) -> bool {
    m.role == "assistant" && m.name.as_deref() == Some(HOST_NOTE)
}
/// The user's latest message and all that followed it.
fn this_turn(c: &Conversation) -> &[Message] {
    &c.messages[question(c).unwrap_or(c.messages.len())..]
}
/// The user's message before that, and all that followed it up to the latest.
fn earlier_turn(c: &Conversation) -> &[Message] {
    let before = &c.messages[..c.messages.len() - this_turn(c).len()];
    let asked = |m: &Message| m.role == "user" && !m.is_host_note();
    &before[before.iter().rposition(asked).unwrap_or(before.len())..]
}
/// Takes the text of files that the host opened out of what the model gets,
/// and keeps their names. The stored conversation keeps the text, and so does
/// the model for a file that it read by itself.
fn forget_opened(messages: &mut [Message]) {
    let mut opened = HashSet::new();
    for m in messages {
        if is_host(m) {
            let calls = m.tool_calls.iter().flatten();
            opened.extend(
                calls
                    .filter(|t| t.name == "read_file")
                    .map(|t| t.id.clone()),
            );
        } else if m.role == "tool"
            && m.tool_call_id
                .as_ref()
                .is_some_and(|id| opened.contains(id))
        {
            m.content = format!(
                "{} was read for the answer that follows. Its text is no longer shown.",
                m.sources.join(", ")
            );
        }
    }
}
/// What tools gave back in this conversation, except to a phone's messages: the
/// user hasn't asked for those files, so no note of theirs rests on them.
fn results(c: &Conversation) -> Vec<&Message> {
    let mut for_phone = false;
    let counts = |m: &&Message| {
        if m.role == "user" && !m.is_host_note() {
            for_phone = m.phone.is_some();
        }
        m.role == "tool" && !m.is_error && !for_phone
    };
    c.messages.iter().filter(counts).collect()
}
/// Whether any file has really been read anywhere in the conversation (a
/// note in a later turn may rest on what an earlier turn read): a result
/// with recorded sources, so a listing or an empty search does not count.
fn has_read(c: &Conversation) -> bool {
    results(c).iter().any(|m| !m.sources.is_empty())
}
/// The files whose text the model has seen in this conversation, newest first.
/// Earlier turns count too: what a file said there is still in front of it, or
/// at least the answer it gave from that file.
fn files_read(c: &Conversation) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for message in results(c).into_iter().rev() {
        for file in &message.sources {
            if !files.contains(file) {
                files.push(file.clone());
            }
        }
    }
    files
}
/// Marks the messages that phones wrote, the emails that were read, and what
/// was found out about texts, from the stored conversation. The page sends the
/// whole conversation back, and isn't asked who wrote what.
fn keep_authors(c: &mut Conversation, snapshot: &Snapshot) {
    let stored = snapshot.conversations.iter().find(|s| s.id == c.id);
    let stored = stored.map_or(&[][..], |s| &s.messages);
    let stored: std::collections::HashMap<_, _> = stored.iter().map(|m| (&m.id, m)).collect();
    let tasks = snapshot.tasks.iter().filter(|t| t.conversation_id == c.id);
    let cleared: HashSet<_> = tasks.flat_map(|t| &t.cleared).collect();
    // A page that is behind must not bring back what was cleared, also if an
    // even older one has dropped the line that says so.
    c.messages
        .retain(|m| stored.contains_key(&m.id) || !cleared.contains(&m.id));
    for m in &mut c.messages {
        let known = stored.get(&m.id);
        if let Some(known) = known.filter(|k| cleared.contains(&k.id)) {
            *m = (*known).clone();
            continue;
        }
        m.phone = known.and_then(|k| k.phone.clone());
        m.mail = known.and_then(|k| k.mail.clone());
        m.text_check = known.and_then(|k| k.text_check.clone());
        // What was found out is about the stored text.
        if let Some(known) = known.filter(|k| text_actions::attached(k).is_some()) {
            m.context.clone_from(&known.context);
        }
    }
}
/// Where the user's latest typed message is; the host's notes are not theirs.
fn question(c: &Conversation) -> Option<usize> {
    c.messages
        .iter()
        .rposition(|m| m.role == "user" && !m.is_host_note())
}
/// The user's latest message, if it was typed on this device. What a phone sent
/// is not the user's own word for writing a file here, also not after an
/// import, when it is no longer known which phone it was.
fn typed_question(c: &Conversation) -> Option<&str> {
    let asked = &c.messages[question(c)?];
    asked.phone.is_none().then_some(&asked.content)
}
/// Whether a note's whole content is one continuous piece of what the user
/// typed in their latest message, whitespace and the content's trailing
/// punctuation aside. An attached page, a tool result, a host note and
/// anything the model said never count. The piece must start and end at whole
/// words and numbers, and very short content could match by accident, so it
/// does not count either.
fn is_dictated(content: &str, c: &Conversation) -> bool {
    const MIN_WORDS: usize = 3;
    const MIN_ALPHANUMERIC: usize = 10;
    const ENDS: [char; 6] = ['.', ',', ';', ':', '!', '?'];
    const OPENERS: [char; 8] = ['"', '\'', '\u{201c}', '\u{2018}', '(', '[', '`', '*'];
    const CLOSERS: [char; 8] = ['"', '\'', '\u{201d}', '\u{2019}', ')', ']', '`', '*'];
    let plain = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some(said) = typed_question(c) else {
        return false;
    };
    let said = plain(said);
    let content = plain(content);
    let content = content.trim_end_matches(|c: char| ENDS.contains(&c) || c == '\u{2026}');
    if content.split(' ').count() < MIN_WORDS
        || content.chars().filter(|c| c.is_alphanumeric()).count() < MIN_ALPHANUMERIC
    {
        return false;
    }
    said.match_indices(content).any(|(at, _)| {
        let before = said[..at].trim_end_matches(OPENERS);
        let after = said[at + content.len()..].trim_start_matches(|c: char| {
            ENDS.contains(&c) || CLOSERS.contains(&c) || c == '\u{2026}'
        });
        // "don't": a quote mark opens something only after a space.
        let starts = before.is_empty() || before.ends_with(' ');
        // "4,200": punctuation ends something only before a space.
        let ends = after.is_empty() || after.starts_with(' ');
        starts && ends
    })
}
/// A short reply that announces a tool action ("Let me read the file.") or
/// denies having access to the files, with no call made. Deliberately narrow:
/// an answer that merely mentions a file or a verb is never held back.
fn narrates_call(text: &str) -> bool {
    const MAX_CHARS: usize = 400;
    const INTENT: [&str; 9] = [
        "let me ",
        "i will ",
        "i'll ",
        "i need to ",
        "i should ",
        "i am going to ",
        "i'm going to ",
        "first, i ",
        "let's ",
    ];
    const VERBS: [&str; 10] = [
        "read", "open", "search", "look", "list", "check", "find", "write", "save", "call",
    ];
    const DENIAL: [&str; 6] = [
        "cannot access",
        "can't access",
        "cannot directly access",
        "do not have access",
        "don't have access",
        "unable to access",
    ];
    let text = text.trim();
    if text.is_empty() || text.chars().count() > MAX_CHARS || text.contains("<tool_call") {
        return false;
    }
    let lower = text.to_lowercase();
    if DENIAL.iter().any(|d| lower.contains(d)) {
        return true;
    }
    // Intent and verb in the same sentence, the verb within a few words.
    lower.split(['.', '!', '?', '\n']).any(|sentence| {
        INTENT.iter().any(|lead| {
            sentence.find(lead).is_some_and(|at| {
                let after = &sentence[at + lead.len()..];
                let window: String = after
                    .split_whitespace()
                    .take(4)
                    .collect::<Vec<_>>()
                    .join(" ");
                VERBS
                    .iter()
                    .any(|verb| window.split_whitespace().any(|w| w.starts_with(verb)))
            })
        })
    })
}
/// The calls of the latest assistant message that no tool message answers yet.
fn outstanding_calls(c: &Conversation) -> Vec<ToolCall> {
    let Some(index) = c.messages.iter().rposition(|m| m.role == "assistant") else {
        return Vec::new();
    };
    let answered: Vec<&str> = c.messages[index + 1..]
        .iter()
        .filter_map(|m| m.tool_call_id.as_deref())
        .collect();
    c.messages[index]
        .tool_calls
        .iter()
        .flatten()
        .filter(|call| !answered.contains(&call.id.as_str()))
        .cloned()
        .collect()
}
/// The approval for writing `path`: the path as it will be written, bound
/// to the file's current version. Fails, in words for whoever asked, when
/// the path is not allowed or the file cannot be checked.
fn proposal(
    task: &Task,
    call: &ToolCall,
    grant: &Grant,
    folder: &Folder,
    path: &str,
    content: &str,
) -> Result<Approval, String> {
    let path = folder.note_target(path)?;
    let expected = folder.version(&path)?;
    let arguments = serde_json::json!({"path": path, "content": content});
    Ok(Approval {
        id: id(),
        task_id: task.id.clone(),
        tool_call_id: call.id.clone(),
        device: grant.device.clone(),
        tool: call.name.clone(),
        binding: tools::binding(&grant.device, &call.name, &arguments, expected.as_deref()),
        arguments,
        target: path,
        expected_version: expected,
        state: "pending".into(),
        created_at: now(),
        decided_at: None,
        decided_by: None,
        without_reading: false,
        read_files: Vec::new(),
        unrequested: false,
        cut_off: false,
    })
}
/// A finished answer in the conversation: its text, the question it
/// answered, and the files its task really read or matched, in the order
/// they were first used. From the recorded tool results, not the text.
fn answer_in(c: &Conversation, message_id: &str) -> Result<(String, String, Vec<String>), String> {
    let index = c
        .messages
        .iter()
        .position(|m| m.id == message_id)
        .ok_or("That answer is not in this conversation.")?;
    let answer = &c.messages[index];
    if answer.role != "assistant" || answer.name.is_some() || answer.interrupted {
        return Err("Only a finished answer can be saved as a note.".into());
    }
    if answer.content.trim().is_empty() {
        return Err("This answer has no text to save.".into());
    }
    let before = &c.messages[..index];
    let start = before
        .iter()
        .rposition(|m| m.role == "user" && !m.is_host_note())
        .ok_or("That answer is not in this conversation.")?;
    let mut sources: Vec<String> = Vec::new();
    for m in &before[start..] {
        // Its own reads, and a file the host kept from the question before.
        if (m.role == "tool" && !m.is_error) || is_host(m) {
            for path in &m.sources {
                if !sources.contains(path) {
                    sources.push(path.clone());
                }
            }
        }
    }
    Ok((
        answer.content.clone(),
        before[start].content.clone(),
        sources,
    ))
}
/// The folder a note about this answer goes to. Sources are paths relative to
/// the folder the answer's task read them from, so an answer that read
/// anything is saved there, whatever folder the user has picked since; one
/// that read nothing goes to the folder the user picked.
fn source_grant(
    store: &Store,
    c: &Conversation,
    message_id: &str,
    picked: &str,
    sources: &[String],
) -> Result<Grant, String> {
    if sources.is_empty() {
        return store.grant(picked);
    }
    let read_from = store
        .snapshot()?
        .tasks
        .into_iter()
        .find(|t| t.conversation_id == c.id && t.assistant_id == message_id)
        .and_then(|t| t.grant_id);
    let Some(read_from) = read_from else {
        return store.grant(picked);
    };
    let grant = store.grant(&read_from)?;
    if grant.revoked_at.is_none() {
        return Ok(grant);
    }
    // Shared again since: the folder is the same (same canonical root, this
    // device), only the grant is new. The revoked grant itself never comes
    // back, and a different folder with the same name is not it.
    active_grant_for(store, &grant.root)?.ok_or_else(|| {
        format!(
            "This answer was read from \"{}\", which is no longer shared. Share it again to save the note beside its sources.",
            grant.label
        )
    })
}
/// The live grant for a folder on this device, by canonical root.
fn active_grant_for(store: &Store, root: &str) -> Result<Option<Grant>, String> {
    Ok(store
        .snapshot()?
        .grants
        .into_iter()
        .find(|g| g.device == store.device && g.revoked_at.is_none() && g.root == root))
}
/// The note: the answer, then the files it rests on.
/// `partly` is one of them that was only read in part.
pub fn note_text(answer: &str, sources: &[String], partly: Option<&str>) -> String {
    let mut out = answer.trim_end().to_string();
    out.push_str("\n\nSources:\n");
    if sources.is_empty() {
        out.push_str("No file in the shared folder was read for this answer.\n");
    } else {
        for path in sources {
            let part = if partly == Some(path) {
                " (only the first part was read)"
            } else {
                ""
            };
            out.push_str(&format!("- {path}{part}\n"));
        }
    }
    out
}
/// A file name from the question's first words: "who-is-the-team-lead.md".
/// Only the first sentence counts ("Who is the team lead? Say which file."),
/// and a full stop does not end it, since file names carry them.
pub fn default_note_path(question: &str) -> String {
    let first = question
        .split(['?', '!', '\n'])
        .find(|part| part.chars().any(char::is_alphanumeric))
        .unwrap_or("");
    let words: Vec<String> = first
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(6)
        .map(|w| w.to_lowercase())
        .collect();
    let mut stem = words.join("-");
    if stem.is_empty() {
        stem = "note".into();
    }
    let cut = stem
        .char_indices()
        .nth(48)
        .map(|(i, _)| i)
        .unwrap_or(stem.len());
    format!("{}.md", &stem[..cut])
}
/// A task whose action has an unknown outcome, and the approval it was
/// carrying out (absent only in damaged or very old records).
fn uncertain(store: &Store, task_id: &str) -> Result<(Task, Option<Approval>), String> {
    let task = store.task(task_id)?;
    if !task.needs_review {
        return Err("This action does not need a review.".into());
    }
    let approval = store
        .approvals_for(task_id)?
        .into_iter()
        .rev()
        .find(|a| a.state == "approved");
    Ok((task, approval))
}
/// Compares the file an approved note was going to with the approved text.
fn look(approval: &Approval, grant: &Grant) -> Result<ActionCheck, String> {
    let folder = Folder::open(grant)?;
    let Action::WriteNote { path, content } = tools::parse(&approval_call(approval))? else {
        return Err("The action was not a note.".into());
    };
    let found = folder.version(&path)?;
    let before = approval.expected_version.as_deref();
    let approved = tools::sha256(content.as_bytes());
    let label = &grant.label;
    let (status, message) = match found.as_deref() {
        None => (
            CheckStatus::Missing,
            format!("There is no file named {path} in {label}."),
        ),
        Some(now) if now == approved && before == Some(now) => (
            CheckStatus::Matches,
            format!("{path} is in {label} and matches the text you approved, but it already did before you approved it."),
        ),
        Some(now) if now == approved => (
            CheckStatus::Matches,
            format!("{path} is in {label} and matches the text you approved."),
        ),
        Some(now) if before == Some(now) => (
            CheckStatus::Unchanged,
            format!("{path} is in {label}, but it still has its earlier text, not the text you approved."),
        ),
        Some(_) => (
            CheckStatus::Different,
            format!("{path} is in {label}, but its text is different from what you approved. It may have been edited since."),
        ),
    };
    Ok(ActionCheck { status, message })
}
fn approval_call(approval: &Approval) -> ToolCall {
    ToolCall {
        id: approval.tool_call_id.clone(),
        name: approval.tool.clone(),
        arguments: approval.arguments.clone(),
    }
}
pub fn transition(task: &mut Task, next: Status) -> Result<(), String> {
    if !task.state.allows(next) {
        return Err(format!(
            "Illegal task transition: {:?} -> {:?}",
            task.state, next
        ));
    }
    task.state = next;
    Ok(())
}
#[cfg(all(target_os = "macos", any(test, debug_assertions)))]
#[path = "host_mail.rs"]
pub mod mail;
#[cfg(test)]
#[path = "probe_tests.rs"]
mod probe_tests;
#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
