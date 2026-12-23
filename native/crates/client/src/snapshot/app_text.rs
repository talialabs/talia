//! The text of the window in a picture (`SnapShotAccessibility.ts`, and the tree rules of
//! `snapShot.ts`): which of an app's windows was taken, its elements as the message carries them
//! (`SnapShotSource.accessibility`), and the plain text of them (`accessibleText`).
//!
//! What goes through here is somebody's window: it is printed nowhere.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// `SNAP_SHOT_ACCESSIBLE_TEXT_MAX_CHARS`
const TEXT_MOST: usize = 32_000;
/// `SNAP_SHOT_ACCESSIBILITY_MAX_SERIALIZED_CHARS`
const SERIALIZED_MOST: usize = 32_000;
/// `SNAP_SHOT_ACCESSIBILITY_MAX_NODES`, and the most nodes the text is read of.
const NODES_MOST: usize = 10_000;
/// How deep a tree that goes into a message is. Upstream allows 512; each level is two of JSON,
/// and talia reads no JSON deeper than 128, so a deeper tree would break the message. What is
/// below stays in the plain text.
const DEPTH_KEPT: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// One element of a window, in the words the message uses.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Element {
    pub role: String,
    pub name: Option<String>,
    pub value: Option<String>,
    pub description: Option<String>,
    pub bounds: Option<Rect>,
    pub active: bool,
    pub busy: bool,
    pub checked: Option<String>,
    pub editable: bool,
    pub enabled: Option<bool>,
    pub expanded: Option<bool>,
    pub focused: bool,
    pub selected: bool,
    pub visible: Option<bool>,
    pub actions: Vec<String>,
    pub children: Vec<Element>,
}

/// The window that was taken, as the lookup saw it.
#[derive(Debug, Clone)]
pub struct Captured<'a> {
    pub title: &'a str,
    /// The name the picture goes by: the title, or the app's where it has none.
    pub source_title: &'a str,
    pub bounds: Rect,
    pub bundle: &'a str,
}

/// What a message says of the window beside its picture: its text, and its app's icon.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Context {
    pub text: Option<String>,
    pub tree: Option<Value>,
    /// The app's icon as a PNG's data URL (`appIconDataUrl`).
    pub icon: Option<String>,
}

