//! Writing in place: `PullRequestMarkdownEditor.tsx` (Write/Preview over a completing textarea,
//! Cancel and Save), the title field of `PullRequestTitleEditor.tsx`, `PullRequestEditButton`,
//! and `PullRequestReactions.tsx`'s reaction pills with their picker. The issue panel draws the
//! same pieces.

use super::textarea::{CompletingTextarea, Frame, Scope, TextareaEvent};
use crate::model::change_request::Reaction;
use crate::model::pr_review as logic;
use crate::i18n::t;
use crate::ui::dialog::Variant;
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::ui::pages::Anchors;
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{self, Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashMap;
use std::rc::Rc;

pub enum EditorEvent {
    Save(String),
    Cancel,
}

/// `PullRequestMarkdownEditor`: the draft it opened from stays while a save runs, so a failed
/// save loses nothing.
pub struct MarkdownEditor {
    pub field: Entity<CompletingTextarea>,
    id: SharedString,
    preview: bool,
    saving: bool,
    allow_empty: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for MarkdownEditor {}

impl MarkdownEditor {
    pub fn new(
        id: impl Into<SharedString>,
        value: &str,
        placeholder: Option<&str>,
        scope: Option<Scope>,
        allow_empty: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| {
            CompletingTextarea::new((6, 12), placeholder.unwrap_or("").to_owned(), scope, Frame::Default, window, cx)
        });
        field.update(cx, |field, cx| {
            field.set_value(value.to_owned(), window, cx);
            field.focus(window, cx);
        });
        let subscriptions = vec![cx.subscribe(&field, |this, field, event: &TextareaEvent, cx| match event {
            TextareaEvent::Change => cx.notify(),
            TextareaEvent::Submit => {
                let text = field.read(cx).value(cx);
                if this.can_save(&text) {
                    cx.emit(EditorEvent::Save(text));
                }
            }
            TextareaEvent::Cancel => {
                if !this.saving {
                    cx.emit(EditorEvent::Cancel);
                }
            }
        })];
        Self {
            field,
            id: id.into(),
            preview: false,
            saving: false,
            allow_empty,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_saving(&mut self, saving: bool, cx: &mut Context<Self>) {
        self.saving = saving;
        self.field.update(cx, |field, cx| field.set_disabled(saving, cx));
        cx.notify();
    }

    fn can_save(&self, text: &str) -> bool {
        !self.saving && (self.allow_empty || !text.trim().is_empty())
    }
}

impl Render for MarkdownEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let text = self.field.read(cx).value(cx);
        let empty = text.trim().is_empty();
        let saving = self.saving;
        let preview = self.preview;
        let toggle = segmented(
            SharedString::from(format!("{}-mode", self.id)),
            vec![
                t_jsx_ctx("Write", "verb, markdown editor mode").into(),
                t_jsx_ctx("Preview", "markdown editor mode").into(),
            ],
            usize::from(preview),
            !saving,
            cx.listener(|this, index: &usize, _, cx| {
                this.preview = *index == 1;
                cx.notify();
            }),
            cx,
        );
        let body: AnyElement = if preview {
            div()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border.opacity(0.6))
                .px_3()
                .py_2()
                .child(if empty {
                    div().tw_xs().text_color(theme.muted_foreground).child(t_jsx("Nothing to preview.")).into_any_element()
                } else {
                    div()
                        .tw_sm()
                        .child(crate::ui::markdown::markdown(format!("{}-preview", self.id), &text))
                        .into_any_element()
                })
                .into_any_element()
        } else {
            self.field.clone().into_any_element()
        };
        let can_save = self.can_save(&text);
        v_flex()
            .w_full()
            .gap_2()
            .child(toggle)
            .child(body)
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        super::parts::xs_button(SharedString::from(format!("{}-cancel", self.id)), None, t_jsx("Cancel"), Variant::Ghost, !saving, cx)
                            .when(!saving, |b| b.on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Cancel)))),
                    )
                    .child(
                        super::parts::xs_button(
                            SharedString::from(format!("{}-save", self.id)),
                            None,
                            if saving { t("Saving...") } else { t("Save") },
                            Variant::Outline,
                            can_save,
                            cx,
                        )
                        .when(can_save, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| {
                                let text = this.field.read(cx).value(cx);
                                cx.emit(EditorEvent::Save(text));
                            }))
                        }),
                    ),
            )
    }
}

