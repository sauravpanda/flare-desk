use crate::{
    contract::*,
    runtime::Runtime,
    store::{validate_conversation, Store},
};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, watch};

pub struct Host {
    pub store: Mutex<Store>,
    runtime: Arc<dyn Runtime>,
    cancel: Mutex<Option<(String, watch::Sender<bool>)>>,
    fault: Mutex<Option<String>>,
    // Set when the host, not the user, stops work (e.g. a mobile app leaving the
    // foreground). The task then ends interrupted with this explanation.
    interrupt_reason: Mutex<Option<String>>,
}
impl Host {
    pub fn new(mut store: Store, runtime: Arc<dyn Runtime>) -> Result<Arc<Self>, String> {
        store.recover()?;
        Ok(Arc::new(Self {
            store: Mutex::new(store),
            runtime,
            cancel: Mutex::new(None),
            fault: Mutex::new(None),
            interrupt_reason: Mutex::new(None),
        }))
    }
    pub fn snapshot(&self) -> Result<Snapshot, String> {
        if let Some(error) = self.fault.lock().unwrap().as_ref() {
            return Err(error.clone());
        }
        self.store.lock().unwrap().snapshot()
    }
    /// Capabilities of the runtime the saved settings select.
    pub fn capabilities(&self) -> Result<Capabilities, String> {
        let settings = self.snapshot()?.settings;
        Ok(self.runtime.capabilities_for(&settings))
    }
    pub fn submit(self: &Arc<Self>, input: Submit) -> Result<Task, String> {
        self.submit_budget(input, Budget::default())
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
        if self.fault.lock().unwrap().is_some() {
            return Err(
                "Storage failed. Restart after repairing storage before submitting more work."
                    .into(),
            );
        }
        if cancel.is_some() || snapshot.tasks.iter().any(|t| t.state.active()) {
            return Err("A task is already running on this device.".into());
        }
        validate_conversation(&input.conversation)?;
        crate::runtime::endpoint(&input.settings.endpoint)?;
        if input.idempotency_key.is_empty()
            || budget.model_steps != 1
            || budget.tool_calls != 0
            || serde_json::to_vec(&input)
                .map_err(|_| "Invalid input")?
                .len()
                > budget.input_bytes
        {
            return Err("Task exceeds the supported input or step budget.".into());
        }
        if snapshot
            .tasks
            .iter()
            .any(|t| t.conversation_id == input.conversation.id && t.needs_review)
        {
            return Err("Review the uncertain action before continuing this conversation.".into());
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
        let assistant_id = id();
        conversation.messages.push(Message {
            id: assistant_id.clone(),
            role: "assistant".into(),
            content: String::new(),
            interrupted: true,
            context: None,
        });
        let mut task = Task {
            version: VERSION,
            id: id(),
            owner_device: store.device.clone(),
            conversation_id: conversation.id.clone(),
            assistant_id,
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
        };
        store.save(&mut task, Some(&conversation), "submitted")?;
        let (tx, rx) = watch::channel(false);
        *cancel = Some((task.id.clone(), tx));
        *self.interrupt_reason.lock().unwrap() = None;
        let host = self.clone();
        let output = task.clone();
        // Worker is owned by the native host, not a webview promise/subscription.
        tauri::async_runtime::spawn(async move {
            if let Err(error) = host.run(task, conversation, rx).await {
                *host.fault.lock().unwrap() = Some(error);
            }
            *host.cancel.lock().unwrap() = None;
        });
        Ok(output)
    }
    pub fn cancel(&self, task_id: &str) -> Result<(), String> {
        let cancel = self.cancel.lock().unwrap();
        let mut store = self.store.lock().unwrap();
        let mut task = store.task(task_id)?;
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
    fn persist(
        &self,
        task: &mut Task,
        c: &Conversation,
        state: Option<Status>,
        kind: &str,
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
        if let Some(state) = state {
            transition(task, state)?;
        }
        store.save(task, Some(c), kind)
    }
    async fn run(
        &self,
        mut task: Task,
        mut c: Conversation,
        mut cancel: watch::Receiver<bool>,
    ) -> Result<(), String> {
        self.persist(&mut task, &c, Some(Status::Running), "started")?;
        let messages = c.messages[..c.messages.len() - 1].to_vec();
        let (tx, mut rx) = mpsc::channel(8);
        let future = self.runtime.generate(task.settings.clone(), messages, tx);
        tokio::pin!(future);
        let deadline = tokio::time::sleep(std::time::Duration::from_millis(task.budget.timeout_ms));
        tokio::pin!(deadline);
        let mut result = None;
        let mut channel_open = true;
        loop {
            if *cancel.borrow() || task.state == Status::Cancelling {
                if task.state != Status::Cancelling {
                    self.persist(&mut task, &c, Some(Status::Cancelling), "cancel-requested")?;
                }
                let confirmed =
                    self.runtime.capabilities_for(&task.settings).cancellation == "confirmed";
                task.cancellation = if confirmed {
                    "confirmed"
                } else {
                    "client-disconnected-backend-unconfirmed"
                }
                .into();
                let reason = self.interrupt_reason.lock().unwrap().take();
                let interrupted = reason.is_some();
                task.error = reason;
                self.persist(
                    &mut task,
                    &c,
                    Some(if confirmed && !interrupted {
                        Status::Cancelled
                    } else {
                        Status::Interrupted
                    }),
                    "cancel-finished",
                )?;
                return Ok(());
            }
            if !channel_open {
                if let Some(result) = result.take() {
                    let state = match result {
                        Ok(()) => {
                            c.messages.last_mut().unwrap().interrupted = false;
                            Status::Completed
                        }
                        Err(error) => {
                            task.error = Some(error);
                            Status::Failed
                        }
                    };
                    self.persist(&mut task, &c, Some(state), "finished")?;
                    if task.state == Status::Cancelling {
                        c.messages.last_mut().unwrap().interrupted = true;
                        continue;
                    }
                    return Ok(());
                }
            }
            tokio::select! {
                biased;
                _ = cancel.changed() => {},
                _ = &mut deadline => {
                    task.error = Some("Task deadline exceeded. Backend cancellation is unconfirmed.".into());
                    task.cancellation = "client-disconnected-backend-unconfirmed".into();
                    self.persist(&mut task, &c, Some(Status::Interrupted), "timeout")?;
                    if task.state == Status::Cancelling { continue; }
                    return Ok(());
                },
                event = rx.recv(), if channel_open => match event {
                    Some(GenerationEvent::Text(text)) => {
                        let message = c.messages.last_mut().unwrap();
                        if message.content.len() + text.len() > task.budget.output_bytes {
                            task.error = Some("Output budget exceeded. Backend cancellation is unconfirmed.".into());
                            task.cancellation = "client-disconnected-backend-unconfirmed".into();
                            self.persist(&mut task, &c, Some(Status::Failed), "output-limit")?;
                            if task.state == Status::Cancelling { continue; }
                            return Ok(());
                        }
                        message.content.push_str(&text);
                        self.persist(&mut task, &c, None, "output")?;
                    },
                    Some(GenerationEvent::ToolRequest(request)) => {
                        task.error = Some(validate_tool(&request).unwrap_err());
                        self.persist(&mut task, &c, Some(Status::Failed), "tool-rejected")?;
                        if task.state == Status::Cancelling { continue; }
                        return Ok(());
                    },
                    None => channel_open = false,
                },
                value = &mut future, if result.is_none() => result = Some(value),
            }
        }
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
pub fn validate_tool(value: &serde_json::Value) -> Result<(), String> {
    if !value.is_object() || !value["name"].is_string() || !value["arguments"].is_object() {
        return Err("Malformed tool request rejected; no action was executed.".into());
    }
    Err("Unknown or unauthorized tool rejected; tools are disabled in this release.".into())
}
#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
