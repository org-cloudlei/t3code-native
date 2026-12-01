//! A captured window's accessibility data (`snapShot.ts`, `SnapShotAccessibility.ts`): the
//! element tree in captured-image pixels, compacted and bounded as `SnapShotAccessibility`
//! allows, and the flat text agents read when the tree is cut short.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// `SNAP_SHOT_ACCESSIBLE_TEXT_MAX_CHARS`.
pub const ACCESSIBLE_TEXT_MAX_CHARS: usize = 32_000;
/// `SNAP_SHOT_ACCESSIBILITY_MAX_NODES`.
pub const MAX_NODES: usize = 10_000;
/// `SNAP_SHOT_ACCESSIBILITY_MAX_SERIALIZED_CHARS`.
pub const MAX_SERIALIZED_CHARS: usize = 32_000;
const MAX_TEXT_TREE_NODES: usize = 10_000;
/// Some apps (seen in Microsoft Outlook) expose cyclic accessibility trees; every walk is
/// bounded by depth.
pub const MAX_TREE_DEPTH: usize = 512;

/// JavaScript string lengths: the contracts' limits count UTF-16 code units.
pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// The longest prefix within `max` UTF-16 units, never splitting a surrogate pair.
pub fn utf16_prefix(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (index, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            return &text[..index];
        }
    }
    text
}

/// `String.prototype.trim`, which also strips the byte order mark.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn js_trim_end(text: &str) -> &str {
    text.trim_end_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// `boundedSnapShotString`: trimmed, NUL-free text within `max` UTF-16 units.
pub fn bounded(value: Option<&str>, max: usize, truncated: &mut bool) -> Option<String> {
    let cleaned = value?.replace('\0', "");
    let candidate = js_trim(&cleaned);
    if candidate.is_empty() {
        return None;
    }
    if utf16_len(candidate) <= max {
        return Some(candidate.to_owned());
    }
    *truncated = true;
    Some(js_trim_end(utf16_prefix(candidate, max)).to_owned())
}

pub fn bounded_quiet(value: Option<&str>, max: usize) -> Option<String> {
    bounded(value, max, &mut false)
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bounds {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageSize {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeState {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub busy: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub checked: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub editable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub expanded: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub focused: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub selected: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub visible: Option<bool>,
}

impl NodeState {
    fn is_empty(&self) -> bool {
        *self == NodeState::default()
    }
}

/// `SnapShotAccessibilityNode`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
    pub bounds: Option<Bounds>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub state: Option<NodeState>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub actions: Option<Vec<String>>,
    pub children: Vec<Node>,
}

impl Node {
    #[cfg(test)]
    pub fn leaf(role: &str) -> Self {
        Node {
            role: role.into(),
            name: None,
            value: None,
            description: None,
            bounds: None,
            state: None,
            actions: None,
            children: Vec::new(),
        }
    }

    fn anonymous_group(&self) -> bool {
        self.role == "group"
            && self.name.is_none()
            && self.value.is_none()
            && self.description.is_none()
            && self.state.is_none()
            && self.actions.is_none()
    }

    /// `JSON.stringify` of the node without its children, as the size budget counts it.
    fn own_serialized_len(&self) -> usize {
        let shell = Node {
            children: Vec::new(),
            ..self.clone()
        };
        serde_json::to_string(&shell).map_or(usize::MAX, |json| utf16_len(&json))
    }
}

/// `SnapShotAccessibility`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "format")]
pub enum Accessibility {
    #[serde(rename = "flat-text")]
    FlatText { text: String, truncated: bool },
    #[serde(rename = "element-tree")]
    ElementTree {
        #[serde(rename = "coordinateSpace")]
        coordinate_space: String,
        #[serde(rename = "imageSize")]
        image_size: ImageSize,
        truncated: bool,
        root: Box<Node>,
    },
}

/// `CapturedWindowAccessibilityContext`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Context {
    #[serde(rename = "accessibleText", skip_serializing_if = "Option::is_none", default)]
    pub accessible_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub accessibility: Option<Accessibility>,
}

/// Anything with a name, a value and children: a rich node, or a flat `tree()` dump.
pub trait TextNode {
    fn text_name(&self) -> Option<&str>;
    fn text_value(&self) -> Option<&str>;
    fn text_children(&self) -> &[Self]
    where
        Self: Sized;
}

impl TextNode for Node {
    fn text_name(&self) -> Option<&str> {
        self.name.as_deref()
    }
    fn text_value(&self) -> Option<&str> {
        self.value.as_deref()
    }
    fn text_children(&self) -> &[Self] {
        &self.children
    }
}

/// A flat dump node (`Element.tree()`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlatNode {
    pub name: Option<String>,
    pub value: Option<String>,
    pub children: Vec<FlatNode>,
}

impl TextNode for FlatNode {
    fn text_name(&self) -> Option<&str> {
        self.name.as_deref()
    }
    fn text_value(&self) -> Option<&str> {
        self.value.as_deref()
    }
    fn text_children(&self) -> &[Self] {
        &self.children
    }
}

/// `accessibleWindowText`: distinct names and values in reading order, within `max` units.
pub fn accessible_window_text<N: TextNode>(root: &N, max: usize) -> String {
    let mut seen: HashSet<String> = HashSet::new();
    let mut stack = vec![root];
    let mut text = String::new();
    let mut length = 0;
    let mut visited = 0;
    while let Some(node) = stack.pop() {
        if length >= max || visited >= MAX_TEXT_TREE_NODES {
            break;
        }
        visited += 1;
        for value in [node.text_name(), node.text_value()] {
            let Some(value) = value else { continue };
            let cleaned = value.replace('\0', "");
            let candidate = js_trim(&cleaned);
            if candidate.is_empty() || seen.contains(candidate) {
                continue;
            }
            let separator = usize::from(!text.is_empty());
            let Some(remaining) = max.checked_sub(length + separator).filter(|r| *r > 0) else {
                return text;
            };
            let kept = utf16_prefix(candidate, remaining);
            if kept.is_empty() {
                return text;
            }
            if separator == 1 {
                text.push('\n');
            }
            text.push_str(kept);
            length += separator + utf16_len(kept);
            if kept.len() < candidate.len() {
                return text;
            }
            seen.insert(candidate.to_owned());
        }
        stack.extend(node.text_children().iter().rev());
    }
    text
}