/// `ToggleGroup variant="segmented"`: the tab bar's look, for any short choice.
pub fn segmented(
    id: impl Into<SharedString>,
    labels: Vec<SharedString>,
    selected: usize,
    enabled: bool,
    on_select: impl Fn(&usize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let dark = theme.is_dark();
    let pressed = if dark { theme.input.opacity(0.72) } else { theme.background };
    let hover = if dark { theme.input.opacity(0.32) } else { theme.background.opacity(0.55) };
    let id: SharedString = id.into();
    let on_select = Rc::new(on_select);
    h_flex()
        .flex_none()
        .self_start()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(8.))
        .bg(theme.input.opacity(0.4))
        .when(!enabled, |d| d.opacity(0.64))
        .children(labels.into_iter().enumerate().map(|(index, label)| {
            let on = index == selected;
            let foreground = theme.foreground;
            let on_select = on_select.clone();
            div()
                .id(SharedString::from(format!("{id}-{index}")))
                .h(px(24.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .map(|d| {
                    if on {
                        d.bg(pressed).text_color(theme.foreground).shadow(vec![BoxShadow {
                            color: hsla(0., 0., 0., 0.1),
                            offset: point(px(0.), px(1.)),
                            blur_radius: px(2.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                    } else {
                        d.text_color(theme.muted_foreground)
                            .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover).text_color(foreground)))
                    }
                })
                .child(label)
                .when(enabled && !on, |d| d.on_click(move |_, window, cx| on_select(&index, window, cx)))
        }))
}

/// `PullRequestEditButton`: a ghost pencil that shows while its `group` is hovered.
pub fn edit_button(id: impl Into<ElementId>, group: impl Into<SharedString>, label: String, cx: &App) -> Stateful<Div> {
    let group = group.into();
    let color = cx.theme().muted_foreground;
    crate::ui::dialog::button_with(id, None, "", Variant::GhostMuted, true, cx)
        .size(px(24.))
        .px_0()
        .flex_none()
        .opacity(0.)
        .group_hover(group, |s| s.opacity(1.))
        .tooltip(tip(label))
        .child(lucide(Lucide::Pencil).size(px(12.)).text_color(color))
}

/// A single-line field in the `ui/input` frame; `small` is `size="sm"`.
pub fn input_field(state: &Entity<InputState>, small: bool, disabled: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let frame = div()
        .w_full()
        .min_w_0()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(if theme.is_dark() { theme.input.opacity(0.32) } else { theme.background })
        .when(disabled, |d| d.opacity(0.64));
    crate::ui::widgets::input_focus_ring(frame, &state.read(cx).focus_handle(cx), cx).child(
        Input::new(state)
            .appearance(false)
            .disabled(disabled)
            .h(px(if small { 26. } else { 30. }))
            .px(px(if small { 9. } else { 11. }))
            .py_0()
            .text_size(px(14.)),
    )
}

pub enum TitleEvent {
    Save(String),
    Cancel,
}

/// `PullRequestTitleEditor`'s field: Enter saves, Escape puts the title back.
pub struct TitleEditor {
    pub input: Entity<InputState>,
    saving: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TitleEvent> for TitleEditor {}

impl TitleEditor {
    pub fn new(value: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |state, cx| {
            state.set_value(value.to_owned(), window, cx);
            state.focus(window, cx);
        });
        let subscriptions = vec![cx.subscribe(&input, |this, input, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => {
                if !this.saving {
                    cx.emit(TitleEvent::Save(input.read(cx).value().to_string()));
                }
            }
            InputEvent::Change => cx.notify(),
            _ => {}
        })];
        Self { input, saving: false, _subscriptions: subscriptions }
    }

    pub fn value(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

}

impl Render for TitleEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let saving = self.saving;
        let empty = self.value(cx).trim().is_empty();
        v_flex()
            .w_full()
            .gap_2()
            .capture_action(cx.listener(|this, _: &input::Escape, _, cx| {
                cx.stop_propagation();
                if !this.saving {
                    cx.emit(TitleEvent::Cancel);
                }
            }))
            .child(input_field(&self.input, true, saving, cx))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        super::parts::xs_button("pr-title-cancel", None, t_jsx("Cancel"), Variant::Ghost, !saving, cx)
                            .when(!saving, |b| b.on_click(cx.listener(|_, _, _, cx| cx.emit(TitleEvent::Cancel)))),
                    )
                    .child(
                        super::parts::xs_button(
                            "pr-title-save",
                            None,
                            if saving { t("Saving...") } else { t("Save") },
                            Variant::Outline,
                            !saving && !empty,
                            cx,
                        )
                        .when(!saving && !empty, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| {
                                let value = this.value(cx);
                                cx.emit(TitleEvent::Save(value));
                            }))
                        }),
                    ),
            )
    }
}

/// A reaction toggle awaiting the host, per subject, until the host reports different reactions
/// (`ReactionBar`'s pending overlay).
#[derive(Default)]
pub struct ReactionState {
    pending: HashMap<String, (String, Vec<(String, bool)>)>,
    /// The subject whose picker is open.
    pub picker: Option<String>,
    pub anchors: Anchors,
}

impl ReactionState {
    pub fn shown(&self, subject: &str, reactions: &[Reaction]) -> Vec<Reaction> {
        let signature = logic::reactions_signature(reactions);
        match self.pending.get(subject) {
            Some((seen, toggles)) if *seen == signature => logic::apply_pending(reactions, toggles),
            _ => reactions.to_vec(),
        }
    }

    pub fn press(&mut self, subject: &str, reactions: &[Reaction], content: &str, reacted: bool) {
        let signature = logic::reactions_signature(reactions);
        let entry = self.pending.entry(subject.to_owned()).or_insert_with(|| (signature.clone(), Vec::new()));
        if entry.0 != signature {
            *entry = (signature, Vec::new());
        }
        entry.1.retain(|(c, _)| c != content);
        entry.1.push((content.to_owned(), reacted));
    }

