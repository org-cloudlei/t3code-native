//! The terminal drawer under the chat (`ThreadTerminalDrawer.tsx`, `PersistentThreadTerminals.tsx`):
//! the thread's server PTYs in split panes, the action group or terminal sidebar, and the
//! drag-to-resize top edge. A right panel terminal tab is the same view in `Host::Panel`
//! (`ThreadTerminalDrawer` with `mode="panel"`): one group, no resize edge.

pub(crate) mod grid;

use super::widgets::{Typography, lucide, tip};
use crate::i18n::t_jsx;
use crate::i18n::{t, t_ctx, t_with};
use crate::model::terminal::{self as model, DrawerState, Split, TerminalSession};
use crate::state::{Route, Stores, TERMINAL_METADATA_KEY, TerminalStore};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use grid::{CellMetrics, Colors, CursorState, Fonts, Granularity, MouseAction, Selection};
use serde_json::json;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use vt100::MouseProtocolMode;

actions!(
    terminal,
    [
        ToggleTerminal,
        SplitTerminal,
        SplitTerminalVertical,
        NewTerminal,
        CloseTerminal,
        PreviousTerminal,
        NextTerminal
    ]
);

const MAC: bool = cfg!(target_os = "macos");
const RESIZE_HANDLE: f32 = 6.;
const SIDEBAR_WIDTH: f32 = 144.;
/// The PTY hears only settled sizes, so a drag does not make the shell reprint its prompt.
const RESIZE_NOTIFY_DELAY: Duration = Duration::from_millis(150);
const BLINK_INTERVAL: Duration = Duration::from_millis(500);
/// Like the composer caret, the cursor holds still once input and output go quiet.
const BLINK_IDLE: Duration = Duration::from_secs(5);
/// `MAX_COMPARED_SELECTION_CELLS`: larger selections clear on output instead of being compared.
const MAX_COMPARED_SELECTION_CELLS: usize = 3_000;
/// `TERMINAL_WRITE_MAX_LENGTH` is in UTF-16 units; this many chars never exceed it.
const WRITE_CHUNK_CHARS: usize = 32_768;

/// The terminal's commands are bound from the server's keybindings (`ui::keys`); gpui-kit's
/// root keys a terminal handles itself stay off it.
pub fn bind_keys(cx: &mut App) {
    // gpui-kit's root moves focus on Tab and copies on Ctrl/Cmd+C; a terminal handles them.
    cx.bind_keys(
        ["tab", "shift-tab", "ctrl-c", "cmd-c"]
            .map(|keys| KeyBinding::new(keys, NoAction {}, Some("Terminal"))),
    );
    cx.on_action(|_: &ToggleTerminal, cx| toggle(&Stores::get(cx), cx));
}

/// A terminal command's label while a terminal has focus (`terminalShortcutLabelOptions`).
fn shortcut(command: &str, cx: &App) -> Option<String> {
    let context = super::keys::context()
        .set("terminalFocus", true)
        .set("terminalOpen", true);
    super::keys::label_in(command, context, cx)
}

fn current_thread(stores: &Stores, cx: &App) -> Option<String> {
    match stores.nav.read(cx).view() {
        Route::Thread(id) => Some(id.clone()),
        _ => None,
    }
}

fn drawer_of(stores: &Stores, thread_id: &str, cx: &App) -> DrawerState {
    stores
        .layout
        .read(cx)
        .terminals
        .get(thread_id)
        .cloned()
        .unwrap_or_default()
}

/// Stores the thread's drawer, dropping it once it is back to the defaults, and saves it.
fn commit(stores: &Stores, thread_id: &str, mut state: DrawerState, cx: &mut App) {
    state.normalize();
    let changed = stores.layout.update(cx, |layout, cx| {
        let next = (!state.is_default()).then_some(&state);
        if layout.terminals.get(thread_id) == next {
            return false;
        }
        if next.is_some() {
            layout.terminals.insert(thread_id.to_owned(), state.clone());
        } else {
            layout.terminals.remove(thread_id);
        }
        cx.notify();
        true
    });
    if changed {
        let drawers = stores.layout.read(cx).terminals.clone();
        stores.prefs.update(cx, |store, _| {
            store.prefs.terminal_drawers = drawers;
            store.prefs.save();
        });
    }
}

/// Asks the view that owns `owner` (`DRAWER`, or a panel tab's surface id) to focus its active
/// terminal on its next render.
fn request_focus(stores: &Stores, owner: &str, cx: &mut App) {
    stores.terminals.update(cx, |store, cx| {
        store.focus_requested = Some(owner.to_owned());
        cx.notify();
    });
}

const DRAWER: &str = "drawer";

/// The terminals the thread's right panel tabs hold; the drawer leaves them alone.
fn panel_terminal_ids(stores: &Stores, thread_id: &str, cx: &App) -> Vec<String> {
    stores
        .layout
        .read(cx)
        .panel(thread_id)
        .map(|panel| panel.terminal_ids().cloned().collect())
        .unwrap_or_default()
}

/// `allocateTerminalId`: the lowest free `term-N` among the drawer, the server and closing ones.
fn allocate(stores: &Stores, thread_id: &str, drawer: &DrawerState, cx: &App) -> String {
    let store = stores.terminals.read(cx);
    let prefix = TerminalStore::key(thread_id, "");
    let closing = store
        .closing
        .iter()
        .filter_map(|key| key.strip_prefix(prefix.as_str()));
    let known = store
        .metadata
        .for_thread(thread_id)
        .map(|summary| summary.terminal_id.as_str());
    let panel = panel_terminal_ids(stores, thread_id, cx);
    model::next_terminal_id(
        drawer
            .terminal_ids
            .iter()
            .chain(&panel)
            .map(String::as_str)
            .chain(known)
            .chain(closing),
    )
}

/// `getTerminalLabel` through the metadata feed: the running process, else "Terminal N".
pub fn label_for(stores: &Stores, thread_id: &str, terminal_id: &str, cx: &App) -> String {
    let store = stores.terminals.read(cx);
    model::session_label(terminal_id, store.metadata.summary(thread_id, terminal_id))
}

/// `closeTerminalSession` for a closed panel tab's terminals: ends the PTY and its history,
/// typing `exit` if the close fails.
pub fn close_session(stores: &Stores, thread_id: &str, terminal_id: &str, cx: &mut App) {
    let key = TerminalStore::key(thread_id, terminal_id);
    stores.terminals.update(cx, |store, _| {
        store.closing.insert(key.clone());
        store.suppressed.insert(key.clone());
    });
    let reply = stores.client.call_with_reply(
        "terminal.close",
        json!({"threadId": thread_id, "terminalId": terminal_id, "deleteHistory": true}),
    );
    let stores = stores.clone();
    let (thread, id) = (thread_id.to_owned(), terminal_id.to_owned());
    cx.spawn(async move |cx| {
        if !matches!(reply.recv().await, Ok(Ok(_))) {
            stores.client.call(
                "terminal.write",
                json!({"threadId": thread, "terminalId": id, "data": "exit\n"}),
            );
        }
        cx.update(|cx| {
            stores.terminals.update(cx, |store, _| {
                store.closing.remove(&key);
            })
        });
    })
    .detach();
}

/// `addTerminalSurface`: a new terminal in its own right panel tab ("Terminal 2", ...).
pub fn open_panel_terminal(stores: &Stores, thread_id: &str, cx: &mut App) -> Option<String> {
    let drawer = drawer_of(stores, thread_id, cx);
    let id = allocate(stores, thread_id, &drawer, cx);
    placed(stores, thread_id, &id, cx);
    super::right_panel::update(stores, thread_id, cx, |panel| panel.open_terminal(&id));
    let surface = crate::model::right_panel::Surface::terminal(&id).id();
    request_focus(stores, &surface, cx);
    Some(id)
}

/// A terminal placed in the drawer again is no longer held back from reconcile.
fn placed(stores: &Stores, thread_id: &str, terminal_id: &str, cx: &mut App) {
    stores.terminals.update(cx, |store, _| {
        store
            .suppressed
            .remove(&TerminalStore::key(thread_id, terminal_id));
        if let Some((_, ids)) = store.observed.get_mut(thread_id) {
            ids.retain(|id| id != terminal_id);
        }
    });
}

/// `toggleTerminalVisibility`: opening an empty drawer reuses a terminal the server already
/// runs for the thread before starting a new one.
pub fn toggle(stores: &Stores, cx: &mut App) {
    let Some(thread_id) = current_thread(stores, cx) else {
        return;
    };
    let mut drawer = drawer_of(stores, &thread_id, cx);
    if drawer.open {
        drawer.set_open(false);
        commit(stores, &thread_id, drawer, cx);
        return;
    }
    if drawer.terminal_ids.is_empty() {
        let panel = panel_terminal_ids(stores, &thread_id, cx);
        let reusable = {
            let store = stores.terminals.read(cx);
            let free = |id: &str| {
                !store.closing.contains(&TerminalStore::key(&thread_id, id))
                    && !panel.iter().any(|p| p == id)
            };
            let summaries: Vec<_> = store.metadata.for_thread(&thread_id).collect();
            summaries
                .iter()
                .find(|s| s.has_running_subprocess && free(&s.terminal_id))
                .or_else(|| summaries.iter().find(|s| free(&s.terminal_id)))
                .map(|s| s.terminal_id.clone())
        };
        let id = reusable.unwrap_or_else(|| allocate(stores, &thread_id, &drawer, cx));
        placed(stores, &thread_id, &id, cx);
        drawer.ensure(&id);
    } else {
        drawer.set_open(true);
    }
    commit(stores, &thread_id, drawer, cx);
    request_focus(stores, DRAWER, cx);
}

