//! The right panel: `RightPanelTabs.tsx` (tab strip, "Add panel surface" menu, "Open a surface"
//! picker), `preview/PreviewPanelShell.tsx` and `preview/RightPanelResizeHandle.tsx` (width and
//! resize edge), `RightPanelSheet.tsx` (the narrow-window sheet), and `PanelLayoutControls.tsx`
//! (the window's top-right toggles while the panel owns the title bar). What a tab shows is
//! `surfaces::Surfaces`; the tabs themselves are `model::right_panel::PanelState`.

pub mod browser;
pub mod device;
pub mod device_screen;
pub mod device_tools;
pub mod editor;
pub mod files;
pub mod l10n;
pub mod linked_items;
pub mod preview;
pub mod search;
pub mod side_chat;
pub mod surfaces;
pub mod webview;

use super::chrome::{CONTROLS_RIGHT, top_bar};
use super::widgets::{Typography, kbd, lucide, tip};
use crate::i18n::{t, t_with};
use crate::model::right_panel::{self as model, Launcher, PanelState, Surface};
use crate::i18n::t_jsx;
use crate::state::{Page, Route, Stores};
use crate::theme;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The tab bar's end inset: on Linux and Windows the caption buttons' inset plus the `w-24`
/// spacer for the floating toggles (`wco:pr-(--workspace-native-controls-inset)`); `pr-28`
/// on macOS.
const TABBAR_END: f32 = if cfg!(target_os = "macos") {
    112.
} else {
    CONTROLS_RIGHT + 96. + 4.
};
/// `RightPanelResizeHandle`: `w-1`.
const RESIZE_HANDLE: f32 = 4.;
/// `TAB_SCROLL_EDGE_TOLERANCE`.
const SCROLL_EDGE: f32 = 1.;
/// A click on a trigger right after its menu closed on that same press only closes it.
const REOPEN_GUARD: Duration = Duration::from_millis(300);

/// The panel key of the route: the thread or draft, when it has a project.
pub fn panel_key(stores: &Stores, cx: &App) -> Option<String> {
    let route = stores.nav.read(cx).view().clone();
    let shell = &stores.shell.read(cx).shell;
    let has_project = match &route {
        Route::Thread(id) => shell
            .thread(id)
            .is_some_and(|thread| shell.project(&thread.project_id).is_some()),
        Route::Draft { project_id } => project_id
            .as_deref()
            .and_then(|id| shell.project(id))
            .or_else(|| shell.default_project())
            .is_some(),
        // The list pages' panels hold the pull requests and issues opened from their rows.
        Route::Page(Page::PullRequests | Page::Issues) => true,
        Route::Settings | Route::Page(_) => false,
    };
    has_project.then(|| route.panel_key())
}

/// The list pages' panels last for the session (`isSessionOnlyRightPanelKey`).
fn is_page_panel(key: &str) -> bool {
    key == crate::state::PULL_REQUESTS_PANEL || key == crate::state::ISSUES_PANEL
}

pub fn state(stores: &Stores, key: &str, cx: &App) -> PanelState {
    stores
        .layout
        .read(cx)
        .panel(key)
        .cloned()
        .unwrap_or_default()
}

/// Changes a thread's panel, dropping it once it is back to the defaults, and saves it.
pub fn update(stores: &Stores, key: &str, cx: &mut App, f: impl FnOnce(&mut PanelState)) {
    if write(stores, key, cx, f) {
        save(stores, cx);
    }
}

/// `update` without saving, for every frame of a resize drag.
fn write(stores: &Stores, key: &str, cx: &mut App, f: impl FnOnce(&mut PanelState)) -> bool {
    stores.layout.update(cx, |layout, cx| {
        let mut panel = layout.panels.get(key).cloned().unwrap_or_default();
        f(&mut panel);
        if layout.panels.get(key) == Some(&panel)
            || (panel.is_default() && !layout.panels.contains_key(key))
        {
            return false;
        }
        if panel.is_default() {
            layout.panels.remove(key);
        } else {
            layout.panels.insert(key.to_owned(), panel);
        }
        cx.notify();
        true
    })
}

fn save(stores: &Stores, cx: &mut App) {
    let mut panels = stores.layout.read(cx).panels.clone();
    panels.retain(|key, _| !is_page_panel(key));
    stores.prefs.update(cx, |store, _| {
        store.prefs.right_panels = panels;
        store.prefs.save();
    });
}

/// `toggleRightPanel`: closes the open panel, else shows it as it was left.
pub fn toggle(stores: &Stores, cx: &mut App) {
    let Some(key) = panel_key(stores, cx) else {
        return;
    };
    browser::float_on_close(stores, &key, cx);
    update(stores, &key, cx, |panel| panel.is_open = !panel.is_open);
}

/// `toggleRightPanelMaximized`: a closed panel opens straight into maximized.
pub fn toggle_maximized(stores: &Stores, cx: &mut App) {
    let Some(key) = panel_key(stores, cx) else {
        return;
    };
    update(stores, &key, cx, |panel| {
        if panel.is_open {
            panel.maximized = !panel.maximized;
        } else {
            panel.is_open = true;
            panel.maximized = true;
        }
    });
}

/// `diff.toggle`, and the details card's Changes row.
pub fn toggle_diff(stores: &Stores, cx: &mut App) {
    let Some(key) = panel_key(stores, cx) else {
        return;
    };
    update(stores, &key, cx, |panel| panel.toggle(Launcher::Diff));
}

pub fn open_diff(stores: &Stores, cx: &mut App) {
    let Some(key) = panel_key(stores, cx) else {
        return;
    };
    update(stores, &key, cx, |panel| panel.open(Launcher::Diff));
}

pub fn open_file(stores: &Stores, relative_path: &str, cx: &mut App) {
    let Some(key) = panel_key(stores, cx) else {
        return;
    };
    update(stores, &key, cx, |panel| panel.open_file(relative_path));
}

/// `preview.toggle`: closes the panel while it shows a browser tab, else opens one.
pub fn toggle_preview(stores: &Stores, cx: &mut App) {
    let Some(key) = panel_key(stores, cx) else {
        return;
    };
    let panel = state(stores, &key, cx);
    let is_browser = |surface: &Surface| matches!(surface, Surface::Browser { .. });
    if panel.is_open && panel.active().is_some_and(is_browser) {
        browser::float_on_close(stores, &key, cx);
        update(stores, &key, cx, |panel| panel.is_open = false);
    } else if let Some(browser) = panel.surfaces.iter().find(|s| is_browser(s)).cloned() {
        update(stores, &key, cx, |panel| panel.upsert(browser));
    } else if availability(stores, cx).get(Launcher::Browser) {
        browser::add(stores, None, cx);
    }
}

/// `rightPanel.close`: the active tab, if there is one.
pub fn close_active(stores: &Stores, window: &mut Window, cx: &mut App) -> bool {
    let Some(key) = panel_key(stores, cx) else {
        return false;
    };
    let panel = state(stores, &key, cx);
    match panel.active() {
        Some(surface) if panel.is_open => {
            close_surfaces(stores, &key, vec![surface.clone()], window, cx);
            true
        }
        _ => false,
    }
}

