//! Where a new thread runs: the draft's workspace mode, branch and worktree
//! (`composerDraftStore`'s `DraftThreadState`), the composer strip's workspace select
//! (`BranchToolbarEnvModeSelector.tsx`), the card's run-context menu (`RunContextSelector`), and
//! the `workspaceStrategy` a launch carries (`useComposerSend.ts`, `planComposerTurn`).

use crate::i18n::t;
use super::Chip;
use crate::model::vcs::{EnvMode, VcsStatus};
use crate::state::{Route, Stores};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;

/// A draft's workspace choices, until its first send.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DraftWorkspace {
    /// Unset until picked: the project's default then decides.
    pub env_mode: Option<EnvMode>,
    /// The branch the draft records: the checkout's, or a new worktree's base.
    pub branch: Option<String>,
    /// An existing worktree the draft runs in (a ref checked out there was picked).
    pub worktree_path: Option<String>,
    pub start_from_origin: Option<bool>,
}

#[derive(Default)]
pub struct DraftStore {
    drafts: HashMap<String, DraftWorkspace>,
}

struct Drafts(Entity<DraftStore>);

impl Global for Drafts {}

pub fn init(cx: &mut App) {
    if !cx.has_global::<Drafts>() {
        let store = cx.new(|_| DraftStore::default());
        cx.set_global(Drafts(store));
    }
}

/// The store, for views that re-render when a draft changes.
pub fn store(cx: &App) -> Option<Entity<DraftStore>> {
    cx.try_global::<Drafts>().map(|d| d.0.clone())
}

pub fn draft(project_id: &str, cx: &App) -> DraftWorkspace {
    store(cx)
        .and_then(|s| s.read(cx).drafts.get(project_id).cloned())
        .unwrap_or_default()
}

pub fn update_draft(project_id: &str, f: impl FnOnce(&mut DraftWorkspace), cx: &mut App) {
    let Some(store) = store(cx) else { return };
    store.update(cx, |store, cx| {
        let entry = store.drafts.entry(project_id.to_owned()).or_default();
        let before = entry.clone();
        f(entry);
        if *entry != before {
            cx.notify();
        }
    });
}

/// A sent draft starts the next one fresh.
pub fn clear_draft(project_id: &str, cx: &mut App) {
    let Some(store) = store(cx) else { return };
    store.update(cx, |store, cx| {
        if store.drafts.remove(project_id).is_some() {
            cx.notify();
        }
    });
}

/// The project a draft route works in.
pub fn draft_project(stores: &Stores, cx: &App) -> Option<String> {
    match stores.nav.read(cx).view() {
        Route::Draft { project_id } => project_id.clone().or_else(|| {
            stores
                .shell
                .read(cx)
                .shell
                .default_project()
                .map(|p| p.id.clone())
        }),
        _ => None,
    }
}

/// A project setting: the project's override, else the server's.
fn project_setting<'a>(settings: &'a Value, project_id: &str, key: &str) -> Option<&'a Value> {
    settings
        .pointer(&format!("/projectSettingsOverrides/{project_id}/{key}"))
        .filter(|v| !v.is_null())
        .or_else(|| settings.get(key).filter(|v| !v.is_null()))
}

/// The draft's mode (`resolveEffectiveEnvMode`): an existing worktree runs in place, else its
/// pick, else `defaultThreadEnvMode`.
pub fn env_mode(stores: &Stores, project_id: &str, cx: &App) -> EnvMode {
    let draft = draft(project_id, cx);
    if draft.worktree_path.is_some() {
        return EnvMode::Local;
    }
    if let Some(mode) = draft.env_mode {
        return mode;
    }
    let settings = &stores.view_config(cx).read(cx).config.settings;
    EnvMode::parse(project_setting(settings, project_id, "defaultThreadEnvMode").and_then(Value::as_str))
}

/// `resolveNewDraftStartFromOrigin`: new worktrees start from the remote when the setting says so.
pub fn start_from_origin(stores: &Stores, project_id: &str, cx: &App) -> bool {
    if let Some(start) = draft(project_id, cx).start_from_origin {
        return start;
    }
    let settings = &stores.view_config(cx).read(cx).config.settings;
    env_mode(stores, project_id, cx) == EnvMode::Worktree
        && project_setting(settings, project_id, "newWorktreesStartFromOrigin")
            .and_then(Value::as_bool)
            == Some(true)
}

