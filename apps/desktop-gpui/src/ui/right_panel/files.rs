//! The Files surface (`files/FileBrowserPanel.tsx`) and a file tab (`files/FilePreviewPanel.tsx`):
//! the project's tree from `projects.listEntries`, path search through `projects.searchEntries`,
//! and the file: an editor for a workspace text file (`EditableFileSurface`, saved as it is
//! typed), a read-only view of a linked, read-only or larger-than-1 MB one, the rendered view a
//! Markdown, Mermaid, CSV, TSV or HTML file can toggle to, or the preview its kind has
//! (`preview`). One view per workspace serves the explorer tab and every file tab, so
//! the tree keeps its folders open and an unsaved edit outlives its tab.

mod comments;

use super::editor::{self, Next, Save};
use crate::i18n::t_jsx;
use super::preview::mode::{self as modes, Rendered};
use super::preview::{self, Target};
use crate::i18n::{t, t_ctx, t_with};
use crate::model::file_preview::{self as kinds, Kind};
use crate::model::right_panel::Surface;
use crate::state::Stores;
use gpui_kit::base::input::EditorState;
use crate::theme;
use crate::ui::markdown::syntax;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

/// `density: "compact"`: 24px rows, 16px icons, Pierre's spacing at 0.8.
const ROW_HEIGHT: f32 = 24.;
const TREE_INSET: f32 = 16.;
const ITEM_PADDING: f32 = 6.4;
const ITEM_GAP: f32 = 4.8;
/// One nesting step: a guide's half icon, its rule and Pierre's level gap.
const LEVEL_INDENT: f32 = 18.7;
/// `useProjectPathSearch(…, 200)` and its result cap.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(200);
const SEARCH_LIMIT: usize = 200;
/// `FileExplorerPane`: its default width, bounds, and the room the file keeps beside it.
const EXPLORER_DEFAULT: f32 = 256.;
const EXPLORER_MIN: f32 = 160.;
const EXPLORER_MAX: f32 = 560.;
const CONTENT_MIN: f32 = 256.;
/// `--diffs-font-size` at the default code size, with the viewer's 20px lines.
const CODE_SIZE: f32 = 13.;
const CODE_LINE: f32 = 20.;

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    path: String,
    directory: bool,
    ignored: bool,
}

impl Entry {
    fn parse(value: &Value) -> Option<Self> {
        Some(Self {
            path: value.get("path")?.as_str()?.to_owned(),
            directory: value.get("kind").and_then(Value::as_str) == Some("directory"),
            ignored: value.get("ignored").and_then(Value::as_bool) == Some(true),
        })
    }

    fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

fn parent_of(path: &str) -> &str {
    path.rfind('/').map_or("", |slash| &path[..slash])
}

/// A visible tree row.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    entry: Entry,
    depth: usize,
    expanded: bool,
}

/// Folders first, then names without regard to case.
fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name().to_lowercase().cmp(&b.name().to_lowercase()))
            .then_with(|| a.name().cmp(b.name()))
    });
}

/// The rows the listed folders show, open folders' children under them.
fn flatten(
    children: &HashMap<String, Vec<Entry>>,
    expanded: &HashSet<String>,
    parent: &str,
    depth: usize,
    out: &mut Vec<Row>,
) {
    let Some(entries) = children.get(parent) else {
        return;
    };
    for entry in entries {
        let open = entry.directory && expanded.contains(&entry.path);
        out.push(Row {
            entry: entry.clone(),
            depth,
            expanded: open,
        });
        if open {
            flatten(children, expanded, &entry.path, depth + 1, out);
        }
    }
}

/// `buildTreeEntries` for a search: the matches and every folder above them, all open.
fn search_tree(matches: &[Entry]) -> (HashMap<String, Vec<Entry>>, HashSet<String>) {
    let mut by_path: HashMap<String, Entry> = HashMap::new();
    for entry in matches {
        by_path.insert(entry.path.clone(), entry.clone());
        let mut path = entry.path.as_str();
        while let Some(slash) = path.rfind('/') {
            path = &path[..slash];
            by_path.entry(path.to_owned()).or_insert_with(|| Entry {
                path: path.to_owned(),
                directory: true,
                ignored: false,
            });
        }
    }
    let mut children: HashMap<String, Vec<Entry>> = HashMap::new();
    let mut expanded = HashSet::new();
    for entry in by_path.into_values() {
        if entry.directory {
            expanded.insert(entry.path.clone());
        }
        children
            .entry(parent_of(&entry.path).to_owned())
            .or_default()
            .push(entry);
    }
    for list in children.values_mut() {
        sort_entries(list);
    }
    (children, expanded)
}

/// `FULL_TEXT_MAX_BYTES`: larger Markdown shows only as source.
const FULL_TEXT_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// `LARGE_TEXT_MAX_BYTES`: a file past its first megabyte reads in full up to this.
const LARGE_TEXT_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// A read file (`ProjectReadFileResult`), split into lines for the virtualized view. Its colors
/// are worked out the first time a line shows, so an edited file never pays for them.
struct FileText {
    text: SharedString,
    lines: Vec<Range<usize>>,
    lang: SharedString,
    dark: bool,
    highlights: std::cell::OnceCell<syntax::Highlights>,
    truncated: bool,
    byte_length: u64,
    read_only: bool,
}

/// Each line's byte range, without its line break.
fn split_lines(text: &str) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            lines.push(start..index);
            start = index + 1;
        }
    }
    lines.push(start..text.len());
    lines
}

impl FileText {
    fn new(path: &str, text: String, truncated: bool, dark: bool) -> Self {
        let lines = split_lines(&text);
        Self::from_lines(path, text, lines, truncated, dark)
    }

    fn from_lines(
        path: &str,
        text: String,
        lines: Vec<Range<usize>>,
        truncated: bool,
        dark: bool,
    ) -> Self {
        Self {
            byte_length: text.len() as u64,
            text: text.into(),
            lines,
            lang: editor::language(path),
            dark,
            highlights: std::cell::OnceCell::new(),
            truncated,
            read_only: false,
        }
    }

    fn highlights(&self) -> &syntax::Highlights {
        self.highlights
            .get_or_init(|| syntax::highlight(&self.lang, &self.text, self.dark))
    }

    /// The line's text and its colors, relative to the line.
    fn line(&self, index: usize) -> (SharedString, Vec<(Range<usize>, HighlightStyle)>) {
        let range = self.lines[index].clone();
        let text: SharedString = self.text[range.clone()]
            .trim_end_matches('\r')
            .to_owned()
            .into();
        let len = text.len();
        let highlights = self.highlights();
        let first = highlights.partition_point(|(r, _)| r.end <= range.start);
        let styles = highlights[first..]
            .iter()
            .take_while(|(r, _)| r.start < range.end)
            .filter_map(|(r, style)| {
                let start = r.start.max(range.start) - range.start;
                let end = (r.end.min(range.end) - range.start).min(len);
                (start < end).then_some((start..end, *style))
            })
            .collect();
        (text, styles)
    }
}

/// Why `projects.readFile` gave no text (`ProjectReadFileError`).
#[derive(Clone, Debug, PartialEq)]
struct ReadFailure {
    message: String,
    /// `binary_file`: the file shows in the document frame instead.
    binary: bool,
    /// `resolvedPath ?? operationPath`.
    attempted: Option<String>,
}

enum Contents {
    Loading,
    Ready(Rc<FileText>),
    Failed(ReadFailure),
}

/// A truncated file read again in full through its asset (`WorkspaceLargeTextPreview`).
enum Large {
    Loading,
    Ready(Rc<FileText>),
    Failed(String),
}

/// A file tab's preview for what is not text.
#[derive(Clone)]
enum PreviewView {
    Image(Entity<preview::image::ImagePreview>),
    Pdf(Entity<preview::pdf::PdfPreview>),
    Document(Entity<preview::document::DocumentPreview>),
    Audio(Entity<preview::audio::AudioPreview>),
    /// Video, which this client opens outside the app.
    Video,
}

/// A text file shown rendered, for the text it was made from.
#[derive(Clone)]
enum RenderedView {
    Markdown(Entity<preview::markdown::MarkdownPreview>),
    Mermaid(Entity<preview::mermaid::MermaidPreview>),
    Table(Entity<preview::table::TablePreview>),
    Html(Entity<preview::html::HtmlPreview>),
}

/// A file's edits started or finished being written; the tab strip shows the dot.
pub struct PendingChanged;