/// Opens what a launcher row names (`onAddBrowser`, `onAddTerminal`, ...).
pub fn launch(stores: &Stores, launcher: Launcher, window: &mut Window, cx: &mut App) {
    let Some(key) = panel_key(stores, cx) else {
        return;
    };
    if !availability(stores, cx).get(launcher) {
        return;
    }
    match launcher {
        Launcher::Browser => return browser::add(stores, None, cx),
        Launcher::Device => return device::add(stores, &key, window, cx),
        _ => {}
    }
    if launcher == Launcher::Terminal {
        if let Route::Thread(thread_id) = stores.nav.read(cx).view().clone() {
            super::terminal::open_panel_terminal(stores, &thread_id, cx);
        }
        return;
    }
    if launcher == Launcher::SideChat {
        side_chat::launch(stores, &key, cx);
        return;
    }
    // `addPullRequestSurface`: the thread's current pull request.
    if launcher == Launcher::PullRequest {
        let target = match stores.nav.read(cx).view() {
            Route::Thread(id) => stores
                .shell
                .read(cx)
                .shell
                .thread(id)
                .and_then(crate::model::change_request::thread_target),
            _ => None,
        };
        if let Some(target) = target {
            update(stores, &key, cx, |panel| {
                panel.open_pull_request(&target.reference, target.url.as_deref())
            });
        }
        return;
    }
    update(stores, &key, cx, |panel| panel.open(launcher));
}

/// The tabs closed this session, for `view.reopenClosed`.
#[derive(Default)]
struct Closed(model::ClosedTabs);

impl Global for Closed {}

/// `remember` for each closing tab; a browser tab keeps the page it showed.
fn remember_closed(key: &str, surfaces: &[Surface], cx: &mut App) {
    let pages: Vec<(Option<String>, Option<String>)> = surfaces
        .iter()
        .map(|surface| match surface {
            Surface::Browser {
                tab_id: Some(tab_id),
            } => cx
                .try_global::<browser::Global_>()
                .map(|store| store.0.read(cx).reopen_target(&(key.to_owned(), tab_id.clone())))
                .unwrap_or_default(),
            _ => (None, None),
        })
        .collect();
    let closed = &mut cx.default_global::<Closed>().0;
    for (surface, (url, profile)) in surfaces.iter().zip(pages) {
        closed.remember(model::ClosedTab {
            key: key.to_owned(),
            surface: surface.clone(),
            url,
            profile,
        });
    }
}

/// The route that shows a panel key's panel.
fn route_for_key(key: &str) -> Option<Route> {
    if key == crate::state::PULL_REQUESTS_PANEL {
        return Some(Route::Page(Page::PullRequests));
    }
    if key == crate::state::ISSUES_PANEL {
        return Some(Route::Page(Page::Issues));
    }
    if let Some(project) = key.strip_prefix("draft:") {
        return Some(Route::Draft {
            project_id: (!project.is_empty()).then(|| project.to_owned()),
        });
    }
    (!key.is_empty()).then(|| Route::Thread(key.to_owned()))
}

/// `view.reopenClosed`: the newest closed tab whose thread is still there comes back, and the
/// app goes to that thread. False when there is nothing to reopen.
pub fn reopen_closed(stores: &Stores, cx: &mut App) -> bool {
    let Some(mut closed) = cx.try_global::<Closed>().map(|c| c.0.clone()) else {
        return false;
    };
    let next = {
        let shell = &stores.shell.read(cx).shell;
        let layout = stores.layout.read(cx);
        closed.take_next(
            |key| match route_for_key(key) {
                Some(Route::Thread(id)) => shell.thread(&id).is_some(),
                Some(Route::Draft { project_id }) => project_id
                    .as_deref()
                    .map_or(shell.default_project().is_some(), |id| shell.project(id).is_some()),
                Some(_) => true,
                None => false,
            },
            |key| layout.panel(key).cloned(),
        )
    };
    cx.set_global(Closed(closed));
    let Some(tab) = next else { return false };
    if let Some(route) = route_for_key(&tab.key)
        && stores.nav.read(cx).view().panel_key() != tab.key
    {
        stores.navigate(route, cx);
    }
    let key = tab.key.clone();
    match tab.surface {
        Surface::Browser { .. } => match route_for_key(&key) {
            Some(Route::Thread(thread_id)) => {
                let store = browser::store(cx);
                store.update(cx, |store, cx| {
                    store.open_tab(&thread_id, tab.url, tab.profile, cx)
                });
            }
            _ => update(stores, &key, cx, |panel| {
                panel.upsert(Surface::Browser { tab_id: None })
            }),
        },
        Surface::File {
            relative_path,
            reveal_line,
            ..
        } => update(stores, &key, cx, |panel| {
            panel.open_file_at(&relative_path, reveal_line)
        }),
        Surface::Device {
            target: Some(target),
        } => update(stores, &key, cx, |panel| panel.open_device(target)),
        Surface::Thread { thread_id } => {
            update(stores, &key, cx, |panel| panel.open_thread(&thread_id))
        }
        surface => update(stores, &key, cx, |panel| panel.upsert(surface)),
    }
    true
}

/// `useRightPanelSurfaceClose`: terminal tabs ask first (unless Settings turned that off) and
/// end their sessions; the rest close at once.
pub fn close_surfaces(
    stores: &Stores,
    key: &str,
    surfaces: Vec<Surface>,
    window: &mut Window,
    cx: &mut App,
) {
    let terminal_ids: Vec<String> = surfaces
        .iter()
        .flat_map(|surface| match surface {
            Surface::Terminal { terminal_ids, .. } => terminal_ids.clone(),
            _ => Vec::new(),
        })
        .collect();
    let tabs: Vec<String> = surfaces
        .iter()
        .filter_map(|surface| match surface {
            Surface::Browser { tab_id } => tab_id.clone(),
            _ => None,
        })
        .collect();
    let finish = {
        let stores = stores.clone();
        let key = key.to_owned();
        let ids: Vec<String> = surfaces.iter().map(Surface::id).collect();
        let terminal_ids = terminal_ids.clone();
        let closing = surfaces.clone();
        move |cx: &mut App| {
            remember_closed(&key, &closing, cx);
            update(&stores, &key, cx, |panel| panel.close(&ids));
            browser::close(&key, &tabs, cx);
            for terminal_id in &terminal_ids {
                super::terminal::close_session(&stores, &key, terminal_id, cx);
            }
            side_chat::release_closed(&stores, &closing, cx);
        }
    };
    let confirm =
        super::settings::client_value(&stores.prefs.read(cx).prefs, "confirmTerminalClose")
            .as_bool()
            .unwrap_or(true);
    if terminal_ids.is_empty() || !confirm {
        finish(cx);
        return;
    }
    let labels: Vec<String> = terminal_ids
        .iter()
        .map(|id| super::terminal::label_for(stores, key, id, cx))
        .collect();
    let (title, description) = if let [label] = labels.as_slice() {
        (
            t_with("Close terminal \"{label}\"?", &[("label", label)]),
            t("This stops the running process and clears its history."),
        )
    } else {
        let quoted = labels
            .iter()
            .map(|label| format!("\"{label}\""))
            .collect::<Vec<_>>()
            .join(", ");
        (
            t_with(
                "Close {count, plural, one {{count} terminal} other {{count} terminals}}?",
                &[("count", &crate::i18n::number(labels.len()))],
            ),
            t_with(
                "This stops their running processes and clears their histories: {labels}.",
                &[("labels", &quoted)],
            ),
        )
    };
    let finish = Rc::new(finish);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let finish = finish.clone();
        alert
            .title(title.clone())
            .description(description.clone())
            .show_cancel(true)
            .cancel_text(t_jsx("Cancel"))
            .ok_text(t_jsx("Confirm"))
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, _, cx| {
                finish(cx);
                true
            })
    });
}

/// Which launcher rows can open (`browserAvailable`, `terminalAvailable`, ...).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Availability([bool; 8]);

impl Availability {
    pub fn get(self, launcher: Launcher) -> bool {
        let index = Launcher::ALL
            .iter()
            .position(|l| *l == launcher)
            .unwrap_or(0);
        self.0[index]
    }
}

