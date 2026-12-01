//! The new thread's context strip under the composer (`BranchToolbar` in composer layout): the
//! workspace select on the left, the branch picker before the permissions on the right. Each
//! is a small view, so the composer only places them.

use crate::i18n::t;
use super::branch::{BranchPicker, Target};
use super::{Chip, actions, chip, store, workspace};
use crate::environment::EnvId;
use crate::environment::grouping::{self, GroupingMode};
use crate::state::{Route, Stores};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::component::popover::Popover;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;

struct Strip {
    workspace: Entity<WorkspaceChip>,
    branch: Entity<BranchChip>,
    host: Entity<HostChip>,
}

impl Global for Strip {}

pub fn init(cx: &mut App) {
    if cx.has_global::<Strip>() {
        return;
    }
    let workspace = cx.new(|cx| WorkspaceChip {
        stores: Stores::get(cx),
        _subscriptions: watch(cx),
    });
    let branch = cx.new(|cx| BranchChip {
        stores: Stores::get(cx),
        _subscriptions: watch(cx),
    });
    let host = cx.new(|cx| {
        let stores = Stores::get(cx);
        let mut subscriptions = watch(cx);
        subscriptions.push(cx.observe(&stores.environments, |_, _, cx| cx.notify()));
        HostChip {
            stores,
            open_now: false,
            balancing: Balancing::Idle,
            _subscriptions: subscriptions,
        }
    });
    cx.set_global(Strip {
        workspace,
        branch,
        host,
    });
}

/// Re-renders a chip when anything it reads changes.
fn watch<T: 'static>(cx: &mut Context<T>) -> Vec<Subscription> {
    let stores = Stores::get(cx);
    let mut subscriptions = vec![
        cx.observe(&stores.nav, |_, _, cx| cx.notify()),
        cx.observe(&stores.shell, |_, _, cx| cx.notify()),
        cx.observe(&stores.streams, |_, _, cx| cx.notify()),
        cx.observe(&stores.config, |_, _, cx| cx.notify()),
    ];
    if let Some(git) = store::entity(cx) {
        subscriptions.push(cx.observe(&git, |_, _, cx| cx.notify()));
    }
    if let Some(drafts) = workspace::store(cx) {
        subscriptions.push(cx.observe(&drafts, |_, _, cx| cx.notify()));
    }
    subscriptions
}

/// `persistComposerContextStrip`: the strip stays under an active thread's composer too.
pub fn persists(cx: &App) -> bool {
    let stores = Stores::get(cx);
    crate::ui::settings::client_value(&stores.prefs.read(cx).prefs, "persistComposerContextStrip")
        == Value::Bool(true)
}

/// The draft's project when it is a folder Git can work in.
fn draft_project(stores: &Stores, cx: &App) -> Option<(String, bool)> {
    if !matches!(stores.nav.read(cx).view(), Route::Draft { .. }) {
        return None;
    }
    project_of(workspace::draft_project(stores, cx)?, stores, cx)
}

/// The project the workspace and branch chips describe: the draft's, or with Composer context
/// on, the open thread's (`shouldShowComposerContextStrip`).
fn context_project(stores: &Stores, cx: &App) -> Option<(String, bool)> {
    match stores.nav.read(cx).view() {
        Route::Thread(id) if persists(cx) => {
            let project_id = stores.shell.read(cx).shell.thread(id)?.project_id.clone();
            project_of(project_id, stores, cx)
        }
        _ => draft_project(stores, cx),
    }
}

/// `project_id` with whether it is the No project folder.
fn project_of(project_id: String, stores: &Stores, cx: &App) -> Option<(String, bool)> {
    let shell = &stores.shell.read(cx).shell;
    let project = shell.project(&project_id)?;
    let scratch = stores
        .config
        .read(cx)
        .config
        .raw
        .get("scratchWorkspaceRoot")
        .and_then(Value::as_str)
        .is_some_and(|root| crate::ui::chat::same_path(&project.workspace_root, root));
    Some((project_id, scratch))
}

/// The workspace select, when the draft's folder offers worktrees.
pub fn workspace_view(cx: &App) -> Option<AnyView> {
    let strip = cx.try_global::<Strip>()?;
    let stores = Stores::get(cx);
    let (_, scratch) = context_project(&stores, cx)?;
    let status = actions::status_of(&stores, cx);
    workspace::offers_workspace_modes(scratch, status.as_ref())
        .then(|| strip.workspace.clone().into())
}

