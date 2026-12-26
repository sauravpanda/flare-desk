//! The text of an HTML mail as a reader sees it. The parser follows the same
//! rules as browsers, so broken HTML can't show a person one thing and the
//! model another. Nothing is loaded, and no HTML leaves this file.
use html5ever::{
    parse_document,
    tendril::{StrTendril, TendrilSink},
    tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeBuilderOpts, TreeSink},
    Attribute, ExpandedName, ParseOpts, QualName,
};
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::HashMap,
    time::{Duration, Instant},
};

/// Real mail stays far below these. Without them, a small mail could take
/// minutes or gigabytes.
const MAX_DEPTH: usize = 500;
const MAX_NODES: usize = 100_000;
const MAX_TIME: Duration = Duration::from_secs(3);
/// Between two looks at the limits.
const CHUNK: usize = 1024;

/// Quoted replies get the `>` of a plain text mail. Also says whether some of
/// the text may be missing.
pub fn html_to_text(html: &str) -> (String, bool) {
    let options = ParseOpts {
        tree_builder: TreeBuilderOpts {
            scripting_enabled: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut parser = parse_document(Page::default(), options);
    let started = Instant::now();
    let mut rest = html;
    let mut incomplete = false;
    while !rest.is_empty() {
        let page = &parser.tokenizer.sink.sink;
        let nodes = page.nodes.borrow().len();
        if page.deep.get() || nodes > MAX_NODES || started.elapsed() > MAX_TIME {
            incomplete = true;
            break;
        }
        let mut end = CHUNK.min(rest.len());
        while !rest.is_char_boundary(end) {
            end += 1;
        }
        parser.process(StrTendril::from_slice(&rest[..end]));
        rest = &rest[end..];
    }
    let page = parser.finish();
    (page.text(), incomplete || page.deep.get())
}

/// What the parser makes: elements and text, each known by its place in a list.
struct Page {
    nodes: RefCell<Vec<Node>>,
    /// Something is nested deeper than any real mail.
    deep: Cell<bool>,
}
#[derive(Default)]
struct Node {
    parent: Option<usize>,
    children: Vec<usize>,
    depth: usize,
    text: Option<String>,
    /// Empty for what isn't an element.
    name: String,
    attributes: Vec<Attribute>,
}
#[derive(Clone)]
struct Handle {
    at: usize,
    name: QualName,
}
impl Default for Page {
    fn default() -> Self {
        Self {
            nodes: RefCell::new(vec![Node::default()]),
            deep: Cell::new(false),
        }
    }
}
impl Page {
    fn add(&self, node: Node) -> usize {
        let mut nodes = self.nodes.borrow_mut();
        nodes.push(node);
        nodes.len() - 1
    }
    fn nothing(&self) -> Handle {
        Handle {
            at: self.add(Node::default()),
            name: QualName::new(None, Default::default(), Default::default()),
        }
    }
    /// Puts something into `parent`, before the child at `place`.
    fn put(&self, parent: usize, place: usize, child: NodeOrText<Handle>) {
        let at = match child {
            NodeOrText::AppendNode(node) => {
                self.take(node.at);
                node.at
            }
            NodeOrText::AppendText(text) => {
                let mut nodes = self.nodes.borrow_mut();
                let before = place.checked_sub(1).map(|i| nodes[parent].children[i]);
                if let Some(before) = before.and_then(|at| nodes[at].text.as_mut()) {
                    before.push_str(&text);
                    return;
                }
                drop(nodes);
                self.add(Node {
                    text: Some(text.to_string()),
                    ..Node::default()
                })
            }
        };
        let mut nodes = self.nodes.borrow_mut();
        let depth = nodes[parent].depth + 1;
        if depth > MAX_DEPTH {
            self.deep.set(true);
        }
        (nodes[at].parent, nodes[at].depth) = (Some(parent), depth);
        let place = place.min(nodes[parent].children.len());
        nodes[parent].children.insert(place, at);
    }
    fn place(&self, child: usize) -> Option<(usize, usize)> {
        let nodes = self.nodes.borrow();
        let parent = nodes[child].parent?;
        // What is moved was nearly always added last.
        let place = nodes[parent].children.iter().rposition(|c| *c == child)?;
        Some((parent, place))
    }
    fn take(&self, child: usize) {
        if let Some((parent, place)) = self.place(child) {
            let mut nodes = self.nodes.borrow_mut();
            nodes[parent].children.remove(place);
            nodes[child].parent = None;
        }
    }
    fn text(&self) -> String {
        let nodes = self.nodes.borrow();
        let mut out = Lines::default();
        // What is still to do, the next last. `None` is the end of an element.
        let mut left = vec![(0, Some(Shown::default()))];
        while let Some((at, shown)) = left.pop() {
            let node = &nodes[at];
            let Some(mut shown) = shown else {
                out.around(&node.name);
                continue;
            };
            if let Some(text) = &node.text {
                if !shown.small && !shown.unseen && !shown.clear {
                    out.text(text, shown.quoted);
                }
                continue;
            }
            if NEVER.contains(&node.name.as_str()) || shown.hides(node) {
                continue;
            }
            if node.name == "br" {
                out.end();
                continue;
            }
            out.around(&node.name);
            left.push((at, None));
            let children = node.children.iter().rev();
            left.extend(children.map(|child| (*child, Some(shown))));
        }
        out.done
    }
}
impl TreeSink for Page {
    type Handle = Handle;
    type Output = Self;
    type ElemName<'a> = ExpandedName<'a>;

    fn finish(self) -> Self {
        self
    }
    fn parse_error(&self, _: Cow<'static, str>) {}
    fn get_document(&self) -> Handle {
        Handle {
            at: 0,
            name: QualName::new(None, Default::default(), Default::default()),
        }
    }
    fn elem_name<'a>(&'a self, target: &'a Handle) -> ExpandedName<'a> {
        target.name.expanded()
    }
    fn create_element(
        &self,
        name: QualName,
        attributes: Vec<Attribute>,
        _: ElementFlags,
    ) -> Handle {
        let at = self.add(Node {
            name: name.local.to_string(),
            attributes,
            ..Node::default()
        });
        Handle { at, name }
    }
    fn create_comment(&self, _: StrTendril) -> Handle {
        self.nothing()
    }
    fn create_pi(&self, _: StrTendril, _: StrTendril) -> Handle {
        self.nothing()
    }
    fn append(&self, parent: &Handle, child: NodeOrText<Handle>) {
        let end = self.nodes.borrow()[parent.at].children.len();
        self.put(parent.at, end, child);
    }
    fn append_based_on_parent_node(
        &self,
        element: &Handle,
        before: &Handle,
        child: NodeOrText<Handle>,
    ) {
        if self.place(element.at).is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(before, child);
        }
    }
    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}
    /// A template is never shown, so its contents may as well be its children.
    fn get_template_contents(&self, target: &Handle) -> Handle {
        target.clone()
    }
    fn same_node(&self, a: &Handle, b: &Handle) -> bool {
        a.at == b.at
    }
    fn set_quirks_mode(&self, _: QuirksMode) {}
    fn append_before_sibling(&self, sibling: &Handle, child: NodeOrText<Handle>) {
        if let NodeOrText::AppendNode(node) = &child {
            self.take(node.at);
        }
        if let Some((parent, place)) = self.place(sibling.at) {
            self.put(parent, place, child);
        }
    }
    fn add_attrs_if_missing(&self, target: &Handle, more: Vec<Attribute>) {
        let known = &mut self.nodes.borrow_mut()[target.at].attributes;
        for one in more {
            if !known.iter().any(|a| a.name == one.name) {
                known.push(one);
            }
        }
    }
    fn remove_from_parent(&self, target: &Handle) {
        self.take(target.at);
    }
    fn reparent_children(&self, node: &Handle, parent: &Handle) {
        let mut nodes = self.nodes.borrow_mut();
        let children = std::mem::take(&mut nodes[node.at].children);
        let depth = nodes[parent.at].depth + 1;
        for child in &children {
            (nodes[*child].parent, nodes[*child].depth) = (Some(parent.at), depth);
        }
        nodes[parent.at].children.extend(children);
    }
}

/// Elements whose text no browser shows.
const NEVER: [&str; 7] = [
    "script", "style", "title", "template", "iframe", "noembed", "noframes",
];
/// How an element's text looks, as far as that can hide it. Elements pass it on
/// to what is in them.
#[derive(Clone, Copy, Default)]
struct Shown {
    small: bool,
    unseen: bool,
    clear: bool,
    quoted: bool,
}
impl Shown {
    /// Takes in what an element sets, and says whether it hides all that is in
    /// it. These are the usual ways to hide text in a mail. Others exist, and
    /// style sheets aren't looked at. In doubt, text counts as visible.
    fn hides(&mut self, node: &Node) -> bool {
        let value = |name: &str| {
            let mut found = node.attributes.iter();
            let found = found.find(|a| &*a.name.local == name);
            found.map(|a| a.value.to_ascii_lowercase())
        };
        let style = declarations(&value("style").unwrap_or_default());
        let get = |name: &str| style.get(name).map_or("", String::as_str);
        self.quoted |= node.name == "blockquote";
        match get("visibility") {
            "hidden" | "collapse" => self.unseen = true,
            "visible" | "initial" => self.unseen = false,
            _ => {}
        }
        match get("color") {
            "" | "inherit" | "currentcolor" => {}
            color => self.clear = is_clear(color),
        }
        if node.name == "font" {
            self.small &= value("size").is_none();
            self.clear &= value("color").is_none();
        }
        // The size is the first length in `font`, after a weight or a style.
        let mut font = get("font").split([' ', '/']);
        let font =
            font.find(|word| length(word).is_some_and(|(n, unit)| n == 0.0 || !unit.is_empty()));
        for size in [font.unwrap_or(""), get("font-size")] {
            match length(size) {
                Some((n, "em" | "%" | "ex" | "ch")) => self.small |= n < 0.1,
                Some((n, "rem")) => self.small = n < 0.1,
                Some((n, _)) => self.small = n < 2.0,
                None => self.small &= matches!(size, "" | "inherit" | "smaller" | "larger"),
            }
        }
        let zero = |name: &str| length(get(name)).is_some_and(|(n, _)| n == 0.0);
        let far =
            |name: &str| length(get(name)).is_some_and(|(n, unit)| n <= -500.0 && unit == "px");
        // Sizes don't limit these.
        let grows = get("display").is_empty()
            && [
                "a", "b", "em", "font", "i", "span", "strong", "table", "tbody", "td", "th", "tr",
                "u",
            ]
            .contains(&node.name.as_str());
        let clipped = matches!(get("overflow"), "hidden" | "clip")
            && ["height", "max-height", "width", "max-width"]
                .iter()
                .any(|name| zero(name));
        let moved = matches!(get("position"), "absolute" | "fixed" | "relative");
        get("display") == "none"
            || get("display").is_empty() && value("hidden").is_some()
            || length(get("opacity")).is_some_and(|(n, unit)| n < 0.1 && unit.is_empty())
            || clipped && !grows
            || moved && (far("left") || far("top"))
            || far("margin-left")
    }
}
/// The last of several values counts, unless an earlier one is `!important`.
fn declarations(style: &str) -> HashMap<String, String> {
    let mut plain = String::with_capacity(style.len());
    let mut rest = style;
    while let Some((before, comment)) = rest.split_once("/*") {
        plain.push_str(before);
        rest = comment.split_once("*/").map_or("", |(_, after)| after);
    }
    plain.push_str(rest);
    let mut found: HashMap<String, (String, bool)> = HashMap::new();
    for rule in plain.split(';') {
        let Some((name, value)) = rule.split_once(':') else {
            continue;
        };
        let (value, important) = match value.split_once('!') {
            Some((value, mark)) => (value, mark.trim() == "important"),
            None => (value, false),
        };
        let name = name.trim().to_string();
        if important || !found.get(&name).is_some_and(|(_, important)| *important) {
            found.insert(name, (value.trim().to_string(), important));
        }
    }
    found
        .into_iter()
        .map(|(name, (value, _))| (name, value))
        .collect()
}
/// A number and its unit.
fn length(value: &str) -> Option<(f32, &str)> {
    let end = value.find(|c: char| c.is_ascii_alphabetic() || c == '%');
    let (number, unit) = value.split_at(end.unwrap_or(value.len()));
    Some((number.trim().parse().ok()?, unit))
}
fn is_clear(color: &str) -> bool {
    let inside = color.split_once('(').and_then(|(name, rest)| {
        let known = ["rgba", "rgb", "hsla", "hsl"].contains(&name.trim());
        rest.strip_suffix(')').filter(|_| known)
    });
    let parts = inside.map(|i| i.split([',', '/', ' ']).filter(|p| !p.is_empty()));
    let alpha = parts.and_then(|mut parts| parts.nth(3));
    color == "transparent" || alpha.and_then(length).is_some_and(|(n, _)| n == 0.0)
}

#[derive(Default)]
struct Lines {
    done: String,
    /// The current line has text already.
    begun: bool,
}
impl Lines {
    /// Where an element begins and where it ends.
    fn around(&mut self, name: &str) {
        match name {
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "ul" | "ol" | "dl"
            | "table" | "pre" => self.end(),
            "address" | "article" | "aside" | "body" | "center" | "dd" | "details" | "div"
            | "dt" | "fieldset" | "figure" | "footer" | "form" | "header" | "hr" | "li"
            | "main" | "nav" | "option" | "section" | "summary" | "tr" => {
                if self.begun {
                    self.end();
                }
            }
            "td" | "th" => self.text(" ", false),
            _ => {}
        }
    }
    fn text(&mut self, text: &str, quoted: bool) {
        for (i, word) in text.split(char::is_whitespace).enumerate() {
            if i > 0 && self.begun && !self.done.ends_with(' ') {
                self.done.push(' ');
            }
            if word.is_empty() {
                continue;
            }
            if !self.begun && quoted {
                self.done.push_str("> ");
            }
            self.begun = true;
            self.done.push_str(word);
        }
    }
    fn end(&mut self) {
        self.done.push('\n');
        self.begun = false;
    }
}