pub fn availability(stores: &Stores, cx: &App) -> Availability {
    let route = stores.nav.read(cx).view().clone();
    let shell = &stores.shell.read(cx).shell;
    let thread = match &route {
        Route::Thread(id) => shell.thread(id),
        _ => None,
    };
    let project = match &route {
        Route::Thread(_) => thread.and_then(|t| shell.project(&t.project_id)),
        Route::Draft { project_id } => project_id
            .as_deref()
            .and_then(|id| shell.project(id))
            .or_else(|| shell.default_project()),
        Route::Settings | Route::Page(_) => None,
    };
    let is_repo = stores
        .streams
        .read(cx)
        .items
        .get("vcs-status")
        .and_then(|item| item.pointer("/local/isRepo"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let nonempty =
        |value: Option<&Vec<serde_json::Value>>| value.is_some_and(|list| !list.is_empty());
    let has_project = project.is_some();
    if matches!(route, Route::Page(_)) {
        return Availability([false; 8]);
    }
    Availability([
        has_project,
        has_project && thread.is_some(),
        has_project,
        has_project && is_repo,
        thread.is_some_and(|t| crate::model::change_request::thread_target(t).is_some()),
        thread.is_some_and(|t| nonempty(t.pull_requests.as_ref()) || nonempty(t.issues.as_ref())),
        true,
        side_chat::available(stores, thread.map(|t| t.id.as_str()), cx),
    ])
}

/// How the panel sits in the window this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placement {
    /// Beside the chat column, this wide.
    Inline(f32),
    /// Over the whole row, the chat column collapsed to nothing.
    Maximized,
    /// Over the chat from the right edge, below the title bar (`RightPanelSheet`).
    Sheet(f32),
}

/// Where the open panel goes, or `None` while it is closed.
pub fn placement(stores: &Stores, window: &Window, cx: &App) -> Option<Placement> {
    let key = panel_key(stores, cx)?;
    let layout = stores.layout.read(cx);
    let panel = layout.panel(&key).filter(|panel| panel.is_open)?;
    let viewport = f32::from(window.viewport_size().width);
    if viewport <= model::SHEET_BREAKPOINT {
        return Some(Placement::Sheet(model::sheet_width(viewport)));
    }
    if panel.maximized {
        return Some(Placement::Maximized);
    }
    let row = viewport
        - if layout.sidebar_open {
            f32::from(layout.sidebar_width)
        } else {
            0.
        };
    // The list pages' panel opens at half the window (`defaultWidth={innerWidth / 2}`).
    let width = panel
        .width
        .or_else(|| is_page_panel(&key).then(|| (viewport / 2.).floor()));
    Some(Placement::Inline(model::clamp_width(width, viewport, row)))
}

/// The width the panel takes from the chat canvas this frame.
pub fn inline_width(stores: &Stores, window: &Window, cx: &App) -> f32 {
    match placement(stores, window, cx) {
        Some(Placement::Inline(width)) => width,
        Some(Placement::Maximized) => f32::from(window.viewport_size().width),
        _ => 0.,
    }
}

/// `ui/toggle.tsx` ghost at `sm`: a 28px square, its icon at 80% of the text color.
pub fn panel_toggle(id: &'static str, icon: Lucide, pressed: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let color = if pressed {
        theme.accent_foreground
    } else {
        theme.foreground
    };
    let accent = theme.accent;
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
        .when(pressed, |b| b.bg(accent))
        .hover(move |b| b.bg(accent))
        .child(lucide(icon).size(px(16.)).text_color(color.opacity(0.8)))
}

/// The terminal drawer and right panel toggles (`PanelLayoutControls`).
pub fn terminal_and_panel_toggles(stores: &Stores, cx: &App) -> [AnyElement; 2] {
    let key = stores.nav.read(cx).view().panel_key();
    let layout = stores.layout.read(cx);
    let terminal_stores = stores.clone();
    let terminal = panel_toggle(
        "toggle-terminal",
        Lucide::PanelBottom,
        layout.terminal_open(&key),
        cx,
    )
    .tooltip(tip(super::keys::titled(&t("Toggle terminal drawer"), "terminal.toggle", cx)))
    .on_click(move |_, _, cx| super::terminal::toggle(&terminal_stores, cx));
    let right_stores = stores.clone();
    let right = panel_toggle(
        "toggle-right",
        Lucide::PanelRight,
        layout.right_open(&key),
        cx,
    )
    .tooltip(tip(super::keys::titled(&t("Toggle right panel"), "rightPanel.toggle", cx)))
    .on_click(move |_, _, cx| toggle(&right_stores, cx));
    [terminal.into_any_element(), right.into_any_element()]
}

/// `RightPanelMaximizeControl`.
fn maximize_toggle(stores: &Stores, cx: &App) -> AnyElement {
    let maximized = panel_key(stores, cx)
        .and_then(|key| stores.layout.read(cx).panel(&key).map(|p| p.maximized))
        .unwrap_or(false);
    let (icon, label) = if maximized {
        (Lucide::Minimize2, "Restore panel size")
    } else {
        (Lucide::Maximize2, "Maximize panel")
    };
    let label = super::keys::titled(&t(label), "rightPanel.toggleMaximized", cx);
    let stores = stores.clone();
    panel_toggle("toggle-maximize", icon, maximized, cx)
        .tooltip(tip(label))
        .on_click(move |_, _, cx| toggle_maximized(&stores, cx))
        .into_any_element()
}

/// `WorkspaceTitlebarControls` while the inline panel owns the title bar: maximize, terminal and
/// panel toggles where the chat header's sat, `--workspace-controls-right` plus `mr-px` from the
/// window's edge. The thread details toggle stays in the chat header.
pub fn titlebar_controls(stores: &Stores, cx: &App) -> AnyElement {
    let [terminal, right] = terminal_and_panel_toggles(stores, cx);
    // `PanelLayoutControls showTerminalControl={false}` on the list pages.
    let terminal = (!stores.nav.read(cx).view().is_utility_page()).then_some(terminal);
    h_flex()
        .id("workspace-titlebar-controls")
        .absolute()
        .top_0()
        .right(px(CONTROLS_RIGHT + 1.))
        .h(px(top_bar()))
        .gap_1()
        .child(maximize_toggle(stores, cx))
        .children(terminal)
        .child(right)
        .into_any_element()
}

/// Keeps a press on a control from reaching the title bar row, which would drag the window;
/// the wheel still scrolls the tab strip under it.
fn no_drag<E: InteractiveElement>(element: E) -> E {
    element.block_mouse_except_scroll()
}

/// `Button` `size="icon-xs"`: 24px with a 14px icon. `muted` is `ghost-muted` (the icon follows
/// the muted text and both brighten on hover); otherwise `ghost` (foreground text, muted icon).
fn icon_xs(
    id: impl Into<ElementId>,
    icon: Lucide,
    muted: bool,
    pressed: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let extra = theme::extra(cx);
    let (accent, fg) = (theme.accent, theme.foreground);
    let color = if muted && !pressed {
        theme.muted_foreground
    } else if muted {
        fg
    } else {
        extra.icon_muted
    };
    div()
        .id(id.into())
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .text_color(color)
        .when(pressed, |d| d.bg(accent))
        .hover(move |d| {
            let d = d.bg(accent);
            if muted { d.text_color(fg) } else { d }
        })
        .child(lucide(icon).size(px(14.)))
}

