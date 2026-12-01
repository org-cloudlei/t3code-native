//! Keyboard navigation in the thread list (`apps/web/src/lib/sidebarTree.ts`): arrow keys move
//! focus between rows without opening them, as VS Code's lists do. Home and End jump to the
//! ends, Right and Left open or close a group or step into and out of it, and the menu key or
//! Shift+F10 opens the row's menu on release. Rows stay in the Tab order.

use super::SidebarView;
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// What a row opens with its menu key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RowKind {
    Thread,
    Folder(String),
    Other,
}

/// A row the keys move between (`[data-sidebar-row]`), the group it sits in
/// (`data-sidebar-parent`), and whether it is an open or closed group (`aria-expanded`).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct NavRow {
    pub id: String,
    pub parent: Option<String>,
    pub expanded: Option<bool>,
    pub kind: RowKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Key {
    Down,
    Up,
    Home,
    End,
    Right,
    Left,
}

impl Key {
    fn of(key: &str) -> Option<Self> {
        Some(match key {
            "down" => Key::Down,
            "up" => Key::Up,
            "home" => Key::Home,
            "end" => Key::End,
            "right" => Key::Right,
            "left" => Key::Left,
            _ => return None,
        })
    }
}

/// The row id of a shelf's header (`shelf:${shelf}`).
pub(super) fn shelf_id(section: crate::model::Section) -> String {
    format!("shelf:{}", section.label().to_lowercase())
}

/// The row id of a project folder (`sidebarFolderRowId`).
pub(super) fn folder_id(project_id: &str) -> String {
    format!("folder:{project_id}")
}

/// What a key does from the row at an index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Focus(usize),
    /// Open or close the group, keeping focus on it.
    Toggle,
    Stay,
}

/// `onKeyDown`'s navigation: clamped at the ends, into a group's first row and back out.
pub(super) fn step(rows: &[NavRow], at: usize, key: Key) -> Step {
    let Some(row) = rows.get(at) else {
        return Step::Stay;
    };
    let find = |f: &dyn Fn(&NavRow) -> bool| rows.iter().position(f).map_or(Step::Stay, Step::Focus);
    match key {
        Key::Down => Step::Focus((at + 1).min(rows.len() - 1)),
        Key::Up => Step::Focus(at.saturating_sub(1)),
        Key::Home => Step::Focus(0),
        Key::End => Step::Focus(rows.len() - 1),
        Key::Right if row.expanded == Some(false) => Step::Toggle,
        Key::Right => find(&|r| r.parent.as_deref() == Some(row.id.as_str())),
        Key::Left if row.expanded == Some(true) => Step::Toggle,
        Key::Left => match &row.parent {
            Some(parent) => find(&|r| r.id == *parent),
            None => Step::Stay,
        },
    }
}

/// `restoreFocus`: the row that left, else its group, else the row now at its index.
pub(super) fn restore(rows: &[NavRow], id: &str, parent: Option<&str>, index: usize) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    rows.iter()
        .position(|r| r.id == id)
        .or_else(|| parent.and_then(|p| rows.iter().position(|r| r.id == p)))
        .or(Some(index.min(rows.len() - 1)))
}

/// The list's rows and their focus handles, rebuilt each frame.
pub(super) struct Tree {
    /// The list itself, whose focus leaving repaints the rings.
    pub list: FocusHandle,
    handles: HashMap<String, FocusHandle>,
    /// The row drawing its focus ring this frame.
    ring_on: Option<String>,
    rows: Vec<NavRow>,
    building: Vec<NavRow>,
    /// Where each row was painted, for keeping a focused row in view.
    bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// The row the keyboard was last on: its id, group and index (`focusedId` and co).
    last: Option<(String, Option<String>, usize)>,
    /// A row to focus once it is drawn (after a rename).
    pending: Option<String>,
    /// The row whose menu key is down; its menu opens on release.
    menu_key: Option<String>,
}

impl Tree {
    pub fn new(cx: &App) -> Self {
        Self {
            list: cx.focus_handle(),
            handles: HashMap::new(),
            ring_on: None,
            rows: Vec::new(),
            building: Vec::new(),
            bounds: Rc::default(),
            last: None,
            pending: None,
            menu_key: None,
        }
    }

    /// Starts a frame's rows.
    pub fn begin(&mut self, window: &Window) {
        self.building.clear();
        self.ring_on = self
            .focused(window)
            .filter(|_| window.last_input_was_keyboard())
            .map(|i| self.rows[i].id.clone());
    }