pub struct FilesView {
    stores: Stores,
    cwd: String,
    project_name: String,
    children: HashMap<String, Vec<Entry>>,
    expanded: HashSet<String>,
    loading: HashSet<String>,
    error: Option<String>,
    search: Entity<InputState>,
    query: String,
    matches: Option<(String, Vec<Entry>, bool)>,
    search_task: Option<Task<()>>,
    rows: Rc<Vec<Row>>,
    tree: UniformListScrollHandle,
    /// The file tab shown now, from the panel's active surface.
    selected: Option<String>,
    /// The panel key and active tab last seen, to focus search when the explorer opens.
    shown: Option<(String, Option<String>)>,
    focus_search: bool,
    contents: HashMap<String, Contents>,
    code: ListState,
    code_path: Option<String>,
    active_line: HashMap<String, usize>,
    wrap: bool,
    explorer_open: bool,
    explorer_width: Option<f32>,
    explorer_drag: Option<(Pixels, f32)>,
    copied: Option<Task<()>>,
    editor_menu: super::MenuState,
    /// The folder's VCS status last seen (`workspaceMutationId`): a change lists and reads again.
    status: Option<Value>,
    /// The status changed while no tab showed this workspace.
    stale: bool,
    /// Editors of the workspace's open text files, made when each first shows.
    editors: HashMap<String, (Entity<EditorState>, Subscription)>,
    /// `fileSaveSessions`: each file's write queue, kept until its last edit is written.
    saves: HashMap<String, Save>,
    large: HashMap<String, (Large, Option<Task<()>>)>,
    previews: HashMap<String, PreviewView>,
    /// Rendered views, with the mode and the text (by address) each was made for.
    rendered: HashMap<String, (Rendered, usize, SharedString, RenderedView)>,
    /// The active file tab's `revealLine` request, and the one a press on the rendered toggle
    /// set aside (`handledReveal`): a pending reveal shows the source.
    active_reveal: Option<(String, u32)>,
    handled_reveal: Option<(String, u32)>,
    /// The file tab's `revealLine` request still to bring into view, and the last one handled.
    reveal: Option<(String, u32, u32)>,
    revealed: HashMap<String, u32>,
    /// Editors whose file changed on disk while they had no unsaved edits.
    outdated: HashSet<String>,
    /// Each editable file's line comments, and the composer watched while any show.
    comments: HashMap<String, comments::Comments>,
    composer_watch: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PendingChanged> for FilesView {}

impl FilesView {
    pub fn new(
        cwd: String,
        project_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = Stores::get(cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search files")));
        let subscriptions = vec![
            cx.observe(&stores.layout, |this, _, cx| this.sync(cx)),
            cx.observe(&stores.nav, |this, _, cx| this.sync(cx)),
            cx.observe(&stores.streams, |this, streams, cx| {
                let status = streams.read(cx).items.get("vcs-status").cloned();
                if status.is_some() && this.status.is_some() && status != this.status {
                    if this.visible() {
                        this.refresh(cx);
                    } else {
                        this.stale = true;
                    }
                }
                if status.is_some() {
                    this.status = status;
                }
            }),
            cx.subscribe(&search, |this, state, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    let query = state.read(cx).value().to_string();
                    this.set_query(query, cx);
                }
            }),
        ];
        let mut this = Self {
            stores,
            cwd,
            project_name,
            children: HashMap::new(),
            expanded: HashSet::new(),
            loading: HashSet::new(),
            error: None,
            search,
            query: String::new(),
            matches: None,
            search_task: None,
            rows: Rc::default(),
            tree: UniformListScrollHandle::new(),
            selected: None,
            shown: None,
            focus_search: false,
            contents: HashMap::new(),
            code: ListState::new(0, ListAlignment::Top, px(400.)),
            code_path: None,
            active_line: HashMap::new(),
            wrap: true,
            explorer_open: true,
            explorer_width: None,
            explorer_drag: None,
            copied: None,
            editor_menu: super::MenuState::default(),
            status: None,
            stale: false,
            editors: HashMap::new(),
            saves: HashMap::new(),
            large: HashMap::new(),
            previews: HashMap::new(),
            rendered: HashMap::new(),
            active_reveal: None,
            handled_reveal: None,
            reveal: None,
            revealed: HashMap::new(),
            outdated: HashSet::new(),
            comments: HashMap::new(),
            composer_watch: None,
            _subscriptions: subscriptions,
        };
        this.load("", cx);
        this.sync(cx);
        this
    }

