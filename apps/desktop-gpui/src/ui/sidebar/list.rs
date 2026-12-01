//! The thread list in the web's `sidebarListItems` order (`Sidebar.tsx`): Pinned, Active (or the
//! boring sidebar's project folders), then the Working, Snoozed and Settled shelves, with the
//! zero-height markers a drag turns into section labels and drop slots.

use super::logic::{self, Item, Marker};
use super::row::{RowLook, Variant};
use super::tree::{self, NavRow, RowKind};
use super::*;
use crate::model::shell::{ActiveSort, sort_section};
use std::cell::RefCell;
use std::collections::HashMap;

/// `FOLDER_PREVIEW_COUNT`: an open folder lists this many threads before "Show more".
const FOLDER_PREVIEW: usize = 6;
/// `SIDEBAR_DRAG_LABEL_HEIGHT`: the Pinned and Active labels a drag opens.
pub(super) const LABEL_HEIGHT: f32 = 24.;
pub(super) const CARD_HEIGHT: f32 = 82.;
pub(super) const SLIM_HEIGHT: f32 = 36.;

/// A boring sidebar folder: one project's Active threads (`groupSidebarThreadsByProject`).
pub(super) struct Folder {
    pub project: Project,
    pub collapsed: bool,
    pub rows: Vec<ThreadShell>,
    /// Threads the folder keeps out of view: everything but the open thread while closed, the
    /// tail past the preview while open.
    pub hidden: Vec<ThreadShell>,
    pub can_show_less: bool,
}

/// What the list shows, derived from the shell and the sidebar's own state.
pub(super) struct ListModel {
    pub multiline: bool,
    pub working_shelf: bool,
    pub sections: HashMap<Section, Vec<ThreadShell>>,
    pub rendered_settled: Vec<ThreadShell>,
    /// Settled rows past the shown tail, which "Show more" pages in.
    pub hidden_settled: usize,
    pub has_older: bool,
    pub folders: Option<Vec<Folder>>,
    /// The sortable list a drag works on.
    pub items: Vec<Item>,
    /// Every rendered row, top to bottom (`orderedThreadKeys`).
    pub ordered: Vec<String>,
    pub route: Option<String>,
    pub no_projects: bool,
    pub scope_names: Vec<String>,
}

impl ListModel {
    pub fn section(&self, section: Section) -> &[ThreadShell] {
        self.sections.get(&section).map_or(&[], Vec::as_slice)
    }

    pub fn count(&self, section: Section) -> usize {
        self.section(section).len()
    }

    pub fn thread(&self, key: &str) -> Option<&ThreadShell> {
        self.sections.values().flatten().find(|t| t.id == key)
    }

    pub fn section_of(&self, key: &str) -> Option<Section> {
        self.sections
            .iter()
            .find(|(_, threads)| threads.iter().any(|t| t.id == key))
            .map(|(section, _)| *section)
    }

    pub fn keys(&self, section: Section) -> Vec<String> {
        self.section(section).iter().map(|t| t.id.clone()).collect()
    }

    /// `isContextDrag` for the list as a whole: folders own their order.
    pub fn sortable(&self) -> bool {
        self.folders.is_none()
    }
}

/// The last frame's geometry, which drags and sweeps hit-test against.
#[derive(Default)]
pub(super) struct Frame {
    /// The sortable items among the list's children, in content coordinates (the list's top
    /// is 0, whatever the scroll).
    pub rects: Vec<(Item, Bounds<Pixels>)>,
    /// The list, in window coordinates.
    pub list: Bounds<Pixels>,
    pub viewport: Bounds<Pixels>,
    pub scroll_y: Pixels,
}

impl Frame {
    pub fn rect(&self, item: &Item) -> Option<Bounds<Pixels>> {
        self.rects.iter().find(|(i, _)| i == item).map(|(_, b)| *b)
    }

    /// `sidebarThreadKeyAtY`: the row at a window y, clamped into the viewport.
    pub fn key_at(&self, y: Pixels, list_top: Pixels) -> Option<String> {
        let visible = y.clamp(self.viewport.top(), self.viewport.bottom() - px(1.)) - list_top;
        let mut key = None;
        for (item, bounds) in &self.rects {
            let Item::Thread { key: row, .. } = item else { continue };
            if key.is_some() && bounds.top() > visible {
                break;
            }
            key = Some(row.clone());
        }
        key
    }
}

/// `routeThreadOnly`: a collapsed shelf still lists the open thread.
fn route_only(threads: &[ThreadShell], route: Option<&str>) -> Vec<ThreadShell> {
    threads
        .iter()
        .filter(|t| Some(t.id.as_str()) == route)
        .cloned()
        .collect()
}