    /// Adds a row this frame draws.
    pub fn declare(&mut self, row: NavRow, cx: &App) {
        self.handles
            .entry(row.id.clone())
            .or_insert_with(|| cx.focus_handle().tab_stop(true));
        self.building.push(row);
    }

    /// Ends the frame: drops rows that left, and moves focus on from a row that left with it.
    pub fn finish(&mut self, window: &mut Window, cx: &mut App) {
        let rows = std::mem::take(&mut self.building);
        let lost = self
            .handles
            .iter()
            .any(|(id, handle)| handle.is_focused(window) && !rows.iter().any(|r| r.id == *id));
        self.handles.retain(|id, _| rows.iter().any(|r| r.id == *id));
        self.bounds.borrow_mut().retain(|id, _| rows.iter().any(|r| r.id == *id));
        let target = if let Some(id) = self.pending.take() {
            rows.iter().position(|r| r.id == id)
        } else if lost {
            self.last
                .as_ref()
                .and_then(|(id, parent, index)| restore(&rows, id, parent.as_deref(), *index))
        } else {
            None
        };
        self.rows = rows;
        if let Some(handle) = target.and_then(|i| self.handles.get(&self.rows[i].id)).cloned() {
            window.defer(cx, move |window, cx| window.focus(&handle, cx));
        }
        if let Some(index) = self.focused(window) {
            let row = &self.rows[index];
            self.last = Some((row.id.clone(), row.parent.clone(), index));
        }
    }

    /// The row holding the keyboard focus itself, not one of its controls.
    fn focused(&self, window: &Window) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| self.handles.get(&r.id).is_some_and(|h| h.is_focused(window)))
    }

    pub fn focus_after_render(&mut self, id: &str) {
        self.pending = Some(id.to_owned());
    }

    /// Makes a row element focusable, ringed while the keyboard is on it (`focus-visible:ring-2
    /// ring-inset`), and measured.
    pub fn focusable<E>(&self, element: E, id: &str, radius: f32, ring: Hsla) -> E
    where
        E: InteractiveElement + ParentElement + Styled + IntoElement,
    {
        use gpui_kit::base::ElementExt as _;
        let Some(handle) = self.handles.get(id) else {
            return element;
        };
        let bounds = self.bounds.clone();
        let key = id.to_owned();
        let shown = self.ring_on.as_deref() == Some(id);
        element
            .track_focus(handle)
            .on_prepaint(move |b, _, _| {
                bounds.borrow_mut().insert(key, b);
            })
            .when(shown, |e| {
                e.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(radius))
                        .border_2()
                        .border_color(ring),
                )
            })
    }
}

impl SidebarView {
    /// `ring-ring`.
    pub(super) fn ring_color(cx: &App) -> Hsla {
        cx.theme().ring
    }