/// A dropdown below its trigger, dismissed by a press outside it.
pub fn dropdown(
    id: impl Into<ElementId>,
    top: f32,
    align_right: bool,
    menu: impl IntoElement,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .absolute()
        .top(px(top))
        .map(|d| if align_right { d.right_0() } else { d.left_0() })
        .child(
            deferred(
                anchored()
                    .anchor(if align_right {
                        Anchor::TopRight
                    } else {
                        Anchor::TopLeft
                    })
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .id(id.into())
                            .occlude()
                            .on_mouse_down_out(move |_, window, cx| on_dismiss(window, cx))
                            .child(menu),
                    ),
            )
            .with_priority(2),
        )
        .into_any_element()
}

/// A menu's open flag that a press outside closes without the same press reopening it.
#[derive(Default)]
pub struct MenuState {
    pub open: bool,
    closed_at: Option<Instant>,
}

impl MenuState {
    /// The trigger's click: opens, unless this press just closed it.
    pub fn toggle(&mut self) {
        let just_closed = self.closed_at.is_some_and(|at| at.elapsed() < REOPEN_GUARD);
        self.open = !self.open && !just_closed;
        self.closed_at = None;
    }

    pub fn dismiss(&mut self) {
        if self.open {
            self.open = false;
            self.closed_at = Some(Instant::now());
        }
    }
}

/// The tab strip's overflow as the last layout left it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Overflow {
    any: bool,
    left: bool,
    right: bool,
}

impl Overflow {
    fn of(handle: &ScrollHandle) -> Self {
        let max = f32::from(handle.max_offset().x);
        let offset = -f32::from(handle.offset().x);
        let any = max > SCROLL_EDGE;
        Self {
            any,
            left: any && offset > SCROLL_EDGE,
            right: any && offset < max - SCROLL_EDGE,
        }
    }
}

struct Resize {
    start_x: Pixels,
    start_width: f32,
    key: String,
}

/// `PointerSensor` `activationConstraint: { distance: 6 }`.
const TAB_DRAG_DISTANCE: f32 = 6.;

/// A tab pressed for `SortableTabList`: it follows the pointer along the strip once it moved
/// past the activation distance.
struct TabDrag {
    key: String,
    id: String,
    start: Point<Pixels>,
    dx: f32,
    active: bool,
}

/// Where the dragged tab sits and which tab it is over (`closestCenter`), from the tabs'
/// positions in the last frame.
struct DragLayout {
    active: usize,
    over: usize,
    stride: f32,
    dx: f32,
}

impl DragLayout {
    /// `horizontalListSortingStrategy`: the tabs between the dragged one and its target make
    /// room for it.
    fn shift(&self, index: usize) -> f32 {
        if index == self.active {
            self.dx
        } else if self.active < self.over && index > self.active && index <= self.over {
            -self.stride
        } else if self.over < self.active && index >= self.over && index < self.active {
            self.stride
        } else {
            0.
        }
    }
}

pub struct RightPanelView {
    stores: Stores,
    surfaces: surfaces::Surfaces,
    tabs: ScrollHandle,
    overflow: Rc<Cell<Overflow>>,
    menu: MenuState,
    menu_focus: FocusHandle,
    menu_highlight: Option<usize>,
    /// The add menu's "Browser" submenu of profiles, and the picker's profile menu.
    profile_submenu: bool,
    /// The pointer is over that submenu.
    in_profiles: Rc<Cell<bool>>,
    picker_profiles: MenuState,
    picker_focus: FocusHandle,
    picker_highlight: Option<usize>,
    resize: Option<Resize>,
    tab_drag: Option<TabDrag>,
    /// Each tab's bounds as the last frame laid them out, by surface id.
    tab_bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// A drag ended on the tab it started on; its click must not activate it.
    suppress_click: bool,
    /// The active tab last rendered, to scroll a newly active tab into view.
    shown: Option<(String, Option<String>)>,
    /// The panel key that was open, so a panel opening on the picker can take the keyboard.
    open_key: Option<String>,
    focus_picker: bool,
    /// The panel itself, which keeps the keyboard in the window once a launcher row it had
    /// focused goes away; a surface that focuses its own content takes it after.
    pub focus: FocusHandle,
    focus_panel: bool,
    /// The panel key and active tab the store last held: closing the active tab passes the
    /// keyboard to the panel instead of the element that went with it.
    active_seen: Option<(String, Option<String>)>,
    _subscriptions: Vec<Subscription>,
}