/// `onEnvModeChange` for a draft: a new worktree drops an existing one it pointed at.
pub fn set_env_mode(stores: &Stores, project_id: &str, mode: EnvMode, cx: &mut App) {
    let settings = stores.view_config(cx).read(cx).config.settings.clone();
    let origin = mode == EnvMode::Worktree
        && project_setting(&settings, project_id, "newWorktreesStartFromOrigin")
            .and_then(Value::as_bool)
            == Some(true);
    update_draft(
        project_id,
        |d| {
            d.env_mode = Some(mode);
            d.start_from_origin = Some(origin);
            if mode == EnvMode::Worktree {
                d.worktree_path = None;
            }
        },
        cx,
    );
}

/// `offersWorkspaceModes`: a project folder a worktree could come from.
pub fn offers_workspace_modes(scratch: bool, status: Option<&VcsStatus>) -> bool {
    !scratch && status.is_none_or(|s| s.is_repo)
}

/// The `workspaceStrategy` a draft launches with, or why it cannot launch.
pub fn launch_strategy(
    draft: &DraftWorkspace,
    env_mode: EnvMode,
    start_from_origin: bool,
    status: Option<&VcsStatus>,
    scratch: bool,
) -> Result<Value, &'static str> {
    let is_repo = status.is_none_or(|s| s.is_repo);
    let offers = offers_workspace_modes(scratch, status);
    // `resolveLiveThreadBranchUpdate`: a draft in the checkout follows its live branch.
    let branch = match env_mode {
        EnvMode::Worktree if offers && draft.worktree_path.is_none() => draft.branch.clone(),
        _ => draft
            .branch
            .clone()
            .filter(|_| draft.worktree_path.is_some())
            .or_else(|| status.and_then(|s| s.ref_name.clone()))
            .or_else(|| draft.branch.clone()),
    };
    if env_mode == EnvMode::Worktree && offers && draft.worktree_path.is_none() {
        let Some(base) = branch else {
            return Err("Select a base branch before sending in New worktree mode.");
        };
        let mut strategy = json!({"type": "worktree", "baseRef": base});
        if start_from_origin {
            strategy["startFromOrigin"] = json!(true);
        }
        return Ok(strategy);
    }
    let mut strategy = match &draft.worktree_path {
        Some(path) => json!({"type": "existing_worktree", "worktreePath": path}),
        None => json!({"type": "root"}),
    };
    if let Some(branch) = branch.filter(|_| is_repo && !scratch) {
        strategy["branch"] = json!(branch);
    }
    Ok(strategy)
}

/// The open draft's `workspaceStrategy`, from its choices and its folder's status.
pub fn draft_strategy(stores: &Stores, project_id: &str, cx: &App) -> Result<Value, &'static str> {
    let shell = &stores.shell.read(cx).shell;
    let scratch = shell.project(project_id).is_some_and(|p| {
        stores
            .config
            .read(cx)
            .config
            .raw
            .get("scratchWorkspaceRoot")
            .and_then(Value::as_str)
            .is_some_and(|root| crate::ui::chat::same_path(&p.workspace_root, root))
    });
    let status = super::actions::status_of(stores, cx);
    launch_strategy(
        &draft(project_id, cx),
        env_mode(stores, project_id, cx),
        start_from_origin(stores, project_id, cx),
        status.as_ref(),
        scratch,
    )
}

/// `resolveCurrentWorkspaceLabel`.
pub fn current_label(worktree: Option<&str>) -> String {
    if worktree.is_some() {
        t("Current worktree")
    } else {
        t("Current checkout")
    }
}

/// `resolveEnvModeLabel`.
pub fn mode_label(mode: EnvMode, worktree: Option<&str>) -> String {
    match mode {
        EnvMode::Worktree => t("New worktree"),
        EnvMode::Local => current_label(worktree),
    }
}

/// The folder icon for a mode: a new worktree, an existing one, or the checkout.
pub fn mode_icon(mode: EnvMode, worktree: Option<&str>) -> Lucide {
    match (mode, worktree) {
        (EnvMode::Worktree, _) => Lucide::FolderGit2,
        (EnvMode::Local, Some(_)) => Lucide::FolderGit,
        (EnvMode::Local, None) => Lucide::Folder,
    }
}

/// `SelectItem` (and the menu's radio items): a 28px row, filled while selected.
fn option_row(
    id: &'static str,
    icon: Lucide,
    label: String,
    selected: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let accent_foreground = theme.accent_foreground;
    div()
        .id(id)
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
                .min_w_0()
                .child(
                    lucide(icon)
                        .size_3()
                        .flex_none()
                        .text_color(theme.muted_foreground),
                )
                .child(div().min_w_0().truncate().child(label)),
        )
}