fn captured_image_bounds(
    bounds: Option<Rect>,
    source: Rect,
    image: ImageSize,
) -> Option<Bounds> {
    let bounds = bounds?;
    if source.width <= 0.
        || source.height <= 0.
        || image.width == 0
        || image.height == 0
        || ![bounds.x, bounds.y, bounds.width, bounds.height]
            .iter()
            .all(|v| v.is_finite())
    {
        return None;
    }
    let scale_x = image.width as f64 / source.width;
    let scale_y = image.height as f64 / source.height;
    let round = |v: f64| (v + 0.5).floor();
    let left = round((bounds.x - source.x) * scale_x).max(0.);
    let top = round((bounds.y - source.y) * scale_y).max(0.);
    let right = round((bounds.x + bounds.width - source.x) * scale_x).min(image.width as f64);
    let bottom = round((bounds.y + bounds.height - source.y) * scale_y).min(image.height as f64);
    (right > left && bottom > top).then_some(Bounds {
        x: left as u32,
        y: top as u32,
        width: (right - left) as u32,
        height: (bottom - top) as u32,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checked {
    On,
    Off,
    Mixed,
}

/// What one element reports, each property read once.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementInfo {
    pub role: Option<String>,
    pub name: Option<String>,
    pub value: Option<String>,
    pub description: Option<String>,
    pub bounds: Option<Rect>,
    pub actions: Vec<String>,
    pub active: bool,
    pub busy: bool,
    pub checked: Option<Checked>,
    pub editable: bool,
    pub enabled: bool,
    pub expanded: Option<bool>,
    pub focused: bool,
    pub selected: bool,
    pub visible: bool,
}

impl Default for ElementInfo {
    fn default() -> Self {
        ElementInfo {
            role: None,
            name: None,
            value: None,
            description: None,
            bounds: None,
            actions: Vec::new(),
            active: false,
            busy: false,
            checked: None,
            editable: false,
            enabled: true,
            expanded: None,
            focused: false,
            selected: false,
            visible: true,
        }
    }
}

/// An accessibility element whose children can be read (xa11y's `Element`, or a fake).
pub trait Element: Sized {
    fn info(&self) -> ElementInfo;
    /// `None` when the element cannot list children at all, `Err` when listing failed.
    fn children(&self) -> Option<Result<Vec<Self>, ()>>;
}

fn accessibility_node(
    info: &ElementInfo,
    source: Rect,
    image: ImageSize,
    root: bool,
    locations_reliable: bool,
    truncated: &mut bool,
) -> Node {
    let name = bounded(info.name.as_deref(), 1_000, truncated);
    let value = bounded(info.value.as_deref(), 8_000, truncated);
    let description = bounded(info.description.as_deref(), 2_000, truncated);
    let state = NodeState {
        active: info.active.then_some(true),
        busy: info.busy.then_some(true),
        checked: info.checked.map(|checked| {
            match checked {
                Checked::On => "on",
                Checked::Off => "off",
                Checked::Mixed => "mixed",
            }
            .to_owned()
        }),
        editable: info.editable.then_some(true),
        enabled: (!info.enabled).then_some(false),
        expanded: info.expanded,
        focused: info.focused.then_some(true),
        selected: info.selected.then_some(true),
        visible: (!info.visible).then_some(false),
    };
    let mut actions: Vec<String> = Vec::new();
    for action in &info.actions {
        if let Some(action) = bounded_quiet(Some(action), 100)
            && !actions.contains(&action)
        {
            actions.push(action);
        }
    }
    actions.truncate(32);
    let value = value.filter(|value| Some(value) != name.as_ref());
    let description = description
        .filter(|description| Some(description) != name.as_ref() && Some(description) != value.as_ref());
    Node {
        role: bounded_quiet(info.role.as_deref(), 100).unwrap_or_else(|| "unknown".into()),
        name,
        value,
        description,
        bounds: if root {
            (image.width > 0 && image.height > 0).then_some(Bounds {
                x: 0,
                y: 0,
                width: image.width,
                height: image.height,
            })
        } else if locations_reliable {
            captured_image_bounds(info.bounds, source, image)
        } else {
            None
        },
        state: (!state.is_empty()).then_some(state),
        actions: (!actions.is_empty()).then_some(actions),
        children: Vec::new(),
    }
}

fn compact_nodes(node: &Node, root: bool, locations_reliable: bool) -> Vec<Node> {
    let children: Vec<Node> = node
        .children
        .iter()
        .flat_map(|child| compact_nodes(child, false, locations_reliable))
        .collect();
    let compacted = Node {
        bounds: if !root && !locations_reliable {
            None
        } else {
            node.bounds
        },
        children,
        ..node.clone()
    };
    if !root && compacted.anonymous_group() {
        match compacted.children.len() {
            0 => return Vec::new(),
            1 => return compacted.children,
            _ => {}
        }
    }
    vec![compacted]
}

/// `compactAccessibilityTree`: anonymous wrappers folded away, then the tree cut to the node
/// and serialized-size budgets.
pub fn compact_tree(root: &Node, descendant_locations_reliable: bool) -> (Node, bool) {
    let compacted = compact_nodes(root, true, descendant_locations_reliable)
        .into_iter()
        .next()
        .unwrap_or_else(|| root.clone());
    let mut nodes = 0;
    let mut serialized = 256;
    let mut truncated = false;
    fn visit(
        node: &Node,
        required: bool,
        nodes: &mut usize,
        serialized: &mut usize,
        truncated: &mut bool,
    ) -> Option<Node> {
        let size = node.own_serialized_len().saturating_add(1);
        if !required && (*nodes >= MAX_NODES || serialized.saturating_add(size) > MAX_SERIALIZED_CHARS)
        {
            *truncated = true;
            return None;
        }
        *nodes += 1;
        *serialized += size;
        let mut copy = Node {
            children: Vec::new(),
            ..node.clone()
        };
        for child in &node.children {
            let Some(child) = visit(child, false, nodes, serialized, truncated) else {
                break;
            };
            copy.children.push(child);
        }
        Some(copy)
    }
    let root = visit(&compacted, true, &mut nodes, &mut serialized, &mut truncated)
        .unwrap_or(compacted);
    (root, truncated)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TreeOptions {
    /// `locationsReliable !== false`.
    pub locations_unreliable: bool,
    pub verify_descendant_locations: bool,
}

/// The rich read's progress, which a timed-out read still reports.
#[derive(Clone, Debug, Default)]
pub struct RichProgress {
    pub root: Option<Node>,
    pub truncated: bool,
    pub locations_reliable: bool,
}

/// `accessibleWindowElementTree`: walks the window depth-first, mapping bounds into the
/// captured image. `progress` keeps the partial tree for a read that runs out of time.
pub fn element_tree<E: Element>(
    element: &E,
    source: Rect,
    image: ImageSize,
    options: TreeOptions,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(&Node, bool, bool),
) -> Option<(Node, bool)> {
    struct Walk<'a> {
        source: Rect,
        image: ImageSize,
        options: TreeOptions,
        stop: &'a AtomicBool,
        nodes: usize,
        truncated: bool,
        varies: bool,
        root_bounds: Rect,
    }
    impl Walk<'_> {
        fn reliable(&self) -> bool {
            !self.options.locations_unreliable
                && (!self.options.verify_descendant_locations || self.varies)
        }
    }
    // Children are filled in place; `path` addresses the node being built so progress can
    // report the whole tree so far.
    fn visit<E: Element>(
        walk: &mut Walk,
        root: &mut Option<Node>,
        path: &mut Vec<usize>,
        current: &E,
        required: bool,
        depth: usize,
        progress: &mut dyn FnMut(&Node, bool, bool),
    ) -> bool {
        if walk.stop.load(Ordering::Relaxed) || walk.nodes >= MAX_NODES {
            walk.truncated = true;
            return false;
        }
        let info = current.info();
        if required && let Some(bounds) = info.bounds {
            walk.root_bounds = bounds;
        }
        if !required
            && let Some(bounds) = info.bounds
            && ((bounds.x - walk.root_bounds.x).abs() > 2.
                || (bounds.y - walk.root_bounds.y).abs() > 2.)
        {
            walk.varies = true;
        }
        let node = accessibility_node(
            &info,
            walk.source,
            walk.image,
            required,
            !walk.options.locations_unreliable,
            &mut walk.truncated,
        );
        walk.nodes += 1;
        match root {
            None => *root = Some(node),
            Some(tree) => {
                let parent = node_at(tree, path);
                parent.children.push(node);
                path.push(parent.children.len() - 1);
            }
        }
        let report = |walk: &Walk, root: &Option<Node>, progress: &mut dyn FnMut(&Node, bool, bool)| {
            if let Some(tree) = root {
                progress(tree, true, walk.reliable());
            }
        };
        report(walk, root, progress);
        let pop = |path: &mut Vec<usize>, required: bool| {
            if !required {
                path.pop();
            }
        };
        let children = match current.children() {
            None => {
                pop(path, required);
                return true;
            }
            Some(Err(())) => {
                walk.truncated = true;
                pop(path, required);
                return true;
            }
            Some(Ok(children)) => children,
        };
        if walk.stop.load(Ordering::Relaxed) {
            walk.truncated = true;
            pop(path, required);
            return true;
        }
        if depth >= MAX_TREE_DEPTH && !children.is_empty() {
            walk.truncated = true;
            pop(path, required);
            return true;
        }
        for child in &children {
            if !visit(walk, root, path, child, false, depth + 1, progress) {
                break;
            }
            report(walk, root, progress);
        }
        pop(path, required);
        true
    }
    fn node_at<'a>(tree: &'a mut Node, path: &[usize]) -> &'a mut Node {
        let mut node = tree;
        for index in path {
            node = &mut node.children[*index];
        }
        node
    }
    let mut walk = Walk {
        source,
        image,
        options,
        stop,
        nodes: 0,
        truncated: false,
        varies: false,
        root_bounds: source,
    };
    let mut root = None;
    let mut path = Vec::new();
    visit(&mut walk, &mut root, &mut path, element, true, 0, progress);
    let root = root?;
    let reliable = walk.reliable();
    let (compacted, cut) = compact_tree(&root, reliable);
    let truncated = walk.truncated || cut;
    progress(&compacted, truncated, reliable);
    Some((compacted, truncated))
}

