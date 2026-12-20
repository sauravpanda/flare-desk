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
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub interrupted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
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
                | (WaitingForApproval, Cancelled)
        )
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    pub model_steps: u32,
    pub tool_calls: u32,
    pub timeout_ms: u64,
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
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Submit {
    pub idempotency_key: String,
    pub conversation: Conversation,
    pub settings: Settings,
    pub retry_of: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub version: u32,
    pub provider: String,
    pub incremental: bool,
    pub cancellation: String,
    pub context_tokens: Option<u32>,
    pub tools: bool,
}
#[derive(Clone, Debug)]
pub enum GenerationEvent {
    Text(String),
    ToolRequest(Value),
}