impl RightPanelView {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let subscriptions = vec![
            cx.observe(&stores.layout, |this, _, cx| this.layout_changed(cx)),
            cx.observe(&stores.nav, |this, _, cx| this.layout_changed(cx)),
            cx.observe(&stores.shell, |_, _, cx| cx.notify()),
            cx.observe(&stores.streams, |_, _, cx| cx.notify()),
            cx.observe(&stores.terminals, |this, store, cx| {
                // Terminal tabs show the running process's name.
                let revision = store.read(cx).metadata.revision;
                if this.surfaces.terminal_revision.replace(revision) != Some(revision) {
                    cx.notify();
                }
            }),
        ];
        Self {
            stores,
            surfaces: surfaces::Surfaces::default(),
            tabs: ScrollHandle::new(),
            overflow: Rc::default(),
            menu: MenuState::default(),
            menu_focus: cx.focus_handle(),
            menu_highlight: None,
            profile_submenu: false,
            in_profiles: Rc::default(),
            picker_profiles: MenuState::default(),
            picker_focus: cx.focus_handle(),
            picker_highlight: None,
            resize: None,
            tab_drag: None,
            tab_bounds: Rc::default(),
            suppress_click: false,
            shown: None,
            open_key: None,
            focus_picker: false,
            focus: cx.focus_handle(),
            focus_panel: false,
            active_seen: None,
            _subscriptions: subscriptions,
        }
    }

    fn layout_changed(&mut self, cx: &mut Context<Self>) {
        let panels = self.stores.layout.read(cx).panels.clone();
        self.surfaces.retain(&panels, cx);
        // `data-workspace-focus-default`: a panel that opens on the picker takes the keyboard.
        let key = self.key(cx);
        let open = key
            .as_ref()
            .and_then(|key| panels.get(key))
            .filter(|panel| panel.is_open);
        let open_key = open.and(key.clone());
        if open_key.is_some() && open_key != self.open_key {
            self.focus_picker = open.is_some_and(|panel| panel.active_surface_id.is_none());
        }
        let active = key.as_ref().map(|key| {
            let active = panels.get(key).and_then(|p| p.active_surface_id.clone());
            (key.clone(), active)
        });
        if let (Some((was_key, Some(was_active))), Some((key, _))) = (&self.active_seen, &active)
            && was_key == key
            && !panels
                .get(key)
                .is_some_and(|p| p.surfaces.iter().any(|s| s.id() == *was_active))
        {
            self.focus_panel = true;
        }
        self.active_seen = active;
        if open_key.is_none() {
            browser::hide_all(cx);
        }
        self.open_key = open_key;
        cx.notify();
    }

    fn key(&self, cx: &App) -> Option<String> {
        panel_key(&self.stores, cx)
    }

    /// `rightPanel.new`: the add menu, while the panel is open.
    pub fn open_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.key(cx) else { return };
        if !self.stores.layout.read(cx).right_open(&key) {
            return;
        }
        self.menu.open = true;
        self.menu_highlight = None;
        window.focus(&self.menu_focus, cx);
        cx.notify();
    }

    fn launch(&mut self, launcher: Launcher, window: &mut Window, cx: &mut Context<Self>) {
        self.menu.dismiss();
        self.profile_submenu = false;
        self.in_profiles.set(false);
        self.picker_profiles.dismiss();
        self.picker_highlight = None;
        self.focus_panel = true;
        launch(&self.stores, launcher, window, cx);
        cx.notify();
    }

    /// `onAddBrowserInProfile`.
    fn launch_browser(&mut self, profile: String, cx: &mut Context<Self>) {
        self.menu.dismiss();
        self.profile_submenu = false;
        self.in_profiles.set(false);
        self.picker_profiles.dismiss();
        self.focus_panel = true;
        browser::add(&self.stores, Some(profile), cx);
        cx.notify();
    }

    /// The profiles a new browser tab can open in (`MenuSubPopup` of profile names).
    fn render_profiles(&self, id: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let store = browser::store(cx);
        let (profiles, _) = store.read(cx).profiles(cx);
        let rows: Vec<AnyElement> = profiles
            .into_iter()
            .map(|profile| {
                let id = profile.id.clone();
                super::popup::item(SharedString::from(format!("profile-{}", profile.id)), cx)
                    .debug_selector(|| format!("profile-{}", profile.name))
                    .child(div().min_w_0().truncate().child(profile.name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.launch_browser(id.clone(), cx)
                    }))
                    .into_any_element()
            })
            .collect();
        super::popup::menu(cx)
            .id(id)
            .max_w(px(224.))
            .children(rows)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tab(
        &self,
        key: &str,
        surface: &Surface,
        index: usize,
        active: bool,
        count: usize,
        shift: f32,
        pending: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let id = surface.id();
        let title = self.title(key, surface, cx);
        let dragging = self
            .tab_drag
            .as_ref()
            .is_some_and(|drag| drag.active && drag.id == id);
        let group: SharedString = format!("panel-tab-{id}").into();
        let (fg, muted, accent) = (theme.foreground, theme.muted_foreground, theme.accent);
        let icon_slot = |hidden_on_hover: bool, child: AnyElement| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .map(|d| {
                    if hidden_on_hover {
                        d.group_hover(group.clone(), |s| s.invisible())
                    } else {
                        d.invisible().group_hover(group.clone(), |s| s.visible())
                    }
                })
                .child(child)
        };
        let close_stores = self.stores.clone();
        let close_key = key.to_owned();
        let close_surface = surface.clone();
        let close_label = format!("Close {title}");
        let close = div()
            .id(SharedString::from(format!("panel-tab-close-{id}")))
            .debug_selector(|| close_label)
            .relative()
            .size(px(16.))
            .flex_none()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(move |s| s.bg(theme.muted))
            .child(icon_slot(true, surface_icon(&self.stores, key, surface, cx)))
            // The file's unsaved edits (`pending`): a dot on the icon's corner.
            .when(pending, |d| {
                d.child(
                    div()
                        .absolute()
                        .right(px(-2.))
                        .bottom(px(-2.))
                        .size(px(6.))
                        .rounded_full()
                        .bg(fg)
                        .group_hover(group.clone(), |s| s.invisible()),
                )
            })
            .child(icon_slot(
                false,
                lucide(Lucide::X).size(px(12.)).into_any_element(),
            ))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                close_surfaces(
                    &close_stores,
                    &close_key,
                    vec![close_surface.clone()],
                    window,
                    cx,
                )
            });
        let activate_key = key.to_owned();
        let activate_id = id.clone();
        let drag_key = key.to_owned();
        let drag_id = id.clone();
        let measured = self.tab_bounds.clone();
        let measured_id = id.clone();
        let aux_stores = self.stores.clone();
        let aux_key = key.to_owned();
        let aux_surface = surface.clone();
        let menu_view = cx.entity().downgrade();
        let menu_key = key.to_owned();
        let menu_surface = surface.clone();
        let tab = h_flex()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .when(shift != 0., |d| d.left(px(shift)))
            .h(px(24.))
            .max_w(px(144.))
            .flex_none()
            .gap(px(2.))
            .pl(px(6.))
            .pr_2()
            .rounded(px(6.))
            .cursor_pointer()
            .tw_xs()
            .map(|d| {
                if active || dragging {
                    d.bg(accent).text_color(fg)
                } else {
                    let hover = accent.opacity(0.6);
                    d.text_color(muted)
                        .hover(move |s| s.bg(hover).text_color(fg))
                }
            })
            .child(close)
            .child(
                div()
                    .id(SharedString::from(format!("panel-tab-title-{id}")))
                    .debug_selector(|| format!("tab-title-{id}"))
                    .min_w_0()
                    .truncate()
                    .tooltip(tip(title.clone()))
                    .child(title.clone()),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        measured.borrow_mut().insert(measured_id.clone(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .block_mouse_except_scroll()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.tab_drag = Some(TabDrag {
                        key: drag_key.clone(),
                        id: drag_id.clone(),
                        start: event.position,
                        dx: 0.,
                        active: false,
                    });
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if std::mem::take(&mut this.suppress_click) {
                    return;
                }
                update(&this.stores, &activate_key, cx, |panel| {
                    panel.activate(&activate_id)
                })
            }))
            .on_mouse_down(MouseButton::Middle, move |_, window, cx| {
                cx.stop_propagation();
                close_surfaces(&aux_stores, &aux_key, vec![aux_surface.clone()], window, cx)
            })
            .context_menu(move |menu, _, _| {
                let item = |label: String, disabled: bool, action: TabAction| {
                    let view = menu_view.clone();
                    let key = menu_key.clone();
                    let surface = menu_surface.clone();
                    PopupMenuItem::new(label)
                        .disabled(disabled)
                        .on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.tab_action(&key, &surface, action, window, cx)
                            });
                        })
                };
                let file = matches!(menu_surface, Surface::File { .. });
                menu.min_w(px(180.))
                    .when(file, |menu| {
                        menu.item(item(t("Copy path"), false, TabAction::CopyPath))
                    })
                    .item(item(t("Close"), false, TabAction::Close))
                    .item(item(t("Close others"), count <= 1, TabAction::CloseOthers))
                    .item(item(
                        t("Close to the right"),
                        index + 1 >= count,
                        TabAction::CloseToRight,
                    ))
                    .item(item(t("Close all"), count == 0, TabAction::CloseAll))
            });
        tab.into_any_element()
    }

    fn tab_action(
        &mut self,
        key: &str,
        surface: &Surface,
        action: TabAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = state(&self.stores, key, cx);
        let id = surface.id();
        let index = panel.surfaces.iter().position(|s| s.id() == id);
        let closing: Vec<Surface> = match action {
            TabAction::CopyPath => {
                if let Surface::File { relative_path, .. } = surface {
                    cx.write_to_clipboard(ClipboardItem::new_string(relative_path.clone()));
                }
                return;
            }
            TabAction::Close => vec![surface.clone()],
            TabAction::CloseOthers => panel
                .surfaces
                .iter()
                .filter(|s| s.id() != id)
                .cloned()
                .collect(),
            TabAction::CloseToRight => index
                .map(|index| panel.surfaces[index + 1..].to_vec())
                .unwrap_or_default(),
            TabAction::CloseAll => panel.surfaces.clone(),
        };
        if !closing.is_empty() {
            close_surfaces(&self.stores, key, closing, window, cx);
        }
    }

    fn title(&self, key: &str, surface: &Surface, cx: &App) -> String {
        if let Surface::Thread { thread_id } = surface {
            return side_chat::title(&self.stores, thread_id, cx);
        }
        if let Surface::Browser {
            tab_id: Some(tab_id),
        } = surface
            && let Some(store) = cx.try_global::<browser::Global_>()
        {
            return store.0.read(cx).tab_title(&(key.to_owned(), tab_id.clone()));
        }
        surface.title(|terminal_id| super::terminal::label_for(&self.stores, key, terminal_id, cx))
    }

    /// The "+" trigger and its menu (`addSurfaceActions` in a `MenuPopup`).
    fn render_add(&self, available: Availability, cx: &mut Context<Self>) -> AnyElement {
        let open = self.menu.open;
        let trigger = icon_xs("add-panel-surface", Lucide::Plus, true, open, cx)
            .debug_selector(|| "Add panel surface".into())
            .when(!open, |d| d.tooltip(tip(t("Add panel surface"))))
            .on_click(cx.listener(|this, _, window, cx| {
                this.menu.toggle();
                this.menu_highlight = None;
                if this.menu.open {
                    window.focus(&this.menu_focus, cx);
                }
                cx.notify();
            }));
        let menu = open.then(|| {
            let theme = cx.theme().clone();
            let extra = theme::extra(cx);
            let rows: Vec<AnyElement> = Launcher::ALL
                .into_iter()
                .enumerate()
                .map(|(index, launcher)| {
                    let enabled = available.get(launcher);
                    let highlighted = self.menu_highlight == Some(index);
                    let accent = theme.accent;
                    super::popup::item(SharedString::from(format!("add-{}", launcher.key())), cx)
                        .debug_selector(|| format!("add-{}", launcher.label()))
                        .when(highlighted, |d| d.bg(accent))
                        .when(!enabled, |d| d.opacity(0.64).cursor_default())
                        .child(
                            launcher_icon(launcher)
                                .size(px(16.))
                                .mx(px(-2.))
                                .text_color(theme.muted_foreground.opacity(0.8)),
                        )
                        .child(t(launcher.label()))
                        .child(
                            div()
                                .ml_auto()
                                .tw_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(extra.secondary_label)
                                .child(launcher.key()),
                        )
                        // `MenuSubTrigger`: hovering the browser row opens its profiles; a
                        // click on the row opens the default one.
                        .when(launcher == Launcher::Browser && enabled, |d| {
                            d.child(
                                lucide(Lucide::ChevronRight)
                                    .size(px(16.))
                                    .text_color(theme.muted_foreground.opacity(0.8)),
                            )
                            .when(self.profile_submenu, |d| d.bg(accent))
                        })
                        .when(enabled, |d| {
                            d.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                let submenu = launcher == Launcher::Browser;
                                if *hovered && this.profile_submenu != submenu {
                                    this.profile_submenu = submenu;
                                    this.in_profiles.set(false);
                                    cx.notify();
                                }
                            }))
                        })
                        .map(|d| {
                            if enabled {
                                d.on_click(cx.listener(move |this, _, window, cx| {
                                    this.launch(launcher, window, cx)
                                }))
                            } else {
                                d.tooltip(tip(t(launcher.disabled_reason())))
                            }
                        })
                        .into_any_element()
                })
                .collect();
            let view = cx.entity().downgrade();
            dropdown(
                "add-panel-surface-menu",
                30.,
                false,
                super::popup::menu(cx)
                    .id("add-panel-surface-list")
                    .relative()
                    .track_focus(&self.menu_focus)
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        this.menu_key(event, available, window, cx)
                    }))
                    .children(rows)
                    .when(self.profile_submenu, |d| {
                        let pointer = self.in_profiles.clone();
                        d.child(
                            div()
                                .absolute()
                                .top(px(0.))
                                .left(relative(1.))
                                .ml_1()
                                .child(
                                    self.render_profiles("add-browser-profiles", cx)
                                        .occlude()
                                        .on_hover(move |hovered, _, _| pointer.set(*hovered)),
                                ),
                        )
                    }),
                {
                    // The submenu sits outside the menu's box; a press on it is not outside.
                    let inside = self.in_profiles.clone();
                    move |_, cx| {
                        if inside.get() {
                            return;
                        }
                        let _ = view.update(cx, |this, cx| {
                            this.menu.dismiss();
                            cx.notify();
                        });
                    }
                },
            )
        });
        div()
            .relative()
            .flex_none()
            .child(no_drag(trigger))
            .children(menu)
            .into_any_element()
    }

    /// `handleAddSurfaceMenuKeyDown`, plus the menu's arrow keys, Enter and Escape.
    fn menu_key(
        &mut self,
        event: &KeyDownEvent,
        available: Availability,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let enabled: Vec<usize> = (0..Launcher::ALL.len())
            .filter(|i| available.get(Launcher::ALL[*i]))
            .collect();
        match navigate(&event.keystroke, &enabled, self.menu_highlight) {
            Nav::Move(index) => self.menu_highlight = Some(index),
            Nav::Pick(index) => self.launch(Launcher::ALL[index], window, cx),
            Nav::Escape => {
                self.menu.dismiss();
                self.profile_submenu = false;
            }
            Nav::None => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn picker_key(
        &mut self,
        event: &KeyDownEvent,
        available: Availability,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let enabled: Vec<usize> = (0..Launcher::ALL.len())
            .filter(|i| available.get(Launcher::ALL[*i]))
            .collect();
        match navigate(&event.keystroke, &enabled, self.picker_highlight) {
            Nav::Move(index) => self.picker_highlight = Some(index),
            Nav::Pick(index) => self.launch(Launcher::ALL[index], window, cx),
            Nav::Escape | Nav::None => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// `RightPanelEmptyState`: "Open a surface", centered above the title bar's height.
    fn render_picker(&self, available: Availability, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let fill = theme.accent.opacity(0.6);
        let rows: Vec<AnyElement> = Launcher::ALL
            .into_iter()
            .enumerate()
            .map(|(index, launcher)| {
                let enabled = available.get(launcher);
                let row = h_flex()
                    .id(SharedString::from(format!("open-{}", launcher.key())))
                    .debug_selector(|| format!("open-{}", launcher.label()))
                    .h(px(32.))
                    .w_full()
                    .px(px(10.))
                    .gap(px(10.))
                    .rounded(px(8.))
                    .tw_sm()
                    .child(launcher_icon(launcher).size(px(16.)).flex_none())
                    .child(div().flex_1().min_w_0().truncate().child(t(launcher.label())))
                    .child(kbd(launcher.key(), cx));
                if !enabled {
                    return row
                        .opacity(0.5)
                        .tooltip(tip(t(launcher.unavailable_hint())))
                        .into_any_element();
                }
                row.cursor_pointer()
                    .when(self.picker_highlight == Some(index), |d| d.bg(fill))
                    .hover(move |d| d.bg(fill))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.picker_highlight = Some(index);
                        } else if this.picker_highlight == Some(index) {
                            this.picker_highlight = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.launch(launcher, window, cx)))
                    .when(launcher == Launcher::Browser, |row| {
                        row.relative().child(self.render_picker_profiles(cx))
                    })
                    .into_any_element()
            })
            .collect();
        v_flex()
            .id("open-a-surface")
            .track_focus(&self.picker_focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                this.picker_key(event, available, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| window.focus(&this.picker_focus, cx)),
            )
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .items_center()
            .justify_center()
            .px_6()
            .pb(px(top_bar()))
            .child(
                div()
                    .w_full()
                    .max_w(px(320.))
                    .py_6()
                    .child(
                        div()
                            .id("open-a-surface-title")
                            .debug_selector(|| "Open a surface".into())
                            .mb_3()
                            .text_center()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(t("Open a surface")),
                    )
                    .child(v_flex().gap(px(2.)).children(rows)),
            )
            .into_any_element()
    }

    /// The picker's "Open browser in a profile" chevron and its menu of profiles.
    fn render_picker_profiles(&self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.picker_profiles.open;
        let trigger = icon_xs("open-browser-profile", Lucide::ChevronDown, true, open, cx)
            .debug_selector(|| "Open browser in a profile".into())
            .when(!open, |d| d.tooltip(tip(t("Open browser in a profile"))))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.picker_profiles.toggle();
                cx.notify();
            }));
        let view = cx.entity().downgrade();
        let menu = open.then(|| {
            dropdown(
                "open-browser-profiles",
                30.,
                true,
                self.render_profiles("open-browser-profile-list", cx),
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.picker_profiles.dismiss();
                        cx.notify();
                    });
                },
            )
        });
        div()
            .absolute()
            .top(px(4.))
            .right(px(32.))
            .child(trigger)
            .children(menu)
            .into_any_element()
    }

    /// The scroll arrows (`Scroll panel tabs`), shown while the tabs overflow.
    fn render_arrows(&self, overflow: Overflow, cx: &mut Context<Self>) -> AnyElement {
        let arrow = |id: &'static str,
                     icon: Lucide,
                     label: &'static str,
                     enabled: bool,
                     direction: f32,
                     cx: &mut Context<Self>| {
            let button = no_drag(
                icon_xs(id, icon, false, false, cx)
                    .debug_selector(|| label.into())
                    .tooltip(tip(t(label))),
            );
            if !enabled {
                return button.opacity(0.64).cursor_default().into_any_element();
            }
            button
                .on_click(cx.listener(move |this, _, _, cx| this.scroll_tabs(direction, cx)))
                .into_any_element()
        };
        h_flex()
            .flex_none()
            .gap(px(2.))
            .child(arrow(
                "scroll-tabs-left",
                Lucide::ChevronLeft,
                "Scroll tabs left",
                overflow.left,
                -1.,
                cx,
            ))
            .child(arrow(
                "scroll-tabs-right",
                Lucide::ChevronRight,
                "Scroll tabs right",
                overflow.right,
                1.,
                cx,
            ))
            .into_any_element()
    }

    /// `scrollTabs`: three quarters of the strip, at least 120px.
    fn scroll_tabs(&mut self, direction: f32, cx: &mut Context<Self>) {
        let width = f32::from(self.tabs.bounds().size.width);
        let max = f32::from(self.tabs.max_offset().x);
        let offset = self.tabs.offset();
        let x = (-f32::from(offset.x) + direction * (width * 0.75).max(120.)).clamp(0., max);
        self.tabs.set_offset(point(px(-x), offset.y));
        cx.notify();
    }

    /// The left edge drags the width; a release stores it for the thread.
    fn render_resize(&self, width: f32, key: &str, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let key = key.to_owned();
        let active = self.resize.is_some();
        div()
            .id("right-panel-resize")
            .group("right-panel-resize")
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(RESIZE_HANDLE))
            .cursor_col_resize()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-0.5))
                    .w(px(1.))
                    .when(active, |d| d.bg(cx.theme().primary.opacity(0.6)))
                    .group_hover("right-panel-resize", move |d| d.bg(border)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.resize = Some(Resize {
                        start_x: event.position.x,
                        start_width: width,
                        key: key.clone(),
                    });
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    /// Window-wide pointer listeners while the edge drags.
    fn render_drag(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.set_window_cursor_style(CursorStyle::ResizeColumn);
                let moved = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ =
                            moved.update(cx, |this, cx| this.drag(event.position.x, window, cx));
                    }
                });
                let released = view.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = released.update(cx, |this, cx| this.end_drag(cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    fn drag(&mut self, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let Some(resize) = &self.resize else { return };
        let viewport = f32::from(window.viewport_size().width);
        let layout = self.stores.layout.read(cx);
        let row = viewport
            - if layout.sidebar_open {
                f32::from(layout.sidebar_width)
            } else {
                0.
            };
        let width = (resize.start_width + f32::from(resize.start_x - x))
            .clamp(model::MIN_WIDTH, model::max_width(viewport, row));
        let key = resize.key.clone();
        write(&self.stores, &key, cx, |panel| panel.width = Some(width));
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.resize.take().is_some() {
            save(&self.stores, cx);
            cx.notify();
        }
    }

    /// The dragged tab's place and target, once it moved past the activation distance.
    fn drag_layout(&self, key: &str, surfaces: &[Surface]) -> Option<DragLayout> {
        let drag = self.tab_drag.as_ref().filter(|d| d.active && d.key == key)?;
        let bounds = self.tab_bounds.borrow();
        let rects: Vec<Bounds<Pixels>> = surfaces
            .iter()
            .map(|s| bounds.get(&s.id()).copied())
            .collect::<Option<_>>()?;
        let active = surfaces.iter().position(|s| s.id() == drag.id)?;
        let rect = rects[active];
        // `restrictToFirstScrollableAncestor`: the tab stays inside the strip.
        let strip = self.tabs.bounds();
        let dx = drag
            .dx
            .max(f32::from(strip.left() - rect.left()))
            .min(f32::from(strip.right() - rect.right()).max(0.));
        let center = f32::from(rect.center().x) + dx;
        let over = rects
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                let a = (f32::from(a.center().x) - center).abs();
                let b = (f32::from(b.center().x) - center).abs();
                a.total_cmp(&b)
            })
            .map_or(active, |(index, _)| index);
        // Neighbors move by the tab's width and the strip's gap.
        let gap = rects
            .get(active + 1)
            .map(|next| f32::from(next.left() - rect.right()))
            .or_else(|| active.checked_sub(1).map(|i| f32::from(rect.left() - rects[i].right())))
            .unwrap_or(4.);
        Some(DragLayout {
            active,
            over,
            stride: f32::from(rect.size.width) + gap,
            dx,
        })
    }

    /// Window-wide pointer listeners while a tab is pressed.
    fn render_tab_drag(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let dragging = self.tab_drag.as_ref().is_some_and(|d| d.active);
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if dragging {
                    window.set_window_cursor_style(CursorStyle::PointingHand);
                }
                let moved = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let _ = moved.update(cx, |this, cx| {
                        let Some(drag) = this.tab_drag.as_mut() else {
                            return;
                        };
                        if !event.dragging() {
                            this.tab_drag = None;
                            cx.notify();
                            return;
                        }
                        let delta = event.position - drag.start;
                        if !drag.active
                            && f32::from(delta.x).hypot(f32::from(delta.y)) >= TAB_DRAG_DISTANCE
                        {
                            drag.active = true;
                        }
                        if drag.active {
                            drag.dx = f32::from(delta.x);
                            cx.notify();
                        }
                    });
                });
                let released = view.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = released.update(cx, |this, cx| this.end_tab_drag(cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    /// `handleDragEnd`: the tab moves to where it was dropped.
    fn end_tab_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.tab_drag.as_ref() else {
            return;
        };
        if !drag.active {
            self.tab_drag = None;
            return;
        }
        let (key, id) = (drag.key.clone(), drag.id.clone());
        let panel = state(&self.stores, &key, cx);
        let layout = self.drag_layout(&key, &panel.surfaces);
        self.tab_drag = None;
        if let Some(layout) = layout
            && layout.over != layout.active
            && let Some(target) = panel.surfaces.get(layout.over).map(Surface::id)
        {
            update(&self.stores, &key, cx, |panel| {
                panel.move_surfaces(std::slice::from_ref(&id), &target)
            });
        }
        // This release runs before the tab's own click handler, which it must not activate.
        self.suppress_click = true;
        let view = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = view.update(cx, |this, _| this.suppress_click = false);
        });
        cx.notify();
    }

    /// The bar keeps its own toggles in the sheet, which sits below the window's controls.
    fn render_sheet_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let [terminal, right] = terminal_and_panel_toggles(&self.stores, cx);
        h_flex()
            .flex_none()
            .mr(px(1.))
            .gap_1()
            .child(maximize_toggle(&self.stores, cx))
            .child(terminal)
            .child(right)
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
enum TabAction {
    CopyPath,
    Close,
    CloseOthers,
    CloseToRight,
    CloseAll,
}