/// A window candidate for `findAccessibleWindow`.
pub trait WindowCandidate {
    fn window_name(&self) -> Option<String>;
    fn window_bounds(&self) -> Option<Rect>;
    fn window_active(&self) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchMode {
    ScreenBounds,
    Wayland,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsPlatform {
    Mac,
    Windows,
    Linux,
}

#[derive(Clone, Debug)]
pub struct CapturedIdentity {
    pub title: String,
    pub source_title: Option<String>,
    pub bounds: Rect,
    pub client_bounds: Option<Rect>,
    pub platform: Option<OsPlatform>,
    pub bundle_id: Option<String>,
}

const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

fn normalize_title(value: &str, mode: MatchMode) -> String {
    let title = js_trim(value);
    if mode != MatchMode::Wayland {
        return title.to_owned();
    }
    // Terminal apps can animate a leading CLI spinner between capture and AT-SPI lookup.
    let mut chars = title.chars();
    match chars.next() {
        Some(c) if SPINNER.contains(&c) => {
            let rest = chars.as_str();
            if rest.is_empty() {
                String::new()
            } else if rest.starts_with(char::is_whitespace) {
                rest.trim_start().to_owned()
            } else {
                title.to_owned()
            }
        }
        _ => title.to_owned(),
    }
}

/// `findAccessibleWindow`: the one window whose title and bounds match the capture.
pub fn find_window<'a, W: WindowCandidate>(
    windows: &'a [W],
    captured: &CapturedIdentity,
    mode: MatchMode,
    allow_untitled_unique_bounds: bool,
) -> Option<&'a W> {
    let titles: HashSet<String> = [Some(captured.title.as_str()), captured.source_title.as_deref()]
        .into_iter()
        .flatten()
        .map(|t| normalize_title(t, mode))
        .filter(|t| !t.is_empty())
        .collect();
    let candidates: Vec<Rect> = match (mode, captured.client_bounds) {
        (MatchMode::Wayland, Some(client)) => vec![captured.bounds, client],
        _ => vec![captured.bounds],
    };
    let matches_bounds = |window: &W| {
        window.window_bounds().is_some_and(|bounds| {
            candidates.iter().any(|candidate| {
                let close = |a: f64, b: f64| (a - b).abs() <= 2.;
                close(bounds.width, candidate.width)
                    && close(bounds.height, candidate.height)
                    && (mode == MatchMode::Wayland
                        || (close(bounds.x, candidate.x) && close(bounds.y, candidate.y)))
            })
        })
    };
    if !titles.is_empty() {
        let matches: Vec<&W> = windows
            .iter()
            .filter(|w| {
                titles.contains(&normalize_title(&w.window_name().unwrap_or_default(), mode))
                    && matches_bounds(w)
            })
            .collect();
        if matches.len() == 1 {
            return Some(matches[0]);
        }
        let active: Vec<&&W> = matches.iter().filter(|w| w.window_active()).collect();
        if active.len() == 1 {
            return Some(active[0]);
        }
        if matches.len() > 1 {
            return None;
        }
        if let Some(browser) = browser_title_match(windows, &titles, captured, mode, &matches_bounds)
        {
            return Some(browser);
        }
    }
    // GTK4 frames may be unnamed; accept only a PID-scoped unique bounds match, never size alone.
    if !allow_untitled_unique_bounds {
        return None;
    }
    let untitled: Vec<&W> = windows
        .iter()
        .filter(|w| {
            normalize_title(&w.window_name().unwrap_or_default(), mode).is_empty()
                && matches_bounds(w)
        })
        .collect();
    (untitled.len() == 1).then(|| untitled[0])
}