/// `resolvePreviousWorktreeSeed`: the project's most recently updated thread in a worktree
/// other than the draft's, as its branch and path.
pub fn previous_worktree(
    stores: &Stores,
    project_id: &str,
    current: Option<&str>,
    cx: &App,
) -> Option<(Option<String>, String)> {
    let shell = &stores.shell.read(cx).shell;
    shell
        .threads
        .iter()
        .filter(|t| t.project_id == project_id)
        .filter_map(|t| {
            let path = t.worktree_path.as_deref().filter(|p| Some(*p) != current)?;
            let at = crate::model::timestamp_ms(t.updated_at.as_deref())?;
            Some((at, t.branch.clone(), path.to_owned()))
        })
        .max_by_key(|(at, ..)| *at)
        .map(|(_, branch, path)| (branch, path))
}

/// `PreviousWorktreeItemContent`: "Previous worktree" over its branch.
fn previous_row(branch: Option<String>, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let accent_foreground = theme.accent_foreground;
    div()
        .id("workspace-previous")
        .flex()
        .items_center()
        .min_h(px(28.))
        .px_2()
        .py_1()
        .rounded(px(4.))
        .tw_sm()
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(move |s| s.bg(accent).text_color(accent_foreground))
        .child(
            h_flex()
                .items_start()
                .gap_1p5()
                .min_w_0()
                .child(
                    // gpui-kit's `IconName` has no `History`; the synced asset is used by path.
                    gpui_kit::component::Icon::empty()
                        .path("icons/history.svg")
                        .size_3()
                        .mt_1()
                        .flex_none()
                        .text_color(theme.muted_foreground),
                )
                .child(
                    gpui_kit::component::v_flex()
                        .min_w_0()
                        .child(crate::i18n::t_jsx("Previous worktree"))
                        .children(branch.map(|branch| {
                            div()
                                .min_w_0()
                                .truncate()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(branch)
                        })),
                ),
        )
}

/// The "Workspace" group both menus show.
fn workspace_options(
    stores: &Stores,
    project_id: &str,
    mode: EnvMode,
    worktree: Option<String>,
    popover: Entity<gpui_kit::component::popover::PopoverState>,
    cx: &App,
) -> Vec<AnyElement> {
    let pick = |id: &'static str, target: EnvMode, cx: &App| {
        let (stores, project_id, popover) = (stores.clone(), project_id.to_owned(), popover.clone());
        option_row(
            id,
            mode_icon(target, worktree.as_deref()),
            mode_label(target, worktree.as_deref()),
            mode == target,
            cx,
        )
        .on_click(move |_, window, cx| {
            set_env_mode(&stores, &project_id, target, cx);
            popover.update(cx, |state, cx| state.dismiss(window, cx));
        })
        .into_any_element()
    };
    let mut options = vec![
        popup::label(crate::i18n::t_jsx("Workspace"), cx).into_any_element(),
        pick("workspace-local", EnvMode::Local, cx),
        pick("workspace-worktree", EnvMode::Worktree, cx),
    ];
    if let Some((branch, path)) = previous_worktree(stores, project_id, worktree.as_deref(), cx) {
        let (project_id, popover) = (project_id.to_owned(), popover.clone());
        options.push(
            previous_row(branch.clone(), cx)
                .on_click(move |_, window, cx| {
                    let (branch, path) = (branch.clone(), path.clone());
                    update_draft(
                        &project_id,
                        |d| {
                            d.branch = branch;
                            d.worktree_path = Some(path);
                            d.env_mode = Some(EnvMode::Worktree);
                        },
                        cx,
                    );
                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                })
                .into_any_element(),
        );
    }
    options
}

/// `BranchToolbarEnvModeSelector` on the composer strip: "Current checkout" or "New worktree".
pub fn mode_select(stores: &Stores, project_id: &str, cx: &App) -> AnyElement {
    let mode = env_mode(stores, project_id, cx);
    let worktree = draft(project_id, cx).worktree_path;
    let label = mode_label(mode, worktree.as_deref());
    let trigger = super::chip("draft-workspace", cx)
        .child(lucide(mode_icon(mode, worktree.as_deref())).size_3())
        .child(label.clone());
    let (stores, project_id) = (stores.clone(), project_id.to_owned());
    Popover::new("draft-workspace-menu")
        .appearance(false)
        .anchor(Anchor::TopLeft)
        .trigger(Chip::new(trigger).tooltip(label))
        .content(move |_, window, cx| {
            let popover = cx.entity();
            let wide = previous_worktree(&stores, &project_id, worktree.as_deref(), cx).is_some();
            let width = (f32::from(window.viewport_size().width) - 32.).min(336.);
            popup::surface(cx)
                .p_1()
                .when(wide, |s| s.w(px(width)))
                .children(workspace_options(
                &stores,
                &project_id,
                mode,
                worktree.clone(),
                popover,
                cx,
            ))
        })
        .into_any_element()
}

