//! `GitActionsControl.tsx` in the card: the quick action and its options menu, the progress
//! and success rows that replace it while an action runs and after it lands, the commit and
//! default-branch dialogs, and the toasts a failure raises.

use super::overlay;
use super::store;
use crate::client::{StreamItem, new_id};
use crate::model::vcs::{
    self, ActionIcon, ActionState, MenuId, MenuNotice, Operation, QuickKind, RUN_ACTION_LABEL,
    StackedAction, VcsStatus,
};
use crate::i18n::{t, t_with};
use crate::state::{Stores, Toast};
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::theme;
use crate::ui::dialog::{self, Variant};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// The folder the actions run in and who follows a branch they create.
#[derive(Clone, Debug, PartialEq)]
pub struct GitTarget {
    pub cwd: String,
    /// The project's name, the dialog's "Folder".
    pub name: String,
    /// The thread whose folder this is, and the branch it records.
    pub thread: Option<(String, Option<String>)>,
    /// The draft's project, for a draft.
    pub draft_project: Option<String>,
    pub project_id: Option<String>,
}

thread_local! {
    /// A typed commit message a failed commit keeps for the retry, per folder.
    static KEPT_MESSAGES: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// What a run asks of `git.runStackedAction`.
#[derive(Clone, Debug, Default)]
struct Request {
    commit_message: Option<String>,
    file_paths: Option<Vec<String>>,
    feature_branch: bool,
    skip_prompt: bool,
}

pub fn status_of(stores: &Stores, cx: &App) -> Option<VcsStatus> {
    stores
        .streams
        .read(cx)
        .items
        .get("vcs-status")
        .map(VcsStatus::parse)
}

fn busy(cwd: &str, cx: &App) -> bool {
    store::entity(cx).is_some_and(|s| s.read(cx).action(cwd).is_some())
}

/// `branchFollower.follow`: the thread's or draft's branch becomes the one an action created.
fn follow(stores: &Stores, target: &GitTarget, branch: String, cx: &mut App) {
    if let Some((thread_id, current)) = &target.thread {
        if current.as_deref() == Some(branch.as_str()) {
            return;
        }
        stores.dispatch(json!({
            "type": "thread.metadata.update",
            "commandId": new_id(),
            "threadId": thread_id,
            "branch": branch,
            "expectedBranch": current,
        }));
    } else if let Some(project_id) = &target.draft_project {
        super::workspace::update_draft(project_id, |d| d.branch = Some(branch), cx);
    }
}

/// `runGitActionWithToast`.
fn run(
    stores: &Stores,
    target: &GitTarget,
    action: StackedAction,
    request: Request,
    window: &mut Window,
    cx: &mut App,
) {
    if busy(&target.cwd, cx) {
        return;
    }
    let status = status_of(stores, cx);
    let branch = status.as_ref().and_then(|s| s.ref_name.clone());
    let is_default = !request.feature_branch && status.as_ref().is_some_and(|s| s.is_default_ref);
    let includes_commit = action.commits()
        && (action == StackedAction::Commit
            || status.as_ref().is_some_and(|s| s.has_changes)
            || request.feature_branch);
    if !request.skip_prompt
        && vcs::requires_default_branch_confirmation(action, is_default)
        && let Some(branch) = branch
    {
        let pending = Pending {
            action,
            branch,
            includes_commit,
            request,
        };
        DefaultBranchDialog::open(stores, target, pending, window, cx);
        return;
    }
    store::show_success(&target.cwd, None, cx);
    let action_id = new_id();
    let now = store::entity(cx).map_or(0, |s| s.read(cx).now_ms());
    store::set_action(
        &target.cwd,
        Some(ActionState::begin(
            Operation::RunChangeRequest,
            action_id.clone(),
            RUN_ACTION_LABEL,
            now,
        )),
        cx,
    );
    let mut input = json!({"actionId": action_id, "cwd": target.cwd, "action": action.as_str()});
    if let Some(message) = &request.commit_message {
        input["commitMessage"] = json!(message);
    }
    if request.feature_branch {
        input["featureBranch"] = json!(true);
    }
    if let Some(paths) = request.file_paths.as_ref().filter(|p| !p.is_empty()) {
        input["filePaths"] = json!(paths);
    }
    if let Some((thread_id, _)) = &target.thread {
        input["threadId"] = json!(thread_id);
    }
    if let Some(project_id) = &target.project_id {
        input["projectId"] = json!(project_id);
    }
    let items = stores.client.stream("git.runStackedAction", input);
    let (stores, target) = (stores.clone(), target.clone());
    let term = status.as_ref().map_or(vcs::Term::Cr, VcsStatus::term);
    cx.spawn(async move |cx| {
        let mut result: Option<Value> = None;
        let mut failure: Option<String> = None;
        while let Ok(item) = items.recv().await {
            match item {
                StreamItem::Item(event) => {
                    let ours = event.get("actionId").and_then(Value::as_str)
                        == Some(action_id.as_str())
                        && event.get("cwd").and_then(Value::as_str) == Some(target.cwd.as_str());
                    if !ours {
                        continue;
                    }
                    cx.update(|cx| {
                        store::update_action(
                            &target.cwd,
                            |state, now| {
                                if let Some(finished) = state.apply(&event, now) {
                                    result = Some(finished);
                                }
                            },
                            cx,
                        )
                    });
                }
                StreamItem::End(end) => {
                    if let Err(error) = end {
                        failure = Some(error);
                    }
                    break;
                }
            }
        }
        cx.update(|cx| {
            store::set_action(&target.cwd, None, cx);
            match (result, failure) {
                (Some(result), None) => {
                    if let Some(branch) = vcs::created_branch(&result) {
                        follow(&stores, &target, branch, cx);
                    }
                    if vcs::committed(&result) {
                        KEPT_MESSAGES.with(|kept| kept.borrow_mut().remove(&target.cwd));
                    }
                    store::show_success(&target.cwd, Some(vcs::stacked_success(&result, term)), cx);
                }
                (_, failure) => {
                    let description = failure
                        .map(|error| vcs::error_message(&error))
                        .unwrap_or_else(|| {
                            format!(
                                "Source control action '{}' ended without a terminal result.",
                                action.as_str()
                            )
                        });
                    if let Some(message) = request.commit_message.filter(|m| !m.is_empty()) {
                        KEPT_MESSAGES.with(|kept| {
                            kept.borrow_mut().entry(target.cwd.clone()).or_insert(message);
                        });
                    }
                    let toast = Toast::error(t("Action failed"))
                        .description(description)
                        .sticky();
                    stores.show_toast(scoped(toast, &target), cx);
                }
            }
        });
    })
    .detach();
}

/// The quick action's `run_pull`.
fn pull(stores: &Stores, target: &GitTarget, cx: &mut App) {
    if busy(&target.cwd, cx) {
        return;
    }
    store::show_success(&target.cwd, None, cx);
    let now = store::entity(cx).map_or(0, |s| s.read(cx).now_ms());
    store::set_action(
        &target.cwd,
        Some(ActionState::begin(
            Operation::Pull,
            new_id(),
            &t("Pulling latest changes..."),
            now,
        )),
        cx,
    );
    let reply = stores
        .client
        .call_with_reply("vcs.pull", json!({"cwd": target.cwd}));
    let (stores, target) = (stores.clone(), target.clone());
    let cwd = target.cwd.clone();
    cx.spawn(async move |cx| {
        let result = reply.recv().await;
        cx.update(|cx| {
            store::set_action(&cwd, None, cx);
            match result {
                Ok(Ok(value)) => store::show_success(&cwd, Some(vcs::pull_success(&value)), cx),
                Ok(Err(error)) => {
                    let toast = Toast::error(t("Pull failed"))
                        .description(vcs::error_message(&error))
                        .sticky();
                    stores.show_toast(scoped(toast, &target), cx);
                }
                Err(_) => {}
            }
        });
    })
    .detach();
}

/// `threadToastData`: the control's toasts show only on its thread.
fn scoped(toast: Toast, target: &GitTarget) -> Toast {
    match &target.thread {
        Some((thread_id, _)) => toast.thread(thread_id.clone()),
        None => toast,
    }
}

/// "Initialize Git" for a plain folder.
pub fn init_git(stores: &Stores, cwd: &str, cx: &mut App) {
    store::set_initializing(cwd, true, cx);
    let reply = stores.client.call_with_reply("vcs.init", json!({"cwd": cwd}));
    let thread = match &stores.nav.read(cx).route {
        crate::state::Route::Thread(id) => Some(id.clone()),
        _ => None,
    };
    let (stores, cwd) = (stores.clone(), cwd.to_owned());
    cx.spawn(async move |cx| {
        let result = reply.recv().await;
        cx.update(|cx| {
            store::set_initializing(&cwd, false, cx);
            if let Ok(Err(error)) = result {
                let toast = Toast::error(t("Git initialization failed"))
                    .error_description(vcs::error_message(&error));
                let toast = match thread {
                    Some(thread) => toast.thread(thread),
                    None => toast,
                };
                stores.show_toast(toast, cx);
            }
        });
    })
    .detach();
}

/// `requestVcsStatusRefresh`: the menu opening, or hovering a row with nothing to offer.
fn refresh_status(stores: &Stores, cwd: &str) {
    stores.client.call("vcs.refreshStatus", json!({"cwd": cwd}));
}

fn action_icon(icon: ActionIcon) -> Lucide {
    match icon {
        ActionIcon::Commit => Lucide::GitCommitHorizontal,
        ActionIcon::Push => Lucide::CloudUpload,
        ActionIcon::Pull => Lucide::CloudDownload,
        ActionIcon::Pr => Lucide::GitPullRequest,
        ActionIcon::Info => Lucide::Info,
    }
}

/// The height of the git row: two lines once a progress output or a success description shows.
pub fn row_height(cwd: &str, cx: &App) -> f32 {
    let Some(store) = store::entity(cx) else {
        return super::ROW;
    };
    let store = store.read(cx);
    let two_lines = match vcs::progress(store.action(cwd)) {
        Some(progress) => progress.output.is_some(),
        None => store.success(cwd).is_some_and(|s| s.description.is_some()),
    };
    if two_lines { 48. } else { super::ROW }
}

/// What the git row shows: progress while an action runs, its success for 10s after, else the
/// quick action and the options chevron.
pub fn render_row(
    stores: &Stores,
    target: &GitTarget,
    status: Option<&VcsStatus>,
    width: f32,
    menu_open: bool,
    on_menu_open: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let fill = super::fill(cx);
    let git = store::entity(cx);
    let (progress, success, now) = git
        .as_ref()
        .map(|s| {
            let s = s.read(cx);
            (
                vcs::progress(s.action(&target.cwd)),
                s.success(&target.cwd).cloned(),
                s.now_ms(),
            )
        })
        .unwrap_or((None, None, 0));
    let line = |text: String| {
        div()
            .min_w_0()
            .truncate()
            .pt(px(2.))
            .tw_2xs()
            .font_weight(FontWeight::NORMAL)
            .text_color(theme.muted_foreground)
            .child(text)
    };
    if let Some(progress) = progress {
        let elapsed = vcs::format_elapsed(progress.started_ms, now);
        let output = progress.output.clone();
        return div()
            .id("details-git-group")
            .w_full()
            .min_h(px(super::ROW))
            .flex_none()
            .rounded(px(8.))
            .bg(fill)
            .px(px(11.))
            .py(px(6.))
            .flex()
            .flex_col()
            .justify_center()
            .tw(13., 19.5)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.foreground.opacity(0.8))
            .child(
                h_flex()
                    .h(px(18.))
                    .gap_3()
                    .child(div().flex_none().mx(px(-2.)).child(super::spinner(16., cx)))
                    .child(div().flex_1().min_w_0().truncate().child(progress.status))
                    .child(
                        div()
                            .flex_none()
                            .tw_2xs()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.muted_foreground)
                            .child(elapsed),
                    ),
            )
            .children(output.map(|output| {
                div()
                    .id("details-git-output")
                    .pl(px(26.))
                    .tooltip(tip(output.clone()))
                    .child(line(output))
            }))
            .into_any_element();
    }
    if let Some(success) = success {
        let extra = theme::extra(cx);
        return div()
            .id("details-git-group")
            .w_full()
            .min_h(px(super::ROW))
            .flex_none()
            .rounded(px(8.))
            .px(px(11.))
            .py(px(6.))
            .flex()
            .flex_col()
            .justify_center()
            .tw(13., 19.5)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.foreground.opacity(0.8))
            .child(
                h_flex()
                    .h(px(18.))
                    .gap_3()
                    .child(
                        lucide(Lucide::Check)
                            .size(px(14.))
                            .flex_none()
                            .text_color(extra.success_foreground),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(success.title)),
            )
            .children(success.description.map(|d| {
                div()
                    .id("details-git-success")
                    .pl(px(26.))
                    .tooltip(tip(d.clone()))
                    .child(line(d))
            }))
            .into_any_element();
    }
    let quick = vcs::quick_action(status, false);
    let primary = super::row("details-git-action", cx)
        .child(super::icon(action_icon(quick.icon()), 16., cx))
        .child(super::label(quick.label.clone()));
    let primary = if quick.disabled {
        let reason = quick
            .hint
            .clone()
            .unwrap_or_else(|| t("This action is currently unavailable."));
        primary.opacity(0.64).tooltip(tip(reason))
    } else {
        let (stores, target, kind) = (stores.clone(), target.clone(), quick.kind);
        primary
            .cursor_pointer()
            .hover(move |s| s.bg(fill))
            .tooltip(tip(quick.label.clone()))
            .on_click(move |_, window, cx| match kind {
                QuickKind::Run(action) => {
                    run(&stores, &target, action, Request::default(), window, cx)
                }
                QuickKind::Pull => pull(&stores, &target, cx),
                QuickKind::OpenPublish => {
                    super::publish::PublishDialog::open(&stores, &target, window, cx)
                }
                QuickKind::Hint => {}
            })
    };
    let has_menu = vcs::git_menu_has_content(status);
    let chevron = super::chevron("details-git-options", cx);
    let end = if has_menu {
        let (stores, target) = (stores.clone(), target.clone());
        let status = status.cloned();
        let menu_width = width;
        Popover::new("details-git-menu")
            .appearance(false)
            .anchor(Anchor::TopRight)
            .trigger(super::Chevron::new(
                chevron.cursor_pointer().hover(move |s| s.bg(fill)),
                t_jsx("Git action options"),
            ))
            .on_open_change({
                let (stores, cwd) = (stores.clone(), target.cwd.clone());
                move |open, window, cx| {
                    if *open {
                        refresh_status(&stores, &cwd);
                    }
                    on_menu_open(*open, window, cx)
                }
            })
            .content(move |_, _, cx| {
                render_menu(&stores, &target, status.as_ref(), menu_width, cx.entity(), cx)
            })
            .into_any_element()
    } else {
        let (stores, cwd) = (stores.clone(), target.cwd.clone());
        chevron
            .opacity(0.64)
            .on_hover(move |hovered, _, _| {
                if *hovered {
                    refresh_status(&stores, &cwd);
                }
            })
            .into_any_element()
    };
    super::split("details-git-group", primary, end, menu_open, true, cx).into_any_element()
}