/// Chrome's macOS AX title can append the browser and profile to the captured page title.
fn browser_title_match<'a, W: WindowCandidate>(
    windows: &'a [W],
    titles: &HashSet<String>,
    captured: &CapturedIdentity,
    mode: MatchMode,
    matches_bounds: &dyn Fn(&W) -> bool,
) -> Option<&'a W> {
    if captured.platform != Some(OsPlatform::Mac) || mode != MatchMode::ScreenBounds {
        return None;
    }
    let bundle = captured.bundle_id.as_deref().unwrap_or("");
    let browser = if matches!(
        bundle,
        "com.google.Chrome"
            | "com.google.Chrome.beta"
            | "com.google.Chrome.dev"
            | "com.google.Chrome.canary"
    ) {
        "Google Chrome"
    } else if bundle == "org.chromium.Chromium" {
        "Chromium"
    } else {
        return None;
    };
    let matches: Vec<&W> = windows
        .iter()
        .filter(|w| {
            if !matches_bounds(w) {
                return false;
            }
            let name = w.window_name().unwrap_or_default();
            let name = js_trim(&name);
            titles.iter().any(|title| {
                let prefix = format!("{title} - {browser}");
                name == prefix
                    || name.strip_prefix(&prefix).is_some_and(|rest| {
                        let mut chars = rest.chars();
                        chars.next() == Some(' ')
                            && matches!(chars.next(), Some('–' | '—' | '-'))
                            && chars.next() == Some(' ')
                            && chars.next().is_some_and(|c| !c.is_whitespace())
                    })
            })
        })
        .collect();
    (matches.len() == 1).then(|| matches[0])
}

/// What a read has gathered so far (`AccessibilityReadProgress`).
#[derive(Clone, Debug, Default)]
pub struct ReadProgress {
    pub accessible_text: Option<String>,
    pub flat_complete: bool,
    pub rich_complete: bool,
    pub rich: RichProgress,
}

/// `accessibilityReadSnapshot`: the best context the progress supports.
pub fn read_snapshot(progress: &ReadProgress, image: ImageSize) -> Option<Context> {
    let rich = progress
        .rich
        .root
        .as_ref()
        .map(|root| compact_tree(root, progress.rich.locations_reliable));
    let rich_text = rich
        .as_ref()
        .map(|(root, _)| accessible_window_text(root, ACCESSIBLE_TEXT_MAX_CHARS));
    let accessible_text = progress
        .accessible_text
        .clone()
        .or_else(|| rich_text.clone())
        .filter(|t| !t.is_empty());
    let rich_truncated = progress.rich.truncated || rich.as_ref().is_some_and(|(_, cut)| *cut);
    let tree = |truncated: bool, root: &Node| Accessibility::ElementTree {
        coordinate_space: "captured-image".into(),
        image_size: image,
        truncated,
        root: Box::new(root.clone()),
    };
    let accessibility = match &rich {
        Some((root, _))
            if progress.rich_complete
                && (!rich_truncated
                    || progress.accessible_text.as_deref().is_none_or(str::is_empty)
                    || progress.accessible_text == rich_text) =>
        {
            Some(tree(rich_truncated, root))
        }
        _ if progress.flat_complete
            && progress.accessible_text.as_deref().is_some_and(|t| !t.is_empty()) =>
        {
            let text = progress.accessible_text.clone().unwrap_or_default();
            Some(Accessibility::FlatText {
                truncated: utf16_len(&text) >= ACCESSIBLE_TEXT_MAX_CHARS,
                text,
            })
        }
        Some((root, _)) => Some(tree(true, root)),
        None => None,
    };
    if accessible_text.is_none() && accessibility.is_none() {
        return None;
    }
    Some(Context {
        accessible_text,
        accessibility,
    })
}

/// The window identity a read looks for (`AccessibleWindowIdentity`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Identity {
    pub title: String,
    pub bounds: Rect,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub client_bounds: Option<Rect>,
    pub process_id: u32,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub bundle_id: Option<String>,
    #[serde(default = "yes")]
    pub accessibility_bounds_reliable: bool,
}

fn yes() -> bool {
    true
}

/// `SnapShotAccessibilityRequest`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub active: Identity,
    pub source_title: String,
    pub image_size: ImageSize,
}

