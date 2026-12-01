//! The environment that acts on a pull request (`ActOnEnvironmentPicker`): on a page, any
//! environment holding a copy of its repository can check it out and open threads on it.

use super::PullRequestDetailView;
use crate::environment::EnvId;
use crate::model::change_request::Detail;
use crate::model::pr_review::{Pickable, pickable_environments};
use crate::ui::widgets::lucide;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

impl PullRequestDetailView {
    /// The environment holding the pull request's project.
    pub(super) fn own_env(&self, detail: &Detail, cx: &App) -> EnvId {
        self.stores.project_env(&detail.project_id, cx)
    }

    /// `pickableEnvironments`: only on a page; a thread's panel acts where the thread is.
    pub(super) fn pickable(&self, detail: &Detail, cx: &App) -> Vec<Pickable> {
        if self.in_thread(cx) {
            return Vec::new();
        }
        let env = self.own_env(detail, cx);
        let environments: Vec<(EnvId, String, &'static str)> = self
            .stores
            .environment_views(cx)
            .into_iter()
            .map(|view| (view.id, view.label, view.machine))
            .collect();
        let projects = &self.stores.shell.read(cx).shell.projects;
        pickable_environments((&env, &detail.project_id), projects, &environments)
    }

    /// `acting`: the environment picked for this pull request, else its own.
    pub(super) fn acting(&self, detail: &Detail, cx: &App) -> Option<Pickable> {
        let chosen = self
            .acting_env
            .as_ref()
            .filter(|(url, _)| *url == detail.url)
            .map(|(_, env)| env.clone())
            .unwrap_or_else(|| self.own_env(detail, cx));
        self.pickable(detail, cx).into_iter().find(|p| p.env == chosen)
    }

    /// `actingEnvironmentId`.
    pub(super) fn acting_env_id(&self, detail: &Detail, cx: &App) -> EnvId {
        self.acting(detail, cx).map_or_else(|| self.own_env(detail, cx), |p| p.env)
    }

    /// `checkoutRoot`: the acting environment's copy, else the pull request's own folder.
    pub(super) fn checkout_root(&self, detail: &Detail, cx: &App) -> String {
        self.acting(detail, cx).map_or_else(|| detail.workspace_root.clone(), |p| p.workspace_root)
    }

    /// The project a thread opened from here starts in (`acting?.projectId ?? detail.projectId`).
    pub(super) fn acting_project(&self, detail: &Detail, cx: &App) -> String {
        self.acting(detail, cx).map_or_else(|| detail.project_id.clone(), |p| p.project_id)
    }

    /// `ActOnEnvironmentPicker`: a separator, then one radio row per environment.
    pub(super) fn render_acting_picker(&self, detail: &Detail, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let pickable = self.pickable(detail, cx);
        if pickable.is_empty() {
            return Vec::new();
        }
        let chosen = self.acting_env_id(detail, cx);
        let enabled = self.handoff.is_none();
        let url = detail.url.clone();
        let mut rows = vec![crate::ui::popup::separator(cx).into_any_element()];
        for (index, pick) in pickable.into_iter().enumerate() {
            let url = url.clone();
            let env = pick.env.clone();
            rows.push(
                crate::ui::pages::item(("pr-acting-env", index), pick.env == chosen, enabled, cx)
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(lucide(crate::environment::machine_icon(pick.machine)).size(px(14.)).flex_none())
                            .child(div().min_w_0().truncate().child(pick.label)),
                    )
                    .when(enabled, |row| {
                        row.on_click(cx.listener(move |this, _, _, cx| {
                            this.acting_env = Some((url.clone(), env.clone()));
                            cx.notify();
                        }))
                    })
                    .into_any_element(),
            );
        }
        rows
    }
}
