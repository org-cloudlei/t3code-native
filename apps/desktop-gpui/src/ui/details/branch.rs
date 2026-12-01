//! The ref picker (`BranchPicker.tsx`) and what picking does (`BranchToolbarBranchSelector.tsx`):
//! switch the checkout to a ref, create one, or, for a new worktree, pick its base.

use crate::i18n::t;
use crate::i18n::t_jsx;
use super::store::{self, Hold};
use super::workspace;
use crate::client::new_id;
use crate::model::vcs::{
    self, EnvMode, PickerItem, VcsRef, VcsStatus, confirmed_ref, local_name_from_remote,
    picker_items, ref_badge, ref_status_text, sanitize_new_ref_name, selection_target,
};
use crate::state::{Route, Stores, ToastKind};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{self, Input, InputEvent, InputState};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::rc::Rc;

/// `BranchPicker`'s list cap (`max-h-56`).
const LIST_MAX_HEIGHT: f32 = 224.;
/// The toolbar popup's `w-80`.
const TOOLBAR_WIDTH: f32 = 320.;

/// Whose branch the picker changes.
#[derive(Clone, Debug, PartialEq)]
pub enum Owner {
    Thread {
        id: String,
        branch: Option<String>,
        worktree: Option<String>,
        /// A running turn: moving it to another worktree is blocked.
        live: bool,
    },
    Draft {
        project_id: String,
    },
}

/// What the open thread or draft picks refs for.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// `branchCwd`: the active worktree, else the project folder.
    pub cwd: String,
    pub project_cwd: String,
    /// The project checkout's root, once its status has loaded.
    pub checkout_root: Option<String>,
    pub active_worktree: Option<String>,
    pub env_mode: EnvMode,
    /// A new-worktree draft picks its base instead of switching anything.
    pub selecting_base: bool,
    pub start_from_origin: bool,
    pub owner: Owner,
    /// `resolvedActiveBranch`.
    pub value: Option<String>,
    /// The status's branch, which a hold replaces.
    pub status_branch: Option<String>,
}

impl Target {
    /// The open thread's or draft's target, read from the stores.
    pub fn resolve(stores: &Stores, status: Option<&VcsStatus>, cx: &App) -> Option<Self> {
        let shell = &stores.shell.read(cx).shell;
        let (project, owner, active_worktree, thread_branch, env_mode) =
            match stores.nav.read(cx).view() {
                Route::Thread(id) => {
                    let thread = shell.thread(id)?;
                    let project = shell.project(&thread.project_id)?;
                    let mode = if thread.worktree_path.is_some() {
                        EnvMode::Worktree
                    } else {
                        EnvMode::Local
                    };
                    (
                        project,
                        Owner::Thread {
                            id: thread.id.clone(),
                            branch: thread.branch.clone(),
                            worktree: thread.worktree_path.clone(),
                            live: thread.is_live(),
                        },
                        thread.worktree_path.clone(),
                        thread.branch.clone(),
                        mode,
                    )
                }
                Route::Draft { .. } => {
                    let project_id = workspace::draft_project(stores, cx)?;
                    let project = shell.project(&project_id)?;
                    let draft = workspace::draft(&project_id, cx);
                    let mode = workspace::env_mode(stores, &project_id, cx);
                    (
                        project,
                        Owner::Draft {
                            project_id: project_id.clone(),
                        },
                        draft.worktree_path.clone(),
                        draft.branch.clone(),
                        mode,
                    )
                }
                Route::Settings | Route::Page(_) => return None,
            };
        let project_cwd = project.workspace_root.clone();
        if project_cwd.is_empty() {
            return None;
        }
        let cwd = active_worktree.clone().unwrap_or_else(|| project_cwd.clone());
        let status_branch = status.and_then(|s| s.ref_name.clone());
        let canonical = vcs::branch_value(
            env_mode,
            active_worktree.as_deref(),
            thread_branch.as_deref(),
            status_branch.as_deref(),
        );
        let held = store::entity(cx)
            .and_then(|s| s.read(cx).shown_branch(&cwd, status_branch.as_deref()));
        let selecting_base = matches!(owner, Owner::Draft { .. })
            && env_mode == EnvMode::Worktree
            && active_worktree.is_none();
        let start_from_origin = match &owner {
            Owner::Draft { project_id } => workspace::start_from_origin(stores, project_id, cx),
            Owner::Thread { .. } => false,
        };
        Some(Self {
            checkout_root: status
                .filter(|_| active_worktree.is_none())
                .and_then(|s| s.root_path.clone()),
            cwd,
            project_cwd,
            active_worktree,
            env_mode,
            selecting_base,
            start_from_origin,
            owner,
            value: held.unwrap_or(canonical),
            status_branch,
        })
    }