impl Context {
    /// Puts it into a `SnapShotSource`.
    pub fn put(&self, source: &mut Value) {
        if let Some(text) = &self.text {
            source["accessibleText"] = text.as_str().into();
        }
        if let Some(tree) = &self.tree {
            source["accessibility"] = tree.clone();
        }
        if let Some(icon) = &self.icon {
            source["appIconDataUrl"] = icon.as_str().into();
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
struct Bounds {
    x: u64,
    y: u64,
    width: u64,
    height: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
struct Node {
    role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    bounds: Option<Bounds>,
    #[serde(skip_serializing_if = "serde_json::Map::is_empty")]
    state: serde_json::Map<String, Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    actions: Vec<String>,
    children: Vec<Node>,
    /// Which it was in the walk, from 0.
    #[serde(skip)]
    number: usize,
}

/// As long as JavaScript counts it.
fn units(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// At most `most` units of `text`, without half a character.
fn cut(text: &str, most: usize) -> &str {
    let mut taken = 0;
    for (at, c) in text.char_indices() {
        taken += c.len_utf16();
        if taken > most {
            return &text[..at];
        }
    }
    text
}

/// What JavaScript's `trim` takes off.
fn space(c: char) -> bool {
    c == '\u{feff}' || c != '\u{85}' && c.is_whitespace()
}

/// `boundedSnapShotString`
fn bounded(value: Option<&str>, most: usize, truncated: &mut bool) -> Option<String> {
    let value = value?.replace('\0', "");
    let candidate = value.trim_matches(space);
    if candidate.is_empty() {
        return None;
    }
    if units(candidate) <= most {
        return Some(candidate.to_owned());
    }
    *truncated = true;
    Some(cut(candidate, most).trim_end_matches(space).to_owned())
}

/// The names and values of a tree, each once, in the order they are read
/// (`accessibleWindowText`).
fn window_text<'a, T>(
    root: &'a T,
    of: impl Fn(&'a T) -> [Option<&'a str>; 2],
    children: impl Fn(&'a T) -> &'a [T],
) -> String {
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    let mut text = String::new();
    let (mut length, mut visited) = (0, 0);
    while length < TEXT_MOST && visited < NODES_MOST {
        let Some(node) = stack.pop() else {
            break;
        };
        visited += 1;
        for value in of(node).into_iter().flatten() {
            let value = value.replace('\0', "");
            let candidate = value.trim_matches(space);
            if candidate.is_empty() || seen.contains(candidate) {
                continue;
            }
            let separator = usize::from(!text.is_empty());
            if length + separator >= TEXT_MOST {
                return text;
            }
            let part = cut(candidate, TEXT_MOST - length - separator);
            if part.is_empty() {
                return text;
            }
            if separator == 1 {
                text.push('\n');
            }
            text.push_str(part);
            length += separator + units(part);
            if part.len() < candidate.len() {
                return text;
            }
            seen.insert(candidate.to_owned());
        }
        stack.extend(children(node).iter().rev());
    }
    text
}

fn element_text(root: &Element) -> String {
    window_text(
        root,
        |e| [e.name.as_deref(), e.value.as_deref()],
        |e| &e.children,
    )
}

fn node_text(root: &Node) -> String {
    window_text(
        root,
        |n| [n.name.as_deref(), n.value.as_deref()],
        |n| &n.children,
    )
}

/// `capturedImageBounds`: a rectangle of the screen in the pixels of the picture.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixels of a picture, held between 0 and its size"
)]
fn in_image(bounds: Option<Rect>, source: Rect, image: (u32, u32)) -> Option<Bounds> {
    let bounds = bounds?;
    let finite = [bounds.x, bounds.y, bounds.width, bounds.height]
        .iter()
        .all(|side| side.is_finite());
    if !finite || source.width <= 0.0 || source.height <= 0.0 || image.0 == 0 || image.1 == 0 {
        return None;
    }
    let (wide, high) = (f64::from(image.0), f64::from(image.1));
    let (across, down) = (wide / source.width, high / source.height);
    // As JavaScript rounds: halves go up.
    let round = |value: f64| (value + 0.5).floor();
    let left = round((bounds.x - source.x) * across).max(0.0);
    let top = round((bounds.y - source.y) * down).max(0.0);
    let right = round((bounds.x + bounds.width - source.x) * across).min(wide);
    let bottom = round((bounds.y + bounds.height - source.y) * down).min(high);
    (right > left && bottom > top).then_some(Bounds {
        x: left as u64,
        y: top as u64,
        width: (right - left) as u64,
        height: (bottom - top) as u64,
    })
}

/// `accessibilityNode`, without its children.
fn node(element: &Element, bounds: Option<Bounds>, truncated: &mut bool) -> Node {
    let name = bounded(element.name.as_deref(), 1_000, truncated);
    let value = bounded(element.value.as_deref(), 8_000, truncated);
    let description = bounded(element.description.as_deref(), 2_000, truncated)
        .filter(|said| Some(said) != name.as_ref() && Some(said) != value.as_ref());
    let mut state = serde_json::Map::new();
    let mut set = |key: &str, value: Value| {
        state.insert(key.to_owned(), value);
    };
    if element.active {
        set("active", true.into());
    }
    if element.busy {
        set("busy", true.into());
    }
    if let Some(checked @ ("on" | "off" | "mixed")) = element.checked.as_deref() {
        set("checked", checked.into());
    }
    if element.editable {
        set("editable", true.into());
    }
    if element.enabled == Some(false) {
        set("enabled", false.into());
    }
    if let Some(expanded) = element.expanded {
        set("expanded", expanded.into());
    }
    if element.focused {
        set("focused", true.into());
    }
    if element.selected {
        set("selected", true.into());
    }
    if element.visible == Some(false) {
        set("visible", false.into());
    }
    let mut actions: Vec<String> = Vec::new();
    for action in &element.actions {
        if let Some(action) = bounded(Some(action), 100, truncated)
            && !actions.contains(&action)
        {
            actions.push(action);
        }
    }
    if actions.len() > 32 {
        *truncated = true;
        actions.truncate(32);
    }
    Node {
        role: bounded(Some(&element.role), 100, truncated).unwrap_or_else(|| "unknown".to_owned()),
        value: value.filter(|value| Some(value) != name.as_ref()),
        description,
        name,
        bounds,
        state,
        actions,
        children: Vec::new(),
        number: 0,
    }
}

/// A thin frame a scrolled-away element leaves on its container's edge: the line it lies on, and
/// where on that line.
fn slivers(bounds: Option<Rect>) -> Vec<(String, f64, f64)> {
    let Some(Rect {
        x,
        y,
        width,
        height,
    }) = bounds
    else {
        return Vec::new();
    };
    let finite = [x, y, width, height].iter().all(|side| side.is_finite());
    if !finite || width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    if height <= 1.0 {
        lines.push((format!("h:{y}:{height}"), x, x + width));
    }
    if width <= 1.0 {
        lines.push((format!("v:{x}:{width}"), y, y + height));
    }
    lines
}

struct Walk {
    source: Rect,
    image: (u32, u32),
    nodes: usize,
    truncated: bool,
    /// Each thin frame: the node it is, by its number, and where it lies.
    thin: HashMap<String, Vec<(usize, f64, f64)>>,
    /// The nodes on the way down to the one being read.
    above: Vec<usize>,
    /// The nodes whose frames are not to be believed.
    doubted: HashSet<usize>,
}

impl Walk {
    /// The node of `element`; none past the most nodes.
    fn visit(&mut self, element: &Element, root: bool, depth: usize) -> Option<Node> {
        if self.nodes >= NODES_MOST {
            self.truncated = true;
            return None;
        }
        let bounds = if root {
            Some(Bounds {
                x: 0,
                y: 0,
                width: u64::from(self.image.0),
                height: u64::from(self.image.1),
            })
        } else {
            in_image(element.bounds, self.source, self.image)
        };
        let number = self.nodes;
        let mut made = node(element, bounds, &mut self.truncated);
        made.number = number;
        self.nodes += 1;
        if !root {
            for (line, start, end) in slivers(element.bounds) {
                let others = self.thin.entry(line).or_default();
                for &(other, from, to) in others.iter() {
                    if self.above.contains(&other) || from >= end || start >= to {
                        continue;
                    }
                    self.doubted.insert(other);
                    self.doubted.insert(number);
                }
                others.push((number, start, end));
            }
        }
        if depth >= 512 {
            self.truncated |= !element.children.is_empty();
            return Some(made);
        }
        self.above.push(number);
        for child in &element.children {
            let Some(child) = self.visit(child, false, depth + 1) else {
                break;
            };
            made.children.push(child);
        }
        self.above.pop();
        Some(made)
    }
}

/// A later frame can put an earlier one in doubt: those are settled when the walk is over.
fn settle(node: &mut Node, doubted: &HashSet<usize>) {
    if doubted.contains(&node.number) {
        node.bounds = None;
    }
    for child in &mut node.children {
        settle(child, doubted);
    }
}

fn anonymous(node: &Node) -> bool {
    node.role == "group"
        && node.name.is_none()
        && node.value.is_none()
        && node.description.is_none()
        && node.state.is_empty()
        && node.actions.is_empty()
}

/// Groups that say nothing give way to what is in them.
fn flatten(mut node: Node, root: bool) -> Vec<Node> {
    node.children = std::mem::take(&mut node.children)
        .into_iter()
        .flat_map(|child| flatten(child, false))
        .collect();
    if !root && anonymous(&node) && node.children.len() < 2 {
        return node.children;
    }
    vec![node]
}

struct Budget {
    nodes: usize,
    chars: usize,
    truncated: bool,
}

impl Budget {
    fn keep(&mut self, mut node: Node, required: bool, depth: usize) -> Option<Node> {
        let children = std::mem::take(&mut node.children);
        let chars = serde_json::to_string(&node).map_or(0, |one| units(&one)) + 1;
        if !required && (self.nodes >= NODES_MOST || self.chars + chars > SERIALIZED_MOST) {
            self.truncated = true;
            return None;
        }
        self.nodes += 1;
        self.chars += chars;
        if depth >= DEPTH_KEPT {
            self.truncated |= !children.is_empty();
            return Some(node);
        }
        for child in children {
            let Some(child) = self.keep(child, false, depth + 1) else {
                break;
            };
            node.children.push(child);
        }
        Some(node)
    }
}

/// `accessibleWindowElementTree` and `compactAccessibilityTree`: the tree that is sent, and
/// whether anything was left out of it.
fn element_tree(window: &Element, source: Rect, image: (u32, u32)) -> Option<(Node, bool)> {
    let mut walk = Walk {
        source,
        image,
        nodes: 0,
        truncated: false,
        thin: HashMap::new(),
        above: Vec::new(),
        doubted: HashSet::new(),
    };
    let mut root = walk.visit(window, true, 0)?;
    settle(&mut root, &walk.doubted);
    let root = flatten(root, true).pop()?;
    let mut budget = Budget {
        nodes: 0,
        chars: 256,
        truncated: false,
    };
    let root = budget.keep(root, true, 0)?;
    Some((root, walk.truncated || budget.truncated))
}

fn near(a: Rect, b: Rect) -> bool {
    [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height]
        .iter()
        .all(|by| by.abs() <= 2.0)
}

/// Chrome's macOS title can append the browser and the profile to the page's.
fn browser_name(bundle: &str) -> Option<&'static str> {
    let channel = bundle.strip_prefix("com.google.Chrome");
    if matches!(channel, Some("" | ".beta" | ".dev" | ".canary")) {
        Some("Google Chrome")
    } else {
        (bundle == "org.chromium.Chromium").then_some("Chromium")
    }
}

/// Which of the app's windows is the one that was taken (`findAccessibleWindow`, by the screen's
/// own frames).
#[must_use]
pub fn find_window(windows: &[Element], captured: &Captured) -> Option<usize> {
    let titles: Vec<&str> = [captured.title, captured.source_title]
        .iter()
        .map(|title| title.trim_matches(space))
        .filter(|title| !title.is_empty())
        .collect();
    let fits = |w: &Element| w.bounds.is_some_and(|b| near(b, captured.bounds));
    let name = |w: &Element| {
        w.name
            .as_deref()
            .unwrap_or_default()
            .trim_matches(space)
            .to_owned()
    };
    let one = |found: &[usize]| match found {
        [only] => Some(*only),
        _ => None,
    };
    let all = |keep: &dyn Fn(&Element) -> bool| -> Vec<usize> {
        let numbered = windows.iter().enumerate();
        numbered
            .filter(|(_, w)| keep(w))
            .map(|(at, _)| at)
            .collect()
    };
    if !titles.is_empty() {
        let matches = all(&|w| titles.contains(&name(w).as_str()) && fits(w));
        if let Some(found) = one(&matches) {
            return Some(found);
        }
        let active: Vec<usize> = matches
            .iter()
            .copied()
            .filter(|&at| windows[at].active)
            .collect();
        if let Some(found) = one(&active) {
            return Some(found);
        }
        if matches.len() > 1 {
            return None;
        }
        if let Some(browser) = browser_name(captured.bundle) {
            let matches = all(&|w| {
                let name = name(w);
                fits(w)
                    && titles.iter().any(|title| {
                        let rest = name.strip_prefix(&format!("{title} - {browser}"));
                        rest.is_some_and(|rest| rest.is_empty() || profile(rest))
                    })
            });
            if let Some(found) = one(&matches) {
                return Some(found);
            }
        }
    }
    one(&all(&|w| name(w).is_empty() && fits(w)))
}

/// ` - Work`, ` – Work`, ` — Work`
fn profile(rest: &str) -> bool {
    let mut chars = rest.chars();
    chars.next() == Some(' ')
        && matches!(chars.next(), Some('-' | '–' | '—'))
        && chars.next() == Some(' ')
        && chars.next().is_some_and(|c| !space(c))
}

/// What a message says of `window`, in a picture of `image` pixels
/// (`accessibilityReadSnapshot`). `unfinished`: the reading ran out of its time.
#[must_use]
pub fn context(
    window: &Element,
    captured: &Captured,
    image: (u32, u32),
    unfinished: bool,
) -> Context {
    let source = window.bounds.unwrap_or(captured.bounds);
    let rich = element_tree(window, source, image);
    let rich_text = rich
        .as_ref()
        .map(|(root, _)| node_text(root))
        .filter(|text| !text.is_empty());
    let flat = (!unfinished)
        .then(|| element_text(window))
        .filter(|text| !text.is_empty());
    let text = flat.clone().or_else(|| rich_text.clone());
    let as_tree = |root: &Node, truncated: bool| {
        json!({
            "format": "element-tree",
            "coordinateSpace": "captured-image",
            "imageSize": {"width": image.0, "height": image.1},
            "truncated": truncated,
            "root": root,
        })
    };
    let whole = rich.as_ref().filter(|(_, truncated)| {
        !unfinished && (!truncated || text.is_none() || text == rich_text)
    });
    let tree = match (whole, &flat, &rich) {
        (Some((root, truncated)), ..) => Some(as_tree(root, *truncated)),
        (None, Some(flat), _) => Some(json!({
            "format": "flat-text",
            "text": flat,
            "truncated": units(flat) >= TEXT_MOST,
        })),
        (None, None, Some((root, _))) => Some(as_tree(root, true)),
        (None, None, None) => None,
    };
    Context {
        text,
        tree,
        icon: None,
    }
}

/// The source of a picture that was made smaller (or larger) after it was read: the frames of its
/// tree go with it (`resizeSnapShotSource`).
#[must_use]
pub fn resize_source(source: &Value, size: (u32, u32)) -> Option<Value> {
    let tree = &source["accessibility"];
    if tree["format"] != "element-tree" {
        return None;
    }
    let was = |side: &str| tree["imageSize"][side].as_u64().filter(|&side| side > 0);
    let (width, height) = (was("width")?, was("height")?);
    if (width, height) == (u64::from(size.0), u64::from(size.1)) {
        return None;
    }
    let mut source = source.clone();
    let to = (u64::from(size.0), u64::from(size.1));
    resize_node(&mut source["accessibility"]["root"], (width, height), to);
    source["accessibility"]["imageSize"] = json!({"width": size.0, "height": size.1});
    Some(source)
}

fn resize_node(node: &mut Value, from: (u64, u64), to: (u64, u64)) {
    if let Some(bounds) = node["bounds"].as_object() {
        let side = |name: &str| bounds.get(name).and_then(Value::as_u64).unwrap_or(0);
        // Halves go up, as `Math.round` takes them.
        let scaled = |at: u64, from: u64, to: u64| to.min((2 * at * to + from) / (2 * from));
        let x = scaled(side("x"), from.0, to.0);
        let y = scaled(side("y"), from.1, to.1);
        let right = scaled(side("x") + side("width"), from.0, to.0);
        let bottom = scaled(side("y") + side("height"), from.1, to.1);
        node["bounds"] = if right > x && bottom > y {
            json!({"x": x, "y": y, "width": right - x, "height": bottom - y})
        } else {
            Value::Null
        };
    }
    for child in node["children"].as_array_mut().into_iter().flatten() {
        resize_node(child, from, to);
    }
}