enum Nav {
    Move(usize),
    Pick(usize),
    Escape,
    None,
}

/// A key press in the picker or menu: a launcher's own key, or moving among the enabled rows.
fn navigate(keystroke: &Keystroke, enabled: &[usize], highlight: Option<usize>) -> Nav {
    let m = &keystroke.modifiers;
    if m.control || m.alt || m.platform {
        return Nav::None;
    }
    let key = keystroke.key.as_str();
    if key == "escape" {
        return Nav::Escape;
    }
    if enabled.is_empty() {
        return Nav::None;
    }
    let position = highlight.and_then(|h| enabled.iter().position(|i| *i == h));
    let len = enabled.len();
    match key {
        "down" | "right" => Nav::Move(enabled[position.map_or(0, |p| (p + 1) % len)]),
        "up" | "left" => Nav::Move(enabled[position.map_or(len - 1, |p| (p + len - 1) % len)]),
        "enter" => position.map_or(Nav::None, |p| Nav::Pick(enabled[p])),
        _ if !m.shift || key.len() == 1 => Launcher::for_key(key)
            .and_then(|launcher| Launcher::ALL.iter().position(|l| *l == launcher))
            .filter(|index| enabled.contains(index))
            .map_or(Nav::None, Nav::Pick),
        _ => Nav::None,
    }
}