/// The options menu (`gitItems`): commit, push and the change request, publishing, and why
/// some are unavailable.
fn render_menu(
    stores: &Stores,
    target: &GitTarget,
    status: Option<&VcsStatus>,
    width: f32,
    popover: Entity<gpui_kit::component::popover::PopoverState>,
    cx: &App,
) -> Div {
    let theme = cx.theme().clone();
    let extra = theme::extra(cx);
    let busy = busy(&target.cwd, cx);
    let mut menu = popup::menu(cx).w(px(width));
    for item in vcs::menu_items(status, busy) {
        let glyph = match item.id {
            MenuId::Commit => Lucide::GitCommitHorizontal,
            MenuId::Push => Lucide::CloudUpload,
            MenuId::Pr => Lucide::GitPullRequest,
        };
        let id = SharedString::from(format!("git-menu-{}", item.label));
        if item.disabled {
            let reason = vcs::menu_disabled_reason(&item, status, busy);
            menu = menu.child(
                super::menu_item(id, glyph, item.label.clone(), false, cx)
                    .when_some(reason, |row, reason| row.tooltip(tip(reason))),
            );
            continue;
        }
        let (stores, target, popover) = (stores.clone(), target.clone(), popover.clone());
        let which = item.id;
        menu = menu.child(
            super::menu_item(id, glyph, item.label.clone(), true, cx).on_click(
                move |_, window, cx| {
                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                    match which {
                        MenuId::Commit => CommitDialog::open(&stores, &target, window, cx),
                        MenuId::Push => run(
                            &stores,
                            &target,
                            StackedAction::Push,
                            Request::default(),
                            window,
                            cx,
                        ),
                        MenuId::Pr => run(
                            &stores,
                            &target,
                            StackedAction::CreatePr,
                            Request::default(),
                            window,
                            cx,
                        ),
                    }
                },
            ),
        );
    }
    if vcs::can_publish(status) {
        let (stores, target, popover) = (stores.clone(), target.clone(), popover.clone());
        menu = menu.child(
            super::menu_item(
                "git-menu-publish",
                Lucide::CloudUpload,
                t_jsx("Publish repository..."),
                !busy,
                cx,
            )
            .when(!busy, |row| {
                row.on_click(move |_, window, cx| {
                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                    super::publish::PublishDialog::open(&stores, &target, window, cx);
                })
            }),
        );
    }
    for notice in vcs::menu_notices(status) {
        let text = match notice {
            MenuNotice::Detached(text) => text,
            MenuNotice::Behind => t_jsx("Behind upstream. Pull/rebase first."),
        };
        menu = menu.child(
            div()
                .px_2()
                .py_1p5()
                .tw_xs()
                .text_color(extra.warning_foreground)
                .child(text),
        );
    }
    let _ = theme;
    menu
}

