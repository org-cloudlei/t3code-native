//! The multi-selection (mod-click, shift-click, its menu and bulk actions), moving on from parked
//! threads, the project folder menu, and the thread jump hints (`Sidebar.tsx`,
//! `threadSelectionStore.ts`, `useThreadJumpHintsVisible`).

use super::list::ListModel;
use super::thread_menu::{Bulk, BulkState, ProjectChoice, ProjectMenu};
use super::*;
use std::collections::HashSet;

/// `THREAD_JUMP_HINT_SHOW_DELAY_MS`.
const JUMP_HINT_DELAY: Duration = Duration::from_millis(200);

fn primary(modifiers: Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        modifiers.platform
    } else {
        modifiers.control
    }
}

impl SidebarView {
    /// The folder menu's handler. `thread.jump.N` is bound by `keys` and lands in [`Self::jump`].
    pub(super) fn register_jumps(cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        App::on_action(cx, move |action: &ProjectMenu, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.run_project_menu(action, cx));
        });
    }

    /// `thread.jump.N`: opens the Nth row as the sidebar shows it, saying whether one was there.
    pub(crate) fn jump(&mut self, index: usize, cx: &mut Context<Self>) -> bool {
        if !self.query.is_empty() {
            return false;
        }
        let Some(id) = self.list_model(cx).ordered.get(index).cloned() else {
            return false;
        };
        self.open(id, cx);
        true
    }

    /// `resolveAdjacentThreadId`: the row above or below the open one, without wrapping; the
    /// first or last row when none is open.
    pub fn adjacent_thread(&self, delta: isize, cx: &App) -> Option<String> {
        let ordered = self.list_model(cx).ordered;
        let current = match self.stores.nav.read(cx).view() {
            Route::Thread(id) => Some(id.clone()),
            _ => None,
        };
        let Some(current) = current else {
            return if delta < 0 {
                ordered.last().cloned()
            } else {
                ordered.first().cloned()
            };
        };
        let index = ordered.iter().position(|id| *id == current)?;
        let next = index as isize + delta;
        (next >= 0).then(|| ordered.get(next as usize).cloned()).flatten()
    }

    /// The window's modifiers changed: hints show once the jump modifier has been held alone
    /// for a moment, and hide as soon as it is released.
    pub fn modifiers_changed(&mut self, modifiers: Modifiers, window: &Window, cx: &mut Context<Self>) {
        // Holding a modifier is routine in a shell, and the model picker owns mod+N while open.
        let blocked = window
            .context_stack()
            .iter()
            .any(|c| c.contains("Terminal") || c.contains("ModelPicker"));
        self.jump_task = None;
        let show = crate::ui::keys::shows_thread_jump_hints(&modifiers, window, cx) && !blocked;
        if self.jump_hints {
            self.jump_hints = false;
            cx.notify();
        }
        if show {
            self.jump_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(JUMP_HINT_DELAY).await;
                let _ = this.update(cx, |this, cx| {
                    this.jump_hints = true;
                    cx.notify();
                });
            }));
        }
    }

    pub(super) fn hide_jump_hints(&mut self, cx: &mut Context<Self>) {
        self.jump_task = None;
        if std::mem::take(&mut self.jump_hints) {
            cx.notify();
        }
    }

    pub(super) fn jump_label(&self, key: &str, model: &ListModel, cx: &App) -> Option<SharedString> {
        if !self.jump_hints {
            return None;
        }
        let index = model.ordered.iter().take(9).position(|id| id == key)?;
        crate::ui::keys::thread_jump_label(index, cx).map(Into::into)
    }

    /// `handleThreadClick`: mod-click toggles the row into the selection, shift-click selects
    /// from the anchor, a plain click opens it.
    pub(super) fn click_row(
        &mut self,
        key: &str,
        event: &ClickEvent,
        in_search: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.drag.is_some() || self.sweep.is_some() {
            return;
        }
        self.click_key(key, event.modifiers(), event.click_count(), in_search, window, cx);
    }

    pub(super) fn click_key(
        &mut self,
        key: &str,
        modifiers: Modifiers,
        clicks: usize,
        in_search: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let route = match self.stores.nav.read(cx).view() {
            Route::Thread(id) => Some(id.clone()),
            _ => None,
        };
        if !in_search {
            let open = route
                .as_deref()
                .filter(|id| self.last_ordered.iter().any(|k| k == id));
            if primary(modifiers) {
                self.selection.toggle(key, open);
                cx.notify();
                return;
            }
            if modifiers.shift {
                let ordered = self.last_ordered.clone();
                self.selection.range_to(key, &ordered, open);
                cx.notify();
                return;
            }
        }
        // The open row's second click is a double-click, which renames it.
        if clicks > 1 && route.as_deref() == Some(key) {
            if !modifiers.modified()
                && !in_search
                && let Some(thread) = self.stores.shell.read(cx).shell.thread(key).cloned()
            {
                self.start_rename(&thread, window, cx);
            }
            return;
        }
        self.open(key.to_owned(), cx);
    }

    /// `planForwardNavigation`: once the open thread is parked, the next card below it
    /// (wrapping) that is not parked or parking with it, else a new thread in its project.
    pub(super) fn forward_route(&self, thread_id: &str, co: &[String], cx: &App) -> Option<Route> {
        if self.stores.nav.read(cx).route != Route::Thread(thread_id.to_owned()) {
            return None;
        }
        let model = self.list_model(cx);
        let parked: HashSet<&str> = model
            .section(Section::Settled)
            .iter()
            .chain(model.section(Section::Snoozed))
            .map(|t| t.id.as_str())
            .collect();
        let order = &model.ordered;
        let next = order.iter().position(|id| id == thread_id).and_then(|index| {
            order[index + 1..]
                .iter()
                .chain(&order[..index])
                .find(|id| !parked.contains(id.as_str()) && !co.contains(id) && **id != thread_id)
        });
        Some(match next {
            Some(id) => Route::Thread(id.clone()),
            None => Route::Draft {
                project_id: self
                    .stores
                    .shell
                    .read(cx)
                    .shell
                    .thread(thread_id)
                    .map(|t| t.project_id.clone()),
            },
        })
    }

    /// `settleThreads`: each thread settles with the rest as co-settling, so the open one moves
    /// past all of them; their undo notices group as "Settled 3".
    pub(super) fn settle_threads(&mut self, keys: &[String], cx: &mut Context<Self>) {
        for key in keys {
            let settled = self
                .stores
                .shell
                .read(cx)
                .shell
                .thread(key)
                .is_none_or(|t| t.settled_override.as_deref() == Some("settled"));
            if !settled {
                self.settle_with(key, keys, cx);
            }
        }
    }

    pub(super) fn snooze_threads(&mut self, keys: &[String], until: &str, cx: &mut Context<Self>) {
        for key in keys {
            self.snooze_and_advance(key, until, keys, cx);
        }
    }

    /// The selection's threads that are still listed, in the order they were picked.
    fn selected_threads(&self, cx: &App) -> Vec<ThreadShell> {
        let model = self.list_model(cx);
        self.selection
            .keys
            .iter()
            .filter_map(|key| model.thread(key).cloned())
            .collect()
    }

    /// `handleMultiSelectContextMenu`.
    pub(super) fn show_bulk_menu(&mut self, position: Point<Pixels>, anchor: &str, window: &mut Window, cx: &mut Context<Self>) {
        let threads = self.selected_threads(cx);
        if threads.is_empty() {
            return;
        }
        let now = chrono::Utc::now().timestamp_millis();
        let loaded = !self.stores.config.read(cx).config.raw.is_null();
        let state = BulkState {
            count: threads.len(),
            pinned: threads.iter().filter(|t| loaded && t.pinned_at.is_some()).count(),
            settling: threads
                .iter()
                .filter(|t| t.settled_override.as_deref() != Some("settled"))
                .count(),
            can_snooze: loaded && threads.iter().all(|t| t.can_snooze(now)),
            titles_supported: if loaded { threads.len() } else { 0 },
            titles_actionable: threads
                .iter()
                .filter(|t| loaded && t.title_regeneration.is_none())
                .count(),
            mark_unread: threads
                .iter()
                .filter(|t| t.can_mark_unread() && !t.is_live())
                .count(),
            snooze_presets: snooze::presets_for(
                &self.stores.config.read(cx).config.settings,
                chrono::Local::now(),
                crate::i18n::intl::TimestampFormat::of(&self.stores.prefs.read(cx).prefs),
            ),
        };
        self.bulk_menu = threads.into_iter().map(|t| t.id).collect();
        let entries = thread_menu::entries(&thread_menu::build_bulk_items(&state));
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        thread_menu::native_menu(entries, anchor).show(position, window, cx);
    }

    pub(super) fn run_bulk(&mut self, choice: &Bulk, window: &mut Window, cx: &mut Context<Self>) {
        let keys = std::mem::take(&mut self.bulk_menu);
        let threads: Vec<ThreadShell> = {
            let shell = &self.stores.shell.read(cx).shell;
            keys.iter().filter_map(|key| shell.thread(key).cloned()).collect()
        };
        if threads.is_empty() {
            return;
        }
        let stores = self.stores.clone();
        match choice {
            Bulk::Unpin => {
                let pinned: Vec<(String, String)> = threads
                    .iter()
                    .filter(|t| t.pinned_at.is_some())
                    .map(|t| (t.id.clone(), t.title.clone()))
                    .collect();
                self.selection.clear();
                self.unpin_all(pinned, cx);
            }
            Bulk::Settle => {
                let settling: Vec<String> = threads
                    .iter()
                    .filter(|t| t.settled_override.as_deref() != Some("settled"))
                    .map(|t| t.id.clone())
                    .collect();
                if settling.is_empty() {
                    return;
                }
                self.settle_threads(&settling, cx);
                self.selection.clear();
            }
            Bulk::Snooze(preset) => match preset.until_at_pick(chrono::Utc::now()) {
                Some(until) => {
                    self.selection.clear();
                    self.snooze_threads(&keys, &until, cx);
                }
                None => {
                    let toast = Toast::warning(t("Could not snooze thread"))
                        .description(t("That snooze time has passed. Choose another time."));
                    stores.show_toast(toast, cx);
                }
            },
            Bulk::SnoozeCustom => {
                let view = cx.entity().downgrade();
                let pick: super::super::snooze_dialog::SnoozePick = Rc::new(move |until, cx| {
                    let keys = keys.clone();
                    let _ = view.update(cx, |this, cx| {
                        this.selection.clear();
                        this.snooze_threads(&keys, &until, cx);
                        cx.notify();
                    });
                });
                cx.emit(SidebarEvent::CustomSnooze(pick));
            }
            Bulk::RegenerateTitles => {
                self.selection.clear();
                for thread in threads.iter().filter(|t| t.title_regeneration.is_none()) {
                    stores.dispatch(commands::regenerate_title(&thread.id));
                }
            }
            Bulk::MarkUnread => {
                for thread in threads.iter().filter(|t| t.can_mark_unread() && !t.is_live()) {
                    stores.dispatch(commands::mark_unread(&thread.id));
                }
                self.selection.clear();
            }
            Bulk::Delete => {
                let count = threads.len();
                let view = cx.entity().downgrade();
                let targets: Vec<(String, String)> = threads
                    .iter()
                    .map(|t| (t.id.clone(), t.project_id.clone()))
                    .collect();
                let delete = move |_: &mut Window, cx: &mut App| {
                    for (id, project_id) in &targets {
                        stores.dispatch(commands::delete(id));
                        leave_thread(&stores, id, project_id, cx);
                    }
                    let ids: Vec<String> = targets.iter().map(|(id, _)| id.clone()).collect();
                    let _ = view.update(cx, |this, cx| {
                        this.selection.remove(&ids);
                        cx.notify();
                    });
                };
                if !self.stores.prefs.read(cx).prefs.confirm_thread_delete {
                    delete(window, cx);
                    return;
                }
                cx.emit(SidebarEvent::Confirm(Confirm {
                    title: t_with(
                        "{count, plural, one {Delete {count} thread?} other {Delete {count} threads?}}",
                        &[("count", &crate::i18n::number(count))],
                    )
                    .into(),
                    description: Some(t("This permanently clears conversation history for these threads.").into()),
                    destructive: true,
                    on_confirm: Rc::new(delete),
                }));
            }
        }
        cx.notify();
    }

    /// Unpins each thread, asking first for each when the setting says so.
    fn unpin_all(&mut self, mut threads: Vec<(String, String)>, cx: &mut Context<Self>) {
        if threads.is_empty() {
            return;
        }
        if !self.stores.prefs.read(cx).prefs.confirm_thread_unpin {
            for (id, _) in &threads {
                unpin_undoable(&self.stores, id, cx);
            }
            return;
        }
        let (id, title) = threads.remove(0);
        let stores = self.stores.clone();
        let view = cx.entity().downgrade();
        cx.emit(SidebarEvent::Confirm(Confirm {
            title: t_with("Unpin thread \"{title}\"?", &[("title", &title)]).into(),
            description: Some(t("This will move the thread out of your pinned section.").into()),

            destructive: false,
            on_confirm: Rc::new(move |_, cx| {
                unpin_undoable(&stores, &id, cx);
                let rest = threads.clone();
                let _ = view.update(cx, |this, cx| this.unpin_all(rest, cx));
            }),
        }));
    }

    /// `handleProjectFolderContextMenu`.
    pub(super) fn show_project_menu(
        &mut self,
        project_id: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.stores.shell.read(cx).shell.project(project_id).cloned() else {
            return;
        };
        let pinnable = project.archived_at.is_none();
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        thread_menu::project_menu(project_id, pinnable.then_some(project.pinned_at.is_some()))
            .show(position, window, cx);
    }

    fn run_project_menu(&mut self, action: &ProjectMenu, cx: &mut Context<Self>) {
        let Some(project) = self
            .stores
            .shell
            .read(cx)
            .shell
            .project(&action.project_id)
            .cloned()
        else {
            return;
        };
        match action.choice {
            ProjectChoice::NewThread => self.new_thread_in(&project.id, cx),
            ProjectChoice::CopyPath => {
                cx.write_to_clipboard(ClipboardItem::new_string(project.workspace_root.clone()))
            }
            ProjectChoice::Pin | ProjectChoice::Unpin => {
                let pinned = action.choice == ProjectChoice::Pin;
                self.stores.client.call(
                    "projects.mutate",
                    commands::set_project_pinned(&project.id, pinned),
                );
            }
            ProjectChoice::Settings => cx.emit(SidebarEvent::ProjectSettings(project.id.clone())),
        }
    }

    /// `useAcknowledgeThreadWoke`: seen as of when it woke.
    pub(super) fn acknowledge_woke(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        let woke_at = self
            .stores
            .shell
            .read(cx)
            .shell
            .thread(thread_id)
            .and_then(|t| t.snoozed_until.clone());
        if let Some(at) = woke_at {
            self.stores.dispatch(commands::visit(thread_id, &at, false));
        }
    }

    /// Escape clears the selection on a thread or draft (`chatRouteCommands`).
    pub(super) fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.cancel_gesture(window, cx) {
            return true;
        }
        if self.selection.is_empty()
            || self.renaming.is_some()
            || self.stores.nav.read(cx).route.is_modal()
        {
            return false;
        }
        self.selection.clear();
        cx.notify();
        false
    }
}