impl SidebarView {
    pub(super) fn folder_mode(&self, cx: &App) -> bool {
        let prefs = &self.stores.prefs.read(cx).prefs;
        super::super::settings::client_value(prefs, "boringSidebarEnabled") == json!(true)
    }

    /// The threads by section, scoped, with a held drop where it landed.
    pub(super) fn list_model(&self, cx: &App) -> ListModel {
        let now = chrono::Utc::now().timestamp_millis();
        let prefs = &self.stores.prefs.read(cx).prefs;
        let folder_mode = self.folder_mode(cx);
        let multiline =
            super::super::settings::client_value(prefs, "boringSidebarMultilineRows") == json!(true);
        // Folders already separate the work, so the boring sidebar has no Working shelf.
        let working_shelf = prefs.working_shelf && !folder_mode;
        let sort = if folder_mode {
            ActiveSort::Send
        } else if working_shelf {
            ActiveSort::Return
        } else {
            ActiveSort::OrderKey
        };
        let scope = self.scope(cx);
        let shell = &self.stores.shell.read(cx).shell;
        let route = match self.stores.nav.read(cx).view() {
            Route::Thread(id) => Some(id.clone()),
            _ => None,
        };
        let route_key = route.as_deref();
        let mut sections: HashMap<Section, Vec<ThreadShell>> = shell
            .sections_sorted(now, working_shelf, sort)
            .into_iter()
            .map(|(section, threads)| {
                let threads = threads
                    .into_iter()
                    .filter(|t| scope.is_empty() || scope.contains(&t.project_id))
                    .cloned()
                    .collect();
                (section, threads)
            })
            .collect();
        if let Some(held) = &self.held {
            apply_held(&mut sections, held, working_shelf, sort);
        }
        let get = |s: Section| sections.get(&s).cloned().unwrap_or_default();
        let (pinned, active, working, snoozed, settled) = (
            get(Section::Pinned),
            get(Section::Active),
            get(Section::Working),
            get(Section::Snoozed),
            get(Section::Settled),
        );
        let expanded = |s: Section| self.expanded_shelves.contains(&s);
        let visible_working = if expanded(Section::Working) {
            working.clone()
        } else {
            route_only(&working, route_key)
        };
        let visible_snoozed = if expanded(Section::Snoozed) {
            snoozed.clone()
        } else {
            route_only(&snoozed, route_key)
        };
        let mut visible_settled: Vec<ThreadShell> =
            settled.iter().take(self.settled_visible).cloned().collect();
        if let Some(route) = route_key
            && !visible_settled.iter().any(|t| t.id == route)
        {
            visible_settled.extend(settled.iter().find(|t| t.id == route).cloned());
        }
        let hidden_settled = settled.len().saturating_sub(visible_settled.len());
        let rendered_settled = if expanded(Section::Settled) {
            visible_settled
        } else {
            route_only(&visible_settled, route_key)
        };
        let folders = folder_mode.then(|| {
            let mut groups = scope_choices(&shell.projects, &shell.threads, "");
            if scope.is_empty() {
                // An archived project keeps a folder for its active threads, below the rest.
                let mut archived: Vec<Project> = shell
                    .projects
                    .iter()
                    .filter(|p| p.archived_at.is_some())
                    .cloned()
                    .collect();
                archived.sort_by(|a, b| a.title.cmp(&b.title));
                groups.extend(archived);
            } else {
                groups.retain(|p| scope.contains(&p.id));
            }
            groups
                .into_iter()
                .filter_map(|project| {
                    let threads: Vec<ThreadShell> = active
                        .iter()
                        .filter(|t| t.project_id == project.id)
                        .cloned()
                        .collect();
                    // A project the user filtered to or pinned keeps a folder to start one in.
                    let keep = !scope.is_empty()
                        || (project.pinned_at.is_some() && project.archived_at.is_none());
                    if threads.is_empty() && !keep {
                        return None;
                    }
                    let collapsed = !self
                        .stores
                        .prefs
                        .read(cx)
                        .prefs
                        .project_expanded
                        .get(&project.id)
                        .copied()
                        .unwrap_or(true);
                    let show_all = !collapsed && self.show_all_folders.contains(&project.id);
                    let preview = if collapsed { 0 } else { FOLDER_PREVIEW };
                    let tail = &threads[preview.min(threads.len())..];
                    let hidden: Vec<ThreadShell> = tail
                        .iter()
                        .filter(|t| Some(t.id.as_str()) != route_key)
                        .cloned()
                        .collect();
                    let lists_all = show_all || hidden.is_empty();
                    let rows = if lists_all {
                        threads.clone()
                    } else {
                        let mut rows: Vec<ThreadShell> =
                            threads.iter().take(preview).cloned().collect();
                        rows.extend(route_only(tail, route_key));
                        rows
                    };
                    let can_show_less = show_all && !hidden.is_empty();
                    Some(Folder {
                        project,
                        collapsed,
                        rows,
                        hidden: if lists_all { Vec::new() } else { hidden },
                        can_show_less,
                    })
                })
                .collect::<Vec<_>>()
        });
        let has_folders = folders.as_ref().is_some_and(|f| !f.is_empty());
        let total = pinned.len() + active.len() + working.len() + snoozed.len() + settled.len();
        fn thread_items(threads: &[ThreadShell], section: Section) -> impl Iterator<Item = Item> + '_ {
            threads.iter().map(move |t| Item::Thread {
                key: t.id.clone(),
                section,
            })
        }
        let mut items = Vec::new();
        if has_folders || total > 0 {
            items.push(Item::Marker(Marker::PinnedHeader));
            items.extend(thread_items(&pinned, Section::Pinned));
            items.push(Item::Marker(Marker::PinnedDivider));
            items.push(Item::Marker(Marker::ActivePlaceholder));
            items.extend(thread_items(&active, Section::Active));
            if !working.is_empty() {
                items.push(Item::Marker(Marker::WorkingHeader));
                items.extend(thread_items(&visible_working, Section::Working));
            }
            if !snoozed.is_empty() {
                items.push(Item::Marker(Marker::SnoozedHeader));
                items.extend(thread_items(&visible_snoozed, Section::Snoozed));
            }
            items.push(Item::Marker(Marker::SettledHeader));
            items.push(Item::Marker(Marker::SettledPlaceholder));
            items.extend(thread_items(&rendered_settled, Section::Settled));
        }
        let mut ordered: Vec<String> = pinned.iter().map(|t| t.id.clone()).collect();
        match &folders {
            Some(folders) => {
                ordered.extend(folders.iter().flat_map(|f| f.rows.iter().map(|t| t.id.clone())))
            }
            None => ordered.extend(active.iter().map(|t| t.id.clone())),
        }
        for rows in [&visible_working, &visible_snoozed, &rendered_settled] {
            ordered.extend(rows.iter().map(|t| t.id.clone()));
        }
        let scope_names = scope
            .iter()
            .filter_map(|id| shell.project(id).map(|p| p.title.clone()))
            .collect();
        ListModel {
            multiline,
            working_shelf,
            sections,
            rendered_settled,
            hidden_settled,
            has_older: shell.older_settled.is_some(),
            folders,
            items,
            ordered,
            route,
            no_projects: shell.projects.is_empty(),
            scope_names,
        }
    }

    /// Releases a held drop once the server placed the row (`isOptimisticDropReleased`).
    pub(super) fn release_held(&mut self, cx: &mut Context<Self>) {
        let Some(held) = self.held.clone() else {
            return;
        };
        let now = chrono::Utc::now().timestamp_millis();
        let working_shelf = self.stores.prefs.read(cx).prefs.working_shelf && !self.folder_mode(cx);
        let shell = &self.stores.shell.read(cx).shell;
        let thread = shell
            .thread(&held.key)
            .filter(|t| t.is_listed())
            .cloned();
        let canonical = thread
            .as_ref()
            .map(|t| match t.section_with(now, working_shelf) {
                Section::Working => Section::Active,
                section => section,
            })
            .unwrap_or(Section::Active);
        let model = self.list_model(cx);
        let destination = if held.section == Section::Pinned {
            model.keys(Section::Pinned)
        } else {
            model.keys(Section::Active)
        };
        let shell = &self.stores.shell.read(cx).shell;
        let key_of = |key: &str| {
            let thread = shell.thread(key)?;
            if held.section == Section::Pinned {
                thread.pin_order_key.clone()
            } else {
                thread.active_order_key.clone()
            }
        };
        if logic::drop_released(&held, thread.as_ref(), canonical, &destination, key_of) {
            self.held = None;
            cx.notify();
        }
    }

    pub(super) fn toggle_folder(&mut self, project_id: &str, cx: &mut Context<Self>) {
        let id = project_id.to_owned();
        self.stores.prefs.update(cx, |prefs, cx| {
            prefs.update(
                |p| {
                    let open = p.project_expanded.get(&id).copied().unwrap_or(true);
                    if open {
                        p.project_expanded.insert(id, false);
                    } else {
                        p.project_expanded.remove(&id);
                    }
                },
                cx,
            )
        });
        cx.notify();
    }

    pub(super) fn render_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let now = chrono::Utc::now();
        let ctx = self.row_context(cx);
        let extra = theme::extra(cx);
        let muted = cx.theme().muted_foreground;
        let ring = Self::ring_color(cx);
        self.tree.begin(window);

        if !self.query.is_empty() {
            let ids = self.search_results(cx);
            let threads: Vec<ThreadShell> = {
                let shell = &self.stores.shell.read(cx).shell;
                ids.iter()
                    .filter_map(|id| shell.thread(id).cloned())
                    .collect()
            };
            let mut list = v_flex().gap_px();
            let mut ids = Vec::new();
            for thread in &threads {
                let section = thread.section(now.timestamp_millis());
                let look = RowLook {
                    in_search: true,
                    draggable: true,
                    file_over: self.file_over.as_deref() == Some(&thread.id),
                    ..RowLook::default()
                };
                list = list.child(div().py_0p5().child(self.render_row(
                    thread,
                    section,
                    Variant::Card,
                    &look,
                    now,
                    &ctx,
                    cx,
                )));
                ids.push(Some(Item::Thread {
                    key: thread.id.clone(),
                    section,
                }));
                if let Some(m) = self.matches.iter().find(|m| m.thread_id == thread.id) {
                    ids.push(None);
                    list = list.child(
                        div()
                            .px(px(10.))
                            .pb_1()
                            .tw_xs()
                            .text_color(extra.sidebar_secondary_label)
                            .line_clamp(2)
                            .child(m.snippet.clone()),
                    );
                }
            }
            let empty = if self.searching {
                Some(t("Searching thread messages…"))
            } else if self.search_failed {
                Some(t("Couldn't search thread messages"))
            } else if threads.is_empty() {
                Some(t("No threads found"))
            } else {
                None
            };
            let list = list.when_some(empty, |list, text| {
                list.child(div().px_2().py_3().tw_sm().text_color(muted).child(text))
            });
            self.tree.finish(window, cx);
            return self.track_list(list, ids, cx).into_any_element();
        }

        let model = self.list_model(cx);
        self.last_ordered = model.ordered.clone();
        let mut list = v_flex().gap_px().min_h_full();
        let mut ids: Vec<Option<Item>> = Vec::new();
        let listed = model.count(Section::Pinned)
            + model.count(Section::Active)
            + model.count(Section::Working)
            + model.count(Section::Snoozed);
        let settled = model.count(Section::Settled);
        let has_folders = model.folders.as_ref().is_some_and(|f| !f.is_empty());
        // A scope can hide every active thread; say so even when its project has settled ones.
        if !has_folders && listed == 0 && (settled == 0 || !model.scope_names.is_empty()) {
            ids.push(None);
            list = list.child(self.render_empty(
                model.no_projects,
                &model.scope_names,
                settled > 0,
                cx,
            ));
        }
        let drag = self.drag_layout(&model);
        let sequence: Vec<Item> = match &drag {
            Some(DragLayout {
                projected: Some(projected),
                ..
            }) => projected.clone(),
            _ => model.items.clone(),
        };
        let projected = drag.as_ref().is_some_and(|d| d.projected.is_some());
        let from = drag.as_ref().map(|d| d.source);
        let target = drag.as_ref().and_then(|d| d.target);
        let mut first_shelf = true;
        for item in &sequence {
            match item {
                Item::Thread { key, section } => {
                    if model.folders.is_some() && *section == Section::Active {
                        continue;
                    }
                    let own = model.section_of(key).unwrap_or(*section);
                    if model.thread(key).is_some() {
                        self.declare_thread(key, own, None, cx);
                    }
                    if drag.as_ref().is_some_and(|d| d.floating.is_some() && d.key == *key) {
                        // The dragged row's slot, sized for where it lands.
                        let height = if projected {
                            if matches!(section, Section::Snoozed | Section::Settled) {
                                SLIM_HEIGHT
                            } else {
                                CARD_HEIGHT
                            }
                        } else {
                            self.drag_source_height()
                        };
                        ids.push(Some(item.clone()));
                        list = list.child(div().flex_none().h(px(height)));
                        continue;
                    }
                    let Some(thread) = model.thread(key).cloned() else {
                        continue;
                    };
                    // A row keeps the look of the section it is in, even projected elsewhere.
                    ids.push(Some(item.clone()));
                    list = list.child(self.render_list_row(&thread, own, None, &model, now, &ctx, cx));
                }
                Item::Marker(Marker::ActivePlaceholder) if model.folders.is_some() => {
                    ids.push(Some(item.clone()));
                    list = list.child(div().h_0().mb(px(-1.)));
                    for folder in model.folders.iter().flatten() {
                        ids.push(None);
                        let folder_row = tree::folder_id(&folder.project.id);
                        self.tree.declare(
                            NavRow {
                                id: folder_row.clone(),
                                parent: None,
                                expanded: Some(!folder.collapsed),
                                kind: RowKind::Folder(folder.project.id.clone()),
                            },
                            cx,
                        );
                        list = list.child(self.render_folder_header(folder, cx));
                        for thread in &folder.rows {
                            self.declare_thread(&thread.id, Section::Active, Some(&folder_row), cx);
                            ids.push(Some(Item::Thread {
                                key: thread.id.clone(),
                                section: Section::Active,
                            }));
                            let variant = if model.multiline {
                                Variant::FolderMultiline
                            } else {
                                Variant::Folder
                            };
                            list = list.child(self.render_list_row(
                                thread,
                                Section::Active,
                                Some(variant),
                                &model,
                                now,
                                &ctx,
                                cx,
                            ));
                        }
                        let show_more = !folder.collapsed && !folder.hidden.is_empty();
                        if show_more || folder.can_show_less {
                            ids.push(None);
                            let id = folder.project.id.clone();
                            let label = if show_more {
                                show_count_more(folder.hidden.len())
                            } else {
                                t("Show less")
                            };
                            let more = format!("{folder_row}:more");
                            self.tree.declare(
                                NavRow {
                                    id: more.clone(),
                                    parent: Some(folder_row.clone()),
                                    expanded: None,
                                    kind: RowKind::Other,
                                },
                                cx,
                            );
                            let row = reveal_row(
                                SharedString::from(format!("folder-more-{id}")),
                                label,
                                !show_more,
                                cx,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.show_all_folders.remove(&id) {
                                    this.show_all_folders.insert(id.clone());
                                }
                                cx.notify();
                            }));
                            list = list.child(self.tree.focusable(row, &more, 6., ring.opacity(0.5)));
                        }
                    }
                }
                Item::Marker(marker) => {
                    let shelf = logic::is_shelf_header(item);
                    if let Some(section) = shelf_of(*marker) {
                        self.tree.declare(
                            NavRow {
                                id: tree::shelf_id(section),
                                parent: None,
                                expanded: Some(self.expanded_shelves.contains(&section)),
                                kind: RowKind::Other,
                            },
                            cx,
                        );
                    }
                    let element = self.render_marker(
                        *marker,
                        &model,
                        projected,
                        from,
                        target,
                        shelf && first_shelf,
                        cx,
                    );
                    if shelf {
                        first_shelf = false;
                    }
                    ids.push(Some(item.clone()));
                    list = list.child(element);
                }
            }
        }
        if self.expanded_shelves.contains(&Section::Settled)
            && (model.hidden_settled > 0 || model.has_older)
        {
            let remaining = model.hidden_settled;
            let label = if self.loading_older {
                t("Loading")
            } else if remaining > 0 {
                show_count_more(remaining.min(SETTLED_PAGE))
            } else {
                t("Show more")
            };
            ids.push(None);
            self.tree.declare(
                NavRow {
                    id: "settled:more".into(),
                    parent: Some(tree::shelf_id(Section::Settled)),
                    expanded: None,
                    kind: RowKind::Other,
                },
                cx,
            );
            let row = reveal_row("show-more-settled", label, false, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    if remaining > 0 {
                        this.settled_visible += SETTLED_PAGE;
                        cx.notify();
                    } else {
                        this.load_older_settled(cx);
                    }
                },
            ));
            list = list.child(self.tree.focusable(row, "settled:more", 6., ring.opacity(0.5)));
        }
        if let Some(DragLayout {
            floating: Some(top),
            key,
            verb,
            ..
        }) = &drag
            && let Some(thread) = model.thread(key).cloned()
        {
            let own = model.section_of(key).unwrap_or(Section::Active);
            let look = RowLook {
                floating: Some(*verb),
                over_pinned: target == Some(Section::Pinned),
                selected: self.selection.contains(key),
                ..RowLook::default()
            };
            let variant = Variant::of(own, None);
            let row = self.render_row(&thread, own, variant, &look, now, &ctx, cx);
            list = list.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(*top))
                    .when(variant == Variant::Card, |d| d.py_0p5())
                    .child(row),
            );
        }
        self.tree.finish(window, cx);
        let list = list
            .track_focus(&self.tree.list)
            .capture_key_down(cx.listener(Self::tree_key_down))
            .capture_key_up(cx.listener(Self::tree_key_up));
        let list = self.track_list(list, ids, cx);
        if drag.is_none() {
            return list.into_any_element();
        }
        // Projected rows open labels and slots; like the web's `after:-bottom-30`, the scroll
        // range grows by 120px, so the shelves at the bottom can scroll up to the dragged row.
        let viewport = self.frame.borrow().viewport.size.height;
        v_flex()
            .child(list.min_h(viewport))
            .child(div().flex_none().h(px(120.)))
            .into_any_element()
    }

    /// A thread row the keys reach, in its shelf or folder.
    fn declare_thread(&mut self, key: &str, section: Section, folder: Option<&str>, cx: &App) {
        let parent = folder.map(str::to_owned).or_else(|| {
            matches!(section, Section::Working | Section::Snoozed | Section::Settled)
                .then(|| tree::shelf_id(section))
        });
        self.tree.declare(
            NavRow {
                id: key.to_owned(),
                parent,
                expanded: None,
                kind: RowKind::Thread,
            },
            cx,
        );
    }

    /// One row of the main list, with what the sidebar's state says about it.
    #[allow(clippy::too_many_arguments)]
    fn render_list_row(
        &self,
        thread: &ThreadShell,
        section: Section,
        variant: Option<Variant>,
        model: &ListModel,
        now: chrono::DateTime<chrono::Utc>,
        ctx: &RowContext,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let variant = variant.unwrap_or(Variant::of(section, None));
        let sweep = self
            .sweep
            .as_ref()
            .filter(|s| s.started && s.keys.contains(&thread.id))
            .map(|s| s.verb);
        let config_loaded = !self.stores.config.read(cx).config.raw.is_null();
        let look = RowLook {
            selected: self.selection.contains(&thread.id),
            sweep,
            jump: self.jump_label(&thread.id, model, cx),
            file_over: self.file_over.as_deref() == Some(&thread.id),
            draggable: config_loaded
                && self.held.is_none()
                && self.renaming.as_ref().is_none_or(|(id, _)| *id != thread.id),
            ..RowLook::default()
        };
        let row = self.render_row(thread, section, variant, &look, now, ctx, cx);
        if variant == Variant::Card {
            div().py_0p5().child(row).into_any_element()
        } else {
            row
        }
    }

    /// Records where the list and its items were laid out, for drags and sweeps.
    fn track_list(&self, list: Div, ids: Vec<Option<Item>>, cx: &mut Context<Self>) -> Div {
        let frame = self.frame.clone();
        let scroll = self.scroll.clone();
        list.relative()
            .on_children_prepainted(move |bounds, _, _| {
                let mut frame = frame.borrow_mut();
                // The list has no padding: its first child sits at its top, and its widest
                // children span it (markers are inset 2px).
                let Some(first) = bounds.first() else {
                    frame.rects.clear();
                    return;
                };
                let left = bounds.iter().map(|b| b.left()).fold(first.left(), |a, b| a.min(b));
                let right = bounds.iter().map(|b| b.right()).fold(first.right(), |a, b| a.max(b));
                let top = first.top();
                frame.list = Bounds::new(point(left, top), size(right - left, px(0.)));
                frame.scroll_y = scroll.offset().y;
                frame.rects = ids
                    .iter()
                    .zip(bounds)
                    .filter_map(|(id, b)| {
                        Some((id.clone()?, Bounds::new(point(b.left(), b.top() - top), b.size)))
                    })
                    .collect();
            })
            .on_drag_move::<ExternalPaths>(cx.listener(
                |this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    let position = event.event.position;
                    let over = if event.bounds.contains(&position) {
                        this.row_at(position)
                    } else {
                        None
                    };
                    if this.file_over != over {
                        this.file_over = over;
                        cx.notify();
                    }
                },
            ))
            .on_file_drop_exit(cx.listener(|this, _, _, cx| {
                if this.file_over.take().is_some() {
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let over = this.file_over.take();
                if let Some(thread_id) = over.or_else(|| this.row_at(window.mouse_position())) {
                    cx.emit(SidebarEvent::DropFiles {
                        thread_id,
                        paths: paths.paths().to_vec(),
                    });
                }
                cx.notify();
            }))
    }

    /// The thread row under a window position, from the last frame.
    pub(super) fn row_at(&self, position: Point<Pixels>) -> Option<String> {
        let frame = self.frame.borrow();
        let top = frame.list.top();
        frame.rects.iter().find_map(|(item, bounds)| match item {
            Item::Thread { key, .. }
                if position.y - top >= bounds.top() && position.y - top < bounds.bottom() =>
            {
                Some(key.clone())
            }
            _ => None,
        })
    }

    /// `SidebarDragBoundary`, `SidebarSectionPlaceholder` and `SidebarSectionHeader`.
    #[allow(clippy::too_many_arguments)]
    fn render_marker(
        &self,
        marker: Marker,
        model: &ListModel,
        projected: bool,
        from: Option<Section>,
        target: Option<Section>,
        first_shelf: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let primary = theme.primary;
        let dragging = from.is_some();
        match marker {
            Marker::PinnedHeader | Marker::PinnedDivider => {
                let section = if marker == Marker::PinnedHeader {
                    Section::Pinned
                } else {
                    Section::Active
                };
                let label = section.title();
                let drop_target = target == Some(section);
                let slot = div()
                    .relative()
                    .mx_0p5()
                    .map(|d| if projected { d.h(px(LABEL_HEIGHT)) } else { d.h_0().mb(px(-1.)) });
                slot.when(dragging, |d| {
                    d.child(
                        h_flex()
                            .absolute()
                            .left_2()
                            .right_2()
                            .top_1()
                            .h_4()
                            .gap_2()
                            .child(
                                div()
                                    .flex_none()
                                    .tw_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if drop_target {
                                        primary
                                    } else {
                                        theme.sidebar_foreground.opacity(0.8)
                                    })
                                    .child(label),
                            )
                            .child(div().h_px().flex_1().bg(if drop_target {
                                primary.opacity(0.5)
                            } else {
                                theme.sidebar_foreground.opacity(0.25)
                            })),
                    )
                })
                .into_any_element()
            }
            Marker::ActivePlaceholder | Marker::SettledPlaceholder => {
                let section = if marker == Marker::ActivePlaceholder {
                    Section::Active
                } else {
                    Section::Settled
                };
                let rendered = if section == Section::Active {
                    model.count(Section::Active)
                } else {
                    model.rendered_settled.len()
                };
                let show = from.is_some_and(|from| {
                    rendered == 0
                        || (from == section
                            && rendered == 1
                            && target.is_some_and(|t| t != section))
                });
                let drop_target = target == Some(section);
                let label = section.title();

                div()
                    .relative()
                    .mx_0p5()
                    .map(|d| if projected { d.h(px(SLIM_HEIGHT)) } else { d.h_0().mb(px(-1.)) })
                    .when(show, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .top_0()
                                .h(px(SLIM_HEIGHT))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .border_1()
                                .border_dashed()
                                .tw_xs()
                                .map(|d| {
                                    if drop_target {
                                        d.border_color(primary.opacity(0.4))
                                            .bg(primary.opacity(0.05))
                                            .text_color(primary)
                                    } else {
                                        d.border_color(theme.sidebar_foreground.opacity(0.25))
                                            .text_color(theme.sidebar_foreground.opacity(0.8))
                                    }
                                })
                                .child(label),
                        )
                    })
                    .into_any_element()
            }
            Marker::WorkingHeader | Marker::SnoozedHeader | Marker::SettledHeader => {
                let section = match marker {
                    Marker::WorkingHeader => Section::Working,
                    Marker::SnoozedHeader => Section::Snoozed,
                    _ => Section::Settled,
                };
                let count = model.count(section);
                let tone = if section == Section::Settled && target == Some(Section::Settled) {
                    Tone::Accent
                } else if section == Section::Settled && dragging {
                    Tone::Emphasized
                } else {
                    Tone::Muted
                };
                self.render_shelf_header(section, count, first_shelf, tone, cx)
                    .into_any_element()
            }
        }
    }

    /// `SidebarProjectFolderHeader`: the project's icon and name, a status dot for hidden
    /// threads that need you, their count while closed, and a new-thread button on hover.
    fn render_folder_header(&self, folder: &Folder, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let project = folder.project.clone();
        let id = project.id.clone();
        let dot = logic::folder_dot(&folder.hidden).map(|dot| match dot {
            logic::FolderDot::Attention => extra.warning,
            logic::FolderDot::Failed => theme.danger,
            logic::FolderDot::Unread => rgb(0x00bc7d).into(),
            logic::FolderDot::Working => rgb(0x2b7fff).into(),
        });
        let count = (folder.collapsed && !folder.hidden.is_empty()).then_some(folder.hidden.len());
        // Read from state rather than group-hover styles: the slot's width follows the hover.
        let hovered = self.hovered_folder.as_deref() == Some(id.as_str());
        let toggle_id = id.clone();
        let menu_id = id.clone();
        let new_id = id.clone();
        let hover_id = id.clone();
        let header = h_flex()
            .id(SharedString::from(format!("folder-row-{id}")))
            .relative()
            .h(px(32.))
            .w_full()
            .px(px(10.))
            .gap(px(10.))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|d| d.bg(extra.row_hover))
            .child(project_badge(&project.title, 16., cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.sidebar_foreground.opacity(0.9))
                    .child(project.title.clone()),
            )
            .children(dot.map(|color| div().size(px(6.)).flex_none().rounded_full().bg(color)))
            // Widens to the new-thread button while it shows; empty, it gives back its gap.
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_end()
                    .when(hovered, |d| d.min_w(px(16.)))
                    .when(count.is_none() && !hovered, |d| d.ml(px(-10.)))
                    .children(count.map(|count| {
                        div()
                            .tw_xs()
                            .text_color(extra.sidebar_muted)
                            .when(hovered, |d| d.invisible())
                            .child(count.to_string())
                    })),
            )
            .child(
                lucide(if folder.collapsed {
                    Lucide::ChevronRight
                } else {
                    Lucide::ChevronDown
                })
                .size(px(12.))
                .flex_none()
                .text_color(extra.sidebar_muted),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_folder(&toggle_id, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.show_project_menu(&menu_id, event.position, window, cx);
                }),
            );
        // `rounded-(--control-radius)`, ringed while the keyboard is on it.
        let header = self.tree.focusable(header, &tree::folder_id(&id), 8., Self::ring_color(cx));
        let new_thread = h_flex()
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(24.))
            .when(!hovered, |d| d.invisible())
            .child(
                icon_button(
                    SharedString::from(format!("folder-new-{id}")),
                    Lucide::SquarePen,
                    24.,
                    14.,
                    cx,
                )
                .tooltip(tip(t_text("New thread in {1}", &[&project.title], None)))

                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.new_thread_in(&new_id, cx);
                })),
            );
        div()
            .id(SharedString::from(format!("folder-{id}")))
            .relative()
            .mt_2()
            .child(header)
            .child(new_thread)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                let next = hovered.then(|| hover_id.clone());
                if *hovered || this.hovered_folder.as_deref() == Some(hover_id.as_str()) {
                    this.hovered_folder = next;
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    pub(super) fn new_thread_in(&mut self, project_id: &str, cx: &mut Context<Self>) {
        self.selection.clear();
        self.stores.navigate(
            Route::Draft {
                project_id: Some(project_id.to_owned()),
            },
            cx,
        );
    }
}