    /// `resolveBranchTriggerLabel`.
    pub fn label(&self, cx: &App) -> String {
        let listed = store::entity(cx).and_then(|s| {
            let value = self.value.as_deref()?;
            s.read(cx)
                .refs(&self.cwd)?
                .page
                .as_ref()?
                .refs
                .iter()
                .find(|r| r.name == value)
                .map(|r| r.is_remote)
        });
        vcs::trigger_label(
            self.env_mode,
            self.active_worktree.as_deref(),
            self.value.as_deref(),
            listed,
            self.start_from_origin,
        )
    }

    /// The trigger is disabled until the first refs load and while a switch runs.
    pub fn disabled(&self, cx: &App) -> bool {
        store::entity(cx).is_some_and(|s| {
            let s = s.read(cx);
            s.switching(&self.cwd)
                || s.refs(&self.cwd)
                    .is_some_and(|list| list.loading && list.page.is_none())
        })
    }
}

/// Loads a checkout's refs the first time a picker for it shows, as the web's mounted
/// selector does, and fills in a new worktree's base once they arrive
/// (`resolveDefaultWorktreeBaseBranch`).
pub fn prime(stores: &Stores, target: &Target, cx: &mut App) {
    let Some(git) = store::entity(cx) else { return };
    let list = git.read(cx).refs(&target.cwd).cloned();
    if list.is_none() {
        store::load_refs(stores, &target.cwd, "", cx);
        return;
    }
    store::settle_hold(&target.cwd, target.status_branch.as_deref(), cx);
    if let (Owner::Draft { project_id }, true, None) =
        (&target.owner, target.selecting_base, &target.value)
        && let Some(base) = list
            .and_then(|l| l.page.filter(|_| l.query.is_empty() && !l.loading))
            .and_then(|page| vcs::default_worktree_base(&page.refs))
    {
        workspace::update_draft(project_id, |d| d.branch = Some(base), cx);
    }
}

/// `isWorktreeChangeBlocked`.
fn blocked(target: &Target, next_worktree: Option<&str>) -> bool {
    match &target.owner {
        Owner::Thread { worktree, live, .. } => *live && next_worktree != worktree.as_deref(),
        Owner::Draft { .. } => false,
    }
}

const BLOCKED: &str = "Stop the current turn to switch worktrees.";

/// `setThreadBranch`: the thread's metadata, or the draft's context.
fn set_branch(
    stores: &Stores,
    target: &Target,
    branch: Option<String>,
    worktree: Option<String>,
    cx: &mut App,
) -> bool {
    if blocked(target, worktree.as_deref()) {
        stores.toast(ToastKind::Warning, t(BLOCKED), None, Some(5), cx);
        return false;
    }
    match &target.owner {
        Owner::Thread { id, .. } => {
            stores.dispatch(json!({
                "type": "thread.metadata.update",
                "commandId": new_id(),
                "threadId": id,
                "branch": branch,
                "worktreePath": worktree,
            }));
        }
        Owner::Draft { project_id } => {
            let mode = vcs::env_mode_after_branch_change(
                worktree.as_deref(),
                target.active_worktree.as_deref(),
                target.env_mode,
            );
            workspace::update_draft(
                project_id,
                |d| {
                    d.branch = branch;
                    d.worktree_path = worktree;
                    d.env_mode = Some(mode);
                },
                cx,
            );
        }
    }
    true
}

/// `selectBranch`.
fn select(stores: &Stores, target: Target, listed: VcsRef, cx: &mut App) {
    if target.selecting_base {
        if let Owner::Draft { project_id } = &target.owner {
            let name = listed.name.clone();
            workspace::update_draft(project_id, |d| d.branch = Some(name), cx);
        }
        return;
    }
    let stores = stores.clone();
    let confirm = listed.worktree_path.clone().map(|worktree| {
        stores.client.call_with_reply(
            "vcs.listRefs",
            json!({"cwd": worktree, "query": listed.name, "refKind": "local", "limit": 1}),
        )
    });
    cx.spawn(async move |cx| {
        let r = match confirm {
            Some(reply) => {
                let fresh = match reply.recv().await {
                    Ok(Ok(value)) => Some(vcs::RefPage::parse(&value)),
                    _ => None,
                };
                confirmed_ref(&listed, fresh.as_ref())
            }
            None => listed,
        };
        cx.update(|cx| switch_to(&stores, &target, r, cx));
    })
    .detach();
}