/// Ticks the progress row's elapsed seconds once a second while an action runs.
pub fn tick_while_running(cwd: &str, cx: &mut Context<super::DetailsView>) -> Option<Task<()>> {
    if !busy(cwd, cx) {
        return None;
    }
    let cwd = cwd.to_owned();
    Some(cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let running = cx.update(|cx| busy(&cwd, cx));
            if !running || this.update(cx, |_, cx| cx.notify()).is_err() {
                return;
            }
        }
    }))
}

// ---------------------------------------------------------------------------------------------
// The commit dialog
// ---------------------------------------------------------------------------------------------

pub struct CommitDialog {
    stores: Stores,
    target: GitTarget,
    focus: FocusHandle,
    message: Entity<TextareaState>,
    excluded: HashSet<String>,
    editing: bool,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl CommitDialog {
    pub fn open(stores: &Stores, target: &GitTarget, window: &mut Window, cx: &mut App) {
        let kept = KEPT_MESSAGES.with(|kept| kept.borrow().get(&target.cwd).cloned());
        let dialog = cx.new(|cx| {
            let message = cx.new(|cx| {
                let mut state = TextareaState::new(window, cx)
                    .auto_grow(3, 12)
                    .placeholder(t("Leave empty to auto-generate"));
                if let Some(kept) = &kept {
                    state.set_value(kept.clone(), window, cx);
                }
                state
            });
            let subscriptions = vec![
                cx.observe(&stores.streams, |_, _, cx| cx.notify()),
                cx.subscribe(&message, |_, _, _: &InputEvent, cx| cx.notify()),
            ];
            Self {
                stores: stores.clone(),
                target: target.clone(),
                focus: cx.focus_handle(),
                message,
                excluded: HashSet::new(),
                editing: false,
                scroll: ScrollHandle::new(),
                _subscriptions: subscriptions,
            }
        });
        let focus = dialog.read(cx).focus.clone();
        overlay::open(dialog.into(), &focus, window, cx);
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        overlay::close(window, cx);
    }

    /// `runDialogAction`.
    fn submit(&mut self, feature_branch: bool, window: &mut Window, cx: &mut Context<Self>) {
        let status = status_of(&self.stores, cx);
        let files: Vec<String> = status
            .as_ref()
            .map(|s| s.files.iter().map(|(path, ..)| path.clone()).collect())
            .unwrap_or_default();
        let selected: Vec<String> = files
            .iter()
            .filter(|path| !self.excluded.contains(*path))
            .cloned()
            .collect();
        if selected.is_empty() {
            return;
        }
        let message = self.message.read(cx).value().trim().to_string();
        KEPT_MESSAGES.with(|kept| kept.borrow_mut().remove(&self.target.cwd));
        let request = Request {
            commit_message: (!message.is_empty()).then_some(message),
            file_paths: (selected.len() != files.len()).then_some(selected),
            feature_branch,
            skip_prompt: feature_branch,
        };
        let (stores, target) = (self.stores.clone(), self.target.clone());
        self.close(window, cx);
        run(&stores, &target, StackedAction::Commit, request, window, cx);
    }

    fn toggle(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.excluded.remove(&path) {
            self.excluded.insert(path);
        }
        cx.notify();
    }
}

impl Render for CommitDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let dark = theme.is_dark();
        let status = status_of(&self.stores, cx);
        let files: Vec<(String, u64, u64)> =
            status.as_ref().map(|s| s.files.clone()).unwrap_or_default();
        let selected: Vec<&(String, u64, u64)> = files
            .iter()
            .filter(|(path, ..)| !self.excluded.contains(path))
            .collect();
        let all_selected = selected.len() == files.len();
        let none_selected = selected.is_empty();
        let muted = theme.muted_foreground;
        // `text-diff-addition`: `--success`, emerald-500 (400 in dark).
        let addition: Hsla = if dark { rgb(0x00d492).into() } else { rgb(0x00bc7d).into() };
        let deletion = theme.danger;
        let counts = |insertions: u64, deletions: u64| {
            h_flex()
                .flex_none()
                .child(
                    div()
                        .text_color(addition)
                        .child(format!("+{}", super::format_count(insertions))),
                )
                .child(div().text_color(muted).whitespace_nowrap().child(" / "))
                .child(
                    div()
                        .text_color(deletion)
                        .child(format!("-{}", super::format_count(deletions))),
                )
        };
        let branch = status
            .as_ref()
            .and_then(|s| s.ref_name.clone())
            .unwrap_or_else(|| t("(detached HEAD)"));
        let is_default = status.as_ref().is_some_and(|s| s.is_default_ref);
        let mono = theme.mono_font_family.clone();
        let file_list = if files.is_empty() {
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(t_jsx_ctx("none", "no files"))
                .into_any_element()
        } else {
            let mut rows = v_flex().gap_1().p_1();
            for (index, (path, insertions, deletions)) in files.iter().enumerate() {
                let excluded = self.excluded.contains(path);
                let toggle_path = path.clone();
                let hover = theme.accent.opacity(0.5);
                rows = rows.child(
                    h_flex()
                        .id(("commit-file", index))
                        .w_full()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded(px(6.))
                        .font_family(mono.clone())
                        .hover(move |s| s.bg(hover))
                        .when(self.editing, |row| {
                            row.child(
                                super::checkbox(!excluded, cx)
                                    .id(("commit-file-check", index))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle(toggle_path.clone(), cx)
                                    })),
                            )
                        })
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .when(excluded, |d| d.text_color(muted))
                                        .child(path.clone()),
                                )
                                .child(if excluded {
                                    div()
                                        .flex_none()
                                        .text_color(muted)
                                        .child(t_jsx("Excluded"))
                                        .into_any_element()
                                } else {
                                    counts(*insertions, *deletions).into_any_element()
                                }),
                        ),
                );
            }
            let (insertions, deletions) = selected
                .iter()
                .fold((0, 0), |(a, d), (_, i, x)| (a + i, d + x));
            v_flex()
                .gap_2()
                .child(
                    div()
                        .relative()
                        .h(px(176.))
                        .rounded(px(8.))
                        .bg(if dark {
                            white().opacity(0.025)
                        } else {
                            theme.popover
                        })
                        .border_1()
                        .border_color(if dark {
                            white().opacity(0.05)
                        } else {
                            black().opacity(0.05)
                        })
                        .child(
                            div()
                                .id("commit-files")
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll)
                                .child(rows),
                        )
                        .child(crate::ui::widgets::scrollbar("commit-files-scrollbar", &self.scroll, cx)),
                )
                .child(
                    h_flex()
                        .justify_end()
                        .font_family(mono.clone())
                        .child(counts(insertions, deletions)),
                )
                .into_any_element()
        };
        let edit = (!files.is_empty()).then(|| {
            dialog::button(
                "commit-edit-files",
                None,
                if self.editing { t_jsx_ctx("Done", "button, finish editing the file list") } else { t_jsx_ctx("Edit", "verb") },
                Variant::Ghost,
                cx,
            )
            .h(px(24.))
            .px(px(7.))
            .tw_xs()
            .on_click(cx.listener(|this, _, _, cx| {
                this.editing = !this.editing;
                cx.notify();
            }))
        });
        let all_files: Vec<String> = files.iter().map(|(p, ..)| p.clone()).collect();
        let files_header = h_flex()
            .justify_between()
            .child(
                h_flex()
                    .gap_2()
                    .when(self.editing && !files.is_empty(), |h| {
                        h.child(
                            super::checkbox_state(
                                if all_selected {
                                    Some(true)
                                } else if none_selected {
                                    Some(false)
                                } else {
                                    None
                                },
                                cx,
                            )
                            .id("commit-files-all")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.excluded.is_empty() {
                                    this.excluded = all_files.iter().cloned().collect();
                                } else {
                                    this.excluded.clear();
                                }
                                cx.notify();
                            })),
                        )
                    })
                    .child(div().text_color(muted).child(t_jsx("Files")))
                    .when(!all_selected && !self.editing, |h| {
                        h.child(
                            div()
                                .text_color(muted)
                                .child(t_with(
                                    "({selected} of {total})",
                                    &[
                                        ("selected", &crate::i18n::number(selected.len())),
                                        ("total", &crate::i18n::number(files.len())),
                                    ],
                                )),
                        )
                    }),
            )
            .children(edit);
        let summary = v_flex()
            .gap_3()
            .p_3()
            .rounded(px(12.))
            .bg(if dark {
                white().opacity(0.035)
            } else {
                theme.background
            })
            .border_1()
            .border_color(if dark {
                white().opacity(0.05)
            } else {
                black().opacity(0.05)
            })
            .tw_sm()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().w(px(48.)).flex_none().text_color(muted).child(t_jsx_ctx("Folder", "the folder Git actions run in")))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(self.target.name.clone()),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().w(px(48.)).flex_none().text_color(muted).child(t_jsx_ctx("Branch", "git branch")))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .justify_between()
                                    .gap_2()
                                    .child(div().font_weight(FontWeight::MEDIUM).child(branch))
                                    .when(is_default, |h| {
                                        h.child(
                                            div()
                                                .text_color(extra.warning_foreground)
                                                .child(t_jsx("Default branch")),
                                        )
                                    }),
                            ),
                    ),
            )
            .child(v_flex().gap_1().child(files_header).child(file_list));
        let message_field = super::field_frame(cx).min_h(px(66.)).px(px(5.)).py(px(3.)).child(
            Textarea::new(&self.message)
                .appearance(false)
                .xsmall()
                .tw_sm()
                .w_full(),
        );
        dialog::overlay("commit-dialog", cx)
            // The message field binds Escape as an action, which runs before key-down listeners.
            .capture_action(cx.listener(|this, _: &gpui_kit::component::input::Escape, window, cx| {
                cx.stop_propagation();
                this.close(window, cx);
            }))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(window, cx);
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .child(
                dialog::popup("commit-popup", 512., cx)
                    .child(
                        dialog::header(
                            t("Commit changes"),
                            Some(
                                t("Review and confirm your commit. Leave the message blank to auto-generate one.")
                                    .into(),
                            ),
                            cx,
                        )
                        .pb_3(),
                    )
                    .child(
                        v_flex()
                            .px_6()
                            .pt_1()
                            .pb_1()
                            .gap_4()
                            .child(summary)
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .tw_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(t_jsx("Commit message (optional)")),
                                    )
                                    .child(message_field),
                            ),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .px_6()
                            .py_4()
                            .child(
                                super::small(dialog::button(
                                    "commit-cancel",
                                    None,
                                    t_jsx("Cancel"),
                                    Variant::Outline,
                                    cx,
                                ))
                                .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                            )
                            .child(
                                super::small(dialog::button_with(
                                    "commit-feature",
                                    None,
                                    t_jsx("Commit on new branch"),
                                    Variant::Outline,
                                    !none_selected,
                                    cx,
                                ))
                                .when(!none_selected, |b| {
                                    b.on_click(cx.listener(|this, _, window, cx| {
                                        this.submit(true, window, cx)
                                    }))
                                }),
                            )
                            .child(
                                super::small(dialog::button_with(
                                    "commit-submit",
                                    None,
                                    t_jsx_ctx("Commit", "verb"),
                                    Variant::Primary,
                                    !none_selected,
                                    cx,
                                ))
                                .when(!none_selected, |b| {
                                    b.on_click(cx.listener(|this, _, window, cx| {
                                        this.submit(false, window, cx)
                                    }))
                                }),
                            ),
                    )
                    .child(
                        dialog::close_button("commit-close", cx)
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
    }
}

