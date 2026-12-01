//! Timeline rows beyond messages and tool work, after `apps/web/src/components/chat/`: lifecycle
//! dividers and subagents (`V2LifecycleRow.tsx`, `TimelineV2EventRow.tsx`), the agent's request
//! cards, the proposed plan, approvals, failed provider rows, and the timeline's end
//! (`ThreadNow.tsx`, `ThreadStatusLine.tsx`, `QueuedRunsControl.tsx`).

pub mod approval;
pub mod background;
pub mod footer;
pub mod lifecycle;
pub mod link;
pub mod mcp;
pub mod plan;
pub mod requests;
pub mod work;
pub mod workflow;
pub mod worktree;

use super::dialog::{self, Variant};
use super::widgets::{Typography, lucide};
use crate::i18n::intl;
use crate::state::{Route, Stores};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme, Icon, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// `--info` (blue-500) and `--success` (emerald-500), which no palette changes.
pub fn info_color() -> Hsla {
    rgb(0x2b7fff).into()
}

pub fn success_color() -> Hsla {
    rgb(0x00bc7d).into()
}

/// What the timeline's cards share: the thread, its environment and the stores.
#[derive(Clone)]
pub struct Ctx {
    pub stores: Stores,
    pub cards: Entity<Cards>,
    pub thread_id: String,
    pub workspace_root: Option<String>,
}

/// Per-card state the web keeps in each card component, by turn item id.
#[derive(Default)]
pub struct Cards {
    pub plans_expanded: HashSet<String>,
    /// Workflow scripts shown whole, by their opening message.
    pub scripts_expanded: HashSet<String>,
    pub plan_copied: Option<String>,
    pub groups_expanded: HashSet<String>,
    pub secrets: HashMap<String, requests::SecretState>,
    pub feedback: HashMap<String, requests::FeedbackState>,
    pub handoffs: HashMap<String, requests::HandoffState>,
    pub links: HashMap<String, link::LinkState>,
    pub responding: HashSet<String>,
    pub footer: footer::FooterState,
    /// MCP servers signed in from a notice, by `(thread, server, notice time)`.
    pub mcp_signed_in: HashSet<(String, String, i64)>,
    /// The routed thread's worktree setup (`subscribeWorktreeSetup`), newest by sequence.
    pub worktree: Option<(String, serde_json::Value)>,
    pub worktree_details: bool,
    /// Children waiting on an approval, by child thread.
    pub child_approvals: HashMap<String, approval::ChildEntry>,
}

impl Cards {
    /// One text input per key, made the first time a card asks for it.
    pub fn input(
        inputs: &mut Vec<Entity<InputState>>,
        index: usize,
        placeholder: &str,
        masked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        while inputs.len() <= index {
            let placeholder = placeholder.to_owned();
            inputs.push(cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .masked(masked)
            }));
        }
        inputs[index].clone()
    }
}

/// Text or an element after a divider's label.
pub enum Detail {
    Text(String),
    Element(AnyElement),
}

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// `TimelineSystemDivider`: a label between hairlines, optionally a button.
pub struct Divider {
    pub id: SharedString,
    pub label: SharedString,
    pub detail: Option<Detail>,
    pub icon: Option<Lucide>,
    pub danger: bool,
    pub separator: bool,
    pub wrap: bool,
    pub action: Option<(SharedString, Handler)>,
}