fn switch_to(stores: &Stores, target: &Target, r: VcsRef, cx: &mut App) {
    let selection = selection_target(
        &target.project_cwd,
        target.checkout_root.as_deref(),
        target.active_worktree.as_deref(),
        &r,
    );
    if blocked(target, selection.next_worktree_path.as_deref()) {
        return;
    }
    if selection.reuse_existing_worktree && !selection.stays_in_active_checkout {
        set_branch(
            stores,
            target,
            Some(r.name.clone()),
            selection.next_worktree_path.clone(),
            cx,
        );
        return;
    }
    let selected = if r.is_remote {
        local_name_from_remote(&r.name, r.remote_name.as_deref())
    } else {
        r.name.clone()
    };
    let checkout = selection.checkout_cwd.clone();
    store::set_switching(&target.cwd, Some(Some(selected.clone())), cx);
    let reply = stores.client.call_with_reply(
        "vcs.switchRef",
        json!({"cwd": checkout, "refName": r.name}),
    );
    let (stores, target) = (stores.clone(), target.clone());
    cx.spawn(async move |cx| {
        let result = reply.recv().await;
        cx.update(|cx| {
            store::set_switching(&target.cwd, None, cx);
            match result {
                Ok(Ok(value)) => {
                    let next = if r.is_remote {
                        value
                            .get("refName")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .unwrap_or(selected)
                    } else {
                        selected
                    };
                    if set_branch(
                        &stores,
                        &target,
                        Some(next.clone()),
                        selection.next_worktree_path.clone(),
                        cx,
                    ) {
                        store::set_hold(
                            &target.cwd,
                            Some(Hold {
                                branch: next,
                                replaces: target.status_branch.clone(),
                            }),
                            cx,
                        );
                    }
                }
                Ok(Err(error)) => stores.toast(
                    ToastKind::Error,
                    t("Failed to switch ref."),
                    Some(vcs::branch_error_message(&error).into()),
                    Some(5),
                    cx,
                ),
                Err(_) => {}
            }
            store::load_refs(&stores, &target.cwd, "", cx);
        });
    })
    .detach();
}

/// `createRef`: creates the ref from what was typed and checks it out.
fn create(stores: &Stores, target: Target, raw: &str, cx: &mut App) {
    let name = sanitize_new_ref_name(raw);
    if name.is_empty() {
        return;
    }
    store::set_switching(&target.cwd, Some(Some(name.clone())), cx);
    let reply = stores.client.call_with_reply(
        "vcs.createRef",
        json!({"cwd": target.cwd, "refName": name, "switchRef": true}),
    );
    let stores = stores.clone();
    cx.spawn(async move |cx| {
        let result = reply.recv().await;
        cx.update(|cx| {
            store::set_switching(&target.cwd, None, cx);
            match result {
                Ok(Ok(value)) => {
                    let next = value
                        .get("refName")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .unwrap_or(name);
                    if set_branch(
                        &stores,
                        &target,
                        Some(next.clone()),
                        target.active_worktree.clone(),
                        cx,
                    ) {
                        store::set_hold(
                            &target.cwd,
                            Some(Hold {
                                branch: next,
                                replaces: target.status_branch.clone(),
                            }),
                            cx,
                        );
                    }
                }
                Ok(Err(error)) => stores.toast(
                    ToastKind::Error,
                    t("Failed to create and switch ref."),
                    Some(vcs::branch_error_message(&error).into()),
                    Some(5),
                    cx,
                ),
                Err(_) => {}
            }
            store::load_refs(&stores, &target.cwd, "", cx);
        });
    })
    .detach();
}

/// The picker's state that outlives a frame.
struct PickerState {
    search: Entity<InputState>,
    query: String,
    highlighted: usize,
    open: bool,
    cwd: String,
    scroll: ScrollHandle,
    _search: Subscription,
}

impl PickerState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search refs...")));
        let subscription = cx.subscribe(&search, |this, search, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                let query = search.read(cx).value().to_string();
                if query != this.query {
                    this.query = query.clone();
                    this.highlighted = 0;
                    this.scroll.set_offset(point(px(0.), px(0.)));
                    let stores = Stores::get(cx);
                    let cwd = this.cwd.clone();
                    cx.defer(move |cx| store::load_refs(&stores, &cwd, query.trim(), cx));
                    cx.notify();
                }
            }
        });
        Self {
            search,
            query: String::new(),
            highlighted: 0,
            open: false,
            cwd: String::new(),
            scroll: ScrollHandle::new(),
            _search: subscription,
        }
    }
}