// ---------------------------------------------------------------------------------------------
// The default-branch dialog
// ---------------------------------------------------------------------------------------------

/// `PendingDefaultBranchAction`.
#[derive(Clone, Debug)]
struct Pending {
    action: StackedAction,
    branch: String,
    includes_commit: bool,
    request: Request,
}

pub struct DefaultBranchDialog {
    stores: Stores,
    target: GitTarget,
    pending: Pending,
    focus: FocusHandle,
}

impl DefaultBranchDialog {
    fn open(stores: &Stores, target: &GitTarget, pending: Pending, window: &mut Window, cx: &mut App) {
        let dialog = cx.new(|cx| Self {
            stores: stores.clone(),
            target: target.clone(),
            pending,
            focus: cx.focus_handle(),
        });
        let focus = dialog.read(cx).focus.clone();
        overlay::open(dialog.into(), &focus, window, cx);
    }

    /// `continuePendingDefaultBranchAction`.
    fn proceed(&mut self, feature_branch: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut request = self.pending.request.clone();
        request.feature_branch = feature_branch;
        request.skip_prompt = true;
        let (stores, target, action) = (self.stores.clone(), self.target.clone(), self.pending.action);
        overlay::close(window, cx);
        run(&stores, &target, action, request, window, cx);
    }
}