/// The card's run-context row for a draft whose folder offers worktrees: the machine, the
/// workspace icon, and a chevron that opens the Workspace menu.
pub fn run_context_menu(
    stores: &Stores,
    project_id: &str,
    row: impl FnOnce(bool, &App) -> Stateful<Div> + 'static,
    width: f32,
    on_open: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let mode = env_mode(stores, project_id, cx);
    let worktree = draft(project_id, cx).worktree_path;
    let (stores, project_id) = (stores.clone(), project_id.to_owned());
    Popover::new("details-run-context-menu")
        .appearance(false)
        .anchor(Anchor::TopLeft)
        .trigger(super::SelectRow::new(row))
        .trigger_style(StyleRefinement::default().w_full())
        .on_open_change(move |open, window, cx| on_open(*open, window, cx))
        .content(move |_, _, cx| {
            let popover = cx.entity();
            popup::menu(cx).w(px(width)).children(workspace_options(
                &stores,
                &project_id,
                mode,
                worktree.clone(),
                popover,
                cx,
            ))
        })
        .into_any_element()
}

/// The locked workspace label a started thread shows (`resolveLockedWorkspaceLabel`).
pub fn locked_label(worktree: Option<&str>, mode: EnvMode) -> String {
    match worktree {
        Some(path) => path
            .rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
            .unwrap_or("Worktree")
            .to_owned(),
        None if mode == EnvMode::Worktree => t("New worktree"),
        None => t("Local checkout"),
    }
}

#[cfg(test)]
mod tests {
    use super::{DraftWorkspace, launch_strategy, locked_label};
    use crate::model::vcs::{EnvMode, VcsStatus};
    use serde_json::json;

    fn repo(branch: &str) -> VcsStatus {
        VcsStatus::parse(&json!({"local": {"isRepo": true, "refName": branch}}))
    }

    #[test]
    fn a_checkout_draft_launches_at_the_root_on_its_live_branch() {
        let draft = DraftWorkspace::default();
        let status = repo("master");
        assert_eq!(
            launch_strategy(&draft, EnvMode::Local, false, Some(&status), false).unwrap(),
            json!({"type": "root", "branch": "master"})
        );
        // No project has no git.
        assert_eq!(
            launch_strategy(&draft, EnvMode::Local, false, Some(&status), true).unwrap(),
            json!({"type": "root"})
        );
    }

    #[test]
    fn a_worktree_draft_needs_a_base_and_may_start_from_the_remote() {
        let status = repo("master");
        let mut draft = DraftWorkspace::default();
        assert!(launch_strategy(&draft, EnvMode::Worktree, false, Some(&status), false).is_err());
        draft.branch = Some("main".into());
        assert_eq!(
            launch_strategy(&draft, EnvMode::Worktree, true, Some(&status), false).unwrap(),
            json!({"type": "worktree", "baseRef": "main", "startFromOrigin": true})
        );
        // A plain folder's worktree keeps each repository on its default branch.
        let plain = VcsStatus::parse(&json!({"local": {"isRepo": false}}));
        assert_eq!(
            launch_strategy(&DraftWorkspace::default(), EnvMode::Worktree, false, Some(&plain), false)
                .unwrap(),
            json!({"type": "root"})
        );
    }

    #[test]
    fn a_ref_from_another_worktree_runs_there() {
        let draft = DraftWorkspace {
            env_mode: Some(EnvMode::Worktree),
            branch: Some("feature".into()),
            worktree_path: Some("/wt/feature".into()),
            start_from_origin: None,
        };
        assert_eq!(
            launch_strategy(&draft, EnvMode::Worktree, false, Some(&repo("master")), false).unwrap(),
            json!({"type": "existing_worktree", "worktreePath": "/wt/feature", "branch": "feature"})
        );
        assert_eq!(locked_label(Some("/wt/feature/"), EnvMode::Worktree), "feature");
        assert_eq!(locked_label(None, EnvMode::Local), "Local checkout");
    }
}
