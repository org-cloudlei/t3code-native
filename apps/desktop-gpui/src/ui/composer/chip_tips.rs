//! What hovering a composer chip shows: `EnvironmentContextChip`'s tooltip, `ThreadContextChip`'s
//! `ThreadChipHoverCard`, `PullRequestChip`'s `PullRequestContextDetails` and `UnresolvedChip`'s
//! note. File chips name their path in the renderer itself.

use super::ComposerView;
use super::chip::{self, ChipIcon};
use crate::i18n::{t, t_with};
use crate::model::str_field;
use crate::ui::widgets::{Typography, lucide, project_badge, provider_logo, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone)]
pub struct ThreadCard {
    title: String,
    project: Option<String>,
    branch: Option<String>,
    /// The provider's driver and the model's label.
    model: Option<(String, String)>,
    unreadable: bool,
}

#[derive(Clone)]
pub struct PullCard {
    state: &'static str,
    heading: String,
    title: String,
    head: String,
    base: String,
    /// The pull request a project here can read, which shows the live preview instead.
    pub(super) target: Option<crate::model::change_request::Reference>,
}

#[derive(Clone)]
pub enum ChipTip {
    Text(String),
    Thread(ThreadCard),
    PullRequest(PullCard),
}

impl ComposerView {
    /// Each chip's tooltip, by its token id.
    pub(super) fn chip_tips(&self, cx: &App) -> HashMap<SharedString, ChipTip> {
        let mut tips = HashMap::new();
        let tokens = self.input.read(cx).tokens();
        let kinds: Vec<ChipIcon> = tokens.iter().map(|span| chip::token_icon(span.token().id())).collect();
        if !tokens.iter().any(|span| span.token().id().starts_with("ctx")) {
            return tips;
        }
        let shell = &self.stores.shell.read(cx).shell;
        let config = &self.stores.view_config(cx).read(cx).config;
        let here = self.composer_environment_id(cx);
        // The composer renders on every keystroke, so the environments are read only for the
        // chips that name one.
        let linked = if kinds.iter().any(|k| matches!(k, ChipIcon::Thread(_))) { self.linked_machines(cx) } else { Vec::new() };
        let known: Vec<String> = if kinds.iter().any(|k| matches!(k, ChipIcon::Machine(_))) {
            self.stores
                .environment_views(cx)
                .iter()
                .filter_map(|view| view.environment.as_ref().and_then(|e| str_field(e, "environmentId")).map(str::to_owned))
                .collect()
        } else {
            Vec::new()
        };
        for span in tokens {
            let id = span.token().id().clone();
            let icon = chip::token_icon(&id);
            let record = chip::token_context_id(&id).and_then(|context_id| self.thread_record(context_id));
            let tip = match (&icon, record) {
                (ChipIcon::Unresolved, _) if id.starts_with("ctx") => {
                    Some(ChipTip::Text(t("This context is no longer available. Remove it or attach it again.")))
                }
                (ChipIcon::Machine(_), Some(record)) => {
                    let environment = str_field(record, "environmentId").unwrap_or_default();
                    Some(ChipTip::Text(if known.iter().any(|k| k == environment) {
                        t("T3 Code environment")
                    } else {
                        t("Machine not in this app")
                    }))
                }
                (ChipIcon::Thread(_), Some(record)) => {
                    let thread_id = str_field(record, "threadId").unwrap_or_default();
                    let environment = str_field(record, "environmentId").unwrap_or_default();
                    let thread = shell.thread(thread_id);
                    let title = thread
                        .map(|t| t.title.trim())
                        .filter(|t| !t.is_empty())
                        .or_else(|| str_field(record, "title"))
                        .unwrap_or_default()
                        .to_owned();
                    let model = thread.and_then(|thread| {
                        let instance = thread.provider_instance_id.clone().or_else(|| {
                            thread.model_selection.as_ref()?.get("instanceId")?.as_str().map(str::to_owned)
                        })?;
                        let provider = config.provider(&instance)?;
                        let selection = thread.model_selection.clone().unwrap_or(Value::Null);
                        let label = config.model_label(&selection);
                        let label = if label.is_empty() {
                            str_field(&selection, "model").unwrap_or_default().trim().to_owned()
                        } else {
                            label
                        };
                        (!label.is_empty()).then(|| (provider.driver.clone(), label))
                    });
                    Some(ChipTip::Thread(ThreadCard {
                        title,
                        project: thread.and_then(|t| shell.project(&t.project_id)).map(|p| p.title.clone()),
                        branch: thread.and_then(|t| t.branch.clone()).filter(|b| !b.is_empty()),
                        model,
                        unreadable: !here.is_empty() && environment != here && !linked.iter().any(|(id, _)| id == environment),
                    }))
                }
                (ChipIcon::PullRequest(_), Some(record)) => self.pull_card(record, cx).map(ChipTip::PullRequest),
                _ => None,
            };
            if let Some(tip) = tip {
                tips.insert(id, tip);
            }
        }
        tips
    }
}