impl Render for DefaultBranchDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let status = status_of(&self.stores, cx);
        let term = status.as_ref().map_or(vcs::Term::Cr, VcsStatus::term);
        let copy = vcs::default_branch_copy(
            self.pending.action,
            &self.pending.branch,
            self.pending.includes_commit,
            term,
        );
        let reason = vcs::feature_branch_unavailable(
            self.pending.action,
            &self.pending.branch,
            status.as_ref().is_none_or(|s| s.has_changes),
        );
        let feature = reason.is_none();
        dialog::overlay("default-branch-dialog", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    overlay::close(window, cx);
                }
            }))
            .on_click(|_, window, cx| overlay::close(window, cx))
            .child(
                dialog::popup("default-branch-popup", 576., cx)
                    .child(
                        dialog::header(copy.title.clone(), Some(copy.description.clone().into()), cx)
                            .children(reason.map(|reason| {
                                div().tw_xs().text_color(theme.muted_foreground).child(reason)
                            })),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .px_6()
                            .py_4()
                            .child(
                                super::small(dialog::button(
                                    "default-branch-abort",
                                    None,
                                    t_jsx("Abort"),
                                    Variant::Outline,
                                    cx,
                                ))
                                .mr_auto()
                                .on_click(|_, window, cx| overlay::close(window, cx)),
                            )
                            .child(
                                super::small(dialog::button(
                                    "default-branch-continue",
                                    None,
                                    copy.continue_label.clone(),
                                    Variant::Outline,
                                    cx,
                                ))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.proceed(false, window, cx)
                                })),
                            )
                            .child(
                                super::small(dialog::button_with(
                                    "default-branch-feature",
                                    None,
                                    t_jsx("Check out feature branch & continue"),
                                    Variant::Primary,
                                    feature,
                                    cx,
                                ))
                                .when(feature, |b| {
                                    b.on_click(cx.listener(|this, _, window, cx| {
                                        this.proceed(true, window, cx)
                                    }))
                                }),
                            ),
                    ),
            )
    }
}
