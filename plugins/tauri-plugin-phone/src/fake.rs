//! An in-memory phone for tests: a fixed screen, a list of installed apps,
//! and a record of every action, with the same checks the real service makes.
use crate::{
    error::{Error, Result},
    models::*,
    validate, PhoneActuator,
};
use std::sync::Mutex;

/// One action the fake was asked to perform, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FakeAction {
    RequestPermission,
    Tap(Tap),
    TypeText(TypeText),
    Swipe(Swipe),
    Press(Key),
    Launch(String),
}

#[derive(Debug)]
struct State {
    enabled: bool,
    package: Option<String>,
    screen: Size,
    nodes: Vec<Node>,
    generation: u64,
    installed: Vec<String>,
    actions: Vec<FakeAction>,
    screenshot_calls: u32,
}

#[derive(Debug)]
pub struct FakePhone {
    state: Mutex<State>,
}
impl Default for FakePhone {
    fn default() -> Self {
        Self::new()
    }
}
impl FakePhone {
    /// A phone with the service on, a 1080×2400 screen and no apps.
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State {
                enabled: true,
                package: None,
                screen: Size {
                    width: 1080,
                    height: 2400,
                },
                nodes: Vec::new(),
                generation: 0,
                installed: Vec::new(),
                actions: Vec::new(),
                screenshot_calls: 0,
            }),
        }
    }
    /// A phone whose user has not turned the service on.
    pub fn disabled() -> Self {
        let phone = Self::new();
        phone.set_enabled(false);
        phone
    }
    pub fn set_enabled(&self, enabled: bool) {
        self.state.lock().unwrap().enabled = enabled;
    }
    /// Replaces the window in front. Node ids are reassigned in order.
    pub fn with_screen(self, package: &str, nodes: Vec<Node>) -> Self {
        self.show(package, nodes);
        self
    }
    pub fn show(&self, package: &str, nodes: Vec<Node>) {
        let mut state = self.state.lock().unwrap();
        state.package = Some(package.into());
        state.nodes = nodes
            .into_iter()
            .enumerate()
            .map(|(index, node)| Node {
                id: index as u32,
                ..node
            })
            .collect();
    }
    pub fn with_installed(self, packages: &[&str]) -> Self {
        self.state
            .lock()
            .unwrap()
            .installed
            .extend(packages.iter().map(|p| p.to_string()));
        self
    }
    pub fn actions(&self) -> Vec<FakeAction> {
        self.state.lock().unwrap().actions.clone()
    }
    pub fn screenshot_calls(&self) -> u32 {
        self.state.lock().unwrap().screenshot_calls
    }
    /// The current text of a node, after any `type_text`.
    pub fn node_text(&self, id: u32) -> Option<String> {
        self.state
            .lock()
            .unwrap()
            .nodes
            .iter()
            .find(|n| n.id == id)
            .and_then(|n| n.text.clone())
    }
    fn ready(&self) -> Result<std::sync::MutexGuard<'_, State>> {
        let state = self.state.lock().unwrap();
        if state.enabled {
            Ok(state)
        } else {
            Err(Error::ServiceNotEnabled)
        }
    }
}

/// A node builder for tests: a clickable button with a label, and so on.
pub fn node(class: &str, text: Option<&str>, bounds: Bounds) -> Node {
    Node {
        class: class.into(),
        text: text.map(Into::into),
        bounds,
        enabled: true,
        ..Node::default()
    }
}