/// The branch picker, once the draft's folder reads as a repository.
pub fn branch_view(cx: &App) -> Option<AnyView> {
    let strip = cx.try_global::<Strip>()?;
    let stores = Stores::get(cx);
    let (_, scratch) = context_project(&stores, cx)?;
    let status = actions::status_of(&stores, cx)?;
    (status.is_repo && !scratch).then(|| strip.branch.clone().into())
}

/// The environments a draft in `project_id` can run on: those holding a project of its group
/// (`useLogicalProjectEnvironments`), in the order the app lists environments.
fn host_options(stores: &Stores, project_id: &str, cx: &App) -> Vec<(EnvId, String, Lucide, String)> {
    let shell = &stores.shell.read(cx).shell;
    let Some(project) = shell.project(project_id) else {
        return Vec::new();
    };
    let mode = GroupingMode::parse(
        crate::ui::settings::client_value(&stores.prefs.read(cx).prefs, "sidebarProjectGroupingMode").as_str(),
    );
    let members = grouping::members(project, &shell.projects, mode);
    stores
        .environment_views(cx)
        .into_iter()
        .filter(|view| view.connected() || view.id == project.environment_id)
        .filter_map(|view| {
            let member = members
                .iter()
                .find(|m| m.environment_id == view.id)
                .map(|m| m.id.clone())?;
            let icon = view.machine_icon();
            Some((view.id, view.label, icon, member))
        })
        .collect()
}

/// `BranchToolbarEnvironmentSelector`: "Run on" for a new thread, when more than one machine
/// holds its project, or as a label when it runs on another machine.
pub fn host_view(cx: &App) -> Option<AnyView> {
    let strip = cx.try_global::<Strip>()?;
    let stores = Stores::get(cx);
    if !stores.multiple_environments(cx) {
        return None;
    }
    let (project_id, _) = draft_project(&stores, cx)?;
    let options = host_options(&stores, &project_id, cx);
    let env = stores.project_env(&project_id, cx);
    // `shouldShowEnvironmentIndicator`.
    (options.len() > 1 || !env.is_primary()).then(|| strip.host.clone().into())
}

/// `composer.host`: opens "Run on" on its next render.
pub fn open_host(cx: &mut App) -> bool {
    let Some(host) = cx.try_global::<Strip>().map(|s| s.host.clone()) else {
        return false;
    };
    if host_view(cx).is_none() {
        return false;
    }
    host.update(cx, |chip, cx| {
        chip.open_now = true;
        cx.notify();
    });
    true
}

/// `composer.cycleHost`: the next machine that holds the draft's project.
pub fn cycle_host(cx: &mut App) -> bool {
    let stores = Stores::get(cx);
    let Some((project_id, _)) = draft_project(&stores, cx) else {
        return false;
    };
    let options = host_options(&stores, &project_id, cx);
    if options.len() < 2 {
        return false;
    }
    let env = stores.project_env(&project_id, cx);
    let index = options.iter().position(|(id, ..)| *id == env).unwrap_or(0);
    let (_, _, _, member) = options[(index + 1) % options.len()].clone();
    stores.set_draft_host(None, false, cx);
    stores.replace(Route::Draft { project_id: Some(member) }, cx);
    true
}

#[derive(Clone, PartialEq)]
enum Balancing {
    Idle,
    Checking,
    Failed,
}

struct HostChip {
    stores: Stores,
    open_now: bool,
    balancing: Balancing,
    _subscriptions: Vec<Subscription>,
}