pub fn launcher_icon(launcher: Launcher) -> gpui_kit::component::Icon {
    lucide(match launcher {
        Launcher::Browser => Lucide::Earth,
        Launcher::Terminal => Lucide::SquareTerminal,
        Launcher::Files => Lucide::Files,
        Launcher::Diff => Lucide::FileDiff,
        Launcher::PullRequest => Lucide::GitPullRequestArrow,
        Launcher::LinkedItems => Lucide::Link2,
        Launcher::Device => Lucide::Smartphone,
        Launcher::SideChat => Lucide::MessagesSquare,
    })
}

/// `SurfaceIcon`: 12px, the file's own icon for a file tab and the page's for a browser tab.
fn surface_icon(stores: &Stores, key: &str, surface: &Surface, cx: &App) -> AnyElement {
    let launcher = match surface {
        Surface::File { relative_path, .. } => {
            return super::file_icon::file_icon_sized(relative_path, false, 12., cx);
        }
        Surface::Thread { thread_id } => return side_chat::tab_icon(stores, thread_id, cx),
        Surface::Browser { tab_id } => {
            let icon = tab_id.as_ref().zip(cx.try_global::<browser::Global_>()).and_then(
                |(tab_id, store)| store.0.read(cx).tab_icon(&(key.to_owned(), tab_id.clone())),
            );
            if let Some(icon) = icon {
                return img(icon).size(px(12.)).rounded(px(2.)).into_any_element();
            }
            Launcher::Browser
        }
        Surface::Terminal { .. } => Launcher::Terminal,
        Surface::Files => Launcher::Files,
        Surface::Diff => Launcher::Diff,
        Surface::PullRequest { .. } | Surface::Issue { .. } => {
            return crate::ui::pull_request::tab_icon(stores, key, surface, cx);
        }
        Surface::LinkedItems => Launcher::LinkedItems,
        Surface::Device { .. } => Launcher::Device,
    };
    launcher_icon(launcher).size(px(12.)).into_any_element()
}