/// The shelf a marker heads.
fn shelf_of(marker: Marker) -> Option<Section> {
    match marker {
        Marker::WorkingHeader => Some(Section::Working),
        Marker::SnoozedHeader => Some(Section::Snoozed),
        Marker::SettledHeader => Some(Section::Settled),
        _ => None,
    }
}

/// `REVEAL_ROW_CLASS_NAME`: Show more and Show less under a shelf or folder.
fn reveal_row(
    id: impl Into<SharedString>,
    label: String,
    flipped: bool,
    cx: &App,
) -> Stateful<Div> {
    let extra = theme::extra(cx);
    let foreground = cx.theme().sidebar_foreground;
    let hover = extra.row_hover;
    h_flex()
        .id(id.into())
        .h(px(SLIM_HEIGHT))
        .flex_none()
        .px(px(10.))
        .gap(px(10.))
        .rounded(px(6.))
        .cursor_pointer()
        .tw_sm()
        .text_color(extra.sidebar_muted)
        .hover(move |row| row.bg(hover).text_color(foreground))
        .child(
            lucide(if flipped {
                Lucide::ChevronUp
            } else {
                Lucide::ChevronDown
            })
            .size(px(16.))
            .flex_none(),
        )
        .child(label)
}

/// `CollapsibleSectionHeader`'s tones.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    Muted,
    Emphasized,
    Accent,
}

