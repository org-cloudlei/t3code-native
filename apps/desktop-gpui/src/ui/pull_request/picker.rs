//! `PullRequestCandidatePicker` behind the Summary's Reviewers and Labels rows
//! (`PullRequestReviewerPicker.tsx`, `PullRequestLabelPicker.tsx`): a searchable list of who can
//! review or which labels exist; picks toggle a draft that is sent when the picker closes.

use super::{PullRequestDetailView, parts};
use crate::i18n::{t, t_with};
use crate::state::Toast;
use crate::ui::dialog::Variant;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Reviewers,
    Labels,
}

impl Kind {
    fn menu(self) -> &'static str {
        match self {
            Kind::Reviewers => "pr-reviewers",
            Kind::Labels => "pr-labels",
        }
    }
}

pub struct Picker {
    pub kind: Kind,
    candidates: Option<Vec<Value>>,
    truncated: bool,
    error: Option<String>,
    /// Picks against what the host has, by candidate key (`selectionChanges`).
    draft: HashMap<String, (bool, Value)>,
    search: Entity<InputState>,
    _subscription: Subscription,
}

fn key(kind: Kind, candidate: &Value) -> String {
    match kind {
        Kind::Reviewers => format!(
            "{}:{}",
            candidate.get("kind").and_then(Value::as_str).unwrap_or("user"),
            candidate.get("id").and_then(Value::as_str).unwrap_or("")
        ),
        Kind::Labels => candidate.get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
    }
}

fn applied(kind: Kind, candidate: &Value) -> bool {
    let field = if kind == Kind::Reviewers { "isRequested" } else { "isApplied" };
    candidate.get(field).and_then(Value::as_bool) == Some(true)
}

impl PullRequestDetailView {
    /// The picker's trigger: a ghost icon button, or an inert one explaining why not.
    pub(super) fn picker_trigger(&self, kind: Kind, allowed: bool, cx: &mut Context<Self>) -> AnyElement {
        let (icon, label, reason) = match kind {
            Kind::Reviewers => (
                Lucide::UserPlus,
                t("Request a review"),
                t("Asking someone to review needs write access on this repository"),
            ),
            Kind::Labels => (Lucide::Tag, t("Change labels"), t("Changing labels needs triage access on this repository")),
        };
        let open = self.menus.is_open(kind.menu());
        let accent = cx.theme().accent;
        let button = parts::icon_xs(SharedString::from(format!("{}-trigger", kind.menu())), icon, Variant::Ghost, cx)
            .relative()
            .when(open, |b| b.bg(accent))
            .child(self.menus.anchors.recorder(kind.menu()));
        if !allowed {
            return button.opacity(0.64).cursor_not_allowed().tooltip(tip(reason)).into_any_element();
        }
        button
            .tooltip(tip(label))
            .on_click(cx.listener(move |this, _, window, cx| this.open_picker(kind, window, cx)))
            .into_any_element()
    }