    /// Follows the panel's active tab: which file shows, and reveals it in the tree. Another
    /// workspace's panel leaves this view as it was.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let ours = super::surfaces::SurfaceContext::resolve(&self.stores, cx)
            .cwd
            .as_deref()
            == Some(self.cwd.as_str());
        let key = super::panel_key(&self.stores, cx).filter(|_| ours);
        let active = key.as_ref().and_then(|key| {
            let layout = self.stores.layout.read(cx);
            let panel = layout.panel(key)?;
            panel.is_open.then(|| panel.active().cloned()).flatten()
        });
        let selected = match &active {
            Some(Surface::File { relative_path, .. }) => Some(relative_path.clone()),
            _ => None,
        };
        self.active_reveal = match &active {
            Some(Surface::File {
                relative_path,
                reveal_line: Some(_),
                reveal_request,
            }) => Some((relative_path.clone(), *reveal_request)),
            _ => None,
        };
        // `revealLine`: a new request for the shown file brings its line into view.
        if let Some(Surface::File {
            relative_path,
            reveal_line: Some(line),
            reveal_request,
        }) = &active
            && self.revealed.get(relative_path) != Some(reveal_request)
            && self.reveal.as_ref().is_none_or(|(_, _, r)| r != reveal_request)
        {
            self.reveal = Some((relative_path.clone(), *line, *reveal_request));
            cx.notify();
        }
        if selected != self.selected {
            // `useFileSaveSession`'s release: leaving a file writes its edits now.
            if let Some(previous) = self.selected.take() {
                self.flush(&previous, cx);
            }
            self.selected = selected.clone();
            if let Some(path) = selected {
                self.reveal_in_tree(&path, cx);
                if kinds::kind(&path).reads_text() {
                    self.read(&path, false, cx);
                }
            }
            self.sync_code(cx);
            cx.notify();
        }
        self.prune(cx);
        let shown = key.map(|key| (key, active.as_ref().map(Surface::id)));
        if shown != self.shown {
            self.focus_search = active == Some(Surface::Files);
            self.shown = shown;
            if self.stale && self.visible() {
                self.stale = false;
                self.refresh(cx);
            }
            cx.notify();
        }
        let visible = self.visible();
        for (path, (_, _, _, view)) in &self.rendered {
            if let RenderedView::Html(page) = view
                && (!visible || self.selected.as_ref() != Some(path))
            {
                page.read(cx).hide();
            }
        }
    }

    /// A Files or file tab is the open panel's active tab.
    fn visible(&self) -> bool {
        self.shown.as_ref().is_some_and(|(_, active)| {
            active
                .as_deref()
                .is_some_and(|id| id == "files" || id.starts_with("file:"))
        })
    }

    /// Drops the editors and previews of files no tab holds; unsaved edits are written first.
    fn prune(&mut self, cx: &mut Context<Self>) {
        let open: HashSet<String> = self
            .stores
            .layout
            .read(cx)
            .panels
            .values()
            .flat_map(|panel| panel.surfaces.iter())
            .filter_map(|surface| match surface {
                Surface::File { relative_path, .. } => Some(relative_path.clone()),
                _ => None,
            })
            .collect();
        let closed: Vec<String> = self
            .editors
            .keys()
            .chain(self.previews.keys())
            .chain(self.rendered.keys())
            .chain(self.large.keys())
            .filter(|path| !open.contains(*path))
            .cloned()
            .collect();
        for path in closed {
            self.flush(&path, cx);
            self.editors.remove(&path);
            self.previews.remove(&path);
            self.rendered.remove(&path);
            self.large.remove(&path);
            self.contents.remove(&path);
        }
    }

    fn load(&mut self, directory: &str, cx: &mut Context<Self>) {
        if !self.loading.insert(directory.to_owned()) {
            return;
        }
        let mut input = json!({"cwd": self.cwd});
        if !directory.is_empty() {
            input["directoryPath"] = json!(directory);
        }
        let reply = self
            .stores
            .client
            .call_with_reply("projects.listEntries", input);
        let directory = directory.to_owned();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.loading.remove(&directory);
                match result {
                    Ok(Ok(value)) => {
                        let mut entries: Vec<Entry> = value
                            .get("entries")
                            .and_then(Value::as_array)
                            .map(|list| list.iter().filter_map(Entry::parse).collect())
                            .unwrap_or_default();
                        entries.retain(|entry| parent_of(&entry.path) == directory);
                        sort_entries(&mut entries);
                        this.children.insert(directory.clone(), entries);
                        this.error = None;
                    }
                    Ok(Err(error)) => this.error = Some(error.to_string()),
                    Err(_) => {}
                }
                this.rebuild(cx);
            });
        })
        .detach();
    }

    /// `handleRefresh`: every listed folder, the search, and the open file read again.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let listed: Vec<String> = self.children.keys().cloned().collect();
        for directory in listed {
            self.load(&directory, cx);
        }
        if !self.query.trim().is_empty() {
            let query = self.query.clone();
            self.set_query(query, cx);
        }
        if let Some(path) = self.selected.clone() {
            self.read(&path, true, cx);
        }
        cx.notify();
    }

    fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query;
        let query: String = self.query.trim().chars().take(256).collect();
        if query.is_empty() {
            self.matches = None;
            self.search_task = None;
            self.rebuild(cx);
            return;
        }
        let client = self.stores.client.clone();
        let input = json!({"cwd": self.cwd, "query": query, "limit": SEARCH_LIMIT});
        self.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let result = client
                .call_with_reply("projects.searchEntries", input)
                .recv()
                .await;
            let _ = this.update(cx, |this, cx| {
                let Ok(Ok(value)) = result else { return };
                let entries = value
                    .get("entries")
                    .and_then(Value::as_array)
                    .map(|list| list.iter().filter_map(Entry::parse).collect())
                    .unwrap_or_default();
                let truncated = value.get("truncated").and_then(Value::as_bool) == Some(true);
                this.matches = Some((query.clone(), entries, truncated));
                this.rebuild(cx);
            });
        }));
        cx.notify();
    }

    fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let mut rows = Vec::new();
        match (&self.matches, self.searching()) {
            (Some((_, matches, _)), true) => {
                let (children, expanded) = search_tree(matches);
                flatten(&children, &expanded, "", 0, &mut rows);
            }
            (None, true) => {}
            _ => flatten(&self.children, &self.expanded, "", 0, &mut rows),
        }
        self.rows = Rc::new(rows);
        cx.notify();
    }

    fn toggle_directory(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_owned());
            if !self.children.contains_key(path) {
                self.load(path, cx);
            }
        }
        self.rebuild(cx);
    }

    /// Opens the folders above a file so its row shows.
    fn reveal_in_tree(&mut self, path: &str, cx: &mut Context<Self>) {
        let mut folder = parent_of(path);
        let mut folders = Vec::new();
        while !folder.is_empty() {
            folders.push(folder.to_owned());
            folder = parent_of(folder);
        }
        for folder in folders.into_iter().rev() {
            self.expanded.insert(folder.clone());
            if !self.children.contains_key(&folder) {
                self.load(&folder, cx);
            }
        }
        self.rebuild(cx);
        if let Some(index) = self.rows.iter().position(|row| row.entry.path == path) {
            self.tree.scroll_to_item(index, ScrollStrategy::Center);
        }
    }

    /// `expandAll`: every listed folder that is not ignored, and the next level under them.
    fn toggle_all(&mut self, cx: &mut Context<Self>) {
        let folders: Vec<String> = self
            .children
            .values()
            .flatten()
            .filter(|entry| entry.directory && !entry.ignored)
            .map(|entry| entry.path.clone())
            .collect();
        if !folders.is_empty() && folders.iter().all(|f| self.expanded.contains(f)) {
            self.expanded.clear();
        } else {
            for folder in folders {
                if !self.children.contains_key(&folder) {
                    self.load(&folder, cx);
                }
                self.expanded.insert(folder);
            }
        }
        self.rebuild(cx);
    }

    fn read(&mut self, path: &str, force: bool, cx: &mut Context<Self>) {
        if !force && self.contents.contains_key(path) {
            return;
        }
        if !self.contents.contains_key(path) {
            self.contents.insert(path.to_owned(), Contents::Loading);
        }
        let reply = self.stores.client.call_with_reply(
            "projects.readFile",
            json!({"cwd": self.cwd, "relativePath": path}),
        );
        let path = path.to_owned();
        let dark = cx.theme().is_dark();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let contents = match result {
                    Ok(Ok(value)) => {
                        let text = value
                            .get("contents")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        let truncated =
                            value.get("truncated").and_then(Value::as_bool) == Some(true);
                        let mut file = FileText::new(&path, text, truncated, dark);
                        file.byte_length = value
                            .get("byteLength")
                            .and_then(Value::as_u64)
                            .unwrap_or(file.byte_length);
                        file.read_only = value.get("readOnly").and_then(Value::as_bool) == Some(true);
                        Contents::Ready(Rc::new(file))
                    }
                    Ok(Err(error)) => Contents::Failed(read_failure(&error)),
                    Err(_) => Contents::Failed(ReadFailure {
                        message: "Could not read this file.".into(),
                        binary: false,
                        attempted: None,
                    }),
                };
                this.received(&path, contents, cx);
            });
        })
        .detach();
    }

    /// A read landed. Unsaved edits win over it (`getOptimisticProjectFileQueryData`); an editor
    /// with none takes the file's new contents (`setExternalFile`).
    fn received(&mut self, path: &str, contents: Contents, cx: &mut Context<Self>) {
        if self.saves.get(path).is_some_and(Save::pending) {
            return;
        }
        if let Contents::Ready(file) = &contents {
            if !self.editable(path, file) {
                self.editors.remove(path);
            } else if self
                .editors
                .get(path)
                .is_some_and(|(editor, _)| editor.read(cx).value().as_ref() != file.text.as_ref())
            {
                // Replacing needs the window; the editor takes it when it next draws.
                self.outdated.insert(path.to_owned());
            }
        }
        if let Contents::Ready(file) = &contents
            && file.truncated
            && !self.large.contains_key(path)
        {
            self.load_large(path, cx);
        }
        self.contents.insert(path.to_owned(), contents);
        if self.selected.as_deref() == Some(path) {
            self.code_path = None;
            self.sync_code(cx);
        }
        cx.notify();
    }

    /// The file's rendered mode, and whether it shows rendered now (`rendered`): the preference,
    /// unless a line still waits to be revealed in the source.
    fn rendered_mode(&self, path: &str, cx: &App) -> Option<(Rendered, bool)> {
        let mode = modes::rendered_mode(path).filter(|_| kinds::kind(path).reads_text())?;
        let file = match self.contents.get(path) {
            Some(Contents::Ready(file)) => Some(file.clone()),
            _ => None,
        };
        // `markdownRenderable`.
        if mode == Rendered::Markdown && file.as_ref().is_some_and(|f| f.byte_length > FULL_TEXT_MAX_BYTES) {
            return None;
        }
        let reveal_handled = match &self.active_reveal {
            Some((reveal_path, request)) if reveal_path == path => {
                self.handled_reveal.as_ref() == Some(&(path.to_owned(), *request))
            }
            _ => true,
        };
        Some((mode, mode.preferred(cx) && reveal_handled))
    }

    fn toggle_rendered(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some((mode, rendered)) = self.rendered_mode(path, cx) else {
            return;
        };
        let pressed = !rendered;
        mode.set_preferred(pressed, cx);
        self.handled_reveal = self
            .active_reveal
            .clone()
            .filter(|(reveal_path, _)| pressed && reveal_path == path);
        self.rendered.remove(path);
        self.code_path = None;
        self.sync_code(cx);
        cx.notify();
    }

    /// The rendered view for the text the file shows, made again when that text changes.
    fn rendered_view(
        &mut self,
        path: &str,
        mode: Rendered,
        file: &Rc<FileText>,
        cx: &mut Context<Self>,
    ) -> RenderedView {
        let address = Rc::as_ptr(file) as usize;
        if let Some((shown, at, text, view)) = self.rendered.get_mut(path)
            && *shown == mode
        {
            if *at != address && *text != file.text {
                // An edited Markdown file keeps its place; other views start again.
                let RenderedView::Markdown(markdown) = view else {
                    self.rendered.remove(path);
                    return self.rendered_view(path, mode, file, cx);
                };
                let next = file.text.clone();
                markdown.update(cx, |markdown, cx| markdown.set_text(next, cx));
                *text = file.text.clone();
            }
            *at = address;
            return view.clone();
        }
        let target = self.target(path, cx);
        let view = match mode {
            Rendered::Markdown => {
                let parent = path.rfind(['/', '\\']).map(|at| &path[..at]);
                let mut place = crate::ui::markdown::Place::of_thread(target.thread_id.as_deref(), cx);
                place.cwd = Some(self.cwd.clone());
                place.image_base = Some(match parent {
                    Some(parent) if is_host_path(path) => parent.to_owned(),
                    Some(parent) => std::path::Path::new(&self.cwd)
                        .join(parent)
                        .to_string_lossy()
                        .into_owned(),
                    None => self.cwd.clone(),
                });
                let id = format!("file-md:{}:{}", self.cwd, path);
                let text = file.text.clone();
                // `onTaskListChange`: only a file this tab may write takes the toggle.
                let on_task: Option<preview::markdown::OnTask> = self.editable(path, file).then(|| {
                    let view = cx.entity().downgrade();
                    let path = path.to_owned();
                    Rc::new(move |marker: usize, checked: bool, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| this.toggle_task(&path, marker, checked, cx));
                    }) as preview::markdown::OnTask
                });
                RenderedView::Markdown(cx.new(|cx| {
                    preview::markdown::MarkdownPreview::new(id, text, place, on_task, cx)
                }))
            }
            Rendered::Mermaid => RenderedView::Mermaid(
                cx.new(|_| preview::mermaid::MermaidPreview::new(file.text.to_string())),
            ),
            Rendered::Table(delimiter) => {
                let text = file.text.clone();
                RenderedView::Table(cx.new(|cx| {
                    preview::table::TablePreview::new(path.to_owned(), text, delimiter, cx)
                }))
            }
            Rendered::Html => {
                RenderedView::Html(cx.new(|cx| preview::html::HtmlPreview::new(target, cx)))
            }
        };
        self.rendered
            .insert(path.to_owned(), (mode, address, file.text.clone(), view.clone()));
        view
    }

    /// `RenderedMarkdownSurface`'s task toggle: the newest contents with the marker set,
    /// shown at once and written through the file's save session.
    fn toggle_task(&mut self, path: &str, marker: usize, checked: bool, cx: &mut Context<Self>) {
        let current = match self.saves.get(path) {
            Some(save) if save.pending() => save.latest.clone(),
            _ => match self.contents.get(path) {
                Some(Contents::Ready(file)) => file.text.to_string(),
                _ => return,
            },
        };
        let next = crate::ui::markdown::tasks::set_checked(&current, marker, checked);
        if next == current {
            return;
        }
        self.edited(path, next.clone(), cx);
        let read_only = matches!(self.contents.get(path), Some(Contents::Ready(file)) if file.read_only);
        let mut file = FileText::new(path, next, false, cx.theme().is_dark());
        file.read_only = read_only;
        self.contents.insert(path.to_owned(), Contents::Ready(Rc::new(file)));
        // The source editor, made earlier, takes the toggled text when it next shows.
        if self.editors.contains_key(path) {
            self.outdated.insert(path.to_owned());
        }
        cx.notify();
    }

    /// `mayOpenEditor`: a whole workspace text file that is not read-only.
    fn editable(&self, path: &str, file: &FileText) -> bool {
        !file.truncated && !file.read_only && !is_host_path(path)
    }

    /// The target the file's previews and downloads read through.
    fn target(&self, path: &str, cx: &App) -> Target {
        Target {
            thread_id: super::surfaces::SurfaceContext::resolve(&self.stores, cx).thread_id,
            cwd: self.cwd.clone(),
            relative_path: path.to_owned(),
        }
    }

    /// `WorkspaceLargeTextPreview`: the whole file, after the first megabyte showed.
    fn load_large(&mut self, path: &str, cx: &mut Context<Self>) {
        let reply = preview::fetch::bytes(
            self.target(path, cx).resource(false, true),
            LARGE_TEXT_MAX_BYTES,
            cx,
        );
        let path_owned = path.to_owned();
        let dark = cx.theme().is_dark();
        let task = cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let path = path_owned;
            let decode_path_main = path.clone();
            let decoded = match result {
                Ok(Ok(bytes)) => {
                    cx.background_executor()
                        .spawn(async move {
                            String::from_utf8(bytes)
                                .map(|text| {
                                    let lines = split_lines(&text);
                                    (text, lines)
                                })
                                .map_err(|_| {
                                    "This file is not UTF-8 text. Open it in another app to view its contents."
                                        .to_owned()
                                })
                        })
                        .await
                }
                Ok(Err(error)) => Err(error),
                Err(_) => return,
            };
            let _ = this.update(cx, |this, cx| {
                let state = match decoded {
                    Ok((text, lines)) => {
                        Large::Ready(Rc::new(FileText::from_lines(&decode_path_main, text, lines, false, dark)))
                    }
                    Err(error) => Large::Failed(error),
                };
                this.large.insert(path.clone(), (state, None));
                if this.selected.as_deref() == Some(path.as_str()) {
                    this.code_path = None;
                    this.sync_code(cx);
                }
                cx.notify();
            });
        });
        self.large
            .insert(path.to_owned(), (Large::Loading, Some(task)));
    }

    /// The editor for an editable file, made the first time it shows.
    fn editor(
        &mut self,
        path: &str,
        file: &FileText,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        if let Some((editor, _)) = self.editors.get(path) {
            return editor.clone();
        }
        let text = self
            .saves
            .get(path)
            .filter(|save| save.pending())
            .map_or_else(|| file.text.to_string(), |save| save.latest.clone());
        let editor = editor::new_editor(path, &text, self.wrap, window, cx);
        let edited = path.to_owned();
        let subscription = cx.subscribe(&editor, move |this, editor, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                let value = editor.read(cx).value().to_string();
                this.edited(&edited, value, cx);
            }
        });
        self.editors
            .insert(path.to_owned(), (editor.clone(), subscription));
        editor
    }

    /// `handleEditChange`: the newest contents, written after the debounce.
    fn edited(&mut self, path: &str, contents: String, cx: &mut Context<Self>) {
        self.remap_comments(path, &contents, cx);
        let current = match self.saves.get(path) {
            Some(save) if save.pending() => Some(save.latest.as_str()),
            _ => match self.contents.get(path) {
                Some(Contents::Ready(file)) => Some(file.text.as_ref()),
                _ => None,
            },
        };
        if current == Some(contents.as_str()) {
            return;
        }
        let was_pending = self.is_pending(path);
        let save = self.saves.entry(path.to_owned()).or_default();
        save.change(contents);
        self.schedule(path, editor::SAVE_DEBOUNCE, cx);
        if !was_pending {
            cx.emit(PendingChanged);
        }
    }

    fn schedule(&mut self, path: &str, delay: Duration, cx: &mut Context<Self>) {
        let Some(save) = self.saves.get_mut(path) else {
            return;
        };
        let path = path.to_owned();
        save.timer = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let _ = this.update(cx, |this, cx| this.persist(&path, cx));
        }));
    }

    /// `persistLatest`: one `projects.writeFile` at a time, the newest contents last.
    fn persist(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(save) = self.saves.get_mut(path) else {
            return;
        };
        save.timer = None;
        let (contents, revision) = match save.begin() {
            Next::Write(contents, revision) => (contents, revision),
            Next::Busy => return,
            Next::Settled => {
                self.saves.remove(path);
                cx.emit(PendingChanged);
                cx.notify();
                return;
            }
        };
        let reply = self.stores.client.call_with_reply(
            "projects.writeFile",
            json!({"cwd": self.cwd, "relativePath": path, "contents": contents}),
        );
        let path = path.to_owned();
        let dark = cx.theme().is_dark();
        cx.spawn(async move |this, cx| {
            let ok = matches!(reply.recv().await, Ok(Ok(_)));
            let _ = this.update(cx, |this, cx| {
                let Some(save) = this.saves.get_mut(&path) else {
                    return;
                };
                let next = save.finish(revision, ok);
                if ok {
                    // `confirmProjectFileQueryData`: the written contents are the file's now.
                    let previous = match this.contents.get(&path) {
                        Some(Contents::Ready(file)) => Some(file.read_only),
                        _ => None,
                    };
                    let mut file = FileText::new(&path, contents, false, dark);
                    file.read_only = previous.unwrap_or(false);
                    this.contents.insert(path.clone(), Contents::Ready(Rc::new(file)));
                }
                match next {
                    Some(delay) => this.schedule(&path, delay, cx),
                    None if !this.saves.get(&path).is_some_and(Save::pending) => {
                        this.saves.remove(&path);
                    }
                    None => {}
                }
                cx.emit(PendingChanged);
                cx.notify();
            });
        })
        .detach();
    }

    /// `flush`: writes a file's edits now instead of after the debounce.
    fn flush(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(save) = self.saves.get_mut(path)
            && save.pending()
        {
            save.flush();
            self.persist(path, cx);
        }
    }

    /// `pendingSurfaceIds`: the file has edits not written yet.
    pub fn is_pending(&self, path: &str) -> bool {
        self.saves.get(path).is_some_and(Save::pending)
    }

    /// The text the read-only viewer shows: a truncated file's whole text once it arrived.
    fn shown_text(&self, path: &str) -> Option<Rc<FileText>> {
        let Some(Contents::Ready(file)) = self.contents.get(path) else {
            return None;
        };
        if file.truncated
            && let Some((Large::Ready(full), _)) = self.large.get(path)
        {
            return Some(full.clone());
        }
        Some(file.clone())
    }

    /// Resets the code list when another file, or another wrap mode, shows.
    fn sync_code(&mut self, _: &mut Context<Self>) {
        let Some(path) = self.selected.clone() else {
            return;
        };
        let count = self.shown_text(&path).map_or(0, |file| file.lines.len());
        if self.code_path.as_deref() == Some(path.as_str()) && self.code.item_count() == count {
            return;
        }
        self.code.reset(count);
        self.code_path = Some(path);
    }

    fn open(&mut self, path: &str, cx: &mut Context<Self>) {
        super::open_file(&self.stores, path, cx);
    }

    /// The file's text as it stands: the editor's, a whole large file's, or the read.
    fn current_text(&self, path: &str, cx: &App) -> Option<String> {
        if let Some((editor, _)) = self.editors.get(path) {
            return Some(editor.read(cx).value().to_string());
        }
        let file = self.shown_text(path)?;
        (!file.truncated).then(|| file.text.to_string())
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected.clone() else {
            return;
        };
        let Some(text) = self.current_text(&path, cx) else {
            // `LargeFileActions`: the whole file is still on its way.
            let toast = crate::state::Toast::error(t("Could not read file"))
                .description(t("The file is still loading. Try again in a moment."));
            self.stores.show_toast(toast, cx);
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// `useFileDownload`: the file to a path the user picks. Text as it stands; anything else,
    /// or a file too large to hold, from the server.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected.clone() else {
            return;
        };
        match self.current_text(&path, cx) {
            Some(text) => {
                let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
                preview::save_as(name, Rc::new(text.into_bytes()), cx);
            }
            None => preview::download(&self.target(&path, cx), cx),
        }
    }

    fn open_in_editor(&self, editor: &str, cx: &mut App) {
        let Some(path) = &self.selected else { return };
        let absolute = std::path::Path::new(&self.cwd).join(path);
        self.stores.client.call(
            "shell.openInEditor",
            json!({"cwd": absolute.to_string_lossy(), "editor": editor}),
        );
        let editor = editor.to_owned();
        self.stores.prefs.update(cx, |prefs, cx| {
            prefs.update(|p| p.last_editor = Some(editor), cx)
        });
    }

    /// The explorer's width: the remembered one inside its bounds, never crowding the file
    /// under 256px.
    fn explorer_width(&self, row: f32) -> f32 {
        let max = EXPLORER_MIN.max(EXPLORER_MAX.min(row - CONTENT_MIN));
        let default = EXPLORER_MIN.max(EXPLORER_DEFAULT.min(row));
        self.explorer_width
            .unwrap_or(default)
            .clamp(EXPLORER_MIN, max)
    }

    fn render_row(&self, index: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let selected = self.selected.as_deref() == Some(row.entry.path.as_str());
        let current = theme.foreground;
        let hover = current.opacity(0.07);
        let icon: AnyElement = if row.entry.directory {
            lucide(if row.expanded {
                Lucide::ChevronDown
            } else {
                Lucide::ChevronRight
            })
            .size(px(16.))
            .flex_none()
            .text_color(extra.icon_muted)
            .into_any_element()
        } else {
            crate::ui::file_icon::file_icon(&row.entry.path, false, cx)
        };
        let path = row.entry.path.clone();
        let directory = row.entry.directory;
        let row_element = h_flex()
            .id(("file-row", index))
            .debug_selector(|| format!("file-row-{index}"))
            .h(px(ROW_HEIGHT))
            .w_full()
            .pl(px(ITEM_PADDING + row.depth as f32 * LEVEL_INDENT))
            .pr(px(ITEM_PADDING))
            .gap(px(ITEM_GAP))
            .rounded(px(6.))
            .cursor_pointer()
            .tw(12., 18.)
            .text_color(if row.entry.ignored {
                theme.muted_foreground
            } else {
                theme.foreground
            })
            .when(selected, |d| d.bg(current.opacity(0.12)))
            .hover(move |d| d.bg(hover))
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(row.entry.name().to_owned()),
            )
            .tooltip(tip(row.entry.path.clone()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if directory {
                    this.toggle_directory(&path, cx);
                } else {
                    this.open(&path, cx);
                }
            }));
        div()
            .w_full()
            .px(px(TREE_INSET))
            .child(row_element)
            .into_any_element()
    }

    /// The explorer's subheader: refresh, "Search files", and expand-all once folders show.
    fn render_explorer_header(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let focused = self.search.focus_handle(cx).is_focused(window);
        let has_folders = self
            .children
            .values()
            .flatten()
            .any(|entry| entry.directory);
        let all_open = has_folders
            && self
                .children
                .values()
                .flatten()
                .filter(|e| e.directory && !e.ignored)
                .all(|e| self.expanded.contains(&e.path));
        let refreshing = !self.loading.is_empty();
        h_flex()
            .h(px(36.))
            .mb_1()
            .flex_none()
            .px_2()
            .gap_1()
            .child(
                ghost_icon("refresh-files", Lucide::RefreshCw, cx)
                    .tooltip(tip(if refreshing {
                        t("Refreshing…")
                    } else {
                        t("Refresh files")
                    }))
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(
                div()
                    .id("search-files")
                    .debug_selector(|| "Search files".into())
                    .flex_1()
                    .min_w_0()
                    .h(px(28.))
                    .px(px(2.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if focused {
                        theme.ring
                    } else {
                        transparent_black()
                    })
                    // `ring-[3px] ring-inset ring-ring/24` while focused.
                    .when(focused, |d| {
                        d.shadow(vec![BoxShadow {
                            color: theme.ring.opacity(0.24),
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(0.),
                            spread_radius: px(4.),
                            inset: true,
                        }])
                    })
                    .tw_sm()
                    .child(
                        Input::new(&self.search)
                            .appearance(false)
                            .px(px(6.))
                            .h(px(26.))
                            .w_full(),
                    ),
            )
            .when(has_folders, |d| {
                let label = if all_open {
                    t("Collapse all folders")
                } else {
                    t("Expand all folders")
                };
                d.child(
                    ghost_icon(
                        "toggle-all-folders",
                        if all_open {
                            Lucide::ChevronsDownUp
                        } else {
                            Lucide::ChevronsUpDown
                        },
                        cx,
                    )
                    .tooltip(tip(label))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_all(cx))),
                )
            })
            .into_any_element()
    }

    fn render_explorer(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let status = |text: String| {
            div()
                .px_3()
                .py_1()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let searching = self.searching();
        let search_pending = searching
            && self
                .matches
                .as_ref()
                .is_none_or(|(query, _, _)| *query != self.query.trim());
        let loading = !self.children.contains_key("") || search_pending;
        let truncated = searching && self.matches.as_ref().is_some_and(|(_, _, t)| *t);
        let no_matches = searching && !search_pending && self.rows.is_empty();
        let rows = self.rows.clone();
        let view = cx.entity().downgrade();
        let tree = uniform_list("file-tree", rows.len(), move |range, _, cx| {
            let Some(view) = view.upgrade() else {
                return Vec::new();
            };
            view.update(cx, |this, cx| {
                range
                    .map(|index| this.render_row(index, &rows[index], cx))
                    .collect()
            })
        })
        .track_scroll(&self.tree)
        .flex_1()
        .min_h_0()
        .w_full();
        v_flex()
            .size_full()
            .min_h_0()
            .bg(theme.background)
            .child(self.render_explorer_header(window, cx))
            .when_some(self.error.clone(), |d, error| {
                d.child(
                    div()
                        .id("files-error")
                        .p_4()
                        .tw(12., 19.5)
                        .text_color(theme.danger)
                        .cursor_pointer()
                        .child(t_with("{error} Click to retry.", &[("error", &error)]))
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                )
            })
            .when(truncated && !search_pending, |d| {
                d.child(status(t_jsx("More matches available. Refine your search.")))
            })
            .when(loading && (self.rows.is_empty() || no_matches), |d| {
                d.child(status(t_jsx("Loading files…")))
            })
            .map(|d| {
                if no_matches {
                    d.child(
                        div()
                            .px_3()
                            .py_4()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(t_jsx("No matching files.")),
                    )
                } else {
                    d.child(tree)
                }
            })
            .into_any_element()
    }

    /// `FileBreadcrumbs`: the project, the folders, then the file in medium weight.
    fn render_breadcrumbs(&self, path: &str, cx: &App) -> AnyElement {
        let theme = cx.theme().clone();
        let separator = || {
            div()
                .w(px(16.))
                .h(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .flex_none()
                .child(
                    lucide(Lucide::ChevronRight)
                        .size(px(14.))
                        .text_color(theme.muted_foreground.opacity(0.6)),
                )
        };
        let mut parts: Vec<&str> = path.split('/').collect();
        let file = parts.pop().unwrap_or(path).to_owned();
        h_flex()
            .id("file-path")
            .debug_selector(|| "File path".into())
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .gap_1()
            .tw_xs()
            .child(
                div()
                    .flex_none()
                    .px(px(2.))
                    .text_color(theme.muted_foreground)
                    .child(self.project_name.clone()),
            )
            .children(parts.into_iter().flat_map(|folder| {
                [
                    separator().into_any_element(),
                    div()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(folder.to_owned())
                        .into_any_element(),
                ]
            }))
            .child(separator())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(file),
            )
            .into_any_element()
    }

    /// `OpenInPicker` compact: the preferred editor and the editor menu.
    fn render_open_in(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let available: Vec<String> = self
            .stores
            .config
            .read(cx)
            .config
            .raw
            .get("availableEditors")
            .and_then(Value::as_array)
            .map(|e| {
                e.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let last = self.stores.prefs.read(cx).prefs.last_editor.clone();
        let preferred = crate::ui::details::preferred_editor(last.as_deref(), &available);
        let border = theme.input;
        let open = self.editor_menu.open;
        let primary = div()
            .id("open-file-in-editor")
            .w(px(14.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .when_some(preferred, |d, editor| {
                d.cursor_pointer()
                    .tooltip(tip(t_with(
                        "Open in {editor}",
                        &[("editor", crate::ui::details::editor_label(editor))],
                    )))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_in_editor(editor, cx)))
            });
        let accent = theme.accent;
        let chooser = div()
            .id("choose-editor")
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .border_l_1()
            .border_color(border)
            .cursor_pointer()
            .when(open, |d| d.bg(accent))
            .hover(move |d| d.bg(accent))
            .when(!open, |d| d.tooltip(tip(t_jsx("Choose editor"))))
            .child(
                lucide(Lucide::ChevronDown)
                    .size(px(16.))
                    .text_color(extra.icon_muted),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.editor_menu.toggle();
                cx.notify();
            }));
        let menu = open.then(|| {
            let options = crate::ui::details::editor_options(&available);
            let mut menu = crate::ui::popup::menu(cx).w(px(200.));
            if options.is_empty() {
                menu = menu.child(
                    crate::ui::popup::item("no-editors", cx)
                        .opacity(0.64)
                        .child(t_jsx("No installed editors found")),
                );
            }
            for editor in options {
                menu = menu.child(
                    crate::ui::popup::item(SharedString::from(format!("file-editor-{editor}")), cx)
                        .child(crate::ui::details::editor_icon(editor, 16., cx))
                        .child(crate::ui::details::editor_label(editor))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.editor_menu.dismiss();
                            this.open_in_editor(editor, cx);
                            cx.notify();
                        })),
                );
            }
            let view = cx.entity().downgrade();
            super::dropdown("file-editor-menu", 28., true, menu, move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.editor_menu.dismiss();
                    cx.notify();
                });
            })
        });
        div()
            .relative()
            .flex_none()
            .child(
                h_flex()
                    .id("open-in-editor")
                    .debug_selector(|| "Open in editor".into())
                    .h(px(24.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(border)
                    .bg(theme.popover)
                    .overflow_hidden()
                    .child(primary)
                    .child(chooser),
            )
            .children(menu)
            .into_any_element()
    }

    /// The file tab's subheader (`FILE_SURFACE_SUBHEADER_CLASS`): breadcrumbs and the actions
    /// the file's kind has.
    fn render_viewer_header(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let kind = kinds::kind(path);
        let ready = match self.contents.get(path) {
            Some(Contents::Ready(file)) if kind.reads_text() => Some(file.clone()),
            _ => None,
        };
        let binary =
            matches!(self.contents.get(path), Some(Contents::Failed(f)) if f.binary);
        let truncated = ready.as_ref().is_some_and(|file| file.truncated);
        let rendered = self.rendered_mode(path, cx).filter(|_| ready.is_some());
        // `showsRawText`, `copyableContents`, `showsLargeText`.
        let raw = ready.is_some() && !rendered.is_some_and(|(_, shown)| shown);
        let copyable = ready
            .as_ref()
            .is_some_and(|file| !file.truncated && (!file.text.is_empty() || self.editors.contains_key(path)));
        // `rendersOwnSave`: PDFs, large text and documents put Save in their own bars.
        let own_save = kind == Kind::Pdf || kind.is_document() || binary;
        let host = is_host_path(path);
        let copy = |cx: &mut Context<Self>| {
            action(
                "file-copy",
                if self.copied.is_some() {
                    Lucide::Check
                } else {
                    Lucide::Copy
                },
                None,
                cx,
            )
            .tooltip(tip(if self.copied.is_some() {
                t("Copied")
            } else {
                t("Copy contents")
            }))
            .on_click(cx.listener(|this, _, _, cx| this.copy(cx)))
        };
        h_flex()
            .h(px(28.))
            .mb_3()
            .flex_none()
            .px_3()
            .gap_2()
            .child(self.render_breadcrumbs(path, cx))
            .child(self.render_open_in(cx))
            .when_some(rendered, |d, (mode, shown)| {
                let toggled = path.to_owned();
                d.child(
                    action("file-rendered", mode.toggle_icon(shown), Some(shown), cx)
                        .tooltip(tip(t(mode.toggle_label(shown))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_rendered(&toggled, cx);
                        })),
                )
            })
            .when(raw, |d| {
                d.child(
                    action("file-wrap", Lucide::TextWrap, Some(self.wrap), cx)
                        .tooltip(tip(if self.wrap {
                            t("Disable word wrap")
                        } else {
                            t("Enable word wrap")
                        }))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.wrap = !this.wrap;
                            let wrap = this.wrap;
                            for (editor, _) in this.editors.values() {
                                editor.update(cx, |state, cx| state.set_soft_wrap(wrap, window, cx));
                            }
                            this.code_path = None;
                            this.sync_code(cx);
                            cx.notify();
                        })),
                )
            })
            .when(copyable || truncated, |d| d.child(copy(cx)))
            .when(!own_save, |d| {
                d.child(
                    action("file-save", Lucide::Download, None, cx)
                        .tooltip(tip(t("Save file")))
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                )
            })
            .when(!host, |d| {
                d.child(
                    action(
                        "file-explorer",
                        Lucide::FolderTree,
                        Some(self.explorer_open),
                        cx,
                    )
                    .tooltip(tip(if self.explorer_open {
                        t("Hide file explorer")
                    } else {
                        t("Show file explorer")
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.explorer_open = !this.explorer_open;
                        cx.notify();
                    })),
                )
            })
            .into_any_element()
    }

    fn render_line(
        &self,
        path: &str,
        file: &FileText,
        index: usize,
        gutter: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let (text, highlights) = file.line(index);
        let active = self.active_line.get(path).copied().unwrap_or(0) == index;
        let selection = theme
            .primary
            .opacity(if theme.is_dark() { 0.16 } else { 0.09 });
        let gutter_fill = theme
            .primary
            .opacity(if theme.is_dark() { 0.22 } else { 0.13 });
        let path = path.to_owned();
        h_flex()
            .id(("code-line", index))
            .debug_selector(|| format!("code-line-{index}"))
            .w_full()
            .items_start()
            .font_family(theme.mono_font_family.clone())
            .tw(CODE_SIZE, CODE_LINE)
            .when(active, |d| d.bg(selection))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.active_line.insert(path.clone(), index);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(gutter))
                    .flex_none()
                    .pr(px(9.))
                    .text_right()
                    .when(active, |d| d.bg(gutter_fill))
                    .text_color(if active {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    })
                    .child((index + 1).to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl_2()
                    .pr_3()
                    .text_color(theme.foreground)
                    .map(|d| {
                        if self.wrap {
                            d
                        } else {
                            d.whitespace_nowrap().overflow_hidden()
                        }
                    })
                    .child(StyledText::new(text).with_highlights(highlights)),
            )
            .into_any_element()
    }

    /// `SourceFilePreview`: the read-only, virtualized lines.
    fn render_lines(&self, path: &str, file: Rc<FileText>, cx: &mut Context<Self>) -> AnyElement {
        let digits = file.lines.len().to_string().len().max(2);
        let gutter = (digits as f32 * CODE_SIZE * 0.6 + 17.).round();
        let view = cx.entity().downgrade();
        let path = path.to_owned();
        let lines = list(self.code.clone(), move |index, _, cx| {
            let Some(view) = view.upgrade() else {
                return div().into_any_element();
            };
            view.update(cx, |this, cx| this.render_line(&path, &file, index, gutter, cx))
        })
        .flex_1()
        .min_h_0()
        .w_full();
        v_flex()
            .relative()
            .size_full()
            .min_h_0()
            .child(div().h(px(8.)).flex_none())
            .child(lines)
            .child(crate::ui::widgets::scrollbar("file-code-scrollbar", &self.code, cx))
            .into_any_element()
    }

    /// The `readFile` failure (`role="alert"`): the reason, the path tried and the workspace.
    fn render_failure(&self, path: &str, failure: &ReadFailure, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let mono = theme.mono_font_family.clone();
        v_flex()
            .id("file-read-failure")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .my_auto()
                    .flex_none()
                    .gap_3()
                    .px_6()
                    .py_6()
                    .items_center()
                    .text_center()
                    .tw(12., 19.5)
                    .child(div().text_color(theme.danger).child(t(&failure.message)))
                    .when_some(failure.attempted.clone(), |d, attempted| {
                        let label: String = crate::i18n::t_parts("Attempted path<code>{2}</code>")
                            .into_iter()
                            .filter_map(|part| match part {
                                crate::i18n::Rich::Text(text) => Some(text),
                                _ => None,
                            })
                            .collect();
                        d.child(
                            v_flex()
                                .text_color(theme.muted_foreground)
                                .child(label.trim().to_owned())
                                .child(
                                    div()
                                        .font_family(mono.clone())
                                        .text_color(theme.foreground)
                                        .child(attempted),
                                ),
                        )
                    })
                    .when(!is_host_path(path), |d| {
                        d.child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(crate::i18n::t_text(
                                    "Workspace folder: <code>{2}</code>. Check the link's path or locate the file in Files.",
                                    &["", &self.cwd],
                                    None,
                                )),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Video, which this client opens in the system's player.
    fn render_media(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let target = self.target(path, cx);
        let client = self.stores.client.clone();
        let label = "Videos play outside this app.";
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .px_6()
            .text_center()
            .child(
                lucide(Lucide::Video)
                    .size(px(24.))
                    .text_color(theme.muted_foreground),
            )
            .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(target.name()))
            .child(div().tw(12., 19.5).text_color(theme.muted_foreground).child(label))
            .child(
                crate::ui::dialog::button(
                    "file-media-open",
                    Some(Lucide::ExternalLink),
                    t_ctx("Open", "verb, opens a file"),
                    crate::ui::dialog::Variant::Outline,
                    cx,
                )
                .on_click(move |_, _, cx| {
                    let (client, resource) = (client.clone(), target.resource(false, false));
                    cx.spawn(async move |cx| {
                        if let Ok(url) = preview::fetch::url(&client, &resource).await {
                            cx.update(|cx| cx.open_url(&url));
                        }
                    })
                    .detach();
                }),
            )
            .into_any_element()
    }

    /// What the file tab shows under its subheader.
    fn render_content(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let kind = kinds::kind(path);
        let binary =
            matches!(self.contents.get(path), Some(Contents::Failed(f)) if f.binary);
        if !kind.reads_text() || binary {
            let target = self.target(path, cx);
            let view = self
                .previews
                .entry(path.to_owned())
                .or_insert_with(|| match kind {
                    Kind::Image => PreviewView::Image(cx.new(|_| {
                        preview::image::ImagePreview::new(
                            crate::ui::media::store::Source::asset(target.resource(true, false)),
                            target.name(),
                            crate::ui::media::is_vector(path),
                        )
                    })),
                    Kind::Pdf => PreviewView::Pdf(cx.new(|cx| preview::pdf::PdfPreview::new(target, cx))),
                    Kind::Audio => PreviewView::Audio(
                        cx.new(|cx| preview::audio::AudioPreview::new(target, cx)),
                    ),
                    Kind::Video => PreviewView::Video,
                    _ => PreviewView::Document(cx.new(|cx| {
                        preview::document::DocumentPreview::new(target, kind, binary, cx)
                    })),
                })
                .clone();
            return match view {
                PreviewView::Image(view) => view.into_any_element(),
                PreviewView::Pdf(view) => view.into_any_element(),
                PreviewView::Document(view) => view.into_any_element(),
                PreviewView::Audio(view) => view.into_any_element(),
                PreviewView::Video => self.render_media(path, cx),
            };
        }
        let file = match self.contents.get(path) {
            None | Some(Contents::Loading) => return preview::loading(cx),
            Some(Contents::Failed(failure)) => {
                let failure = failure.clone();
                return self.render_failure(path, &failure, cx);
            }
            Some(Contents::Ready(file)) => file.clone(),
        };
        if let Some((mode, true)) = self.rendered_mode(path, cx) {
            let shown = match mode {
                Rendered::Mermaid => file.clone(),
                _ => self.shown_text(path).unwrap_or_else(|| file.clone()),
            };
            return match self.rendered_view(path, mode, &shown, cx) {
                RenderedView::Markdown(view) => view.into_any_element(),
                RenderedView::Table(view) => view.into_any_element(),
                RenderedView::Html(view) => view.into_any_element(),
                RenderedView::Mermaid(view) => v_flex()
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .when(file.truncated, |d| {
                        d.child(preview::notice(
                            t_with(
                                "{count, plural, one {Preview limited to the first 1 MB of a {formatted} byte file.} other {Preview limited to the first 1 MB of a {formatted} byte file.}}",
                                &[
                                    ("count", &file.byte_length.to_string()),
                                    ("formatted", &kinds::group_digits(file.byte_length)),
                                ],
                            ),
                            cx,
                        ))
                    })
                    .child(view)
                    .into_any_element(),
            };
        }
        let reveal = self
            .reveal
            .clone()
            .filter(|(reveal_path, _, _)| reveal_path == path);
        if self.editable(path, &file) {
            let editor = self.editor(path, &file, window, cx);
            if self.outdated.remove(path) {
                editor::replace(&editor, &file.text, window, cx);
            }
            if let Some((_, line, request)) = reveal {
                editor::reveal(&editor, line, window, cx);
                self.revealed.insert(path.to_owned(), request);
                self.reveal = None;
            }
            return self.render_commentable_editor(path, &editor, cx);
        }
        if file.truncated
            && let Some((Large::Failed(error), _)) = self.large.get(path)
        {
            let view = cx.entity().downgrade();
            let retry_path = path.to_owned();
            return preview::failure(
                error.clone(),
                Some(Rc::new(move |cx: &mut App| {
                    let _ = view.update(cx, |this, cx| {
                        this.large.remove(&retry_path);
                        this.load_large(&retry_path, cx);
                        cx.notify();
                    });
                })),
                cx,
            );
        }
        let shown = self.shown_text(path).unwrap_or(file);
        if let Some((_, line, request)) = reveal {
            let row = (line as usize).saturating_sub(1).min(shown.lines.len().saturating_sub(1));
            self.active_line.insert(path.to_owned(), row);
            self.code.scroll_to(ListOffset {
                item_ix: row.saturating_sub(10),
                offset_in_item: px(0.),
            });
            self.revealed.insert(path.to_owned(), request);
            self.reveal = None;
        }
        self.render_lines(path, shown, cx)
    }

    fn render_viewer(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let row = f32::from(window.viewport_size().width)
            .min(super::inline_width(&self.stores, window, cx).max(1.))
            - 1.;
        let width = match self.explorer_drag {
            Some(_) => self.explorer_width.unwrap_or(EXPLORER_DEFAULT),
            None => self.explorer_width(row),
        };
        let border = theme.border.opacity(0.6);
        let handle = div()
            .id("resize-file-explorer")
            .group("resize-file-explorer")
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(4.))
            .cursor_col_resize()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-0.5))
                    .w(px(1.))
                    .group_hover("resize-file-explorer", move |d| d.bg(border)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.explorer_drag = Some((event.position.x, width));
                    this.explorer_width = Some(width);
                    cx.notify();
                }),
            );
        v_flex()
            .size_full()
            .min_h_0()
            .child(self.render_viewer_header(path, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(self.render_content(path, window, cx)),
                    )
                    .when(self.explorer_open, |d| {
                        d.child(
                            div()
                                .id("file-explorer")
                                .debug_selector(|| "File explorer".into())
                                .relative()
                                .flex_none()
                                .w(px(width))
                                .h_full()
                                .border_l_1()
                                .border_color(border)
                                .child(self.render_explorer(window, cx))
                                .child(handle),
                        )
                    }),
            )
            .when(self.explorer_drag.is_some(), |d| {
                d.child(self.render_drag(row, cx))
            })
            .into_any_element()
    }

    fn render_drag(&self, row: f32, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.set_window_cursor_style(CursorStyle::ResizeColumn);
                let moved = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let _ = moved.update(cx, |this, cx| {
                        let Some((start, width)) = this.explorer_drag else {
                            return;
                        };
                        let max = EXPLORER_MIN.max(EXPLORER_MAX.min(row - CONTENT_MIN));
                        let next =
                            (width + f32::from(start - event.position.x)).clamp(EXPLORER_MIN, max);
                        this.explorer_width = Some(next);
                        cx.notify();
                    });
                });
                let released = view.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = released.update(cx, |this, cx| {
                            this.explorer_drag = None;
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
}

/// `isHostPath`: an absolute path, which a link can open read-only outside the workspace.
fn is_host_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || path.starts_with('\\')
        || (bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/'))
}

/// The `ProjectReadFileError` inside an RPC failure's cause.
fn find_read_error(value: &Value) -> Option<&Value> {
    match value {
        Value::Object(map) => {
            if map.get("_tag").and_then(Value::as_str) == Some("ProjectReadFileError")
                || map.contains_key("failure")
            {
                return Some(value);
            }
            map.values().find_map(find_read_error)
        }
        Value::Array(items) => items.iter().find_map(find_read_error),
        _ => None,
    }
}

/// `filePreviewReadErrorMessage`: a `readFile` failure in the web's words.
fn read_failure(error: &str) -> ReadFailure {
    let cause = error
        .find('{')
        .and_then(|start| serde_json::from_str::<Value>(&error[start..]).ok());
    let detail = cause.as_ref().and_then(find_read_error);
    let field = |key: &str| {
        detail
            .and_then(|d| d.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let failure = field("failure").or_else(|| {
        [
            "binary_file",
            "path_not_file",
            "workspace_path_outside_root",
            "resolved_path_outside_root",
            "operation_failed",
        ]
        .into_iter()
        .find(|code| error.contains(code))
        .map(str::to_owned)
    });
    let message = match failure.as_deref() {
        Some("path_not_file") => "The path is a directory or special file, not a regular file.".into(),
        Some("binary_file") => "The file is binary and cannot be displayed as text.".into(),
        Some("workspace_path_outside_root") => "The requested path is outside the workspace.".into(),
        Some("resolved_path_outside_root") => {
            "The path resolves to a location outside the workspace.".into()
        }
        Some("operation_failed") if field("operation").as_deref() == Some("realpath-workspace-root") => {
            "The workspace folder could not be accessed.".into()
        }
        Some("operation_failed") => {
            "The file could not be accessed or read. It may be missing or inaccessible.".into()
        }
        _ => field("message").unwrap_or_else(|| format!("Could not read this file. {error}")),
    };
    ReadFailure {
        message,
        binary: failure.as_deref() == Some("binary_file"),
        attempted: field("resolvedPath").or_else(|| field("operationPath")),
    }
}

/// `Button` ghost `icon-xs` with a muted 14px icon.
fn ghost_icon(id: &'static str, icon: Lucide, cx: &App) -> Stateful<Div> {
    let accent = cx.theme().accent;
    let muted = theme::extra(cx).icon_muted;
    div()
        .id(id)
        .debug_selector(|| id.into())
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .hover(move |d| d.bg(accent))
        .child(lucide(icon).size(px(14.)).text_color(muted))
}

/// `FileSurfaceAction`: a 28px ghost button, or a toggle when `pressed` is known.
fn action(id: &'static str, icon: Lucide, pressed: Option<bool>, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let color = match pressed {
        Some(_) => theme.foreground.opacity(0.8),
        None => theme::extra(cx).icon_muted,
    };
    div()
        .id(id)
        .debug_selector(|| id.into())
        .size(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .when(pressed == Some(true), |d| d.bg(accent))
        .hover(move |d| d.bg(accent))
        .child(lucide(icon).size(px(14.)).text_color(color))
}

impl Render for FilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::debug::render("files");
        crate::ui::widgets::sync_placeholder(&self.search, t("Search files"), window, cx);
        // Opening the explorer tab puts the keyboard in its search (`data-workspace-focus-default`).
        if std::mem::take(&mut self.focus_search) {
            let search = self.search.focus_handle(cx);
            window.focus(&search, cx);
        }
        let body = match self.selected.clone() {
            Some(path) => self.render_viewer(&path, window, cx),
            None => self.render_explorer(window, cx),
        };
        div()
            .id("files-surface")
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let keystroke = &event.keystroke;
                let primary = if cfg!(target_os = "macos") {
                    keystroke.modifiers.platform
                } else {
                    keystroke.modifiers.control
                };
                if keystroke.key == "escape" && this.searching() {
                    this.search
                        .update(cx, |state, cx| state.set_value("", window, cx));
                    cx.stop_propagation();
                } else if primary && keystroke.key == "f" && !keystroke.modifiers.shift {
                    let handle = this.search.focus_handle(cx);
                    window.focus(&handle, cx);
                    cx.stop_propagation();
                }
            }))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, FileText, flatten, is_host_path, read_failure, search_tree, sort_entries};
    use std::collections::{HashMap, HashSet};

    fn entry(path: &str, directory: bool) -> Entry {
        Entry {
            path: path.into(),
            directory,
            ignored: false,
        }
    }

    #[test]
    fn folders_sort_first_and_open_folders_nest() {
        let mut root = vec![
            entry("README.md", false),
            entry("src", true),
            entry("math.ts", false),
        ];
        sort_entries(&mut root);
        assert_eq!(
            root.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
            ["src", "math.ts", "README.md"]
        );
        let mut children = HashMap::new();
        children.insert(String::new(), root);
        children.insert("src".to_owned(), vec![entry("src/a.ts", false)]);
        let mut rows = Vec::new();
        flatten(&children, &HashSet::new(), "", 0, &mut rows);
        assert_eq!(rows.len(), 3);
        let expanded: HashSet<String> = ["src".to_owned()].into();
        rows.clear();
        flatten(&children, &expanded, "", 0, &mut rows);
        assert_eq!(rows[1].entry.path, "src/a.ts");
        assert_eq!(rows[1].depth, 1);
        assert!(rows[0].expanded);
    }

    #[test]
    fn search_results_show_under_their_folders() {
        let (children, expanded) = search_tree(&[entry("a/b/c.ts", false), entry("d.ts", false)]);
        let mut rows = Vec::new();
        flatten(&children, &expanded, "", 0, &mut rows);
        let paths: Vec<_> = rows
            .iter()
            .map(|r| (r.entry.path.as_str(), r.depth))
            .collect();
        assert_eq!(paths, [("a", 0), ("a/b", 1), ("a/b/c.ts", 2), ("d.ts", 0)]);
    }

    #[test]
    fn read_failures_read_like_the_web() {
        let failure = read_failure(
            r#"rpc failure: {"_tag":"Fail","error":{"_tag":"ProjectReadFileError","failure":"operation_failed","operation":"open","operationPath":"/repo/missing.ts","message":"x"}}"#,
        );
        assert_eq!(
            failure.message,
            "The file could not be accessed or read. It may be missing or inaccessible."
        );
        assert_eq!(failure.attempted.as_deref(), Some("/repo/missing.ts"));
        assert!(read_failure("rpc failure: binary_file").binary);
        assert!(is_host_path("/etc/hosts"));
        assert!(is_host_path("C:\\x"));
        assert!(!is_host_path("src/a.ts"));
    }

    #[test]
    fn lines_carry_their_own_highlights() {
        let file = FileText::new("x.txt", "one\ntwo\n".into(), false, false);
        assert_eq!(file.lines.len(), 3);
        assert_eq!(file.line(1).0.as_ref(), "two");
        assert_eq!(file.line(2).0.as_ref(), "");
    }
}