/// A drop held where it landed, applied to the sections (`partitionSidebarThreads`).
fn apply_held(
    sections: &mut HashMap<Section, Vec<ThreadShell>>,
    held: &logic::HeldDrop,
    working_shelf: bool,
    sort: ActiveSort,
) {
    let mut canonical = None;
    for threads in sections.values_mut() {
        if let Some(index) = threads.iter().position(|t| t.id == held.key) {
            canonical = Some(threads.remove(index));
        }
    }
    let Some(thread) = canonical else { return };
    let mut projected = logic::apply_drop(
        &thread,
        held.section,
        &held.occurred_at,
        held.assigned.get(&held.key).map(String::as_str),
    );
    if !held.clears_snooze {
        projected.snoozed_at = thread.snoozed_at.clone();
        projected.snoozed_until = thread.snoozed_until.clone();
    }
    let section = match held.section {
        Section::Pinned => Section::Pinned,
        Section::Settled => Section::Settled,
        _ if working_shelf && projected.is_working() && projected.pending_runtime_request.is_none() => {
            Section::Working
        }
        _ => Section::Active,
    };
    let bucket = sections.entry(section).or_default();
    bucket.push(projected);
    sort_section(section, bucket, sort);
    if let Some(order) = &held.order
        && matches!(section, Section::Pinned | Section::Active)
    {
        let threads = std::mem::take(bucket);
        *bucket = logic::order_by_preferred(threads, order, |t| t.id.as_str());
    }
}

/// What a drag changes in the list's layout.
pub(super) struct DragLayout {
    pub key: String,
    pub source: Section,
    pub target: Option<Section>,
    pub verb: Option<logic::DropVerb>,
    /// The sections as the drop would leave them; `None` keeps them in place.
    pub projected: Option<Vec<Item>>,
    /// The dragged row's top, in content coordinates, while it follows the pointer.
    pub floating: Option<f32>,
}

pub(super) type FrameCell = std::rc::Rc<RefCell<Frame>>;

/// The reveal row under a folder or the settled shelf.
fn show_count_more(count: usize) -> String {
    t_with(
        "{count, plural, one {Show {count} more} other {Show {count} more}}",
        &[("count", &crate::i18n::number(count))],
    )
}