/// One frame of the open picker, shared by its listeners.
#[derive(Clone)]
struct Frame {
    stores: Stores,
    target: Target,
    state: Entity<PickerState>,
    items: Rc<Vec<PickerItem>>,
    refs: Rc<Vec<VcsRef>>,
}

impl Frame {
    fn pick(&self, index: usize, popover: &Entity<PopoverState>, window: &mut Window, cx: &mut App) {
        let Some(item) = self.items.get(index).cloned() else {
            return;
        };
        popover.update(cx, |state, cx| state.dismiss(window, cx));
        match item {
            PickerItem::Create(raw) => create(&self.stores, self.target.clone(), &raw, cx),
            PickerItem::Ref(name) => {
                if let Some(r) = self.refs.iter().find(|r| r.name == name).cloned() {
                    select(&self.stores, self.target.clone(), r, cx);
                }
            }
        }
    }

    fn step(&self, delta: isize, cx: &mut App) {
        let count = self.items.len();
        if count == 0 {
            return;
        }
        self.state.update(cx, |state, cx| {
            let next = (state.highlighted as isize + delta).clamp(0, count as isize - 1) as usize;
            state.highlighted = next;
            state.scroll.scroll_to_item(next);
            cx.notify();
        });
        // Paging continues as the highlight nears the end (`onEndReachedThreshold`).
        let highlighted = self.state.read(cx).highlighted;
        if highlighted + 5 >= count {
            store::load_next(&self.stores, &self.target.cwd, cx);
        }
    }
}

/// Draws the trigger given whether the popup is open and whether the trigger is disabled.
type TriggerFn = Box<dyn FnOnce(bool, bool, &App) -> AnyElement>;

/// `BranchPicker` around a trigger, opening under it in the card or above it on the strip.
#[derive(IntoElement)]
pub struct BranchPicker {
    id: SharedString,
    target: Target,
    /// The card's row width, or `None` on the composer strip.
    panel_width: Option<f32>,
    trigger: TriggerFn,
}

impl BranchPicker {
    /// `trigger` draws the control given whether the popup is open and whether it is disabled.
    pub fn new(
        id: impl Into<SharedString>,
        target: Target,
        panel_width: Option<f32>,
        trigger: impl FnOnce(bool, bool, &App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            target,
            panel_width,
            trigger: Box::new(trigger),
        }
    }
}

/// The trigger, given the popup's open state; it holds its fill while open.
#[derive(IntoElement)]
struct Trigger {
    build: TriggerFn,
    open: bool,
}

impl Selectable for Trigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Trigger {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        (self.build)(self.open, false, cx)
    }
}

impl RenderOnce for BranchPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(
            SharedString::from(format!("{}-state", self.id)),
            cx,
            PickerState::new,
        );
        let stores = Stores::get(cx);
        let target = self.target;
        let disabled = target.disabled(cx);
        let search_focus = state.read(cx).search.read(cx).focus_handle(cx);
        let panel_width = self.panel_width;
        let trigger = Trigger {
            build: self.trigger,
            open: false,
        };
        if disabled {
            return (trigger.build)(false, true, cx);
        }
        let on_open = {
            let (state, stores, target) = (state.clone(), stores.clone(), target.clone());
            move |open: &bool, window: &mut Window, cx: &mut App| {
                let open = *open;
                // A search leaves its filtered page behind; the trigger and the default base read
                // the full list.
                if !open && !state.read(cx).query.trim().is_empty() {
                    store::load_refs(&stores, &target.cwd, "", cx);
                }
                state.update(cx, |state, cx| {
                    state.open = open;
                    state.query.clear();
                    state.highlighted = 0;
                    state.cwd = target.cwd.clone();
                    cx.notify();
                });
                let search = state.read(cx).search.clone();
                search.update(cx, |search, cx| search.set_value("", window, cx));
                if open {
                    store::refresh_local_status(&stores, &target.cwd);
                    store::load_refs(&stores, &target.cwd, "", cx);
                    window.on_next_frame(move |window, cx| {
                        search.update(cx, |search, cx| search.focus(window, cx))
                    });
                }
            }
        };
        let content = {
            let (state, stores, target) = (state.clone(), stores.clone(), target.clone());
            move |_: &mut PopoverState, window: &mut Window, cx: &mut Context<PopoverState>| {
                render_popup(&stores, &target, &state, panel_width, cx.entity(), window, cx)
            }
        };
        Popover::new(self.id)
            .appearance(false)
            .anchor(if panel_width.is_some() {
                Anchor::TopLeft
            } else {
                Anchor::BottomRight
            })
            .track_focus(&search_focus)
            .on_open_change(on_open)
            .trigger(trigger)
            .when(panel_width.is_some(), |p| {
                p.trigger_style(StyleRefinement::default().w_full())
            })
            .content(content)
            .into_any_element()
    }
}

