//! Repositories: `chat/ThreadRepositorySections.tsx` over `threadRepositorySections` and
//! `threadChangedRepositories` (`client-runtime/state/threadRepositories.ts`). Git state and
//! actions for the other repositories a thread changed, each folded to one row until opened.
//! Folded sections keep only a local status; the open one's actions read the remote too.

use super::actions::{self, GitTarget};
use super::blocks::Size;
use super::{ROW, fill, icon};
use crate::model::str_field;
use crate::model::thread::ThreadDetail;
use crate::model::vcs::VcsStatus;
use crate::state::Stores;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;

/// `THREAD_REPOSITORY_SECTIONS_VISIBLE`.
pub const VISIBLE: usize = 4;

/// The stream that holds one repository's status.
pub fn stream(cwd: &str) -> String {
    format!("details-repository:{cwd}")
}

/// `ThreadRepositorySection` for a repository the thread changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    /// The repository's path; stable across renders.
    pub key: String,
    pub name: String,
    pub cwd: String,
}

fn basename(path: &str) -> String {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_owned()
}

/// `threadChangedRepositories`: by name and path, then most recently changed first.
pub fn changed(detail: &ThreadDetail) -> Vec<Section> {
    let mut scopes: Vec<(String, Section)> = detail
        .entities
        .checkpoint_scopes
        .iter()
        .filter_map(|scope| {
            let path = str_field(scope, "repositoryPath")?.to_owned();
            let cwd = str_field(scope, "cwd")?.to_owned();
            Some((
                str_field(scope, "id")?.to_owned(),
                Section {
                    name: str_field(scope, "label")
                        .map(str::to_owned)
                        .unwrap_or_else(|| basename(&cwd)),
                    key: path,
                    cwd,
                },
            ))
        })
        .collect();
    scopes.sort_by(|a, b| a.1.name.cmp(&b.1.name).then_with(|| a.1.key.cmp(&b.1.key)));
    if scopes.len() >= 2 {
        let last = |scope: &str| {
            detail
                .entities
                .checkpoints
                .iter()
                .filter(|c| {
                    str_field(c, "scopeId") == Some(scope)
                        && c.get("runId").is_some_and(|r| !r.is_null())
                })
                .filter_map(|c| c.get("ordinalWithinScope").and_then(Value::as_i64))
                .max()
                .unwrap_or(-1)
        };
        scopes.sort_by_key(|(id, _)| std::cmp::Reverse(last(id)));
    }
    scopes.into_iter().map(|(_, section)| section).collect()
}

/// `threadRepositorySections` without pins or a task folder: the changed repositories but the
/// thread's own folder, the first few unless all are asked for.
pub fn sections(
    changed: Vec<Section>,
    thread_cwd: Option<&str>,
    show_all: bool,
) -> (Vec<Section>, usize) {
    let mut seen: Vec<String> = thread_cwd.map(str::to_owned).into_iter().collect();
    let mut all = Vec::new();
    for section in changed {
        if !seen.contains(&section.key) {
            seen.push(section.key.clone());
            all.push(section);
        }
    }
    if show_all || all.len() <= VISIBLE {
        return (all, 0);
    }
    let hidden = all.len() - VISIBLE;
    all.truncate(VISIBLE);
    (all, hidden)
}

/// The sections, the open one's actions, and "Show N more"; sections past the first few scroll
/// as the web's overflow does.
pub fn size(
    shown: &[Section],
    hidden: usize,
    show_all: bool,
    expanded: Option<&str>,
    cx: &App,
) -> Size {
    let mut size = Size::ZERO;
    for (index, section) in shown.iter().enumerate() {
        let mut height = ROW;
        if expanded == Some(section.key.as_str()) {
            height += actions::row_height(&section.cwd, cx);
        }
        if index >= VISIBLE {
            size.lists += height;
        } else {
            size.fitting += height;
        }
    }
    if hidden > 0 || (show_all && shown.len() > VISIBLE) {
        size.fitting += ROW;
    }
    size
}