/// Where a terminal view shows its terminals.
#[derive(Clone, Debug, PartialEq)]
pub enum Host {
    /// The drawer under the chat, from `LayoutStore::terminals`.
    Drawer,
    /// A right panel tab: the `Surface::Terminal` with this id in the thread's panel.
    Panel {
        thread_id: String,
        surface_id: String,
    },
    /// The Welcome page's install or sign-in terminal (`AgentInstallTerminal`): one session the
    /// page opened itself, in `cwd`, outside any thread's drawer.
    Setup {
        thread_id: String,
        terminal_id: String,
        cwd: String,
    },
}

/// The owner a `Host::Setup` view answers focus requests for.
pub const SETUP: &str = "setup";

/// `runProjectScript`: a new drawer terminal opened in `cwd` at the script size, with
/// `input` typed once it runs. A failure reaches the thread as a toast.
pub fn run_in_new_terminal(
    stores: &Stores,
    thread_id: &str,
    mut open: serde_json::Value,
    input: String,
    failure: String,
    cx: &mut App,
) {
    let mut drawer = drawer_of(stores, thread_id, cx);
    let id = allocate(stores, thread_id, &drawer, cx);
    placed(stores, thread_id, &id, cx);
    open["threadId"] = json!(thread_id);
    open["terminalId"] = json!(id);
    open["cols"] = json!(120);
    open["rows"] = json!(30);
    let reply = stores.client.call_with_reply("terminal.open", open);
    drawer.new_terminal(&id);
    commit(stores, thread_id, drawer, cx);
    request_focus(stores, DRAWER, cx);
    let (stores, thread) = (stores.clone(), thread_id.to_owned());
    cx.spawn(async move |cx| {
        let opened = reply.recv().await;
        let error = match opened {
            Ok(Ok(_)) => {
                let written = stores.client.call_with_reply(
                    "terminal.write",
                    json!({"threadId": thread, "terminalId": id, "data": input}),
                );
                match written.recv().await {
                    Ok(Ok(_)) => None,
                    Ok(Err(error)) => Some(error),
                    Err(_) => None,
                }
            }
            Ok(Err(error)) => Some(error),
            Err(_) => None,
        };
        if let Some(error) = error {
            let text = crate::model::vcs::error_message(&error);
            cx.update(|cx| {
                let description = if text.is_empty() { failure } else { text };
                stores.notify_error(description, cx)
            });
        }
    })
    .detach();
}

/// What the last frame showed, for the pane's pointer handlers.
#[derive(Clone, Copy, Default)]
struct Viewport {
    bounds: Bounds<Pixels>,
    origin_y: f32,
    rows: u16,
    cols: u16,
    scrollback: usize,
    /// Rows scrolled up from the live screen.
    scroll: usize,
}

impl Viewport {
    fn top(&self) -> usize {
        self.scrollback - self.scroll.min(self.scrollback)
    }

    fn point(&self, metrics: CellMetrics, position: Point<Pixels>) -> grid::Point {
        let x = f32::from(position.x - self.bounds.origin.x) - grid::PADDING;
        let y = f32::from(position.y - self.bounds.origin.y) - self.origin_y;
        let col = (x / metrics.width)
            .floor()
            .clamp(0., self.cols.saturating_sub(1) as f32) as u16;
        let row = (y / metrics.height)
            .floor()
            .clamp(0., self.rows.saturating_sub(1) as f32) as usize;
        grid::Point {
            line: self.top() + row,
            col,
        }
    }

    fn cell(&self, metrics: CellMetrics, position: Point<Pixels>) -> (u16, u16) {
        let point = self.point(metrics, position);
        (point.col, (point.line - self.top()) as u16)
    }

    /// The 6px track inset 1px from the right and 4px from the top and bottom.
    fn track(&self) -> Bounds<Pixels> {
        let b = self.bounds;
        Bounds::new(
            point(b.right() - px(1. + grid::SCROLLBAR_WIDTH), b.top() + px(4.)),
            size(px(grid::SCROLLBAR_WIDTH), b.size.height - px(8.)),
        )
    }

    fn thumb(&self) -> Option<Bounds<Pixels>> {
        let track = self.track();
        let thumb = grid::thumb(
            f32::from(track.size.height),
            self.scrollback,
            self.rows as usize,
            self.top(),
        )?;
        Some(Bounds::new(
            point(track.left() + px(1.), track.top() + px(thumb.top)),
            size(px(grid::SCROLLBAR_WIDTH - 2.), px(thumb.height)),
        ))
    }
}

type ResizeHook = Rc<dyn Fn(&mut App)>;

struct Pane {
    focus: FocusHandle,
    viewport: Rc<Cell<Viewport>>,
    selection: Option<Selection>,
    selection_text: String,
    revision: u64,
    wheel: f32,
    track_hovered: bool,
    /// The measured grid the PTY should hear once it settles.
    pending_grid: Option<(u16, u16)>,
    settle: Option<Task<()>>,
    ended: bool,
    _focus: [Subscription; 2],
}

enum Drag {
    Resize {
        start_y: Pixels,
        start_height: f32,
        height: f32,
    },
    Select(String),
    Thumb {
        terminal_id: String,
        grab: f32,
    },
    Mouse {
        terminal_id: String,
        button: MouseButton,
        cell: (u16, u16),
    },
}

#[derive(Clone)]
struct Setup {
    fonts: Fonts,
    metrics: CellMetrics,
    baseline_shift: f32,
    /// The typography it was measured for: the terminal family and size.
    typography: (Option<String>, u32),
}

pub struct TerminalView {
    stores: Stores,
    host: Host,
    thread_id: Option<String>,
    /// The drawer state last rendered, so any change to it re-renders the drawer.
    shown: Option<DrawerState>,
    panes: HashMap<String, Pane>,
    setup: Option<Setup>,
    drag: Option<Drag>,
    /// The room and height the chat last laid the drawer out with.
    max_height: Cell<f32>,
    shown_height: Cell<f32>,
    /// Called while the top edge drags, so the chat lays the drawer out at its new height.
    pub on_resize: Option<ResizeHook>,
    /// `onSessionExited` for a `Host::Setup` view, whose shell leaving closes its card.
    pub on_exit: Option<ResizeHook>,
    focused: Option<String>,
    window_active: bool,
    cursor_on: bool,
    last_activity: Instant,
    blink: Option<Task<()>>,
    reconciled: Option<(String, u64)>,
    _subscriptions: Vec<Subscription>,
}