fn render_popup(
    stores: &Stores,
    target: &Target,
    state: &Entity<PickerState>,
    panel_width: Option<f32>,
    popover: Entity<PopoverState>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let list = store::entity(cx).and_then(|s| s.read(cx).refs(&target.cwd).cloned());
    let refs: Vec<VcsRef> = list
        .as_ref()
        .and_then(|l| l.page.as_ref())
        .map(|p| p.refs.clone())
        .unwrap_or_default();
    let s = state.read(cx);
    let items = picker_items(&refs, &s.query, !target.selecting_base);
    let frame = Frame {
        stores: stores.clone(),
        target: target.clone(),
        state: state.clone(),
        items: Rc::new(items),
        refs: Rc::new(refs),
    };
    let highlighted = s.highlighted.min(frame.items.len().saturating_sub(1));
    let focused = s.search.read(cx).focus_handle(cx).is_focused(window);
    let search = s.search.clone();
    let search_row = div().flex_none().px_3().pt(px(10.)).child(
        div()
            .relative()
            .top(px(-1.))
            .pb(px(6.))
            .border_b_1()
            .border_color(if focused {
                theme.ring
            } else {
                theme.border.opacity(0.7)
            })
            .child(
                lucide(Lucide::Search)
                    .size(px(16.))
                    .absolute()
                    .top(px(6.))
                    .left_0()
                    .text_color(theme.muted_foreground.opacity(0.55)),
            )
            .child(
                div().h(px(26.)).child(
                    Input::new(&search)
                        .appearance(false)
                        .xsmall()
                        .h(px(26.))
                        .p_0()
                        .pl(px(20.))
                        .tw(14., 26.),
                ),
            ),
    );
    let project_cwd = target.project_cwd.clone();
    let mut rows = v_flex()
        .id("branch-picker-list")
        .max_h(px(LIST_MAX_HEIGHT))
        .overflow_y_scroll()
        .track_scroll(&s.scroll)
        .pl(px(8.))
        .pr(px(10.))
        .py(px(12.))
        .on_scroll({
            let frame = frame.clone();
            move |_, _, cx| {
                let scroll = frame.state.read(cx).scroll.clone();
                let max = f32::from(scroll.max_offset().y);
                let offset = -f32::from(scroll.offset().y);
                if max - offset < LIST_MAX_HEIGHT * 0.5 {
                    store::load_next(&frame.stores, &frame.target.cwd, cx);
                }
            }
        });
    for (index, item) in frame.items.iter().enumerate() {
        let selected = matches!(item, PickerItem::Ref(name) if Some(name) == target.value.as_ref());
        let fill = if index == highlighted {
            Some(theme.foreground.opacity(0.09))
        } else if selected {
            Some(theme.foreground.opacity(0.06))
        } else {
            None
        };
        let (frame_move, frame_click, popover) = (frame.clone(), frame.clone(), popover.clone());
        let row = div()
            .id(("branch-item", index))
            .flex()
            .items_center()
            .min_h(px(28.))
            .px_2()
            .py_1()
            .rounded(px(4.))
            .tw_sm()
            .text_color(theme.foreground)
            .cursor_pointer()
            .when_some(fill, |d, fill| d.bg(fill))
            .on_mouse_move(move |_, _, cx| {
                if frame_move.state.read(cx).highlighted != index {
                    frame_move.state.update(cx, |state, cx| {
                        state.highlighted = index;
                        cx.notify();
                    });
                }
            })
            .on_click(move |_, window, cx| frame_click.pick(index, &popover, window, cx));
        let row = match item {
            PickerItem::Ref(name) => {
                let badge = frame
                    .refs
                    .iter()
                    .find(|r| &r.name == name)
                    .and_then(|r| ref_badge(r, Some(&project_cwd)));
                let copy = name.clone();
                row.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .justify_between()
                        .gap_2()
                        .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                        .children(badge.map(|badge| {
                            div()
                                .flex_none()
                                .tw(10., 14.)
                                .text_color(theme.muted_foreground.opacity(0.45))
                                .child(badge)
                        })),
                )
                .context_menu(move |menu, _, _| {
                    let copy = copy.clone();
                    menu.item(
                        gpui_kit::component::menu::PopupMenuItem::new(t("Copy branch name"))
                            .icon(lucide(Lucide::Copy))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                            }),
                    )
                })
                .into_any_element()
            }
            PickerItem::Create(raw) => row.child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(crate::i18n::t_text("Create new ref \"{1}\"", &[&sanitize_new_ref_name(raw)], None)),
            )
            .into_any_element(),
        };
        rows = rows.child(row);
    }
    let initial_pending = list.as_ref().is_some_and(|l| l.loading && l.page.is_none());
    let fetching_next = list.as_ref().is_some_and(|l| l.fetching_next);
    let status = list
        .as_ref()
        .and_then(|l| l.error.clone())
        .or_else(|| {
            ref_status_text(
                initial_pending || list.is_none(),
                fetching_next,
                frame.refs.len(),
                list.as_ref().and_then(|l| l.page.as_ref()),
            )
        });
    let notice = frame
        .refs
        .iter()
        .any(|r| {
            let next = if target.selecting_base {
                None
            } else {
                selection_target(
                    &target.project_cwd,
                    target.checkout_root.as_deref(),
                    target.active_worktree.as_deref(),
                    r,
                )
                .next_worktree_path
            };
            blocked(target, next.as_deref())
        })
        .then_some(BLOCKED);
    let status_line = |text: String| {
        div()
            .px_3()
            .py_2()
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .child(text)
    };
    let origin = target.selecting_base.then(|| {
        let (stores, owner) = (stores.clone(), target.owner.clone());
        let checked = target.start_from_origin;
        h_flex()
            .id("branch-picker-origin")
            .justify_between()
            .gap_3()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(theme.border.opacity(0.6))
            .tw_xs()
            .cursor_pointer()
            .tooltip(tip(
                t("Uses the latest commit of the base branch’s tracked remote branch, even if its name differs. Otherwise uses the same-named branch on origin. Uses your local branch if that remote branch is missing."),
            ))
            .on_click(move |_, _, cx| {
                if let Owner::Draft { project_id } = &owner {
                    workspace::update_draft(project_id, |d| d.start_from_origin = Some(!checked), cx);
                }
                let _ = &stores;
            })
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1p5()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child(lucide(Lucide::RefreshCw).size_3().flex_none())
                    .child(div().truncate().child(t_jsx("Start from remote"))),
            )
            .child(super::switch(checked, true, cx))
    });
    let width = panel_width.unwrap_or(TOOLBAR_WIDTH);
    let (up, down, enter, escape) = (frame.clone(), frame.clone(), frame.clone(), popover.clone());
    let enter_popover = popover.clone();
    popup::surface(cx)
        .w(px(width))
        .max_h(px(368.))
        .overflow_hidden()
        // Rows keep focus in the search field, as the web's list items do.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .capture_action(move |_: &input::MoveUp, _, cx| {
            cx.stop_propagation();
            up.step(-1, cx)
        })
        .capture_action(move |_: &input::MoveDown, _, cx| {
            cx.stop_propagation();
            down.step(1, cx)
        })
        .capture_action(move |_: &input::Enter, window, cx| {
            cx.stop_propagation();
            let index = enter.state.read(cx).highlighted;
            enter.pick(index, &enter_popover, window, cx);
        })
        .capture_action(move |_: &input::Escape, window, cx| {
            cx.stop_propagation();
            escape.update(cx, |state, cx| state.dismiss(window, cx));
        })
        .child(search_row)
        .child(
            v_flex()
                .min_h_0()
                .flex_1()
                .when(frame.items.is_empty(), |v| {
                    v.child(
                        div()
                            .p_2()
                            .text_center()
                            .tw_sm()
                            .text_color(theme.muted_foreground)
                            .child(t_jsx("No refs found.")),
                    )
                })
                .when(!frame.items.is_empty(), |v| {
                    v.child(
                        div()
                            .relative()
                            .child(rows)
                            .child(crate::ui::widgets::scrollbar(
                                "branch-picker-scrollbar",
                                &s.scroll,
                                cx,
                            )),
                    )
                })
                .children(origin)
                .children(notice.map(|n| status_line(t(n))))
                .children(status.map(status_line)),
        )
        .into_any_element()
}