/// `repositorySectionSummary`.
struct Summary {
    branch: Option<String>,
    is_repo: bool,
    changed_files: usize,
    insertions: u64,
    deletions: u64,
    pull_request: Option<u64>,
}

fn summary(status: Option<&Value>) -> Option<Summary> {
    let raw = status?;
    let status = VcsStatus::parse(raw);
    Some(Summary {
        branch: status.ref_name.clone(),
        is_repo: status.is_repo,
        changed_files: status.files.len(),
        insertions: status.working_tree.0,
        deletions: status.working_tree.1,
        pull_request: raw.pointer("/remote/pr/number").and_then(Value::as_u64),
    })
}

/// What the block's sections and menus keep: the open section and whether all show.
#[derive(Default)]
pub struct State {
    thread: Option<String>,
    pub expanded: Option<String>,
    pub show_all: bool,
    pub menu: bool,
    /// The streams held, by repository folder, with whether each reads the remote.
    pub held: Vec<(String, bool)>,
}

impl State {
    pub fn follow(&mut self, thread: Option<&str>) {
        if self.thread.as_deref() != thread {
            self.thread = thread.map(str::to_owned);
            self.expanded = None;
            self.show_all = false;
            self.menu = false;
        }
    }

    /// Holds a status stream for each shown section, with the remote for the open one, and
    /// drops the rest (`useEnvironmentQuery` mounts and unmounts with each section).
    pub fn hold(&mut self, stores: &Stores, wanted: Vec<(String, bool)>) {
        for (cwd, remote) in &self.held {
            if !wanted.iter().any(|(c, r)| c == cwd && r == remote) {
                stores.client.unsubscribe(stream(cwd));
            }
        }
        for (cwd, remote) in &wanted {
            if !self.held.iter().any(|(c, r)| c == cwd && r == remote) {
                stores.client.subscribe(
                    stream(cwd),
                    "subscribeVcsStatus",
                    serde_json::json!({"cwd": cwd, "includeRemote": remote}),
                );
            }
        }
        self.held = wanted;
    }
}