impl Divider {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            detail: None,
            icon: None,
            danger: false,
            separator: true,
            wrap: false,
            action: None,
        }
    }

    pub fn icon(mut self, icon: Lucide) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn detail(mut self, detail: Detail) -> Self {
        self.detail = Some(detail);
        self
    }

    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        on_click: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some((label.into(), Rc::new(on_click)));
        self
    }

    pub fn render(self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let muted = if self.danger {
            theme.danger
        } else {
            theme.muted_foreground
        };
        let rule = || div().h(px(1.)).flex_1().bg(theme.border.opacity(0.7));
        let label = h_flex()
            .flex_none()
            .gap(px(6.))
            .font_weight(FontWeight::MEDIUM)
            .children(self.icon.map(|icon| lucide(icon).size(px(12.)).flex_none()))
            .child(self.label.clone());
        let separator = self.separator;
        let wrap = self.wrap;
        let detail = self.detail.map(|detail| {
            let body = match detail {
                Detail::Text(text) => {
                    let text = if separator { format!("·\u{a0}{text}") } else { text };
                    div()
                        .when(!wrap, |d| d.max_w(px(320.)).truncate())
                        .when(wrap, |d| d.ml(px(6.)).whitespace_normal())
                        .child(text)
                        .into_any_element()
                }
                Detail::Element(element) => h_flex()
                    .min_w_0()
                    .when(separator, |d| d.child("·\u{a0}"))
                    .child(element)
                    .into_any_element(),
            };
            div().min_w_0().text_color(muted.opacity(0.7)).child(body)
        });
        let content = |pill: Div| {
            if wrap {
                pill.child(
                    div()
                        .min_w_0()
                        .text_center()
                        .child(h_flex().flex_wrap().justify_center().child(label).children(detail)),
                )
            } else {
                pill.flex()
                    .flex_wrap()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .child(label)
                    .children(detail)
            }
        };
        let pill = match self.action {
            Some((tip, on_click)) => {
                let (accent, fg) = (theme.accent, theme.foreground);
                content(
                    div()
                        .min_w_0()
                        .px(px(10.))
                        .py_1()
                        .rounded_full()
                        .border_1()
                        .border_color(theme.border.opacity(0.7))
                        .bg(theme.background),
                )
                .id(self.id.clone())
                .cursor_pointer()
                .hover(move |s| s.bg(accent).text_color(fg))
                .tooltip(super::widgets::tip(tip))
                .on_click(move |_, window, cx| on_click(window, cx))
                .into_any_element()
            }
            None => content(div().min_w_0().px_2().py_1().rounded_full()).into_any_element(),
        };
        h_flex()
            .min_w_0()
            .gap_2()
            .py_2()
            .tw_2xs()
            .text_color(muted)
            .child(rule())
            .child(pill)
            .child(rule())
            .into_any_element()
    }
}