/// The accessibility tree of the running desktop: apps by PID, every app, or the foreground one.
pub trait Desktop {
    type Window: Element + WindowCandidate + Send + 'static;
    fn windows_for_pid(&self, pid: u32) -> Vec<Self::Window>;
    fn windows_of_all_apps(&self) -> Vec<Self::Window>;
    /// Windows only: the foreground app's PID and windows.
    fn foreground(&self) -> (Option<u32>, Vec<Self::Window>);
    fn flat_tree(&self, window: &Self::Window, depth: usize) -> Option<FlatNode>;
    fn match_mode(&self) -> MatchMode;
    fn platform(&self) -> OsPlatform;
}

fn foreground_absent<D: Desktop>(desktop: &D) -> bool {
    desktop.platform() != OsPlatform::Windows
}

/// `readCapturedWindowAccessibility` up to the walk: the matching window and how far its
/// locations can be trusted, or `None` when no window matches.
pub fn locate<D: Desktop>(desktop: &D, request: &Request) -> Option<(D::Window, Rect, TreeOptions)> {
    let active = &request.active;
    let foreground = (desktop.platform() == OsPlatform::Windows).then(|| desktop.foreground());
    let pid_windows = match foreground {
        Some((pid, windows)) if pid == Some(active.process_id) => windows,
        Some(_) => Vec::new(),
        None => desktop.windows_for_pid(active.process_id),
    };
    let has_pid_windows = !pid_windows.is_empty();
    let untitled = foreground_absent(desktop) && has_pid_windows;
    let windows = if has_pid_windows || !foreground_absent(desktop) {
        pid_windows
    } else {
        // Flatpak apps reach AT-SPI through xdg-dbus-proxy, so the compositor's PID misses.
        desktop.windows_of_all_apps()
    };
    let mode = desktop.match_mode();
    let captured = CapturedIdentity {
        title: active.title.clone(),
        source_title: Some(request.source_title.clone()),
        bounds: active.bounds,
        client_bounds: active.client_bounds,
        platform: Some(desktop.platform()),
        bundle_id: if has_pid_windows {
            active.bundle_id.clone()
        } else {
            None
        },
    };
    let index = {
        let found = find_window(&windows, &captured, mode, untitled)?;
        windows.iter().position(|w| std::ptr::eq(w, found))?
    };
    let window = windows.into_iter().nth(index)?;
    let accessible = window.window_bounds();
    let matching = match (mode, active.client_bounds, accessible) {
        (MatchMode::Wayland, Some(client), Some(bounds))
            if (bounds.width - client.width).abs() <= 2.
                && (bounds.height - client.height).abs() <= 2. =>
        {
            client
        }
        _ => active.bounds,
    };
    let reliable = active.accessibility_bounds_reliable
        && (mode == MatchMode::ScreenBounds
            || accessible.is_some_and(|bounds| {
                (bounds.x - matching.x).abs() <= 2. && (bounds.y - matching.y).abs() <= 2.
            }));
    // Preserve the screenshot frame origin and scale so coordinates include decorations.
    let source = match (mode, active.client_bounds) {
        (MatchMode::Wayland, Some(_)) => active.bounds,
        _ => accessible.unwrap_or(active.bounds),
    };
    Some((
        window,
        source,
        TreeOptions {
            locations_unreliable: !reliable,
            verify_descendant_locations: mode == MatchMode::Wayland,
        },
    ))
}