/// The block's rows.
#[allow(clippy::too_many_arguments)]
pub fn render(
    stores: &Stores,
    shown: &[Section],
    hidden: usize,
    state: &State,
    thread: Option<(String, Option<String>)>,
    width: f32,
    update: impl Fn(&mut App, &dyn Fn(&mut State)) + Clone + 'static,
    cx: &App,
) -> Vec<AnyElement> {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let fill = fill(cx);
    let streams = &stores.streams.read(cx).items;
    let mut rows = Vec::new();
    for section in shown {
        let open = state.expanded.as_deref() == Some(section.key.as_str());
        let raw = streams.get(&stream(&section.cwd));
        let summary = summary(raw);
        let detail = match &summary {
            None => String::new(),
            Some(s) if !s.is_repo => crate::i18n::t("Not a Git repository"),
            Some(s) => s.branch.clone().unwrap_or_else(|| crate::i18n::t("Detached HEAD")),
        };
        let counts = summary.as_ref().filter(|s| s.is_repo).map(|s| {
            h_flex()
                .ml_auto()
                .pl_2()
                .flex_none()
                .gap_2()
                .font_family(theme.mono_font_family.clone())
                .when_some(s.pull_request, |d, number| {
                    d.child(
                        div()
                            .font_family(theme.font_family.clone())
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.muted_foreground)
                            .child(format!("#{number}")),
                    )
                })
                .when(s.changed_files > 0, |d| {
                    d.child(
                        div()
                            .text_color(extra.success_foreground)
                            .child(format!("+{}", super::format_count(s.insertions))),
                    )
                    .child(
                        div()
                            .text_color(extra.error_foreground)
                            .child(format!("-{}", super::format_count(s.deletions))),
                    )
                })
        });
        let key = section.key.clone();
        let toggle = update.clone();
        rows.push(
            super::row(SharedString::from(format!("details-repository-{key}")), cx)
                .cursor_pointer()
                .hover(move |s| s.bg(fill))
                .on_click(move |_, _, cx| {
                    let key = key.clone();
                    toggle(cx, &move |s: &mut State| {
                        s.expanded = if s.expanded.as_deref() == Some(key.as_str()) {
                            None
                        } else {
                            Some(key.clone())
                        };
                    })
                })
                .child(icon(
                    if open {
                        Lucide::ChevronDown
                    } else {
                        Lucide::ChevronRight
                    },
                    16.,
                    cx,
                ))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_none()
                                .max_w(px((width - 60.) * 2. / 3.))
                                .truncate()
                                .child(section.name.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(theme.muted_foreground)
                                .child(detail),
                        )
                        .children(counts),
                )
                .into_any_element(),
        );
        if open {
            let status = raw.map(VcsStatus::parse);
            let target = GitTarget {
                cwd: section.cwd.clone(),
                name: section.name.clone(),
                thread: thread.clone(),
                draft_project: None,
                project_id: None,
            };
            let menu = update.clone();
            rows.push(
                div()
                    .pl_4()
                    .child(actions::render_row(
                        stores,
                        &target,
                        status.as_ref(),
                        width - 16.,
                        state.menu,
                        move |open, _, cx| menu(cx, &move |s: &mut State| s.menu = open),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
    }
    if hidden > 0 || (state.show_all && shown.len() > VISIBLE) {
        let (muted, hover) = (theme.muted_foreground, theme.foreground.opacity(0.8));
        rows.push(
            super::row("details-repositories-more", cx)
                .text_color(muted)
                .cursor_pointer()
                .hover(move |s| s.bg(fill).text_color(hover))
                .on_click(move |_, _, cx| update(cx, &|s: &mut State| s.show_all = !s.show_all))
                .child(
                    super::label(if state.show_all {
                        crate::i18n::t("Show fewer")
                    } else {
                        crate::i18n::t_with("Show {count} more", &[("count", &crate::i18n::number(hidden))])
                    })
                    .ml(px(26.)),
                )
                .into_any_element(),
        );
    }
    vec![v_flex().children(rows).into_any_element()]
}

#[cfg(test)]
mod tests {
    use super::{Section, changed, sections};
    use crate::model::thread::ThreadDetail;
    use serde_json::json;

    #[test]
    fn changed_repositories_sort_by_their_latest_change() {
        let mut detail = ThreadDetail::default();
        detail.apply(&json!({"kind": "snapshot", "projection": {
            "thread": {"id": "t"},
            "checkpointScopes": [
                {"id": "root", "cwd": "/w", "parentScopeId": null},
                {"id": "a", "cwd": "/w/api", "repositoryPath": "/w/api", "parentScopeId": "root"},
                {"id": "b", "cwd": "/w/web", "label": "Web", "repositoryPath": "/w/web", "parentScopeId": "root"},
            ],
            "checkpoints": [
                {"scopeId": "a", "runId": "r1", "ordinalWithinScope": 1},
                {"scopeId": "b", "runId": "r2", "ordinalWithinScope": 2},
            ],
        }}));
        let list = changed(&detail);
        let names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Web", "api"]);
        let (shown, hidden) = sections(list, Some("/w/web"), false);
        assert_eq!((shown.len(), hidden), (1, 0));
    }

    #[test]
    fn sections_past_the_first_four_fold_away() {
        let section = |n: usize| Section {
            key: format!("/r{n}"),
            name: format!("r{n}"),
            cwd: format!("/r{n}"),
        };
        let all: Vec<Section> = (0..6).map(section).collect();
        let (shown, hidden) = sections(all.clone(), None, false);
        assert_eq!((shown.len(), hidden), (4, 2));
        let (shown, hidden) = sections(all, None, true);
        assert_eq!((shown.len(), hidden), (6, 0));
    }
}
