//! The Code tab (`PullRequestCodeTab.tsx`): the pull request's diff as the Diff surface draws
//! one (`ui::diff`), under the tab's toolbar of file count, totals and expand-all.

use super::{PullRequestDetailView, parts};
use crate::model::diff::FileStat;
use crate::state::Stores;
use crate::ui::dialog::Variant;
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::*;
use serde_json::json;
use std::rc::Rc;

/// `diffLayout`, which the Diff surface's stacked/split toggle also sets.
pub fn split(stores: &Stores, cx: &App) -> bool {
    crate::ui::settings::client_value(&stores.prefs.read(cx).prefs, "diffLayout") == json!("split")
}

fn wrap(stores: &Stores, cx: &App) -> bool {
    crate::ui::settings::client_value(&stores.prefs.read(cx).prefs, "wordWrap")
        .as_bool()
        .unwrap_or(true)
}

impl PullRequestDetailView {
    fn toggle_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_owned());
        }
        self.rebuild(cx);
    }

    pub(super) fn render_code(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let slot = self.slot(cx);
        let diff = slot.and_then(|s| s.diff.clone());
        let message = |text: String| {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .px_5()
                .tw_xs()
                .text_color(theme.muted_foreground.opacity(0.7))
                .child(text)
                .into_any_element()
        };
        let Some(diff) = diff else {
            return match slot.and_then(|s| s.diff_error.clone()) {
                Some(error) if !slot.is_some_and(|s| s.diff_pending) => message(error),
                _ => message(format!("Loading {} diff...", self.term(cx).singular)),
            };
        };
        let files = diff.files.len();
        let (additions, deletions) = diff.totals();
        let all_open = files > 0 && diff.files.iter().all(|f| self.expanded.contains(&f.path));
        let toolbar = h_flex()
            .h(px(40.))
            .flex_none()
            .justify_between()
            .gap_2()
            .border_b_1()
            .border_color(theme.border.opacity(0.6))
            .bg(theme.background)
            .px_4()
            .tw_xs()
            .text_color(theme.muted_foreground)
            .child(
                parts::meta_line(
                    vec![
                        div()
                            .flex_none()
                            .child(format!("{files} {}", if files == 1 { "file" } else { "files" }))
                            .into_any_element(),
                    ]
                    .into_iter()
                    .chain(parts::diff_stat(additions, deletions, cx).map(IntoElement::into_any_element))
                    .collect(),
                    cx,
                )
                .flex_1(),
            )
            .child(
                parts::xs_button(
                    "pr-code-expand",
                    None,
                    if all_open { "Collapse all" } else { "Expand all" },
                    Variant::GhostMuted,
                    files > 0,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let paths: Vec<String> = this
                        .slot(cx)
                        .and_then(|s| s.diff.clone())
                        .map(|d| d.files.iter().map(|f| f.path.clone()).collect())
                        .unwrap_or_default();
                    if all_open {
                        this.expanded.clear();
                    } else {
                        this.expanded.extend(paths);
                    }
                    this.rebuild(cx);
                })),
            );
        if files == 0 {
            return v_flex()
                .size_full()
                .child(toolbar)
                .child(message("No changes".into()))
                .into_any_element();
        }
        let lines = self.code_lines.clone();
        let wrap = wrap(&self.stores, cx);
        let view = cx.entity().downgrade();
        let toggle: crate::ui::diff::Toggle = Rc::new(move |path: &str, cx: &mut App| {
            let path = path.to_owned();
            let _ = view.update(cx, |this, cx| this.toggle_file(&path, cx));
        });
        let stats: Rc<Vec<FileStat>> = Rc::new(diff.files.clone());
        let file = move |index: usize, _: &App| stats.get(index).cloned();
        let body = list(self.code_list.clone(), move |index, _, cx| {
            crate::ui::diff::DiffView::render_line(&lines[index], index, wrap, &file, toggle.clone(), cx)
        })
        .size_full();
        v_flex()
            .size_full()
            .child(toolbar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .child(crate::ui::widgets::scrollbar("pr-code-scrollbar", &self.code_list, cx)),
            )
            .into_any_element()
    }
}