impl PhoneActuator for FakePhone {
    fn status(&self) -> Result<Status> {
        let state = self.state.lock().unwrap();
        Ok(Status {
            supported: true,
            service_enabled: state.enabled,
            api_level: 35,
            can_screenshot: true,
            foreground_package: state.package.clone(),
        })
    }
    fn request_permission(&self) -> Result<()> {
        self.state
            .lock()
            .unwrap()
            .actions
            .push(FakeAction::RequestPermission);
        Ok(())
    }
    fn tree(&self, options: &TreeOptions) -> Result<Tree> {
        validate::tree_options(options)?;
        let mut state = self.ready()?;
        state.generation += 1;
        let mut nodes: Vec<Node> = state
            .nodes
            .iter()
            .filter(|n| n.depth < options.max_depth)
            .cloned()
            .map(|mut n| {
                let clip = |text: Option<String>| {
                    text.map(|t| t.chars().take(options.max_text_chars as usize).collect())
                };
                n.text = if n.password { None } else { clip(n.text) };
                n.description = clip(n.description);
                n
            })
            .collect();
        let truncated = nodes.len() > options.max_nodes as usize || nodes.len() < state.nodes.len();
        nodes.truncate(options.max_nodes as usize);
        Ok(Tree {
            generation: state.generation,
            package: state.package.clone(),
            screen: state.screen,
            nodes,
            truncated,
        })
    }
    fn screenshot(&self, options: &ScreenshotOptions) -> Result<Screenshot> {
        validate::screenshot_options(options)?;
        let mut state = self.ready()?;
        state.screenshot_calls += 1;
        let longest = state.screen.width.max(state.screen.height).max(1);
        let scale = (options.max_dimension as f64 / longest as f64).min(1.0);
        Ok(Screenshot {
            width: ((state.screen.width as f64 * scale).round() as u32).max(1),
            height: ((state.screen.height as f64 * scale).round() as u32).max(1),
            mime: "image/jpeg".into(),
            // Not an image; tests only check the envelope.
            base64: "ZmFrZQ==".into(),
        })
    }
    fn tap(&self, tap: &Tap) -> Result<ActionResult> {
        validate::tap(tap)?;
        let mut state = self.ready()?;
        let detail = match tap.target {
            Target::Point { x, y } => {
                let on_screen = (x as u32) < state.screen.width && (y as u32) < state.screen.height;
                if !on_screen {
                    return Err(Error::Failed(format!(
                        "({x}, {y}) is off the {}×{} screen.",
                        state.screen.width, state.screen.height
                    )));
                }
                "gesture"
            }
            Target::Node { id, generation } => {
                if generation.is_some_and(|g| g != state.generation) {
                    return Err(Error::Failed(
                        "The screen was read again since that node id; read it and pick the node again."
                            .into(),
                    ));
                }
                let Some(node) = state.nodes.iter().find(|n| n.id == id) else {
                    return Err(Error::Failed(format!(
                        "Node {id} is not in the last screen read."
                    )));
                };
                if node.bounds.is_empty() {
                    return Err(Error::Failed(format!("Node {id} has no bounds to tap.")));
                }
                if tap.long_press && node.long_clickable || !tap.long_press && node.clickable {
                    "click action"
                } else {
                    "gesture"
                }
            }
        };
        state.actions.push(FakeAction::Tap(*tap));
        Ok(ActionResult {
            performed: true,
            detail: Some(detail.into()),
        })
    }
    fn type_text(&self, input: &TypeText) -> Result<ActionResult> {
        validate::type_text(input)?;
        let mut state = self.ready()?;
        let index = match input.node {
            Some(id) => state.nodes.iter().position(|n| n.id == id).ok_or_else(|| {
                Error::Failed(format!("Node {id} is not in the last screen read."))
            })?,
            None => state
                .nodes
                .iter()
                .position(|n| n.focused && n.editable)
                .ok_or_else(|| {
                    Error::Failed(
                        "No text field has focus. Tap a field first, or pass its node id.".into(),
                    )
                })?,
        };
        if !state.nodes[index].editable {
            return Err(Error::Failed(format!(
                "Node {} is not an editable field.",
                state.nodes[index].id
            )));
        }
        let node = &mut state.nodes[index];
        node.text = Some(if input.append {
            format!("{}{}", node.text.clone().unwrap_or_default(), input.text)
        } else {
            input.text.clone()
        });
        state.actions.push(FakeAction::TypeText(input.clone()));
        Ok(ActionResult {
            performed: true,
            detail: Some("set text".into()),
        })
    }
    fn swipe(&self, swipe: &Swipe) -> Result<ActionResult> {
        validate::swipe(swipe)?;
        let mut state = self.ready()?;
        state.actions.push(FakeAction::Swipe(*swipe));
        Ok(ActionResult {
            performed: true,
            detail: Some("gesture".into()),
        })
    }
    fn press(&self, key: Key) -> Result<ActionResult> {
        let mut state = self.ready()?;
        state.actions.push(FakeAction::Press(key));
        if matches!(key, Key::Home | Key::Recents) {
            state.package = Some("com.android.launcher".into());
            state.nodes.clear();
        }
        Ok(ActionResult {
            performed: true,
            detail: None,
        })
    }
    fn launch(&self, package: &str) -> Result<ActionResult> {
        validate::package(package)?;
        let mut state = self.ready()?;
        if !state.installed.iter().any(|p| p == package) {
            return Err(Error::Failed(format!(
                "No launchable app with package \"{package}\" is installed."
            )));
        }
        state.package = Some(package.into());
        state.nodes.clear();
        state.actions.push(FakeAction::Launch(package.into()));
        Ok(ActionResult {
            performed: true,
            detail: None,
        })
    }
}