    /// A refused toggle drops back to what the host has.
    pub fn refused(&mut self, subject: &str, content: &str) {
        if let Some((_, toggles)) = self.pending.get_mut(subject) {
            toggles.retain(|(c, _)| c != content);
        }
    }
}

/// `onReact(content, reacted)`.
pub type OnReact = Rc<dyn Fn(String, bool, &mut Window, &mut App)>;

/// Opens or closes a reaction bar's picker.
pub type OnPicker = Rc<dyn Fn(&mut Window, &mut App)>;

/// `ReactionBar`: each reaction's pill, and the picker's trigger where the viewer may react.
pub fn reaction_bar(
    id: &str,
    shown: &[Reaction],
    can_react: bool,
    anchors: &Anchors,
    on_react: OnReact,
    on_picker: OnPicker,
    cx: &App,
) -> Option<Div> {
    if shown.is_empty() && !can_react {
        return None;
    }
    let theme = cx.theme();
    let primary = theme.primary;
    let foreground = theme.foreground;
    let pill = |id: SharedString| {
        h_flex()
            .id(id)
            .flex_none()
            .h(px(24.))
            .gap_1()
            .rounded_full()
            .border_1()
            .px_2()
            .tw_xs()
    };
    let mut bar = h_flex().min_w_0().flex_wrap().gap_1();
    for reaction in shown {
        let reacted = reaction.viewer_has_reacted;
        let content = reaction.content.clone();
        let on_react = on_react.clone();
        bar = bar.child(
            pill(SharedString::from(format!("{id}-reaction-{content}")))
                .map(|d| {
                    if reacted {
                        d.border_color(primary.opacity(0.6)).bg(primary.opacity(0.1)).text_color(foreground)
                    } else {
                        d.border_color(theme.border.opacity(0.7)).bg(theme.muted.opacity(0.4)).text_color(theme.muted_foreground)
                    }
                })
                .when(can_react, |d| d.cursor_pointer().hover(move |s| s.border_color(primary.opacity(0.6))))
                .tooltip(tip(logic::reaction_tooltip(reaction)))
                .child(super::parts::reaction_emoji(&reaction.content))
                .child(reaction.count.to_string())
                .when(can_react, |d| d.on_click(move |_, window, cx| on_react(content.clone(), !reacted, window, cx))),
        );
    }
    if can_react {
        let anchor = format!("{id}-react");
        bar = bar.child(
            pill(SharedString::from(anchor.clone()))
                .relative()
                .px(px(6.))
                .border_color(theme.border.opacity(0.7))
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(move |s| s.border_color(primary.opacity(0.6)).text_color(foreground))
                .tooltip(tip(t("Add a reaction")))
                .child(svg().path("icons/smile-plus.svg").size(px(14.)).text_color(theme.muted_foreground))
                .child(anchors.recorder(anchor))
                .on_click(move |_, window, cx| on_picker(window, cx)),
        );
    }
    Some(bar)
}

/// The picker's panel: every reaction in order, the viewer's own tinted.
pub fn reaction_picker(id: &str, shown: &[Reaction], on_react: OnReact, cx: &App) -> Div {
    let theme = cx.theme();
    let accent = theme.accent;
    let primary = theme.primary;
    popup::surface(cx).py_2().px_3().gap_0().child(
        h_flex().gap(px(2.)).children(logic::REACTION_ORDER.iter().map(|content| {
            let reacted = shown.iter().find(|r| r.content == *content).is_some_and(|r| r.viewer_has_reacted);
            let on_react = on_react.clone();
            let content = (*content).to_owned();
            div()
                .id(SharedString::from(format!("{id}-pick-{content}")))
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .text_size(px(16.))
                .cursor_pointer()
                .when(reacted, |d| d.bg(primary.opacity(0.1)))
                .hover(move |s| s.bg(accent))
                .tooltip(tip(logic::reaction_name(&content)))
                .child(super::parts::reaction_emoji(&content))
                .on_click(move |_, window, cx| on_react(content.clone(), !reacted, window, cx))
        })),
    )
}

/// `PopoverPopup side="top" align="start"`: a panel above its trigger, closed by a press outside.
pub fn popover_above(
    target: Bounds<Pixels>,
    panel: impl IntoElement,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    window: &Window,
) -> impl IntoElement {
    let size = window.viewport_size();
    div()
        .child(
            deferred(
                anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .id("popover-backdrop")
                        .w(size.width)
                        .h(size.height)
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            cx.stop_propagation();
                            on_close(window, cx)
                        }),
                ),
            )
            .with_priority(3),
        )
        .child(
            deferred(
                anchored()
                    .anchor(Anchor::BottomLeft)
                    .attach(target, Anchor::TopLeft)
                    .offset(point(px(0.), px(-4.)))
                    .child(div().occlude().child(panel)),
            )
            .with_priority(4),
        )
}
