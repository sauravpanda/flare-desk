//! The typed JSON shapes shared by the Rust API, the Kotlin service and the
//! webview. Every argument is validated in [`crate::validate`] before it
//! reaches the phone, and every result is bounded in size.
use serde::{Deserialize, Serialize};

/// Hard ceilings a caller may never exceed, whatever it asks for.
pub const MAX_TREE_DEPTH: u32 = 64;
pub const MAX_TREE_NODES: u32 = 2000;
pub const MAX_TEXT_CHARS: u32 = 2000;
/// Characters one `type_text` call may enter.
pub const MAX_TYPE_CHARS: usize = 2000;
pub const MAX_PACKAGE_CHARS: usize = 255;
pub const MIN_SWIPE_MS: u32 = 50;
pub const MAX_SWIPE_MS: u32 = 5000;
pub const MIN_SCREENSHOT_DIMENSION: u32 = 64;
pub const MAX_SCREENSHOT_DIMENSION: u32 = 2048;
/// A shorter or slower drag can end as a tap or a long press, which would let
/// a swipe press a button. Android's own thresholds are about 8dp (32 px on
/// the densest screens) and 400 ms; these stay well clear of both. The service
/// checks again with the device's real values.
pub const MIN_SWIPE_DISTANCE: i32 = 120;
pub const MIN_SWIPE_SPEED: i64 = 200; // pixels per second
/// Coordinates are screen pixels; no phone is wider or taller than this.
pub const MAX_COORDINATE: i32 = 16384;

/// Whether the actuator can work right now, and why not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// `false` everywhere but debug builds of the Android app.
    pub supported: bool,
    /// The accessibility service is bound: the user turned it on in the
    /// system settings and Android started it.
    pub service_enabled: bool,
    pub api_level: u32,
    /// Screenshots need Android 11 (API 30).
    pub can_screenshot: bool,
    /// Package of the window in front, as last reported to the service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_package: Option<String>,
}

/// Bounds on one screen read. Defaults fit a small model's context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TreeOptions {
    pub max_depth: u32,
    pub max_nodes: u32,
    /// Characters kept of each node's text and description.
    pub max_text_chars: u32,
    /// Skip nodes Android reports as not visible to the user.
    pub visible_only: bool,
}
impl Default for TreeOptions {
    fn default() -> Self {
        Self {
            max_depth: 24,
            max_nodes: 300,
            max_text_chars: 120,
            visible_only: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
impl Bounds {
    pub fn contains(&self, point: Point) -> bool {
        (self.left..self.right).contains(&point.x) && (self.top..self.bottom).contains(&point.y)
    }
    pub fn center(&self) -> Point {
        Point {
            x: (self.left + self.right) / 2,
            y: (self.top + self.bottom) / 2,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// One accessibility node. Ids are positions in the read they came from, so
/// they are only meaningful together with that read's `generation`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Node {
    pub id: u32,
    pub parent: Option<u32>,
    pub depth: u32,
    /// The view class, without its package (`Button`, `EditText`, `View`).
    pub class: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_id: Option<String>,
    /// The placeholder of an empty field, or its label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    pub bounds: Bounds,
    pub clickable: bool,
    pub long_clickable: bool,
    pub editable: bool,
    pub focusable: bool,
    pub focused: bool,
    pub scrollable: bool,
    pub checkable: bool,
    pub checked: bool,
    pub selected: bool,
    pub enabled: bool,
    /// A password field, or something inside one: its text, description and
    /// hint are never reported.
    pub password: bool,
}

/// The window in front, flattened in document order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tree {
    /// Increases with every read; node ids belong to one generation.
    pub generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    pub screen: Size,
    pub nodes: Vec<Node>,
    /// The depth or node limit cut the read short.
    pub truncated: bool,
}

/// Where to tap: a screen point, or a node of the read the tap names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Target {
    Point { x: i32, y: i32 },
    Node { id: u32 },
}

// Every action on what is on screen names the read it was decided from. The
// service refuses it unless that is the latest read, nothing was done since,
// the same window is in front, and the target still looks the way it was read.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tap {
    pub target: Target,
    pub generation: u64,
    #[serde(default)]
    pub long_press: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeText {
    pub text: String,
    /// The field to write into.
    pub node: u32,
    pub generation: u64,
    /// Add to the field's current text instead of replacing it.
    #[serde(default)]
    pub append: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Swipe {
    pub from: Point,
    pub to: Point,
    pub generation: u64,
    #[serde(default = "default_swipe_ms")]
    pub duration_ms: u32,
}
fn default_swipe_ms() -> u32 {
    300
}

/// The system buttons the service may press. Nothing else (power, volume,
/// notifications, quick settings) is exposed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Key {
    Back,
    Home,
    Recents,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Press {
    pub key: Key,
    /// Required for `back`, which acts on the app in front. Home and recents
    /// do the same thing whatever is on screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScreenshotOptions {
    /// The longer side is scaled down to this many pixels.
    pub max_dimension: u32,
    /// JPEG quality, 10 to 100.
    pub quality: u8,
}
impl Default for ScreenshotOptions {
    fn default() -> Self {
        Self {
            max_dimension: 720,
            quality: 70,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Screenshot {
    pub width: u32,
    pub height: u32,
    /// Always `image/jpeg` today.
    pub mime: String,
    pub base64: String,
}

/// The outcome of a screen action that did not fail outright.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionResult {
    pub performed: bool,
    /// How it was done (`click action`, `gesture`) or a note for the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// What the host will need when it registers the operations as tools: reads
/// run freely inside a session the user started, writes act on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Access {
    Read,
    Write,
}

/// Every operation the actuator offers, for registries and audit records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Status,
    Tree,
    Screenshot,
    Tap,
    TypeText,
    Swipe,
    Press,
    Launch,
}
impl Operation {
    pub const ALL: [Operation; 8] = [
        Operation::Status,
        Operation::Tree,
        Operation::Screenshot,
        Operation::Tap,
        Operation::TypeText,
        Operation::Swipe,
        Operation::Press,
        Operation::Launch,
    ];
    pub fn access(self) -> Access {
        match self {
            Operation::Status | Operation::Tree | Operation::Screenshot => Access::Read,
            Operation::Tap
            | Operation::TypeText
            | Operation::Swipe
            | Operation::Press
            | Operation::Launch => Access::Write,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Operation::Status => "status",
            Operation::Tree => "tree",
            Operation::Screenshot => "screenshot",
            Operation::Tap => "tap",
            Operation::TypeText => "type_text",
            Operation::Swipe => "swipe",
            Operation::Press => "press",
            Operation::Launch => "launch",
        }
    }
}