impl TerminalView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_host(Host::Drawer, window, cx)
    }

    /// The view of one right panel terminal tab.
    pub fn new_panel(
        thread_id: String,
        surface_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_host(
            Host::Panel {
                thread_id,
                surface_id,
            },
            window,
            cx,
        )
    }

    /// The view of the Welcome page's setup terminal.
    pub fn new_setup(
        thread_id: String,
        terminal_id: String,
        cwd: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_host(
            Host::Setup {
                thread_id,
                terminal_id,
                cwd,
            },
            window,
            cx,
        )
    }

    fn with_host(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        if host == Host::Drawer {
            stores.client.subscribe(
                TERMINAL_METADATA_KEY,
                "subscribeTerminalMetadata",
                json!({}),
            );
        }
        let subscriptions = vec![
            cx.observe_in(&stores.terminals, window, |this, _, _, cx| {
                this.terminals_changed(cx)
            }),
            cx.observe_in(&stores.nav, window, |this, _, window, cx| {
                this.reconcile(cx);
                this.sync(window, cx)
            }),
            cx.observe_in(&stores.layout, window, |this, _, window, cx| {
                this.sync(window, cx)
            }),
            cx.observe_in(&stores.shell, window, |this, _, window, cx| {
                this.sync(window, cx)
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                this.window_active = window.is_window_active();
                this.wake(cx);
                cx.notify();
            }),
        ];
        let mut this = Self {
            stores,
            host,
            thread_id: None,
            shown: None,
            panes: HashMap::new(),
            setup: None,
            drag: None,
            max_height: Cell::new(f32::MAX),
            shown_height: Cell::new(model::DEFAULT_DRAWER_HEIGHT),
            on_resize: None,
            on_exit: None,
            focused: None,
            window_active: window.is_window_active(),
            cursor_on: true,
            last_activity: Instant::now(),
            blink: None,
            reconciled: None,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    /// The drawer's height for this frame, or `None` while it is closed: the live drag, else
    /// the thread's saved height, within the room the window leaves.
    pub fn height(&self, window: &Window, composer: Pixels, cx: &App) -> Option<Pixels> {
        let thread_id = current_thread(&self.stores, cx)?;
        let layout = self.stores.layout.read(cx);
        let drawer = layout.terminals.get(&thread_id).filter(|d| d.open)?;
        let max = model::max_drawer_height(
            f32::from(window.viewport_size().height),
            super::chrome::top_bar(),
            f32::from(composer),
        );
        self.max_height.set(max);
        let height = match &self.drag {
            Some(Drag::Resize { height, .. }) => *height,
            _ => model::clamp_drawer_height(drawer.height, max),
        };
        self.shown_height.set(height);
        Some(px(height))
    }

    fn drawer(&self, cx: &App) -> Option<DrawerState> {
        let thread_id = self.thread_id.as_deref()?;
        match &self.host {
            Host::Drawer => Some(drawer_of(&self.stores, thread_id, cx)),
            Host::Panel { surface_id, .. } => self.panel_group(thread_id, surface_id, cx),
            Host::Setup { terminal_id, .. } => {
                let mut state = DrawerState {
                    open: true,
                    terminal_ids: vec![terminal_id.clone()],
                    active_terminal_id: terminal_id.clone(),
                    groups: vec![model::TerminalGroup {
                        id: SETUP.to_owned(),
                        terminal_ids: vec![terminal_id.clone()],
                        vertical: false,
                    }],
                    active_group_id: SETUP.to_owned(),
                    ..DrawerState::default()
                };
                state.normalize();
                Some(state)
            }
        }
    }

    /// A panel tab as a drawer of one group, so splits and closes follow the drawer's rules.
    fn panel_group(&self, thread_id: &str, surface_id: &str, cx: &App) -> Option<DrawerState> {
        let layout = self.stores.layout.read(cx);
        let surface = layout
            .panel(thread_id)?
            .surfaces
            .iter()
            .find(|surface| surface.id() == surface_id)?;
        let crate::model::right_panel::Surface::Terminal {
            terminal_ids,
            active_terminal_id,
            vertical,
            ..
        } = surface
        else {
            return None;
        };
        let mut state = DrawerState {
            open: true,
            terminal_ids: terminal_ids.clone(),
            active_terminal_id: active_terminal_id.clone(),
            groups: vec![model::TerminalGroup {
                id: surface_id.to_owned(),
                terminal_ids: terminal_ids.clone(),
                vertical: *vertical,
            }],
            active_group_id: surface_id.to_owned(),
            ..DrawerState::default()
        };
        state.normalize();
        Some(state)
    }

    fn owner(&self) -> &str {
        match &self.host {
            Host::Drawer => DRAWER,
            Host::Panel { surface_id, .. } => surface_id,
            Host::Setup { .. } => SETUP,
        }
    }

    /// The thread whose terminals this view shows now: the drawer's while it is open, a panel
    /// tab's while it is the open panel's active tab.
    fn shown_thread(&self, cx: &App) -> Option<String> {
        if let Host::Setup { thread_id, .. } = &self.host {
            return Some(thread_id.clone());
        }
        let current = current_thread(&self.stores, cx)?;
        let layout = self.stores.layout.read(cx);
        match &self.host {
            Host::Drawer => layout.terminal_open(&current).then_some(current),
            Host::Panel {
                thread_id,
                surface_id,
            } => (*thread_id == current
                && layout.panel(thread_id).is_some_and(|panel| {
                    panel.is_open && panel.active_surface_id.as_deref() == Some(surface_id)
                }))
            .then_some(current),
            Host::Setup { .. } => None,
        }
    }

    fn key(&self, terminal_id: &str) -> Option<String> {
        self.thread_id
            .as_deref()
            .map(|thread| TerminalStore::key(thread, terminal_id))
    }

    /// Attaches the panes the drawer shows on the current thread and detaches the rest, so
    /// the server sizes each PTY to the viewers that remain.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let thread = self.shown_thread(cx);
        let mut changed = false;
        if thread != self.thread_id {
            for id in self.panes.keys().cloned().collect::<Vec<_>>() {
                self.detach(&id, cx);
            }
            self.thread_id = thread;
            self.drag = None;
            changed = true;
        }
        let drawer = self.drawer(cx);
        if drawer != self.shown {
            self.shown = drawer.clone();
            changed = true;
        }
        let wanted: Vec<String> = drawer
            .map(|drawer| drawer.visible().0.to_vec())
            .unwrap_or_default();
        for id in self.panes.keys().cloned().collect::<Vec<_>>() {
            if !wanted.contains(&id) {
                self.detach(&id, cx);
                changed = true;
            }
        }
        for id in wanted {
            if !self.panes.contains_key(&id) && self.attach(&id, window, cx) {
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// Where a terminal starts: its server summary's folder, else the thread's worktree or
    /// project (`projectScriptCwd`), with `projectScriptRuntimeEnv`.
    fn launch(&self, thread_id: &str, terminal_id: &str, cx: &App) -> Option<serde_json::Value> {
        if let Host::Setup { cwd, .. } = &self.host {
            return Some(json!({ "cwd": cwd }));
        }
        let shell = &self.stores.shell.read(cx).shell;
        let thread = shell.thread(thread_id)?;
        let project = shell.project(&thread.project_id)?;
        let summary = self
            .stores
            .terminals
            .read(cx)
            .metadata
            .summary(thread_id, terminal_id)
            .cloned();
        let (cwd, worktree) = match summary {
            Some(summary) => (summary.cwd, summary.worktree_path),
            None => (
                thread
                    .worktree_path
                    .clone()
                    .unwrap_or_else(|| project.workspace_root.clone()),
                thread.worktree_path.clone(),
            ),
        };
        let mut env = json!({ "T3CODE_PROJECT_ROOT": project.workspace_root });
        let mut payload = json!({ "cwd": cwd, "env": env.clone() });
        if let Some(worktree) = worktree {
            env["T3CODE_WORKTREE_PATH"] = json!(worktree);
            payload["env"] = env;
            payload["worktreePath"] = json!(worktree);
        }
        Some(payload)
    }

    fn attach(&mut self, terminal_id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(thread_id) = self.thread_id.clone() else {
            return false;
        };
        let Some(mut payload) = self.launch(&thread_id, terminal_id, cx) else {
            return false;
        };
        let key = TerminalStore::key(&thread_id, terminal_id);
        self.stores.terminals.update(cx, |store, _| {
            store
                .sessions
                .insert(key.clone(), TerminalSession::default());
        });
        payload["threadId"] = json!(thread_id);
        payload["terminalId"] = json!(terminal_id);
        payload["maxHistoryBytes"] = json!(model::MAX_HISTORY_BYTES);
        self.stores
            .client
            .subscribe(key, "terminal.attach", payload);
        let focus = cx.focus_handle();
        let id = terminal_id.to_owned();
        let blur_id = id.clone();
        let subscriptions = [
            cx.on_focus(&focus, window, move |this, _, cx| {
                this.focused = Some(id.clone());
                this.wake(cx);
                cx.notify();
            }),
            cx.on_blur(&focus, window, move |this, _, cx| {
                if this.focused.as_deref() == Some(blur_id.as_str()) {
                    this.focused = None;
                }
                cx.notify();
            }),
        ];
        self.panes.insert(
            terminal_id.to_owned(),
            Pane {
                focus,
                viewport: Rc::default(),
                selection: None,
                selection_text: String::new(),
                revision: 0,
                wheel: 0.,
                track_hovered: false,
                pending_grid: None,
                settle: None,
                ended: false,
                _focus: subscriptions,
            },
        );
        true
    }

    /// Detaches every pane before a closed panel tab drops this view.
    pub fn release_sessions(&mut self, cx: &mut Context<Self>) {
        for id in self.panes.keys().cloned().collect::<Vec<_>>() {
            self.detach(&id, cx);
        }
        self.thread_id = None;
    }

    fn detach(&mut self, terminal_id: &str, cx: &mut Context<Self>) {
        let Some(key) = self.key(terminal_id) else {
            return;
        };
        self.panes.remove(terminal_id);
        if self.focused.as_deref() == Some(terminal_id) {
            self.focused = None;
        }
        self.stores.client.unsubscribe(key.clone());
        self.stores.terminals.update(cx, |store, _| {
            store.sessions.remove(&key);
        });
    }

    fn terminals_changed(&mut self, cx: &mut Context<Self>) {
        self.reconcile(cx);
        let Some(thread_id) = self.thread_id.clone() else {
            return;
        };
        let mut ended = Vec::new();
        let mut replies = Vec::new();
        let mut output = false;
        self.stores.terminals.update(cx, |store, _| {
            for (id, pane) in &mut self.panes {
                let key = TerminalStore::key(&thread_id, id);
                let Some(session) = store.sessions.get_mut(&key) else {
                    continue;
                };
                replies.extend(session.replies.drain(..).map(|reply| (id.clone(), reply)));
                if let Some(notice) = session.ended
                    && !pane.ended
                {
                    pane.ended = true;
                    session.system_message(notice);
                    ended.push(id.clone());
                }
                if session.revision == pane.revision {
                    continue;
                }
                pane.revision = session.revision;
                output = true;
                if let Some(selection) = &pane.selection {
                    let (_, cols) = session.parser.screen().size();
                    let (start, end) = selection.bounds();
                    let still = selection.cells(cols) <= MAX_COMPARED_SELECTION_CELLS
                        && grid::selection_text(&mut session.parser, start, end)
                            == pane.selection_text;
                    if !still {
                        pane.selection = None;
                    }
                }
            }
        });
        for (id, reply) in replies {
            self.reply(&id, reply, cx);
        }
        // `onSessionExited`: an exited shell leaves the drawer.
        for id in ended {
            self.close_terminal(&id, cx);
        }
        if output && self.focused.is_some() {
            self.wake(cx);
        }
        cx.notify();
    }

    /// `reconcileTerminalIds` against `subscribeTerminalMetadata` for the open thread.
    fn reconcile(&mut self, cx: &mut Context<Self>) {
        if self.host != Host::Drawer {
            return;
        }
        let Some(thread_id) = current_thread(&self.stores, cx) else {
            return;
        };
        let panel = panel_terminal_ids(&self.stores, &thread_id, cx);
        let (server_ids, observed, previous, snapshot_id) = {
            let store = self.stores.terminals.read(cx);
            let seen = Some((thread_id.clone(), store.metadata.revision));
            if !store.metadata.loaded || self.reconciled == seen {
                return;
            }
            self.reconciled = seen;
            let all: Vec<String> = store
                .metadata
                .for_thread(&thread_id)
                .map(|s| s.terminal_id.clone())
                .collect();
            let server_ids: Vec<String> = all
                .iter()
                .filter(|id| {
                    !store
                        .suppressed
                        .contains(&TerminalStore::key(&thread_id, id))
                        && !panel.contains(id)
                })
                .cloned()
                .collect();
            let snapshot_id = store.metadata.snapshot_id.clone();
            let previous = store
                .observed
                .get(&thread_id)
                .filter(|(snapshot, _)| *snapshot == snapshot_id)
                .map(|(_, ids)| ids.clone())
                .unwrap_or_default();
            let mut observed = all;
            observed.sort();
            (server_ids, observed, previous, snapshot_id)
        };
        let mut drawer = drawer_of(&self.stores, &thread_id, cx);
        drawer.reconcile(&server_ids, &previous);
        commit(&self.stores, &thread_id, drawer, cx);
        self.stores.terminals.update(cx, |store, _| {
            if observed.is_empty() {
                store.observed.remove(&thread_id);
            } else {
                store.observed.insert(thread_id, (snapshot_id, observed));
            }
        });
    }

    /// Restarts the cursor blink; it stops on its own after `BLINK_IDLE`.
    fn wake(&mut self, cx: &mut Context<Self>) {
        self.cursor_on = true;
        self.last_activity = Instant::now();
        if self.blink.is_some() || self.focused.is_none() || !self.window_active {
            return;
        }
        self.blink = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                let running = this.update(cx, |this, cx| {
                    let blinking = this.focused.is_some()
                        && this.window_active
                        && this.last_activity.elapsed() < BLINK_IDLE;
                    this.cursor_on = !this.cursor_on || !blinking;
                    cx.notify();
                    if !blinking {
                        this.blink = None;
                    }
                    blinking
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// The server rejects input until the shell runs.
    fn running(&self, terminal_id: &str, cx: &App) -> bool {
        self.key(terminal_id).is_some_and(|key| {
            self.stores
                .terminals
                .read(cx)
                .sessions
                .get(&key)
                .is_some_and(|session| session.status == "running")
        })
    }

    fn write(&self, terminal_id: &str, data: &str, cx: &App) {
        let Some(thread_id) = &self.thread_id else {
            return;
        };
        if data.is_empty() || !self.running(terminal_id, cx) {
            return;
        }
        let chars: Vec<char> = data.chars().collect();
        for chunk in chars.chunks(WRITE_CHUNK_CHARS) {
            self.stores.client.call(
                "terminal.write",
                json!({
                    "threadId": thread_id,
                    "terminalId": terminal_id,
                    "data": chunk.iter().collect::<String>(),
                }),
            );
        }
    }

    /// `onReply`: the answer to an app's query, which the server takes from one viewer.
    fn reply(&self, terminal_id: &str, data: String, cx: &App) {
        if let Some(thread_id) = &self.thread_id
            && self.running(terminal_id, cx)
        {
            self.stores.client.call(
                "terminal.write",
                json!({"threadId": thread_id, "terminalId": terminal_id, "data": data, "reply": true}),
            );
        }
    }

    /// Mouse reports may carry bytes above ASCII, which `terminal.write` takes as `binary`.
    fn write_bytes(&self, terminal_id: &str, bytes: &[u8], cx: &App) {
        if bytes.is_ascii() {
            self.write(
                terminal_id,
                std::str::from_utf8(bytes).unwrap_or_default(),
                cx,
            );
            return;
        }
        let Some(thread_id) = &self.thread_id else {
            return;
        };
        if !self.running(terminal_id, cx) {
            return;
        }
        self.stores.client.call(
            "terminal.write",
            json!({
                "threadId": thread_id,
                "terminalId": terminal_id,
                "data": bytes.iter().map(|b| char::from(*b)).collect::<String>(),
                "binary": true,
            }),
        );
    }

    /// Waits for the grid to settle before reflowing a large log and telling the PTY.
    fn schedule_settle(
        &mut self,
        terminal_id: &str,
        grid: Option<(u16, u16)>,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.panes.get_mut(terminal_id) else {
            return;
        };
        if pane.settle.is_some() && pane.pending_grid == grid {
            return;
        }
        pane.pending_grid = grid;
        let id = terminal_id.to_owned();
        pane.settle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESIZE_NOTIFY_DELAY).await;
            let _ = this.update(cx, |this, cx| this.settle(&id, cx));
        }));
    }

    fn settle(&mut self, terminal_id: &str, cx: &mut Context<Self>) {
        let (Some(thread_id), Some(key)) = (self.thread_id.clone(), self.key(terminal_id)) else {
            return;
        };
        let Some(pane) = self.panes.get_mut(terminal_id) else {
            return;
        };
        pane.settle = None;
        let grid = pane.pending_grid.take();
        let report = self.stores.terminals.update(cx, |store, cx| {
            let session = store.sessions.get_mut(&key)?;
            if session.is_stale() {
                session.reflow();
                cx.notify();
            }
            let grid = grid.filter(|_| session.status == "running")?;
            session.reported_grid = Some(grid);
            Some(grid)
        });
        if let Some((rows, cols)) = report {
            self.stores.client.call(
                "terminal.resize",
                json!({"threadId": thread_id, "terminalId": terminal_id, "cols": cols, "rows": rows}),
            );
        }
    }

    fn settle_all(&mut self, cx: &mut Context<Self>) {
        let pending: Vec<String> = self
            .panes
            .iter()
            .filter(|(_, pane)| pane.settle.is_some())
            .map(|(id, _)| id.clone())
            .collect();
        for id in pending {
            self.settle(&id, cx);
        }
    }

    fn update_drawer(&self, cx: &mut Context<Self>, update: impl FnOnce(&mut DrawerState)) {
        let Some(thread_id) = self.thread_id.clone() else {
            return;
        };
        if matches!(self.host, Host::Setup { .. }) {
            return;
        }
        let Host::Panel { surface_id, .. } = &self.host else {
            let mut drawer = drawer_of(&self.stores, &thread_id, cx);
            update(&mut drawer);
            commit(&self.stores, &thread_id, drawer, cx);
            return;
        };
        let Some(mut group) = self.panel_group(&thread_id, surface_id, cx) else {
            return;
        };
        update(&mut group);
        let (ids, split) = group.visible();
        let (ids, vertical) = (ids.to_vec(), split == Split::Vertical);
        let active = group.active_terminal_id.clone();
        super::right_panel::update(&self.stores, &thread_id, cx, |panel| {
            panel.set_terminals(surface_id, ids, active, vertical)
        });
    }

    fn activate(&mut self, terminal_id: &str, cx: &mut Context<Self>) {
        let id = terminal_id.to_owned();
        self.update_drawer(cx, |drawer| drawer.set_active(&id));
        request_focus(&self.stores, self.owner(), cx);
    }

    fn launch_terminal(&mut self, split: Option<Split>, cx: &mut Context<Self>) {
        let (Some(thread_id), Some(drawer)) = (self.thread_id.clone(), self.drawer(cx)) else {
            return;
        };
        if matches!(self.host, Host::Setup { .. }) {
            return;
        }
        // A panel tab's "New Terminal" opens another tab (`onNewTerminal: addTerminalSurface`).
        if split.is_none() && self.host != Host::Drawer {
            open_panel_terminal(&self.stores, &thread_id, cx);
            return;
        }
        if split.is_some() && drawer.split_limit_reached() {
            return;
        }
        let id = allocate(&self.stores, &thread_id, &drawer, cx);
        placed(&self.stores, &thread_id, &id, cx);
        self.update_drawer(cx, |drawer| match split {
            Some(split) => drawer.split(&id, split),
            None => drawer.new_terminal(&id),
        });
        request_focus(&self.stores, self.owner(), cx);
    }

    /// `closeTerminalSession`: ends the PTY and its history, typing `exit` if the close fails.
    fn close_terminal(&mut self, terminal_id: &str, cx: &mut Context<Self>) {
        let Some(thread_id) = self.thread_id.clone() else {
            return;
        };
        // The setup card owns its session and closes it with itself.
        if matches!(self.host, Host::Setup { .. }) {
            if let Some(on_exit) = self.on_exit.clone() {
                on_exit(cx);
            }
            return;
        }
        close_session(&self.stores, &thread_id, terminal_id, cx);
        let id = terminal_id.to_owned();
        self.update_drawer(cx, |drawer| drawer.close(&id));
        request_focus(&self.stores, self.owner(), cx);
    }

    fn label(&self, terminal_id: &str, cx: &App) -> String {
        let summary = self.thread_id.as_deref().and_then(|thread| {
            self.stores
                .terminals
                .read(cx)
                .metadata
                .summary(thread, terminal_id)
                .cloned()
        });
        model::session_label(terminal_id, summary.as_ref())
    }

    /// `confirmTerminalClose`, unless Settings turned the confirmation off.
    fn confirm_close(&mut self, terminal_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let confirm = super::settings::client_value(
            &self.stores.prefs.read(cx).prefs,
            "confirmTerminalClose",
        )
        .as_bool()
        .unwrap_or(true);
        if !confirm {
            self.close_terminal(terminal_id, cx);
            return;
        }
        let label = self.label(terminal_id, cx);
        let view = cx.entity().downgrade();
        let id = terminal_id.to_owned();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            let id = id.clone();
            alert
                .title(t_with("Close terminal \"{label}\"?", &[("label", &label)]))
                .description(t("This stops the running process and clears its history."))
                .show_cancel(true)
                .cancel_text(t_jsx("Cancel"))
                .ok_text(t_jsx("Confirm"))
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.close_terminal(&id, cx));
                    true
                })
        });
    }

    fn active_id(&self, cx: &App) -> Option<String> {
        self.drawer(cx)
            .map(|drawer| drawer.active_terminal_id)
            .filter(|id| !id.is_empty())
    }

    fn with_parser<R>(
        &self,
        terminal_id: &str,
        cx: &mut Context<Self>,
        read: impl FnOnce(&mut vt100::Parser) -> R,
    ) -> Option<R> {
        let key = self.key(terminal_id)?;
        self.stores.terminals.update(cx, |store, _| {
            store.sessions.get_mut(&key).map(|s| read(&mut s.parser))
        })
    }

    fn selected_text(&self, terminal_id: &str, cx: &mut Context<Self>) -> Option<String> {
        let (start, end) = self.panes.get(terminal_id)?.selection.as_ref()?.bounds();
        self.with_parser(terminal_id, cx, |parser| {
            grid::selection_text(parser, start, end)
        })
        .filter(|text| !text.is_empty())
    }

    fn copy(&mut self, terminal_id: &str, cx: &mut Context<Self>) -> bool {
        let Some(text) = self.selected_text(terminal_id, cx) else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }

    fn paste_text(&mut self, terminal_id: &str, text: &str, cx: &mut Context<Self>) {
        let bracketed = self
            .with_parser(terminal_id, cx, |parser| parser.screen().bracketed_paste())
            .unwrap_or(false);
        self.write(terminal_id, &grid::paste_bytes(text, bracketed), cx);
    }

    fn paste(&mut self, terminal_id: &str, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_text(terminal_id, &text, cx);
        }
    }

    fn select_all(&mut self, terminal_id: &str, cx: &mut Context<Self>) {
        let Some(last) = self.with_parser(terminal_id, cx, |parser| {
            let (rows, cols) = parser.screen().size();
            grid::Point {
                line: grid::scrollback_len(parser) + rows as usize - 1,
                col: cols.saturating_sub(1),
            }
        }) else {
            return;
        };
        let first = grid::Point { line: 0, col: 0 };
        let text = self
            .with_parser(terminal_id, cx, |parser| {
                grid::selection_text(parser, first, last)
            })
            .unwrap_or_default();
        if let Some(pane) = self.panes.get_mut(terminal_id) {
            pane.selection = Some(Selection {
                anchor: (first, first),
                head: (last, last),
                granularity: Granularity::Cell,
                moved: true,
            });
            pane.selection_text = text;
        }
        cx.notify();
    }

    fn scroll_to(&mut self, terminal_id: &str, scroll: usize, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get(terminal_id) {
            let mut viewport = pane.viewport.get();
            let scroll = scroll.min(viewport.scrollback);
            if viewport.scroll != scroll {
                viewport.scroll = scroll;
                pane.viewport.set(viewport);
                cx.notify();
            }
        }
    }

    fn mouse_mode(&self, terminal_id: &str, cx: &App) -> MouseProtocolMode {
        self.key(terminal_id)
            .and_then(|key| {
                self.stores
                    .terminals
                    .read(cx)
                    .sessions
                    .get(&key)
                    .map(|s| s.parser.screen().mouse_protocol_mode())
            })
            .unwrap_or(MouseProtocolMode::None)
    }

    fn report_mouse(
        &self,
        terminal_id: &str,
        action: MouseAction,
        cell: (u16, u16),
        modifiers: Modifiers,
        cx: &App,
    ) {
        let Some(key) = self.key(terminal_id) else {
            return;
        };
        let report = self
            .stores
            .terminals
            .read(cx)
            .sessions
            .get(&key)
            .and_then(|s| {
                let screen = s.parser.screen();
                grid::mouse_report(
                    screen.mouse_protocol_mode(),
                    screen.mouse_protocol_encoding(),
                    action,
                    cell.0,
                    cell.1,
                    modifiers,
                )
            });
        if let Some(bytes) = report {
            self.write_bytes(terminal_id, &bytes, cx);
        }
    }

    fn on_key(&mut self, terminal_id: &str, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let m = &keystroke.modifiers;
        let key = keystroke.key.as_str();
        let primary = if MAC {
            m.platform && !m.control
        } else {
            m.control && !m.platform
        };
        let chord = primary && !m.alt && m.shift != MAC;
        let has_selection = self
            .panes
            .get(terminal_id)
            .is_some_and(|pane| pane.selection.is_some());
        let handled = if chord && key == "a" {
            self.select_all(terminal_id, cx);
            true
        } else if (chord && key == "c") || (m.control && !m.shift && key == "insert") {
            self.copy(terminal_id, cx);
            true
        } else if !MAC && has_selection && m.control && !m.shift && !m.alt && key == "c" {
            // Plain Ctrl+C copies a selection and clears it, so the next press interrupts.
            self.copy(terminal_id, cx);
            if let Some(pane) = self.panes.get_mut(terminal_id) {
                pane.selection = None;
            }
            cx.notify();
            true
        } else if (chord && key == "v") || (m.shift && !m.control && key == "insert") {
            self.paste(terminal_id, cx);
            true
        } else {
            false
        };
        if handled {
            cx.stop_propagation();
            return;
        }
        let (application_cursor, alternate) = self
            .with_parser(terminal_id, cx, |parser| {
                let screen = parser.screen();
                (screen.application_cursor(), screen.alternate_screen())
            })
            .unwrap_or((false, false));
        if !alternate && let Some(pane) = self.panes.get(terminal_id) {
            let viewport = pane.viewport.get();
            let page = viewport.rows.max(1) as usize;
            let history = match key {
                "pageup" if m.shift && !m.control && !m.alt && !m.platform => {
                    Some(viewport.scroll + page)
                }
                "pagedown" if m.shift && !m.control && !m.alt && !m.platform => {
                    Some(viewport.scroll.saturating_sub(page))
                }
                "home" if m.shift && primary && !m.alt => Some(viewport.scrollback),
                "end" if m.shift && primary && !m.alt => Some(0),
                _ => None,
            };
            if let Some(scroll) = history {
                self.scroll_to(terminal_id, scroll, cx);
                cx.stop_propagation();
                return;
            }
        }
        let bytes = match grid::prompt_shortcut(keystroke, MAC) {
            Some(data) if !alternate || key == "k" || key == "backspace" => Some(data.to_owned()),
            _ if m.platform => None,
            _ => grid::key_bytes(keystroke, application_cursor),
        };
        if let Some(bytes) = bytes {
            self.scroll_to(terminal_id, 0, cx);
            self.write(terminal_id, &bytes, cx);
            self.wake(cx);
            cx.stop_propagation();
        }
    }

    fn on_mouse_down(
        &mut self,
        terminal_id: &str,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(setup) = self.setup.clone() else {
            return;
        };
        if self.active_id(cx).as_deref() != Some(terminal_id) {
            self.activate(terminal_id, cx);
        }
        let Some(pane) = self.panes.get(terminal_id) else {
            return;
        };
        window.focus(&pane.focus, cx);
        let viewport = pane.viewport.get();
        if event.button == MouseButton::Left
            && viewport.scrollback > 0
            && viewport.track().contains(&event.position)
        {
            let grab = match viewport.thumb() {
                Some(thumb) if thumb.contains(&event.position) => {
                    f32::from(event.position.y - thumb.top())
                }
                Some(thumb) => f32::from(thumb.size.height) / 2.,
                None => 0.,
            };
            self.drag = Some(Drag::Thumb {
                terminal_id: terminal_id.to_owned(),
                grab,
            });
            self.drag_thumb(terminal_id, event.position, grab, cx);
            return;
        }
        let cell = viewport.cell(setup.metrics, event.position);
        if self.mouse_mode(terminal_id, cx) != MouseProtocolMode::None && !event.modifiers.shift {
            self.report_mouse(
                terminal_id,
                MouseAction::Press(event.button),
                cell,
                event.modifiers,
                cx,
            );
            self.drag = Some(Drag::Mouse {
                terminal_id: terminal_id.to_owned(),
                button: event.button,
                cell,
            });
            return;
        }
        match event.button {
            MouseButton::Left => {
                let point = viewport.point(setup.metrics, event.position);
                let (granularity, range) = match event.click_count {
                    0 | 1 => (Granularity::Cell, Some((point, point))),
                    2 => (
                        Granularity::Word,
                        self.with_parser(terminal_id, cx, |p| grid::word_at(p, point)),
                    ),
                    _ => (
                        Granularity::Line,
                        self.with_parser(terminal_id, cx, |p| grid::line_at(p, point)),
                    ),
                };
                let range = range.unwrap_or((point, point));
                if let Some(pane) = self.panes.get_mut(terminal_id) {
                    pane.selection = Some(Selection {
                        anchor: range,
                        head: range,
                        granularity,
                        moved: false,
                    });
                }
                self.drag = Some(Drag::Select(terminal_id.to_owned()));
                cx.notify();
            }
            // Linux pastes the terminal's own selection on middle click.
            MouseButton::Middle if cfg!(target_os = "linux") => {
                if let Some(text) = self.selected_text(terminal_id, cx) {
                    self.paste_text(terminal_id, &text, cx);
                }
            }
            _ => {}
        }
    }

    fn on_mouse_move(&mut self, terminal_id: &str, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get_mut(terminal_id) else {
            return;
        };
        let hovered = pane.viewport.get().track().contains(&event.position);
        if hovered != pane.track_hovered {
            pane.track_hovered = hovered;
            cx.notify();
        }
        if self.drag.is_none() && self.mouse_mode(terminal_id, cx) == MouseProtocolMode::AnyMotion {
            let Some(setup) = &self.setup else { return };
            let cell = self.panes[terminal_id]
                .viewport
                .get()
                .cell(setup.metrics, event.position);
            self.report_mouse(
                terminal_id,
                MouseAction::Motion(None),
                cell,
                event.modifiers,
                cx,
            );
        }
    }

    fn on_scroll(
        &mut self,
        terminal_id: &str,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(setup) = self.setup.clone() else {
            return;
        };
        let Some(pane) = self.panes.get_mut(terminal_id) else {
            return;
        };
        let pixels = f32::from(event.delta.pixel_delta(window.line_height()).y);
        let (rows, remainder) = grid::wheel_rows(-pixels, setup.metrics.height, pane.wheel);
        pane.wheel = remainder;
        if rows == 0 {
            return;
        }
        let viewport = pane.viewport.get();
        let cell = viewport.cell(setup.metrics, event.position);
        cx.stop_propagation();
        if self.mouse_mode(terminal_id, cx) != MouseProtocolMode::None && !event.modifiers.shift {
            for _ in 0..rows.unsigned_abs() {
                self.report_mouse(
                    terminal_id,
                    MouseAction::Wheel { up: rows < 0 },
                    cell,
                    event.modifiers,
                    cx,
                );
            }
            return;
        }
        let (alternate, application_cursor) = self
            .with_parser(terminal_id, cx, |p| {
                (
                    p.screen().alternate_screen(),
                    p.screen().application_cursor(),
                )
            })
            .unwrap_or((false, false));
        if alternate {
            // Alternate screens have no scrollback; send arrow keys like xterm.
            let arrow = match (rows < 0, application_cursor) {
                (true, true) => "\x1bOA",
                (true, false) => "\x1b[A",
                (false, true) => "\x1bOB",
                (false, false) => "\x1b[B",
            };
            self.write(terminal_id, &arrow.repeat(rows.unsigned_abs() as usize), cx);
            return;
        }
        let scroll = (viewport.scroll as i64 - rows as i64).max(0) as usize;
        self.scroll_to(terminal_id, scroll, cx);
    }

    fn drag_thumb(
        &mut self,
        terminal_id: &str,
        position: Point<Pixels>,
        grab: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.panes.get(terminal_id) else {
            return;
        };
        let viewport = pane.viewport.get();
        let track = viewport.track();
        let top = grid::offset_at(
            f32::from(track.size.height),
            viewport.scrollback,
            viewport.rows as usize,
            f32::from(position.y - track.top()),
            grab,
        );
        self.scroll_to(
            terminal_id,
            viewport.scrollback - top.min(viewport.scrollback),
            cx,
        );
    }

    fn drag_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(setup) = self.setup.clone() else {
            return;
        };
        match &mut self.drag {
            Some(Drag::Resize {
                start_y,
                start_height,
                height,
            }) => {
                let next = model::clamp_drawer_height(
                    *start_height + f32::from(*start_y - event.position.y),
                    self.max_height.get(),
                );
                if next != *height {
                    *height = next;
                    if let Some(on_resize) = self.on_resize.clone() {
                        on_resize(cx);
                    }
                    cx.notify();
                }
            }
            Some(Drag::Select(terminal_id)) => {
                let terminal_id = terminal_id.clone();
                let Some(pane) = self.panes.get(&terminal_id) else {
                    return;
                };
                let point = pane.viewport.get().point(setup.metrics, event.position);
                let granularity = pane.selection.as_ref().map(|s| s.granularity);
                let head = match granularity {
                    Some(Granularity::Word) => {
                        self.with_parser(&terminal_id, cx, |p| grid::word_at(p, point))
                    }
                    Some(Granularity::Line) => {
                        self.with_parser(&terminal_id, cx, |p| grid::line_at(p, point))
                    }
                    _ => Some((point, point)),
                }
                .unwrap_or((point, point));
                if let Some(selection) = self
                    .panes
                    .get_mut(&terminal_id)
                    .and_then(|pane| pane.selection.as_mut())
                    && selection.head != head
                {
                    selection.head = head;
                    selection.moved = true;
                    cx.notify();
                }
            }
            Some(Drag::Thumb { terminal_id, grab }) => {
                let (terminal_id, grab) = (terminal_id.clone(), *grab);
                self.drag_thumb(&terminal_id, event.position, grab, cx);
            }
            Some(Drag::Mouse {
                terminal_id,
                button,
                cell,
            }) => {
                let (terminal_id, button) = (terminal_id.clone(), *button);
                let Some(pane) = self.panes.get(&terminal_id) else {
                    return;
                };
                let next = pane.viewport.get().cell(setup.metrics, event.position);
                if next != *cell {
                    *cell = next;
                    self.report_mouse(
                        &terminal_id,
                        MouseAction::Motion(Some(button)),
                        next,
                        event.modifiers,
                        cx,
                    );
                }
            }
            None => {}
        }
    }

    fn drag_end(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        match drag {
            Drag::Resize {
                start_height,
                height,
                ..
            } => {
                // A drag that ends where it started keeps the saved height, which may be taller
                // than the capped height it started from.
                if height != start_height {
                    self.update_drawer(cx, |drawer| drawer.set_height(height));
                }
                self.settle_all(cx);
                if let Some(on_resize) = self.on_resize.clone() {
                    on_resize(cx);
                }
            }
            Drag::Select(terminal_id) => {
                let selection = self
                    .panes
                    .get(&terminal_id)
                    .and_then(|pane| pane.selection.clone());
                match selection {
                    Some(s) if !s.moved && s.granularity == Granularity::Cell => {
                        if let Some(pane) = self.panes.get_mut(&terminal_id) {
                            pane.selection = None;
                        }
                    }
                    Some(_) => {
                        let text = self.selected_text(&terminal_id, cx).unwrap_or_default();
                        if let Some(pane) = self.panes.get_mut(&terminal_id) {
                            pane.selection_text = text;
                        }
                    }
                    None => {}
                }
            }
            Drag::Mouse {
                terminal_id,
                button,
                cell,
            } => {
                self.report_mouse(
                    &terminal_id,
                    MouseAction::Release(button),
                    cell,
                    event.modifiers,
                    cx,
                );
            }
            Drag::Thumb { .. } => {}
        }
        cx.notify();
    }

    fn setup(&mut self, window: &mut Window, cx: &App) -> Setup {
        let typography = crate::theme::fonts::get(cx);
        let wanted = (
            typography.terminal_family(),
            typography.terminal_size().to_bits(),
        );
        if let Some(setup) = self.setup.as_ref().filter(|s| s.typography == wanted) {
            return setup.clone();
        }
        let font_size = typography.terminal_size();
        let installed = cx.text_system().all_font_names();
        // A chosen family leads `DEFAULT_TERMINAL_FONT_FAMILY`'s stack.
        let family: SharedString = wanted
            .0
            .clone()
            .map(SharedString::from)
            .or_else(|| grid::resolve_family(&installed).map(SharedString::from))
            .unwrap_or_else(|| cx.theme().mono_font_family.clone());
        let mut fonts = Fonts::new(family, grid::installed_fallbacks(&installed));
        fonts.size = font_size;
        let size = px(font_size);
        let text = cx.text_system();
        let font_id = text.resolve_font(fonts.regular());
        let advance = text
            .advance(font_id, size, 'M')
            .map(|advance| f32::from(advance.width))
            .unwrap_or(font_size * 0.6);
        let sample = window.text_system().shape_line(
            "M".into(),
            size,
            &[TextRun {
                len: 1,
                font: fonts.regular().clone(),
                color: black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        let (ascent, descent) = (f32::from(sample.ascent), f32::from(sample.descent));
        let metrics = CellMetrics::new(
            font_size,
            advance,
            f32::from(text.cap_height(font_id, size)),
            descent,
        );
        let gpui_baseline = (metrics.height - ascent - descent) / 2. + ascent;
        let setup = Setup {
            fonts,
            metrics,
            baseline_shift: metrics.baseline - gpui_baseline,
            typography: wanted,
        };
        self.setup = Some(setup.clone());
        setup
    }

    fn render_pane(
        &self,
        drawer: &DrawerState,
        index: usize,
        setup: &Setup,
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (visible, split) = drawer.visible();
        let terminal_id = visible[index].as_str();
        let active = drawer.active_terminal_id == terminal_id;
        let (Some(pane), Some(key)) = (self.panes.get(terminal_id), self.key(terminal_id)) else {
            return div().flex_1().into_any_element();
        };
        let border = cx.theme().border;
        let window_focused = self.window_active && self.focused.as_deref() == Some(terminal_id);
        let cursor = match (window_focused, self.cursor_on) {
            (false, _) => CursorState::Hollow,
            (true, true) => CursorState::Block,
            (true, false) => CursorState::Hidden,
        };
        let selection = pane.selection.as_ref().map(Selection::bounds);
        let thumb_color = if pane.track_hovered
            || matches!(&self.drag, Some(Drag::Thumb { terminal_id: id, .. }) if id == terminal_id)
        {
            colors.thumb_hover
        } else {
            colors.thumb
        };
        let store = self.stores.terminals.clone();
        let viewport = pane.viewport.clone();
        let view = cx.entity().downgrade();
        let setup = setup.clone();
        let id = terminal_id.to_owned();
        let painter = canvas(
            move |bounds, window, cx| {
                let metrics = setup.metrics;
                let measured =
                    metrics.grid(f32::from(bounds.size.width), f32::from(bounds.size.height));
                let previous = viewport.get();
                let built = store.update(cx, |store, _| {
                    let session = store.sessions.get_mut(&key)?;
                    let target = match session.shared_grid {
                        Some((rows, cols)) => (rows.min(measured.0), cols.min(measured.1)),
                        None => measured,
                    };
                    session.fit(target.0, target.1);
                    let scrollback = grid::scrollback_len(&mut session.parser);
                    // A view scrolled into history stays on its rows as output arrives.
                    let grown = scrollback.saturating_sub(previous.scrollback);
                    let scroll = if previous.scroll > 0 {
                        (previous.scroll + grown).min(scrollback)
                    } else {
                        0
                    };
                    session.parser.set_scrollback(scroll);
                    let rows = session.parser.screen().size().0;
                    let frame = grid::frame(
                        session.parser.screen(),
                        &colors,
                        scrollback - scroll,
                        selection,
                        if scroll > 0 {
                            CursorState::Hidden
                        } else {
                            cursor
                        },
                    );
                    session.parser.set_scrollback(0);
                    let report =
                        session.status == "running" && session.reported_grid != Some(measured);
                    let settle =
                        (report || session.is_stale()).then_some(report.then_some(measured));
                    Some((frame, scrollback, scroll, rows, target.1, settle))
                });
                let (frame, scrollback, scroll, rows, cols, settle) = built?;
                let slack = f32::from(bounds.size.height)
                    - grid::PADDING * 2.
                    - rows as f32 * metrics.height;
                let origin_y = grid::PADDING + if scrollback > 0 { slack.max(0.) } else { 0. };
                let next = Viewport {
                    bounds,
                    origin_y,
                    rows,
                    cols,
                    scrollback,
                    scroll,
                };
                viewport.set(next);
                if let Some(grid) = settle {
                    let _ = view.update(cx, |this, cx| this.schedule_settle(&id, grid, cx));
                }
                let layout = grid::Layout {
                    fonts: &setup.fonts,
                    metrics,
                    baseline_shift: setup.baseline_shift,
                    colors: &colors,
                    // Rows start on whole pixels, as the web rounds them to device pixels.
                    origin: point(
                        (bounds.origin.x + px(grid::PADDING)).round(),
                        (bounds.origin.y + px(origin_y)).round(),
                    ),
                };
                let thumb = next.thumb().map(|bounds| (bounds, thumb_color));
                Some(layout.lay_out(&frame, thumb, window))
            },
            |_, painted, window, cx| {
                if let Some(painted) = painted {
                    painted.paint(window, cx);
                }
            },
        )
        .size_full();
        let has_selection = pane.selection.is_some();
        let menu_view = cx.entity().downgrade();
        let menu_id = terminal_id.to_owned();
        let menu = move |menu: gpui_kit::component::menu::PopupMenu,
                         _: &mut Window,
                         _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
            let item =
                |label: String,
                 run: fn(&mut TerminalView, &str, &mut Context<TerminalView>)| {
                    let view = menu_view.clone();
                    let id = menu_id.clone();
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            run(this, &id, cx);
                            if let Some(pane) = this.panes.get(&id) {
                                window.focus(&pane.focus, cx);
                            }
                        });
                    })
                };
            menu.min_w(px(180.))
                .item(
                    item(t("Copy"), |this, id, cx| {
                        this.copy(id, cx);
                    })
                    .disabled(!has_selection),
                )
                .item(item(t("Paste"), TerminalView::paste))
                .item(item(t_ctx("Select all", "select all terminal text"), TerminalView::select_all))
                .item(item(t("Jump to latest"), |this, id, cx| {
                    this.scroll_to(id, 0, cx)
                }))
        };
        let (key_id, down_id, move_id, scroll_id) = (
            terminal_id.to_owned(),
            terminal_id.to_owned(),
            terminal_id.to_owned(),
            terminal_id.to_owned(),
        );
        div()
            .id(SharedString::from(format!("terminal-pane-{terminal_id}")))
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .when(index > 0, |d| match split {
                Split::Horizontal => d.border_l_1(),
                Split::Vertical => d.border_t_1(),
            })
            .border_color(if active { border } else { border.opacity(0.7) })
            .track_focus(&pane.focus)
            // `terminalFocus` for the keybindings' `when` clauses.
            .key_context("Terminal terminalFocus")
            .cursor_text()
            .on_key_down(
                cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    this.on_key(&key_id, event, cx)
                }),
            )
            .on_any_mouse_down(
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.on_mouse_down(&down_id, event, window, cx)
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                this.on_mouse_move(&move_id, event, cx)
            }))
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                this.on_scroll(&scroll_id, event, window, cx)
            }))
            // A quick click can release before the frame that listens window-wide.
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::release))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::release))
            .child(painter)
            .context_menu(menu)
            .into_any_element()
    }

    /// `TerminalActionButton`s: split, split vertically, new and close.
    fn action_buttons(
        &self,
        drawer: &DrawerState,
        in_sidebar: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let limit = drawer.split_limit_reached();
        let max = model::MAX_TERMINALS_PER_GROUP;
        let max = max.to_string();
        let labelled = |plain: &str, with_shortcut: &str, command: &str| match shortcut(command, cx) {
            Some(shortcut) => t_with(with_shortcut, &[("shortcut", &shortcut)]),
            None => t(plain),
        };
        let split_label = |horizontal: bool| match (limit, horizontal) {
            (true, true) => t_with("Split Terminal Horizontally (max {max} per group)", &[("max", &max)]),
            (true, false) => t_with("Split Terminal Vertically (max {max} per group)", &[("max", &max)]),
            (false, true) => labelled(
                "Split Terminal Horizontally",
                "Split Terminal Horizontally ({shortcut})",
                "terminal.split",
            ),
            (false, false) => labelled(
                "Split Terminal Vertically",
                "Split Terminal Vertically ({shortcut})",
                "terminal.splitVertical",
            ),
        };
        let active = drawer.active_terminal_id.clone();
        type Handler = Box<dyn Fn(&mut TerminalView, &mut Window, &mut Context<TerminalView>)>;
        let buttons: [(&str, Icon, String, bool, Handler); 4] = [
            (
                "terminal-split",
                lucide(Lucide::SquareSplitHorizontal),
                split_label(true),
                limit,
                Box::new(|this, _, cx| this.launch_terminal(Some(Split::Horizontal), cx)),
            ),
            (
                "terminal-split-vertical",
                lucide(Lucide::SquareSplitVertical),
                split_label(false),
                limit,
                Box::new(|this, _, cx| this.launch_terminal(Some(Split::Vertical), cx)),
            ),
            (
                "terminal-new",
                lucide(Lucide::Plus),
                labelled("New Terminal", "New Terminal ({shortcut})", "terminal.new"),
                false,
                Box::new(|this, _, cx| this.launch_terminal(None, cx)),
            ),
            (
                "terminal-close",
                Icon::empty().path("icons/trash-2.svg"),
                labelled("Close Terminal", "Close Terminal ({shortcut})", "terminal.close"),
                false,
                Box::new(move |this, window, cx| this.confirm_close(&active, window, cx)),
            ),
        ];
        let separator = theme.border.opacity(if in_sidebar { 0.7 } else { 0.8 });
        let hover = if in_sidebar {
            theme.accent.opacity(0.7)
        } else {
            theme.accent
        };
        let mut out = Vec::new();
        for (index, (id, icon, label, disabled, handler)) in buttons.into_iter().enumerate() {
            if index > 0 && !in_sidebar {
                out.push(div().h(px(16.)).w(px(1.)).bg(separator).into_any_element());
            }
            let button = div()
                .id(id)
                .debug_selector(|| id.into())
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.foreground.opacity(0.9))
                .map(|d| {
                    if in_sidebar {
                        d.h_full().px_1()
                    } else {
                        d.p_1()
                    }
                })
                .when(in_sidebar && index > 0, |d| {
                    d.border_l_1().border_color(separator)
                })
                .map(|d| {
                    if disabled {
                        d.opacity(0.64).cursor_not_allowed()
                    } else {
                        d.cursor_pointer().hover(move |s| s.bg(hover))
                    }
                })
                .child(icon.size(px(13.)).text_color(theme.foreground.opacity(0.9)))
                .tooltip(tip(label))
                .when(!disabled, |d| {
                    d.on_click(cx.listener(move |this, _, window, cx| handler(this, window, cx)))
                });
            out.push(button.into_any_element());
        }
        out
    }

    /// The tab list beside the panes once the thread has several terminals.
    fn render_sidebar(&self, drawer: &DrawerState, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let edge = theme.border.opacity(0.7);
        let headers = drawer.show_group_headers();
        let groups: Vec<AnyElement> = drawer
            .ordered_groups()
            .into_iter()
            .map(|group| {
                let group_active = group.terminal_ids.contains(&drawer.active_terminal_id);
                let target = if group_active {
                    drawer.active_terminal_id.clone()
                } else {
                    group.terminal_ids[0].clone()
                };
                let count = group.terminal_ids.len();
                let (label, icon) = match (count > 1, group.vertical) {
                    (false, _) => (t_ctx("Single", "terminal group with one terminal"), Lucide::Square),
                    (true, true) => (t_ctx("Stacked", "terminals split vertically"), Lucide::SquareSplitVertical),
                    (true, false) => (
                        t_ctx("Side by side", "terminals split horizontally"),
                        Lucide::SquareSplitHorizontal,
                    ),
                };
                let header = h_flex()
                    .id(SharedString::from(format!("terminal-group-{}", group.id)))
                    .h(px(22.))
                    .w_full()
                    .gap_1()
                    .px(px(6.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .tw_2xs()
                    .map(|d| {
                        if group_active {
                            d.bg(theme.accent.opacity(0.5)).text_color(theme.foreground)
                        } else {
                            let hover = theme.accent.opacity(0.4);
                            let fg = theme.foreground;
                            d.text_color(theme.muted_foreground)
                                .hover(move |s| s.bg(hover).text_color(fg))
                        }
                    })
                    .child(lucide(icon).size(px(12.)).flex_none())
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(
                        div()
                            .tw(10., 14.)
                            .text_color(theme.muted_foreground.opacity(0.7))
                            .child(count.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.activate(&target, cx)));
                let rows: Vec<AnyElement> = group
                    .terminal_ids
                    .iter()
                    .map(|id| self.render_tab(id, id == &drawer.active_terminal_id, cx))
                    .collect();
                div()
                    .pb(px(2.))
                    .when(headers, |d| d.child(header))
                    .child(v_flex().gap(px(2.)).children(rows))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .w(px(SIDEBAR_WIDTH))
            .min_w(px(SIDEBAR_WIDTH))
            .h_full()
            .border_1()
            .border_color(edge)
            .bg(theme.muted.opacity(0.1))
            .child(
                h_flex()
                    .h(px(22.))
                    .flex_none()
                    .justify_end()
                    .border_b_1()
                    .border_color(edge)
                    .child(
                        h_flex()
                            .h_full()
                            .items_stretch()
                            .children(self.action_buttons(drawer, true, cx)),
                    ),
            )
            .child(
                div()
                    .id("terminal-tabs")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_1()
                    .py_1()
                    .children(groups),
            )
            .into_any_element()
    }

    fn render_tab(&self, terminal_id: &str, active: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let label = self.label(terminal_id, cx);
        let close_label = match shortcut("terminal.close", cx).filter(|_| active) {
            Some(shortcut) => t_with("Close {terminal} ({shortcut})", &[("terminal", &label), ("shortcut", &shortcut)]),
            None => t_with("Close {terminal}", &[("terminal", &label)]),
        };
        let group: SharedString = format!("terminal-tab-{terminal_id}").into();
        let close_id = terminal_id.to_owned();
        let open_id = terminal_id.to_owned();
        let hover = theme.accent.opacity(0.6);
        let fg = theme.foreground;
        let muted = theme.muted;
        h_flex()
            .id(group.clone())
            .group(group.clone())
            .h(px(24.))
            .w_full()
            .gap(px(2.))
            .pl(px(6.))
            .pr(px(8.))
            .rounded(px(6.))
            .tw_xs()
            .map(|d| {
                if active {
                    d.bg(theme.accent).text_color(fg)
                } else {
                    d.text_color(theme.muted_foreground)
                        .hover(move |s| s.bg(hover).text_color(fg))
                }
            })
            .child(
                div()
                    .id(SharedString::from(format!(
                        "terminal-tab-close-{terminal_id}"
                    )))
                    .relative()
                    .size(px(16.))
                    .flex_none()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(muted))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .group_hover(group.clone(), |s| s.invisible())
                            .child(lucide(Lucide::SquareTerminal).size(px(12.))),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .invisible()
                            .group_hover(group, |s| s.visible())
                            .child(lucide(Lucide::X).size(px(12.))),
                    )
                    .tooltip(tip(close_label))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_close(&close_id, window, cx)
                    })),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "terminal-tab-open-{terminal_id}"
                    )))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .truncate()
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.activate(&open_id, cx))),
            )
            .into_any_element()
    }

    /// Window-wide pointer listeners while a drag is on, so it follows the pointer anywhere.
    fn drag_listener(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let resizing = matches!(self.drag, Some(Drag::Resize { .. }));
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if resizing {
                    window.set_window_cursor_style(CursorStyle::ResizeRow);
                }
                let moved = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = moved.update(cx, |this, cx| this.drag_move(event, cx));
                    }
                });
                let released = view.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = released.update(cx, |this, cx| this.drag_end(event, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    fn release(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.drag_end(event, cx);
    }

    fn with_active(
        &mut self,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut Self, String, &mut Context<Self>),
    ) {
        if let Some(id) = self.active_id(cx) {
            run(self, id, cx);
        }
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(drawer) = self.drawer(cx) else {
            return div().id("terminal-drawer").into_any_element();
        };
        let setup = self.setup(window, cx);
        if self.stores.terminals.read(cx).focus_requested.as_deref() == Some(self.owner())
            && let Some(pane) = self.panes.get(&drawer.active_terminal_id)
        {
            self.stores
                .terminals
                .update(cx, |store, _| store.focus_requested = None);
            window.focus(&pane.focus, cx);
        }
        let panel = self.host != Host::Drawer;
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let colors = Colors {
            foreground: extra.terminal_foreground,
            background: extra.terminal_background,
            cursor: extra.terminal_cursor,
            selection: extra.terminal_selection,
            ..Colors::new(theme.foreground, theme.background, theme.is_dark())
        };
        let (visible, split) = drawer.visible();
        let panes: Vec<AnyElement> = (0..visible.len())
            .map(|index| self.render_pane(&drawer, index, &setup, colors, cx))
            .collect();
        let sidebar = drawer.terminal_ids.len() > 1;
        // Panes stretch across the split's other axis, like grid tracks.
        let panes = div()
            .flex()
            .when(split == Split::Vertical, |d| d.flex_col())
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .children(panes);
        let resize_handle = div()
            .id("terminal-drawer-resize")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(RESIZE_HANDLE))
            .cursor_row_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let height = this.shown_height.get();
                    this.drag = Some(Drag::Resize {
                        start_y: event.position.y,
                        start_height: height,
                        height,
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release));
        div()
            .id("terminal-drawer")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(!panel, |d| d.border_t_1())
            .border_color(theme.border.opacity(0.8))
            .bg(theme.background)
            .on_action(cx.listener(|this, _: &SplitTerminal, _, cx| {
                this.launch_terminal(Some(Split::Horizontal), cx)
            }))
            .on_action(cx.listener(|this, _: &SplitTerminalVertical, _, cx| {
                this.launch_terminal(Some(Split::Vertical), cx)
            }))
            .on_action(cx.listener(|this, _: &NewTerminal, _, cx| this.launch_terminal(None, cx)))
            .on_action(cx.listener(|this, _: &CloseTerminal, window, cx| {
                this.with_active(cx, |this, id, cx| this.confirm_close(&id, window, cx))
            }))
            .on_action(cx.listener(|this, _: &PreviousTerminal, _, cx| {
                if let Some(id) = this.drawer(cx).and_then(|d| d.cycle(false)) {
                    this.activate(&id, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTerminal, _, cx| {
                if let Some(id) = this.drawer(cx).and_then(|d| d.cycle(true)) {
                    this.activate(&id, cx);
                }
            }))
            .child(
                div().flex_1().min_h_0().w_full().child(
                    h_flex()
                        .size_full()
                        .bg(theme.background)
                        .when(sidebar, |d| d.gap(px(6.)))
                        .child(div().flex_1().min_w_0().h_full().child(panes))
                        .when(sidebar, |d| d.child(self.render_sidebar(&drawer, cx))),
                ),
            )
            .when(!panel, |d| d.child(resize_handle))
            .when(!sidebar && !matches!(self.host, Host::Setup { .. }), |d| {
                d.child(
                    h_flex()
                        .absolute()
                        .top(px(8.))
                        .right(px(8.))
                        .overflow_hidden()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme.border.opacity(0.8))
                        .bg(theme.background)
                        .shadow_xs()
                        .children(self.action_buttons(&drawer, false, cx)),
                )
            })
            .when(self.drag.is_some(), |d| d.child(self.drag_listener(cx)))
            .into_any_element()
    }
}