impl HostChip {
    /// `onAutoEnvironment`: asks each machine how busy it is and moves the draft to the one with
    /// the most free CPU and memory, weighted by its preference (`chooseLoadBalancedEnvironment`).
    fn auto_balance(&mut self, project_id: String, cx: &mut Context<Self>) {
        let options = host_options(&self.stores, &project_id, cx);
        let weights = self
            .stores
            .prefs
            .read(cx)
            .prefs
            .client
            .get("loadBalancingWeights")
            .cloned()
            .unwrap_or(Value::Null);
        self.balancing = Balancing::Checking;
        self.stores.set_draft_host(None, true, cx);
        cx.notify();
        let asks: Vec<_> = options
            .iter()
            .map(|(env, _, _, member)| {
                let weight = weights.get(env.as_str()).and_then(Value::as_f64).unwrap_or(50.);
                let reply = self
                    .stores
                    .client
                    .on(env)
                    .call_with_reply("server.getHostResources", serde_json::json!({}));
                (member.clone(), weight, reply)
            })
            .collect();
        cx.spawn(async move |this, cx| {
            let mut best: Option<(String, f64)> = None;
            for (member, weight, reply) in asks {
                let timeout = cx.background_executor().timer(std::time::Duration::from_secs(5));
                let answer = futures_lite_select(reply.recv(), timeout).await;
                let Some(Ok(Ok(resources))) = answer else { continue };
                if let Some(score) = balance_score(&resources, weight)
                    && best.as_ref().is_none_or(|(_, top)| score > *top)
                {
                    best = Some((member, score));
                }
            }
            let _ = this.update(cx, |this, cx| {
                match best {
                    Some((member, _)) => {
                        this.balancing = Balancing::Idle;
                        this.stores.replace(Route::Draft { project_id: Some(member) }, cx);
                    }
                    None => this.balancing = Balancing::Failed,
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// The first of a reply and a timer.
async fn futures_lite_select<T>(
    reply: impl std::future::Future<Output = T>,
    timer: impl std::future::Future<Output = ()>,
) -> Option<T> {
    use futures_util::future::{Either, select};
    match select(std::pin::pin!(reply), std::pin::pin!(timer)).await {
        Either::Left((value, _)) => Some(value),
        Either::Right(_) => None,
    }
}

/// `chooseLoadBalancedEnvironment`'s score for one `HostResourcesSnapshot`.
fn balance_score(resources: &Value, weight: f64) -> Option<f64> {
    let number = |key: &str| resources.get(key).and_then(Value::as_f64);
    let cpu = number("cpuUtilization")?;
    let cpus = number("cpuCount")?;
    let total = number("totalMemoryBytes")?;
    let available = number("availableMemoryBytes")?;
    if !weight.is_finite() || weight <= 0. || cpu >= 0.95 || total <= 0. || cpus <= 0. {
        return None;
    }
    let free = available / total;
    (free > 0.05).then_some(weight * cpus * (1. - cpu) * free)
}

impl Render for HostChip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((project_id, _)) = draft_project(&self.stores, cx) else {
            return div().into_any_element();
        };
        let options = host_options(&self.stores, &project_id, cx);
        let env = self.stores.project_env(&project_id, cx);
        let active = options.iter().find(|(id, ..)| *id == env).cloned();
        let auto = self.stores.environments.read(cx).auto_balance;
        let balancing = self.balancing.clone();
        let auto_label = auto.then(|| match balancing {
            Balancing::Checking => t("Checking machines…"),
            Balancing::Failed => t("Auto balance unavailable"),
            Balancing::Idle => t("Auto balance"),
        });
        let label: SharedString = auto_label
            .clone()
            .map(SharedString::from)
            .or_else(|| active.as_ref().map(|(_, label, ..)| label.clone().into()))
            .unwrap_or_else(|| t("Run on").into());
        let icon = if auto {
            Lucide::Scale
        } else {
            active.as_ref().map_or(Lucide::Server, |(_, _, icon, _)| *icon)
        };
        if options.len() < 2 {
            let theme = cx.theme();
            return h_flex()
                .id("draft-host-locked")
                .h_6()
                .min_w_0()
                .px(px(7.))
                .gap_1p5()
                .tw_xs()
                .text_color(theme.muted_foreground.opacity(0.7))
                .tooltip(crate::ui::widgets::tip(label.clone()))
                .child(lucide(icon).size_3().flex_none())
                .child(div().min_w_0().truncate().child(label))
                .into_any_element();
        }
        let tooltip = match crate::ui::keys::label("composer.host", cx) {
            Some(shortcut) => format!("{label} · {shortcut}"),
            None => label.to_string(),
        };
        let balancing_on = crate::ui::settings::client_value(&self.stores.prefs.read(cx).prefs, "loadBalancingEnabled")
            .as_bool()
            == Some(true);
        let trigger = super::chip("draft-host", cx)
            .child(lucide(icon).size_3().flex_none())
            .child(div().min_w_0().truncate().child(label));
        let open_now = std::mem::take(&mut self.open_now);
        let stores = self.stores.clone();
        let chip = cx.entity().downgrade();
        // `Separator orientation="vertical" className="mx-0.5 h-3.5!"` before the workspace.
        let separator = workspace_view(cx).is_some().then(|| {
            div()
                .mx_0p5()
                .w_px()
                .h(px(14.))
                .flex_none()
                .bg(cx.theme().border)
        });
        let menu = Popover::new("draft-host-menu")
            .appearance(false)
            .anchor(Anchor::BottomLeft)
            .when(open_now, |p| p.open(true))
            .trigger(Chip::new(trigger).tooltip(tooltip))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let mut items = vec![popup::label(crate::i18n::t_jsx("Run on"), cx).into_any_element()];
                if balancing_on {
                    let (popover, chip, project_id) = (popover.clone(), chip.clone(), project_id.clone());
                    items.push(
                        host_row("draft-host-auto", Lucide::Scale, auto_label.clone().unwrap_or_else(|| t("Auto balance")).into(), auto, cx)
                            .on_click(move |_, window, cx| {
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                                let _ = chip.update(cx, |chip, cx| chip.auto_balance(project_id.clone(), cx));
                            })
                            .into_any_element(),
                    );
                }
                for (id, label, icon, member) in options.clone() {
                    let selected = !auto && id == env;
                    let (popover, stores) = (popover.clone(), stores.clone());
                    items.push(
                        host_row(
                            SharedString::from(format!("draft-host-{id}")),
                            icon,
                            label.into(),
                            selected,
                            cx,
                        )
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            stores.set_draft_host(None, false, cx);
                            stores.replace(Route::Draft { project_id: Some(member.clone()) }, cx);
                        })
                        .into_any_element(),
                    );
                }
                popup::menu(cx).children(items)
            });
        h_flex()
            .gap_1()
            .child(menu)
            .children(separator)
            .into_any_element()
    }
}

/// A "Run on" item: the machine's icon and name, marked when chosen.
fn host_row(id: impl Into<ElementId>, icon: Lucide, label: SharedString, selected: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let accent_foreground = theme.accent_foreground;
    div()
        .id(id.into())
        .flex()
        .items_center()
        .min_h(px(28.))
        .px_2()
        .py_1()
        .rounded(px(4.))
        .tw_sm()
        .text_color(theme.foreground)
        .cursor_pointer()
        .when(selected, |d| d.bg(theme.foreground.opacity(0.08)))
        .hover(move |s| s.bg(accent).text_color(accent_foreground))
        .child(
            h_flex()
                .gap_1p5()
                .child(lucide(icon).size_3().flex_none())
                .child(label),
        )
}

struct WorkspaceChip {
    stores: Stores,
    _subscriptions: Vec<Subscription>,
}

impl Render for WorkspaceChip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Route::Thread(id) = self.stores.nav.read(cx).view() {
            return self.locked(&id.clone(), cx);
        }
        match draft_project(&self.stores, cx) {
            Some((project_id, _)) => workspace::mode_select(&self.stores, &project_id, cx),
            None => div().into_any_element(),
        }
    }
}