impl Render for RightPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::debug::render("right-panel");
        let theme = cx.theme().clone();
        let Some(key) = self.key(cx) else {
            return div().id("right-panel").into_any_element();
        };
        let panel = state(&self.stores, &key, cx);
        let placement = placement(&self.stores, window, cx);
        let available = availability(&self.stores, cx);
        let active = panel.active().cloned();
        let active_id = active.as_ref().map(Surface::id);

        if std::mem::take(&mut self.focus_picker) && active_id.is_none() {
            window.focus(&self.picker_focus, cx);
        } else if std::mem::take(&mut self.focus_panel) {
            window.focus(&self.focus, cx);
        }
        // A newly active tab scrolls into view.
        let shown = Some((key.clone(), active_id.clone()));
        if self.shown != shown {
            if let Some(index) = active_id
                .as_ref()
                .and_then(|id| panel.surfaces.iter().position(|s| s.id() == *id))
            {
                self.tabs.scroll_to_item(index);
            }
            self.shown = shown;
        }
        if !panel.is_open && self.menu.open {
            self.menu.open = false;
        }

        let overflow = self.overflow.get();
        let count = panel.surfaces.len();
        let drag = self.drag_layout(&key, &panel.surfaces);
        let cwd = surfaces::SurfaceContext::resolve(&self.stores, cx).cwd;
        let tabs: Vec<AnyElement> = panel
            .surfaces
            .iter()
            .enumerate()
            .map(|(index, surface)| {
                let is_active = active_id.as_deref() == Some(surface.id().as_str());
                let shift = drag.as_ref().map_or(0., |drag| drag.shift(index));
                let pending = match (surface, &cwd) {
                    (Surface::File { relative_path, .. }, Some(cwd)) => {
                        self.surfaces.file_pending(cwd, relative_path, cx)
                    }
                    _ => false,
                };
                self.render_tab(&key, surface, index, is_active, count, shift, pending, cx)
            })
            .collect();
        let can_add = Launcher::ALL.iter().any(|l| available.get(*l));
        let strip = h_flex()
            .id("right-panel-tab-list")
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_1()
            .overflow_x_scroll()
            .track_scroll(&self.tabs)
            .children(tabs)
            .when(can_add, |d| d.child(self.render_add(available, cx)));
        // The overflow is known after layout; a change re-renders with or without the arrows.
        let watch = {
            let handle = self.tabs.clone();
            let cell = self.overflow.clone();
            let view = cx.entity().downgrade();
            canvas(
                |_, _, _| {},
                move |_, _, _, cx| {
                    let now = Overflow::of(&handle);
                    if cell.replace(now) != now {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    }
                },
            )
            .absolute()
            .size_0()
        };
        let sheet = matches!(placement, Some(Placement::Sheet(_)));
        let maximized = matches!(placement, Some(Placement::Maximized));
        let bar = super::chrome::drag_area(h_flex().id("right-panel-tab-bar"))
            .relative()
            .h(px(top_bar()))
            .flex_none()
            .gap_1()
            .pl_2()
            .pr(px(if sheet { 12. } else { TABBAR_END }))
            .child(strip)
            .when(overflow.any, |d| d.child(self.render_arrows(overflow, cx)))
            .when(sheet, |d| d.child(self.render_sheet_controls(cx)))
            .child(watch);

        let body = match &active {
            None => self.render_picker(available, cx),
            Some(surface) => {
                let context = surfaces::SurfaceContext::resolve(&self.stores, cx);
                self.surfaces.body(&context, surface, window, cx)
            }
        };
        // Only a showing browser tab keeps its page on screen; menus of this panel, which a
        // page in a child window would cover, take it off while they show.
        if !matches!(active, Some(Surface::Browser { .. })) || !panel.is_open {
            browser::hide_all(cx);
        }
        browser::set_covered("panel-menu", self.menu.open || self.picker_profiles.open, cx);
        let setup = device::render_setup(window, cx);
        let width = match placement {
            Some(Placement::Inline(width)) => width,
            _ => 0.,
        };
        div()
            .id("right-panel")
            .debug_selector(|| "Workspace panel".into())
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .when(!maximized, |d| d.border_l_1().border_color(theme.border))
            .child(bar)
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
            .when(matches!(placement, Some(Placement::Inline(_))), |d| {
                d.child(self.render_resize(width, &key, cx))
            })
            .when(self.resize.is_some(), |d| d.child(self.render_drag(cx)))
            .when(self.tab_drag.is_some(), |d| d.child(self.render_tab_drag(cx)))
            .children(setup)
            .into_any_element()
    }
}