impl ComposerView {
    /// A pull request chip's record as `PullRequestContextDetails` shows it.
    pub(super) fn pull_card(&self, record: &Value, cx: &App) -> Option<PullCard> {
        let pull = record.get("pullRequest").filter(|p| p.is_object())?;
        let text = |key| str_field(pull, key).unwrap_or_default().to_owned();
        let state = crate::model::change_request::state_key(
            str_field(pull, "state").unwrap_or_default(),
            pull.get("isDraft").and_then(Value::as_bool) == Some(true),
        );
        let term = crate::model::change_request::parse_change_request_url(&text("url"))
            .map_or("github", |link| link.provider);
        let number = pull.get("number").and_then(Value::as_u64).unwrap_or_default().to_string();
        Some(PullCard {
            state,
            heading: t_with(
                "{term, select, mr {Merge request} cr {Change request} other {Pull request}} #{number}",
                &[("term", crate::model::change_request::term(term).kind()), ("number", &number)],
            ),
            title: text("title"),
            head: text("headBranch"),
            base: text("baseBranch"),
            target: self.pull_request_target(&text("url"), cx),
        })
    }
}

/// `chip` with what hovering it shows.
pub fn with_tip(chip: Stateful<Div>, shown: Option<&ChipTip>) -> AnyElement {
    match shown.cloned() {
        None => chip.into_any_element(),
        Some(ChipTip::Text(text)) => chip.tooltip(tip(text)).into_any_element(),
        Some(ChipTip::Thread(card)) => chip
            .tooltip(move |_, cx| cx.new(|_| ThreadCardView(card.clone())).into())
            .into_any_element(),
        // `PullRequestLinkPreview` takes over the hover.
        Some(ChipTip::PullRequest(card)) if card.target.is_some() => chip.into_any_element(),
        Some(ChipTip::PullRequest(card)) => chip
            .tooltip(move |window, cx| {
                let card = card.clone();
                gpui_kit::component::tooltip::Tooltip::element(move |_, cx| pull_details(&card, cx)).build(window, cx)
            })
            .into_any_element(),
    }
}

/// `PullRequestContextDetails`.
pub(super) fn pull_details(card: &PullCard, cx: &App) -> Div {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let (icon, tone) = crate::ui::pull_request::parts::state_glyph(card.state, cx);
    let code = |text: &str| {
        div()
            .min_w_0()
            .truncate()
            .font_family(theme.mono_font_family.clone())
            .child(text.to_owned())
    };
    v_flex()
        .max_w(px(320.))
        .gap_1()
        .py_0p5()
        .tw_xs()
        .child(
            h_flex()
                .gap_1p5()
                .font_weight(FontWeight::MEDIUM)
                .child(icon.size(px(14.)).flex_none().text_color(tone))
                .child(div().text_color(theme.foreground).child(card.heading.clone()))
                .child(div().text_color(tone).child(crate::model::change_request::state_label(card.state))),
        )
        .child(div().text_color(theme.foreground).child(card.title.clone()))
        .child(
            h_flex()
                .min_w_0()
                .gap_1()
                .tw(10., 14.)
                .text_color(extra.secondary_label)
                .child(code(&card.head))
                .child(lucide(Lucide::ArrowRight).size(px(12.)).flex_none())
                .child(code(&card.base)),
        )
}

/// `ThreadHoverCardPopup` holding `ThreadChipHoverCard`.
struct ThreadCardView(ThreadCard);

impl Render for ThreadCardView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = &self.0;
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let soft = theme.foreground.opacity(0.75);
        let row = |icon: AnyElement, label: String, color: Hsla| {
            h_flex()
                .min_w_0()
                .gap_2()
                .child(div().flex_none().size_3().flex().items_center().child(icon))
                .child(div().min_w_0().truncate().text_color(color).child(label))
        };
        let rows = v_flex()
            .gap(px(6.))
            .pl(px(2.))
            .tw_xs()
            .text_color(theme.muted_foreground)
            .when_some(card.project.clone(), |d, project| {
                d.child(row(project_badge(&project, 12., cx).into_any_element(), project, soft))
            })
            .when_some(card.branch.clone(), |d, branch| {
                d.child(row(
                    lucide(Lucide::GitBranch).size(px(12.)).text_color(theme.muted_foreground).into_any_element(),
                    branch,
                    theme.muted_foreground,
                ))
            })
            .when_some(card.model.clone(), |d, (driver, label)| {
                d.child(row(div().opacity(0.6).child(provider_logo(&driver, 12., cx)).into_any_element(), label, soft))
            })
            .when(card.unreadable, |d| {
                d.child(
                    h_flex()
                        .min_w_0()
                        .items_start()
                        .gap_2()
                        .text_color(extra.warning)
                        .child(div().mt_0p5().flex_none().child(lucide(Lucide::CircleAlert).size(px(12.))))
                        .child(div().min_w_0().flex_1().child(t(
                            "On another machine, so this machine's agent can't read it. Remove it or switch back to send.",
                        ))),
                )
            });
        v_flex()
            .max_w(px(322.))
            .p_3()
            .gap_2()
            .rounded(px(6.))
            .border_1()
            .border_color(crate::ui::popup::glass_border(cx))
            .map(|d| crate::ui::popup::glass_backdrop(d, cx))
            .shadow(vec![
                BoxShadow {
                    color: hsla(0., 0., 0., 0.25),
                    offset: point(px(0.), px(20.)),
                    blur_radius: px(25.),
                    spread_radius: px(-5.),
                    inset: false,
                },
                BoxShadow {
                    color: hsla(0., 0., 0., 0.25),
                    offset: point(px(0.), px(8.)),
                    blur_radius: px(10.),
                    spread_radius: px(-6.),
                    inset: false,
                },
            ])
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .tw(12., 15.)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(card.title.clone()),
            )
            .child(rows)
    }
}