    /// `onKeyDown` on the list, before any row's own keys.
    pub(super) fn tree_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.tree.focused(window) else {
            return;
        };
        let keystroke = &event.keystroke;
        let m = keystroke.modifiers;
        let row = self.tree.rows[at].clone();
        let menu_key = keystroke.key == "menu" || (m.shift && keystroke.key == "f10");
        if menu_key && !m.alt && !m.control && !m.platform {
            window.prevent_default();
            cx.stop_propagation();
            self.tree.menu_key = Some(row.id);
            return;
        }
        if m.alt || m.control || m.platform || m.shift {
            return;
        }
        // The row's own keys: Enter and Space open a thread, F2 renames it.
        if row.kind == RowKind::Thread {
            match keystroke.key.as_str() {
                "enter" | "space" => {
                    window.prevent_default();
                    cx.stop_propagation();
                    self.open(row.id, cx);
                    return;
                }
                "f2" => {
                    if self.renaming.is_none()
                        && let Some(thread) = self.stores.shell.read(cx).shell.thread(&row.id).cloned()
                    {
                        window.prevent_default();
                        cx.stop_propagation();
                        self.start_rename(&thread, window, cx);
                    }
                    return;
                }
                _ => {}
            }
        }
        let Some(key) = Key::of(&keystroke.key) else {
            return;
        };
        window.prevent_default();
        cx.stop_propagation();
        match step(&self.tree.rows, at, key) {
            Step::Focus(index) => self.focus_row(index, window, cx),
            Step::Toggle => self.toggle_row(&row, cx),
            Step::Stay => {}
        }
    }

    /// `onKeyUp`: the menu opens at the row's bottom-left corner on release, when focus stayed.
    pub(super) fn tree_key_up(&mut self, event: &KeyUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(event.keystroke.key.as_str(), "menu" | "f10") {
            return;
        }
        let Some(id) = self.tree.menu_key.take() else {
            return;
        };
        window.prevent_default();
        cx.stop_propagation();
        let Some(row) = self.tree.focused(window).map(|i| self.tree.rows[i].clone()).filter(|r| r.id == id) else {
            return;
        };
        let Some(bounds) = self.tree.bounds.borrow().get(&row.id).copied() else {
            return;
        };
        let position = point(bounds.left(), bounds.bottom());
        match row.kind {
            RowKind::Thread => self.show_thread_menu(&row.id, position, false, window, cx),
            RowKind::Folder(project_id) => self.show_project_menu(&project_id, position, window, cx),
            RowKind::Other => {}
        }
    }

    /// Focuses a row and scrolls it into view (`block: "nearest"`).
    fn focus_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.tree.rows.get(index) else {
            return;
        };
        if let Some(handle) = self.tree.handles.get(&row.id) {
            window.focus(handle, cx);
        }
        let viewport = self.frame.borrow().viewport;
        if let Some(bounds) = self.tree.bounds.borrow().get(&row.id) {
            let mut offset = self.scroll.offset();
            if bounds.top() < viewport.top() {
                offset.y += viewport.top() - bounds.top();
            } else if bounds.bottom() > viewport.bottom() {
                offset.y -= bounds.bottom() - viewport.bottom();
            }
            let max = self.scroll.max_offset().y;
            offset.y = offset.y.clamp(-max, px(0.));
            self.scroll.set_offset(offset);
        }
        cx.notify();
    }

    /// A group row's click: open or close the shelf or folder.
    fn toggle_row(&mut self, row: &NavRow, cx: &mut Context<Self>) {
        if let RowKind::Folder(project_id) = &row.kind {
            self.toggle_folder(project_id, cx);
            return;
        }
        use crate::model::Section;
        if let Some(section) = [Section::Working, Section::Snoozed, Section::Settled]
            .into_iter()
            .find(|s| shelf_id(*s) == row.id)
        {
            self.toggle_shelf(section, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Key, NavRow, RowKind, Step, restore, step};

    fn row(id: &str, parent: Option<&str>, expanded: Option<bool>) -> NavRow {
        NavRow {
            id: id.into(),
            parent: parent.map(str::to_owned),
            expanded,
            kind: RowKind::Other,
        }
    }

    #[test]
    fn moves_between_rows_and_clamps_at_the_ends() {
        let rows = [row("first", None, None), row("second", None, None), row("last", None, None)];
        assert_eq!(step(&rows, 0, Key::Down), Step::Focus(1));
        assert_eq!(step(&rows, 1, Key::End), Step::Focus(2));
        assert_eq!(step(&rows, 2, Key::Down), Step::Focus(2));
        assert_eq!(step(&rows, 2, Key::Home), Step::Focus(0));
        assert_eq!(step(&rows, 0, Key::Up), Step::Focus(0));
    }

    #[test]
    fn opens_a_group_before_entering_it_and_returns_to_it() {
        let closed = [row("project", None, Some(false))];
        assert_eq!(step(&closed, 0, Key::Right), Step::Toggle);
        let open = [row("project", None, Some(true)), row("thread", Some("project"), None)];
        assert_eq!(step(&open, 0, Key::Right), Step::Focus(1));
        assert_eq!(step(&open, 1, Key::Left), Step::Focus(0));
        assert_eq!(step(&open, 0, Key::Left), Step::Toggle);
        assert_eq!(step(&open, 1, Key::Right), Step::Stay);
    }

    #[test]
    fn a_collapsed_shelf_still_reaches_its_listed_row() {
        let rows = [row("shelf:settled", None, Some(false)), row("thread", Some("shelf:settled"), None)];
        assert_eq!(step(&rows, 0, Key::Down), Step::Focus(1));
    }

    #[test]
    fn focus_follows_a_row_that_moved_else_its_group_else_its_place() {
        let rows = [row("a", None, None), row("shelf:settled", None, Some(true)), row("moved", Some("shelf:settled"), None)];
        assert_eq!(restore(&rows, "moved", None, 0), Some(2));
        assert_eq!(restore(&rows, "gone", Some("shelf:settled"), 0), Some(1));
        assert_eq!(restore(&rows, "gone", None, 9), Some(2));
        assert_eq!(restore(&[], "gone", None, 0), None);
    }
}