impl WorkspaceChip {
    /// `BranchToolbarEnvModeSelector` once a thread has started: the workspace it runs in, as a
    /// label (`resolveLockedWorkspaceLabel`).
    fn locked(&self, thread_id: &str, cx: &App) -> AnyElement {
        let Some(thread) = self.stores.shell.read(cx).shell.thread(thread_id) else {
            return div().into_any_element();
        };
        let worktree = thread.worktree_path.clone();
        let icon = if worktree.is_some() {
            Lucide::FolderGit
        } else {
            Lucide::Folder
        };
        let label: SharedString = match worktree.as_deref() {
            Some(path) => path
                .rsplit(['/', '\\'])
                .find(|part| !part.is_empty())
                .unwrap_or("Worktree")
                .to_owned()
                .into(),
            None => t("Local checkout").into(),
        };
        let tooltip: SharedString = worktree.map_or_else(|| label.clone(), SharedString::from);
        let theme = cx.theme();
        h_flex()
            .id("thread-workspace")
            .flex_none()
            .min_w_0()
            .h_6()
            .px(px(7.))
            .gap_1p5()
            .border_1()
            .border_color(transparent_black())
            .tw_xs()
            .text_color(theme.muted_foreground.opacity(0.7))
            .tooltip(crate::ui::widgets::tip(tooltip))
            .child(lucide(icon).size_3().flex_none())
            .child(div().min_w_0().truncate().child(label))
            .into_any_element()
    }
}

struct BranchChip {
    stores: Stores,
    _subscriptions: Vec<Subscription>,
}

impl Render for BranchChip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = actions::status_of(&self.stores, cx);
        let Some(target) = Target::resolve(&self.stores, status.as_ref(), cx) else {
            return div().into_any_element();
        };
        let label = target.label(cx);
        BranchPicker::new("draft-branch-picker", target, None, move |open, disabled, cx| {
            let tooltip = crate::i18n::t_with("Branch: {branch}", &[("branch", &label)]);
            super::chip_state(
                chip("draft-branch", cx)
                    .child(lucide(Lucide::GitBranch).size_3().flex_none())
                    .child(div().min_w_0().truncate().child(label)),
                open,
                Some(tooltip.into()),
                cx,
            )
            .when(disabled, |c| c.opacity(0.64))
            .into_any_element()
        })
        .into_any_element()
    }
}