/// `WorkLogRow`: a 24px icon slot, a label in `text-secondary-label`, then what trails it.
pub fn work_log_row(
    icon: impl IntoElement,
    label: impl IntoElement,
    trailing: Option<AnyElement>,
    wrap: bool,
    cx: &App,
) -> Div {
    let extra = crate::theme::extra(cx);
    div().w_full().min_w_0().rounded(px(6.)).px_0p5().py_0p5().child(
        h_flex()
            .min_h(px(24.))
            .min_w_0()
            .gap(px(6.))
            .tw_sm()
            .line_height(relative(1.625))
            .when(wrap, |l| l.items_start())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .when(wrap, |l| l.items_start())
                    .child(
                        div()
                            .size(px(24.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(extra.secondary_label)
                            .when(!wrap, |d| d.truncate())
                            .child(label),
                    ),
            )
            .children(trailing),
    )
}

/// The muted 14px glyph work log rows lead with (`size-3.5 text-icon-muted`).
pub fn row_icon(icon: Lucide, cx: &App) -> Icon {
    lucide(icon)
        .size(px(14.))
        .text_color(crate::theme::extra(cx).icon_muted)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Default,
    Muted,
}

/// `InlineButton`: text that underlines on hover, 64% opaque when disabled.
pub fn inline_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    tone: Tone,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let foreground = theme.foreground;
    let rest = match tone {
        Tone::Default => theme.foreground,
        Tone::Muted => theme.muted_foreground,
    };
    let color = if enabled {
        rest
    } else {
        theme.background.blend(rest.opacity(0.64))
    };
    div()
        .id(id.into())
        .flex_none()
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .when(enabled, |b| {
            b.cursor_pointer()
                .hover(move |s| s.underline().text_color(foreground))
        })
        .child(label.into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Size {
    /// `size="xs"`: 24px, 12px text, a 14px icon.
    Xs,
    /// `size="sm"`: 28px, 14px text, a 16px icon.
    Sm,
}

/// `Button` at `xs` or `sm`, in the dialog's variants.
pub fn button(
    id: impl Into<ElementId>,
    icon: Option<Lucide>,
    label: impl Into<SharedString>,
    variant: Variant,
    size: Size,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let (height, pad, icon_size) = match size {
        Size::Xs => (24., 7., 14.),
        Size::Sm => (28., 9., 16.),
    };
    let label: SharedString = label.into();
    let button = dialog::button_with(id, None, "", variant, enabled, cx)
        .h(px(height))
        .px(px(pad))
        .gap(px(6.))
        .when(size == Size::Xs, |b| b.tw_xs())
        .when(size == Size::Sm, |b| b.tw_sm());
    let theme = cx.theme();
    let icon_color = match variant {
        Variant::Primary => theme.primary_foreground,
        Variant::Outline | Variant::Ghost => theme.muted_foreground,
        Variant::GhostMuted => theme.muted_foreground,
        Variant::Destructive => white(),
        Variant::DestructiveOutline => theme.danger,
    };
    button
        .children(icon.map(|icon| {
            lucide(icon)
                .size(px(icon_size))
                .mx(px(-2.))
                .text_color(icon_color)
        }))
        .when(!label.is_empty(), |b| b.child(label))
}

/// A square icon button (`size="icon-xs"`: 24px with a 14px icon).
pub fn icon_xs(
    id: impl Into<ElementId>,
    icon: Lucide,
    variant: Variant,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    button(id, Some(icon), "", variant, Size::Xs, enabled, cx)
        .w(px(24.))
        .px_0()
}

/// `rounded-xl border border-border/60 bg-card p-4`, the request cards' frame.
pub fn card(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap_3()
        .p_4()
        .rounded(px(12.))
        .border_1()
        .border_color(theme.border.opacity(0.6))
        .bg(crate::theme::extra(cx).card)
}

/// `text-xs text-destructive`, a card's inline error.
pub fn error_line(text: impl Into<SharedString>, cx: &App) -> Div {
    div().tw_xs().text_color(cx.theme().danger).child(text.into())
}

/// `onOpenThread` for a related thread: a subagent or side chat of this one opens where the
/// click and `sideThreadOpenTarget` ask; anything else opens in place.
pub fn open_thread(stores: &Stores, current: &str, thread_id: &str, alternate: bool, cx: &mut App) {
    let shell = &stores.shell.read(cx).shell;
    let child = shell.thread(thread_id).is_some_and(|t| {
        t.lineage.parent_thread_id.as_deref() == Some(current)
            && (t.lineage.side_chat == Some(true)
                || t.lineage.relationship_to_parent.as_deref() == Some("subagent"))
    });
    if child {
        let preference = super::settings::client_value(
            &stores.prefs.read(cx).prefs,
            "sideThreadOpenTarget",
        );
        let panel = (preference.as_str() != Some("main")) != alternate;
        if panel {
            super::right_panel::side_chat::open_tab(stores, current, thread_id, cx);
            return;
        }
    }
    if thread_id != current {
        stores.navigate(Route::Thread(thread_id.to_owned()), cx);
    }
}

/// A one-shot RPC whose result lands on the card state, with the error string on failure.
pub fn call(
    stores: &Stores,
    cards: &Entity<Cards>,
    tag: &'static str,
    payload: serde_json::Value,
    done: impl FnOnce(&mut Cards, Result<serde_json::Value, String>, &mut App) + 'static,
    cx: &mut App,
) {
    let reply = stores.client.call_with_reply(tag, payload);
    let cards = cards.downgrade();
    cx.spawn(async move |cx| {
        let result = reply
            .recv()
            .await
            .unwrap_or_else(|_| Err("The connection closed.".into()));
        cx.update(|cx| {
            let _ = cards.update(cx, |cards, cx| {
                done(cards, result, cx);
                cx.notify();
            });
        });
    })
    .detach();
}

fn timestamp_format(cx: &App) -> intl::TimestampFormat {
    intl::TimestampFormat::of(&cx.global::<Stores>().prefs.read(cx).prefs)
}

/// `formatShortTimestamp` on the viewer's clock: `9:05 AM`.
pub fn short_time(ms: Option<i64>, cx: &App) -> String {
    let format = timestamp_format(cx);
    ms.and_then(intl::local_ms).map(|at| intl::short_timestamp(at, format)).unwrap_or_default()
}

/// `TimelineRowTimestamp`: `formatDayAwareTimestamp`, with `formatChatTimestampTooltip` on hover.
pub fn row_timestamp(id: impl Into<ElementId>, ms: Option<i64>, cx: &App) -> Stateful<Div> {
    let row = div().id(id);
    let Some(at) = ms.and_then(intl::local_ms) else {
        return row;
    };
    let format = timestamp_format(cx);
    row.child(intl::day_aware_timestamp(at, intl::now(), format))
        .tooltip(move |window, cx| super::widgets::tip(intl::chat_timestamp_tooltip(at, format))(window, cx))
}
