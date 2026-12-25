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
    Press(Press),
    Launch(String),
}

#[derive(Debug)]
struct State {
    enabled: bool,
    package: Option<String>,
    screen: Size,
    nodes: Vec<Node>,
    generation: u64,
    /// The screen as last read, until an action uses it up.
    read: Option<(Option<String>, Vec<Node>)>,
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
                read: None,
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

impl State {
    /// Uses up the read an action names, and returns what it showed.
    fn take_read(&mut self, generation: u64) -> Result<Vec<Node>> {
        if generation != self.generation || self.read.is_none() {
            return Err(Error::Failed(
                "That screen read is out of date. Read the screen again and pick from the new result."
                    .into(),
            ));
        }
        let (package, nodes) = self.read.take().unwrap_or_default();
        if package != self.package {
            return Err(Error::Failed(
                "Another window came to the front since the screen was read. Read the screen again."
                    .into(),
            ));
        }
        Ok(nodes)
    }
    /// The named node, if it is still what was read.
    fn unchanged(&self, read: &[Node], id: u32) -> Result<Node> {
        let node = read
            .iter()
            .find(|n| n.id == id)
            .ok_or_else(|| Error::Failed(format!("Node {id} is not in the last screen read.")))?;
        if subtree(&self.nodes, id) != subtree(read, id) {
            return Err(changed());
        }
        Ok(node.clone())
    }
    /// Fails if what a touch at this point is decided from has changed.
    fn point_unchanged(&self, read: &[Node], point: Point) -> Result<()> {
        if touched(&self.nodes, point) != touched(read, point) {
            return Err(changed());
        }
        Ok(())
    }
}
/// The node and everything inside it. Parents come before their children.
fn subtree(nodes: &[Node], id: u32) -> Vec<&Node> {
    let mut inside = vec![id];
    nodes
        .iter()
        .filter(|n| {
            let within = n.id == id || n.parent.is_some_and(|p| inside.contains(&p));
            if within {
                inside.push(n.id);
            }
            within
        })
        .collect()
}
/// Every node that covers a point, and everything inside those that take a
/// press, as the service compares them.
fn touched(nodes: &[Node], point: Point) -> Vec<&Node> {
    nodes
        .iter()
        .filter(|n| n.bounds.contains(point))
        .flat_map(|n| {
            if n.clickable || n.long_clickable {
                subtree(nodes, n.id)
            } else {
                vec![n]
            }
        })
        .collect()
}
fn changed() -> Error {
    Error::Failed(
        "That part of the screen changed since it was read. Read the screen again.".into(),
    )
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
                if n.password {
                    (n.text, n.description, n.hint) = (None, None, None);
                }
                n.text = clip(n.text);
                n.description = clip(n.description);
                n.hint = clip(n.hint);
                n
            })
            .collect();
        let truncated = nodes.len() > options.max_nodes as usize || nodes.len() < state.nodes.len();
        nodes.truncate(options.max_nodes as usize);
        let shown = state
            .nodes
            .iter()
            .filter(|n| nodes.iter().any(|kept| kept.id == n.id))
            .cloned()
            .collect();
        state.read = Some((state.package.clone(), shown));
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
        let read = state.take_read(tap.generation)?;
        let detail = match tap.target {
            Target::Point { x, y } => {
                let on_screen = (x as u32) < state.screen.width && (y as u32) < state.screen.height;
                if !on_screen {
                    return Err(Error::Failed(format!(
                        "({x}, {y}) is off the {}×{} screen.",
                        state.screen.width, state.screen.height
                    )));
                }
                state.point_unchanged(&read, Point { x, y })?;
                "gesture"
            }
            Target::Node { id } => {
                let node = state.unchanged(&read, id)?;
                if node.bounds.is_empty() {
                    return Err(Error::Failed(format!("Node {id} has no bounds to tap.")));
                }
                if tap.long_press && node.long_clickable || !tap.long_press && node.clickable {
                    "click action"
                } else {
                    state.point_unchanged(&read, node.bounds.center())?;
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
        let read = state.take_read(input.generation)?;
        if !state.unchanged(&read, input.node)?.editable {
            return Err(Error::Failed(format!(
                "Node {} is not an editable field.",
                input.node
            )));
        }
        let node = &mut state.nodes[input.node as usize];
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
        let read = state.take_read(swipe.generation)?;
        state.point_unchanged(&read, swipe.from)?;
        state.actions.push(FakeAction::Swipe(*swipe));
        Ok(ActionResult {
            performed: true,
            detail: Some("gesture".into()),
        })
    }
    fn press(&self, press: &Press) -> Result<ActionResult> {
        validate::press(press)?;
        let mut state = self.ready()?;
        if press.key == Key::Back {
            state.take_read(press.generation.unwrap_or_default())?;
        }
        state.read = None;
        state.actions.push(FakeAction::Press(*press));
        if matches!(press.key, Key::Home | Key::Recents) {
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
        state.read = None;
        state.actions.push(FakeAction::Launch(package.into()));
        Ok(ActionResult {
            performed: true,
            detail: None,
        })
    }
}