    fn open_picker(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if self.menus.is_open(kind.menu()) {
            self.close_menus(cx);
            return;
        }
        self.close_menus(cx);
        self.menus.toggle(kind.menu());
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(match kind {
                Kind::Reviewers => t("Search people with access"),
                Kind::Labels => t("Search labels"),
            })
        });
        search.update(cx, |state, cx| state.focus(window, cx));
        let subscription = cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        self.picker = Some(Picker {
            kind,
            candidates: None,
            truncated: false,
            error: None,
            draft: HashMap::new(),
            search,
            _subscription: subscription,
        });
        let tag = match kind {
            Kind::Reviewers => "pullRequests.reviewerCandidates",
            Kind::Labels => "pullRequests.labelCandidates",
        };
        let reply = self.stores.client.call_with_reply(tag, self.reference.to_json());
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let _ = this.update(cx, |this, cx| {
                let Some(picker) = this.picker.as_mut().filter(|p| p.kind == kind) else {
                    return;
                };
                match result {
                    Ok(value) => {
                        picker.candidates = Some(
                            value
                                .get("candidates")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default(),
                        );
                        picker.truncated = value.get("truncated").and_then(Value::as_bool) == Some(true);
                    }
                    Err(error) => picker.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Closes the open menu; a closing picker sends what changed, removals first.
    pub(super) fn close_menus(&mut self, cx: &mut Context<Self>) {
        self.menus.close();
        if let Some(picker) = self.picker.take() {
            let mut add = Vec::new();
            let mut remove = Vec::new();
            for (selected, candidate) in picker.draft.into_values() {
                if selected { add.push(candidate) } else { remove.push(candidate) }
            }
            for (people, on) in [(remove, false), (add, true)] {
                if people.is_empty() {
                    continue;
                }
                self.send_change(picker.kind, people, on, cx);
            }
        }
        cx.notify();
    }

    fn send_change(&mut self, kind: Kind, items: Vec<Value>, on: bool, cx: &mut Context<Self>) {
        // `PULL_REQUEST_CHANGE_BATCH_LIMIT`.
        for batch in items.chunks(25) {
            let (tag, input) = match kind {
                Kind::Reviewers => (
                    "pullRequests.requestReviewers",
                    self.reference.with(json!({
                        "reviewers": batch.iter().map(|c| json!({"id": c.get("id"), "kind": c.get("kind")})).collect::<Vec<_>>(),
                        "requested": on,
                    })),
                ),
                Kind::Labels => (
                    "pullRequests.setLabels",
                    self.reference.with(json!({
                        "labels": batch.iter().filter_map(|c| c.get("name").cloned()).collect::<Vec<_>>(),
                        "applied": on,
                    })),
                ),
            };
            let names = batch
                .iter()
                .filter_map(|c| c.get(if kind == Kind::Reviewers { "login" } else { "name" }).and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(", ");
            let reply = self.stores.client.call_with_reply(tag, input);
            cx.spawn(async move |this, cx| {
                let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
                let _ = this.update(cx, |this, cx| {
                    if let Err(error) = result {
                        let title = match (kind, on) {
                            (Kind::Reviewers, true) => t_with("Could not ask {logins} for a review", &[("logins", &names)]),
                            (Kind::Reviewers, false) => {
                                t_with("Could not take back the review request to {logins}", &[("logins", &names)])
                            }
                            (Kind::Labels, true) => t_with("Could not put {names} on", &[("names", &names)]),
                            (Kind::Labels, false) => t_with("Could not take {names} off", &[("names", &names)]),
                        };
                        this.stores.show_toast(Toast::error(title).error_description(error), cx);
                    }
                    let reference = this.reference.clone();
                    this.store.update(cx, |store, cx| store.load(&reference, true, cx));
                });
            })
            .detach();
        }
    }

    pub(super) fn render_picker(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let mut panel = crate::ui::pages::menu_panel(288., cx).w(px(288.)).p_0();
        let Some(picker) = &self.picker else {
            return panel;
        };
        let kind = picker.kind;
        panel = panel.child(
            div()
                .px_2()
                .py(px(6.))
                .border_b_1()
                .border_color(theme.border)
                .tw_sm()
                .child(Input::new(&picker.search).appearance(false).cleanable(false)),
        );
        let query = picker.search.read(cx).value().trim().to_lowercase();
        let mut list = v_flex().p_1();
        match (&picker.candidates, &picker.error) {
            (_, Some(error)) => {
                let label = if kind == Kind::Reviewers {
                    t("The people with access could not be read.")
                } else {
                    t("The labels could not be read.")
                };
                list = list.child(div().p_2().tw_xs().text_color(theme.muted_foreground).child(format!("{label} {error}")));
            }
            (None, None) => {
                let bar = theme.muted_foreground.opacity(0.15);
                list = list.children((0..4).map(|_| {
                    h_flex()
                        .h(px(28.))
                        .px_2()
                        .gap_2()
                        .child(div().size(px(16.)).rounded_full().bg(bar))
                        .child(div().w(px(120.)).h(px(10.)).rounded(px(4.)).bg(bar))
                }));
            }
            (Some(candidates), None) => {
                let shown: Vec<&Value> = candidates
                    .iter()
                    .filter(|c| {
                        query.is_empty()
                            || ["login", "name"].iter().any(|field| {
                                c.get(*field)
                                    .and_then(Value::as_str)
                                    .is_some_and(|v| v.to_lowercase().contains(&query))
                            })
                    })
                    .collect();
                if shown.is_empty() {
                    let text = match (kind, query.is_empty()) {
                        (Kind::Reviewers, true) => t("Nobody else has access to this repository."),
                        (Kind::Reviewers, false) => t("Nobody with access matches that."),
                        (Kind::Labels, true) => t("This repository has no labels."),
                        (Kind::Labels, false) => t("No label matches that."),
                    };
                    list = list.child(div().p_2().tw_xs().text_color(theme.muted_foreground).child(text));
                }
                for (index, candidate) in shown.into_iter().enumerate() {
                    let candidate_key = key(kind, candidate);
                    let selected = picker
                        .draft
                        .get(&candidate_key)
                        .map_or(applied(kind, candidate), |(on, _)| *on);
                    let content: AnyElement = match kind {
                        Kind::Reviewers => {
                            let login = candidate.get("login").and_then(Value::as_str).unwrap_or("ghost");
                            let avatar = crate::ui::avatar::avatar(
                                login,
                                candidate.get("avatarUrl").and_then(Value::as_str),
                                16.,
                                window,
                                cx,
                            );
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(6.))
                                .child(avatar)
                                .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(login.to_owned()))
                                .when(candidate.get("kind").and_then(Value::as_str) == Some("team"), |d| {
                                    d.child(div().flex_none().text_color(theme.muted_foreground).child("team"))
                                })
                                .into_any_element()
                        }
                        Kind::Labels => {
                            let name = candidate.get("name").and_then(Value::as_str).unwrap_or("");
                            let color = crate::model::pull_requests::label_color(candidate.get("color").and_then(Value::as_str));
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .child(crate::ui::pages::label_chip(name, color, None, cx).h(px(18.)).px(px(5.)).tw_xs())
                                .into_any_element()
                        }
                    };
                    let candidate = candidate.clone();
                    let initially = applied(kind, &candidate);
                    list = list.child(
                        crate::ui::pages::item(SharedString::from(format!("{}-{index}", kind.menu())), false, true, cx)
                            .tw_xs()
                            .child(content)
                            .when(selected, |row| row.child(lucide(Lucide::Check).size(px(14.)).flex_none()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let Some(picker) = this.picker.as_mut() else { return };
                                let key = key(kind, &candidate);
                                let now = picker.draft.get(&key).map_or(initially, |(on, _)| *on);
                                if !now == initially {
                                    picker.draft.remove(&key);
                                } else {
                                    picker.draft.insert(key, (!now, candidate.clone()));
                                }
                                cx.notify();
                            })),
                    );
                }
                if picker.truncated {
                    list = list.child(
                        div()
                            .px_2()
                            .py(px(6.))
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(match kind {
                                Kind::Reviewers => t(
                                    "This repository has more people with access than are listed here. Search to find them.",
                                ),
                                Kind::Labels => {
                                    t("This repository has more labels than are listed here. Apply the rest on the host.")
                                }
                            }),
                    );
                }
            }
        }
        panel.child(div().id(SharedString::from(format!("{}-list", kind.menu()))).max_h(px(288.)).overflow_y_scroll().child(list))
    }
}