/// The flat and rich reads of one window, run side by side; a timeout reports what they have.
pub fn read_window<D>(
    desktop: Arc<D>,
    window: D::Window,
    source: Rect,
    options: TreeOptions,
    request: &Request,
    timeout: std::time::Duration,
) -> Option<Context>
where
    D: Desktop + Send + Sync + 'static,
    D::Window: Clone,
{
    use std::sync::Mutex;
    let image = request.image_size;
    let progress = Arc::new(Mutex::new(ReadProgress::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let flat = {
        let (desktop, window, progress, done) =
            (desktop.clone(), window.clone(), progress.clone(), done_tx.clone());
        std::thread::Builder::new()
            .name("snapshot-a11y-flat".into())
            .spawn(move || {
                let text = desktop
                    .flat_tree(&window, MAX_TREE_DEPTH)
                    .map(|tree| accessible_window_text(&tree, ACCESSIBLE_TEXT_MAX_CHARS))
                    .filter(|t| !t.is_empty());
                if let Ok(mut progress) = progress.lock() {
                    progress.accessible_text = text;
                    progress.flat_complete = true;
                }
                let _ = done.send(());
            })
    };
    let rich = {
        let (progress, stop, done) = (progress.clone(), stop.clone(), done_tx);
        std::thread::Builder::new()
            .name("snapshot-a11y-tree".into())
            .spawn(move || {
                let mut report = |root: &Node, truncated: bool, reliable: bool| {
                    if let Ok(mut progress) = progress.lock() {
                        progress.rich = RichProgress {
                            root: Some(root.clone()),
                            truncated,
                            locations_reliable: reliable,
                        };
                    }
                };
                let tree = element_tree(&window, source, image, options, &stop, &mut report);
                if let Ok(mut progress) = progress.lock() {
                    if let Some((root, truncated)) = tree {
                        progress.rich.root = Some(root);
                        progress.rich.truncated = truncated;
                    }
                    progress.rich_complete = true;
                }
                let _ = done.send(());
            })
    };
    let deadline = std::time::Instant::now() + timeout;
    let mut finished = usize::from(flat.is_err()) + usize::from(rich.is_err());
    while finished < 2 {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if done_rx.recv_timeout(left).is_err() {
            break;
        }
        finished += 1;
    }
    stop.store(true, Ordering::Relaxed);
    let progress = progress.lock().ok()?.clone();
    read_snapshot(&progress, image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::rc::Rc;

    #[derive(Clone)]
    struct Fake {
        info: ElementInfo,
        children: Option<Rc<dyn Fn() -> Vec<Fake>>>,
    }

    impl Element for Fake {
        fn info(&self) -> ElementInfo {
            self.info.clone()
        }
        fn children(&self) -> Option<Result<Vec<Self>, ()>> {
            self.children.as_ref().map(|read| Ok(read()))
        }
    }

    fn el(role: &str, bounds: Option<Rect>, children: Vec<Fake>) -> Fake {
        Fake {
            info: ElementInfo {
                role: Some(role.into()),
                bounds,
                ..ElementInfo::default()
            },
            children: Some(Rc::new(move || children.clone())),
        }
    }

    fn named(mut fake: Fake, name: &str) -> Fake {
        fake.info.name = Some(name.into());
        fake
    }

    fn tree(root: &Fake, source: Rect, image: (u32, u32), options: TreeOptions) -> (Node, bool) {
        let stop = AtomicBool::new(false);
        element_tree(
            root,
            source,
            ImageSize {
                width: image.0,
                height: image.1,
            },
            options,
            &stop,
            &mut |_, _, _| {},
        )
        .unwrap()
    }

    fn wayland() -> TreeOptions {
        TreeOptions {
            locations_unreliable: false,
            verify_descendant_locations: true,
        }
    }

    #[test]
    fn caps_text_without_splitting_a_surrogate_pair() {
        let root = FlatNode {
            value: Some("abc😀def".into()),
            ..FlatNode::default()
        };
        assert_eq!(accessible_window_text(&root, 5), "abc😀");
    }

    #[test]
    fn stops_traversing_very_large_trees() {
        let mut children = vec![FlatNode::default(); 10_000];
        children.push(FlatNode {
            value: Some("past node limit".into()),
            ..FlatNode::default()
        });
        let root = FlatNode {
            children,
            ..FlatNode::default()
        };
        assert!(!accessible_window_text(&root, 100).contains("past node limit"));
    }

    #[test]
    fn maps_bounds_into_captured_image_pixels_and_keeps_state() {
        let mut save = el("button", Some(Rect::new(300., 350., 100., 50.)), vec![]);
        save.info.name = Some("Save".into());
        save.info.description = Some("Save the document".into());
        save.info.focused = true;
        save.info.actions = vec!["press".into(), "press".into()];
        let mut window = named(el("window", Some(Rect::new(100., 200., 800., 600.)), vec![save]), "Editor");
        window.info.active = true;
        let (root, truncated) = tree(
            &window,
            Rect::new(100., 200., 800., 600.),
            (1_600, 1_200),
            TreeOptions::default(),
        );
        assert!(!truncated);
        assert_eq!(
            serde_json::to_value(&root).unwrap(),
            json!({
                "role": "window",
                "name": "Editor",
                "bounds": {"x": 0, "y": 0, "width": 1600, "height": 1200},
                "state": {"active": true},
                "children": [{
                    "role": "button",
                    "name": "Save",
                    "description": "Save the document",
                    "bounds": {"x": 400, "y": 300, "width": 200, "height": 100},
                    "state": {"focused": true},
                    "actions": ["press"],
                    "children": [],
                }],
            })
        );
    }

    #[test]
    fn drops_child_bounds_when_a_wayland_provider_reports_only_the_root_origin() {
        let window = el(
            "window",
            Some(Rect::new(0., 0., 800., 600.)),
            vec![named(el("button", Some(Rect::new(0., 0., 100., 50.)), vec![]), "Save")],
        );
        let (root, _) = tree(&window, Rect::new(0., 0., 800., 600.), (1_600, 1_200), wayland());
        assert_eq!(
            root.bounds,
            Some(Bounds {
                x: 0,
                y: 0,
                width: 1_600,
                height: 1_200
            })
        );
        assert_eq!(root.children[0].bounds, None);
    }

    #[test]
    fn keeps_wayland_child_bounds_after_real_position_variation() {
        let window = el(
            "window",
            Some(Rect::new(0., 0., 800., 600.)),
            vec![named(el("button", Some(Rect::new(20., 30., 100., 50.)), vec![]), "Save")],
        );
        let (root, _) = tree(&window, Rect::new(0., 0., 800., 600.), (1_600, 1_200), wayland());
        assert_eq!(
            root.children[0].bounds,
            Some(Bounds {
                x: 40,
                y: 60,
                width: 200,
                height: 100
            })
        );
    }

    #[test]
    fn a_title_bar_offset_is_not_descendant_variation() {
        let window = el(
            "window",
            Some(Rect::new(100., 229., 800., 571.)),
            vec![named(el("button", Some(Rect::new(100., 229., 100., 50.)), vec![]), "Save")],
        );
        let (root, _) = tree(&window, Rect::new(100., 200., 800., 600.), (1_600, 1_200), wayland());
        assert_eq!(root.children[0].bounds, None);
    }

    #[test]
    fn collapses_anonymous_wrappers_and_duplicate_text() {
        let mut save = named(el("button", Some(Rect::new(20., 30., 80., 24.)), vec![]), "Save");
        save.info.value = Some("Save".into());
        save.info.description = Some("Save".into());
        save.info.actions = vec!["press".into()];
        let inner = el(
            "group",
            Some(Rect::new(0., 0., 800., 600.)),
            vec![save, el("group", None, vec![])],
        );
        let outer = el("group", Some(Rect::new(0., 0., 800., 600.)), vec![inner]);
        let window = named(el("window", Some(Rect::new(0., 0., 800., 600.)), vec![outer]), "Editor");
        let (root, _) = tree(&window, Rect::new(0., 0., 800., 600.), (800, 600), TreeOptions::default());
        assert_eq!(
            serde_json::to_value(&root.children).unwrap(),
            json!([{
                "role": "button",
                "name": "Save",
                "bounds": {"x": 20, "y": 30, "width": 80, "height": 24},
                "actions": ["press"],
                "children": [],
            }])
        );
    }

    #[test]
    fn truncates_before_the_serialized_payload_grows_without_bound() {
        let children = (0..10)
            .map(|index| {
                let mut text = el("text", None, vec![]);
                text.info.value = Some(format!("{index}{}", "x".repeat(8_000)));
                text
            })
            .collect();
        let window = el("window", Some(Rect::new(0., 0., 800., 600.)), children);
        let (root, truncated) =
            tree(&window, Rect::new(0., 0., 800., 600.), (800, 600), TreeOptions::default());
        assert!(truncated);
        assert!(root.children.len() < 10);
        let json = json!({"truncated": truncated, "root": root}).to_string();
        assert!(utf16_len(&json) <= 32_000);
    }

    #[test]
    fn stops_descending_a_cyclic_tree() {
        fn looping() -> Fake {
            Fake {
                info: ElementInfo {
                    role: Some("group".into()),
                    name: Some("Loop".into()),
                    ..ElementInfo::default()
                },
                children: Some(Rc::new(|| vec![looping()])),
            }
        }
        let window = Fake {
            info: ElementInfo {
                role: Some("window".into()),
                name: Some("Inbox".into()),
                ..ElementInfo::default()
            },
            children: Some(Rc::new(|| vec![looping()])),
        };
        let (root, truncated) =
            tree(&window, Rect::new(0., 0., 800., 600.), (800, 600), TreeOptions::default());
        assert!(truncated);
        assert_eq!(root.name.as_deref(), Some("Inbox"));
    }

    #[test]
    fn keeps_anonymous_groups_that_organize_several_children() {
        let mut group = Node::leaf("group");
        group.bounds = Some(Bounds {
            x: 0,
            y: 0,
            width: 800,
            height: 100,
        });
        for name in ["Back", "Forward"] {
            let mut button = Node::leaf("button");
            button.name = Some(name.into());
            group.children.push(button);
        }
        let mut window = Node::leaf("window");
        window.children.push(group);
        let (root, _) = compact_tree(&window, true);
        assert_eq!(root.children[0].role, "group");
        assert_eq!(root.children[0].children.len(), 2);
    }

    struct Window {
        name: Option<&'static str>,
        bounds: Rect,
        active: bool,
    }

    impl WindowCandidate for Window {
        fn window_name(&self) -> Option<String> {
            self.name.map(str::to_owned)
        }
        fn window_bounds(&self) -> Option<Rect> {
            Some(self.bounds)
        }
        fn window_active(&self) -> bool {
            self.active
        }
    }

    fn win(name: &'static str, bounds: Rect) -> Window {
        Window {
            name: Some(name),
            bounds,
            active: false,
        }
    }

    fn captured(title: &str) -> CapturedIdentity {
        CapturedIdentity {
            title: title.into(),
            source_title: None,
            bounds: Rect::new(100., 200., 800., 600.),
            client_bounds: None,
            platform: None,
            bundle_id: None,
        }
    }

    fn found(windows: &[Window], captured: &CapturedIdentity, mode: MatchMode) -> Option<usize> {
        find_window(windows, captured, mode, false)
            .map(|w| windows.iter().position(|c| std::ptr::eq(c, w)).unwrap())
    }

    const CHROME_TITLE: &str = "Issues · pingdotgg/t3code";

    fn chrome_capture() -> CapturedIdentity {
        CapturedIdentity {
            title: CHROME_TITLE.into(),
            platform: Some(OsPlatform::Mac),
            bundle_id: Some("com.google.Chrome".into()),
            ..captured("")
        }
    }

    fn chrome_window() -> Window {
        Window {
            name: Some("Issues · pingdotgg/t3code - Google Chrome – Profile"),
            bounds: Rect::new(100., 200., 800., 600.),
            active: true,
        }
    }

    #[test]
    fn uses_a_browser_suffix_only_when_no_exact_title_matches() {
        let exact = win(CHROME_TITLE, Rect::new(100., 200., 800., 600.));
        let both = [chrome_window(), exact];
        assert_eq!(found(&both, &chrome_capture(), MatchMode::ScreenBounds), Some(1));
        assert_eq!(found(&[chrome_window()], &chrome_capture(), MatchMode::ScreenBounds), Some(0));
    }

    #[test]
    fn rejects_bad_browser_suffix_matches() {
        let mut moved = chrome_window();
        moved.bounds.x = 0.;
        assert_eq!(found(&[moved], &chrome_capture(), MatchMode::ScreenBounds), None);
        let mut inactive = chrome_window();
        inactive.active = false;
        assert_eq!(
            found(&[chrome_window(), inactive], &chrome_capture(), MatchMode::ScreenBounds),
            None
        );
        let page = CapturedIdentity {
            title: "Issues".into(),
            ..chrome_capture()
        };
        assert_eq!(found(&[chrome_window()], &page, MatchMode::ScreenBounds), None);
        let suffixed = CapturedIdentity {
            title: format!("{CHROME_TITLE} - Google Chrome"),
            ..chrome_capture()
        };
        assert_eq!(found(&[chrome_window()], &suffixed, MatchMode::ScreenBounds), None);
    }

    #[test]
    fn keeps_strict_titles_outside_macos_chrome() {
        for (platform, bundle) in [
            (OsPlatform::Linux, Some("com.google.Chrome")),
            (OsPlatform::Windows, Some("com.google.Chrome")),
            (OsPlatform::Mac, Some("com.example.Editor")),
            (OsPlatform::Mac, None),
        ] {
            let capture = CapturedIdentity {
                platform: Some(platform),
                bundle_id: bundle.map(str::to_owned),
                ..chrome_capture()
            };
            assert_eq!(found(&[chrome_window()], &capture, MatchMode::ScreenBounds), None);
        }
    }

    #[test]
    fn matches_one_window_by_captured_bounds() {
        let windows = [
            win("Private", Rect::new(0., 0., 400., 300.)),
            win("Editor", Rect::new(101., 199., 800., 601.)),
        ];
        assert_eq!(found(&windows, &captured("Editor"), MatchMode::ScreenBounds), Some(1));
    }

    #[test]
    fn uses_the_source_title_when_the_active_title_changed() {
        let windows = [win("Editor — saved", Rect::new(100., 200., 800., 600.))];
        let capture = CapturedIdentity {
            source_title: Some("Editor — saved".into()),
            ..captured("Editor — saving")
        };
        assert_eq!(found(&windows, &capture, MatchMode::ScreenBounds), Some(0));
    }

    #[test]
    fn the_active_match_disambiguates_equal_windows() {
        let mut active = win("Editor", Rect::new(100., 200., 800., 600.));
        active.active = true;
        let windows = [win("Editor", Rect::new(100., 200., 800., 600.)), active];
        assert_eq!(found(&windows, &captured("Editor"), MatchMode::ScreenBounds), Some(1));
    }

    #[test]
    fn equal_bounds_with_another_title_do_not_match() {
        let windows = [win("Private", Rect::new(100., 200., 800., 600.))];
        assert_eq!(found(&windows, &captured("Editor"), MatchMode::ScreenBounds), None);
    }

    #[test]
    fn matches_wayland_windows_without_a_screen_position() {
        let title = "hello world (Draft) - Text Editor";
        let capture = CapturedIdentity {
            bounds: Rect::new(479., 342., 700., 520.),
            ..captured(title)
        };
        let windows = [win(title, Rect::new(0., 0., 700., 520.))];
        assert_eq!(found(&windows, &capture, MatchMode::Wayland), Some(0));
        assert_eq!(found(&windows, &capture, MatchMode::ScreenBounds), None);
    }

    #[test]
    fn matches_a_decorated_wayland_window_by_its_client_size() {
        let client = Rect::new(100., 229., 800., 571.);
        let windows = [win("Editor", Rect::new(0., 0., 800., 571.))];
        let decorated = CapturedIdentity {
            client_bounds: Some(client),
            ..captured("Editor")
        };
        assert_eq!(found(&windows, &decorated, MatchMode::Wayland), Some(0));
        assert_eq!(found(&windows, &decorated, MatchMode::ScreenBounds), None);
        assert_eq!(found(&windows, &captured("Editor"), MatchMode::Wayland), None);
    }

    #[test]
    fn does_not_guess_between_client_and_frame_size_matches() {
        let client = Rect::new(100., 229., 800., 571.);
        let decorated = CapturedIdentity {
            client_bounds: Some(client),
            ..captured("Editor")
        };
        let windows = [win("Editor", client), win("Editor", Rect::new(100., 200., 800., 600.))];
        assert_eq!(found(&windows, &decorated, MatchMode::Wayland), None);
        let others = [
            win("Private", client),
            win("Editor", Rect::new(100., 229., 800., 550.)),
        ];
        assert_eq!(found(&others, &decorated, MatchMode::Wayland), None);
    }

    #[test]
    fn distinguishes_same_title_wayland_windows_by_size() {
        let windows = [
            win("Editor", Rect::new(0., 0., 400., 300.)),
            win("Editor", Rect::new(0., 0., 801., 599.)),
        ];
        assert_eq!(found(&windows, &captured("Editor"), MatchMode::Wayland), Some(1));
    }

    #[test]
    fn untitled_windows_need_a_pid_scoped_unique_bounds_match() {
        let untitled = [win("", Rect::new(100., 200., 800., 600.))];
        assert_eq!(found(&untitled, &captured(""), MatchMode::Wayland), None);
        let unnamed = [Window {
            name: None,
            bounds: Rect::new(100., 200., 800., 600.),
            active: false,
        }];
        assert!(find_window(&unnamed, &captured("Editor"), MatchMode::Wayland, true).is_some());
        assert!(find_window(&unnamed, &captured("Editor"), MatchMode::Wayland, false).is_none());
        let titled = [win("Preferences", Rect::new(100., 200., 800., 600.))];
        assert!(find_window(&titled, &captured("Editor"), MatchMode::Wayland, true).is_none());
        let ambiguous = [
            win("Editor", Rect::new(100., 200., 800., 600.)),
            win("Editor", Rect::new(0., 0., 800., 600.)),
        ];
        assert!(find_window(&ambiguous, &captured("Editor"), MatchMode::Wayland, true).is_none());
    }

    #[test]
    fn matches_a_wayland_spinner_starting_or_stopping() {
        for (title, name) in [("⠋ t3code", "t3code"), ("t3code", "⠙ t3code")] {
            let windows = [win(name, Rect::new(100., 200., 800., 600.))];
            assert_eq!(found(&windows, &captured(title), MatchMode::Wayland), Some(0), "{title}");
        }
        for (title, name) in [
            ("⠋ t3code", "⠙ private"),
            ("t3code ⠋", "t3code ⠙"),
            ("⠋t3code", "⠙t3code"),
            ("⠁ t3code", "⠙ t3code"),
            ("⠋", "⠋"),
        ] {
            let windows = [win(name, Rect::new(100., 200., 800., 600.))];
            assert_eq!(found(&windows, &captured(title), MatchMode::Wayland), None, "{title}");
        }
    }

    #[test]
    fn a_timed_out_read_keeps_the_partial_tree_as_truncated() {
        let mut root = Node::leaf("window");
        root.name = Some("Editor".into());
        let progress = ReadProgress {
            rich: RichProgress {
                root: Some(root),
                truncated: true,
                locations_reliable: true,
            },
            ..ReadProgress::default()
        };
        let context = read_snapshot(&progress, ImageSize { width: 10, height: 10 }).unwrap();
        assert_eq!(context.accessible_text.as_deref(), Some("Editor"));
        assert!(matches!(
            context.accessibility,
            Some(Accessibility::ElementTree { truncated: true, .. })
        ));
        let flat = ReadProgress {
            accessible_text: Some("Flat".into()),
            flat_complete: true,
            ..ReadProgress::default()
        };
        assert_eq!(
            read_snapshot(&flat, ImageSize { width: 10, height: 10 }).unwrap().accessibility,
            Some(Accessibility::FlatText {
                text: "Flat".into(),
                truncated: false
            })
        );
        assert_eq!(read_snapshot(&ReadProgress::default(), ImageSize { width: 1, height: 1 }), None);
    }

    #[test]
    fn bounded_strings_trim_and_cut_on_utf16_units() {
        let mut cut = false;
        assert_eq!(bounded(Some("  a\0b  "), 10, &mut cut).as_deref(), Some("ab"));
        assert!(!cut);
        assert_eq!(bounded(Some("ab😀cd"), 3, &mut cut).as_deref(), Some("ab"));
        assert!(cut);
        assert_eq!(bounded(Some("\u{feff} "), 3, &mut false), None);
    }
}
