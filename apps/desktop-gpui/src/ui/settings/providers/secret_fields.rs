//! What the usage source, text generator and secret provider dialogs share: the dialog frame
//! (`ui/dialog.tsx` with a panel and a `bare` footer, `ui/alert-dialog.tsx`), labeled fields, and
//! `SecretSourceInput` read as the user types, as those dialogs' controlled inputs are.
//!
//! The fields live in the Providers draft pool, so "/" types into them instead of jumping to
//! search; their values are read live from the field rather than committed on blur.

use super::drafts::{DraftOptions, Drafts};
use super::form::{SecretSource, is_one_password_reference};
use crate::i18n::t_jsx;
use super::layout;
use crate::i18n::{t, t_ctx, t_with};
use crate::ui::dialog::{self, Variant};
use crate::ui::popup;
use crate::ui::settings::{SettingsView, kit};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::rc::Rc;

/// Something a dialog does to Settings, such as submitting it.
pub type Action = Rc<dyn Fn(&mut SettingsView, &mut Window, &mut Context<SettingsView>)>;

/// Picks a secret field's source: a provider id, or `None` for a typed value.
pub type PickSource = Rc<dyn Fn(Option<String>, &mut App)>;

/// Closes a dialog: clears its state and returns focus to Settings.
pub type Close = fn(&mut SettingsView, &mut Window, &mut Context<SettingsView>);

/// `dialog-backdrop` over Settings holding `popup`; Escape and a click outside close it.
pub fn overlay(
    id: &'static str,
    focus: &FocusHandle,
    close: Close,
    popup: impl IntoElement,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    dialog::overlay(id, cx)
        .track_focus(focus)
        .capture_action(cx.listener(
            move |this, _: &gpui_kit::component::input::Escape, window, cx| {
                cx.stop_propagation();
                close(this, window, cx);
            },
        ))
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                close(this, window, cx);
            }
        }))
        .on_click(cx.listener(move |this, _, window, cx| close(this, window, cx)))
        .child(popup)
        .into_any_element()
}

/// `DialogHeader` above a panel: `p-6 pb-3`, the title, the description, and anything after.
pub fn header(
    title: impl Into<SharedString>,
    description: Option<AnyElement>,
    rest: Option<AnyElement>,
    cx: &App,
) -> Div {
    v_flex()
        .gap_2()
        .px_6()
        .pt_6()
        .pb_3()
        .child(
            div()
                .tw(20., 27.5)
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .children(description.map(|description| {
            div()
                .tw_sm()
                .text_color(cx.theme().muted_foreground)
                .child(description)
        }))
        .children(rest)
}

/// `DialogPanel` before a `bare` footer.
pub fn panel() -> Div {
    v_flex().px_6().pt_1().pb_1().gap_4()
}

/// `DialogFooter variant="bare"`.
pub fn bare_footer() -> Div {
    h_flex().flex_wrap().justify_end().gap_2().px_6().py_4()
}

/// A `Label` (`text-sm/4 font-medium`) over its control, `grid gap-1.5`.
pub fn field(label: impl Into<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .gap(px(6.))
        .child(
            div()
                .tw(14., 16.)
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().foreground)
                .child(label.into()),
        )
        .child(control)
}

/// The default-size `ui/input` frame at full width, marked invalid in the destructive color.
pub fn input(state: &Entity<InputState>, invalid: bool, mono: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let frame = div()
        .w_full()
        .min_w_0()
        .rounded(px(8.))
        .border_1()
        .border_color(if invalid {
            theme.danger.opacity(0.36)
        } else {
            theme.input
        })
        .bg(dialog::control_fill(cx))
        .shadow(dialog::control_shadow());
    crate::ui::widgets::input_focus_ring(frame, &state.read(cx).focus_handle(cx), cx).child(
        gpui_kit::component::input::Input::new(state)
            .appearance(false)
            .h(px(30.))
            .px(px(11.))
            .py_0()
            .text_size(px(14.))
            .when(mono, |i| {
                i.font_family(theme.mono_font_family.clone())
                    .text_size(px(13.))
            }),
    )
}

/// A pooled field whose value the dialog reads as it changes. Its commit only keeps the typed
/// text showing after it loses focus.
pub fn live(
    drafts: &mut Drafts,
    key: String,
    value: &str,
    placeholder: &str,
    masked: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    drafts.input(
        key,
        value,
        placeholder,
        DraftOptions {
            masked,
            ..Default::default()
        },
        window,
        cx,
        |_, _, _| true,
    )
}

/// Whether a dialog is still open, after its Enter ran.
pub type Open = fn(&SettingsView) -> bool;

/// Re-renders Settings as a dialog field changes and submits on Enter. Enter leaves the field,
/// so focus returns to the dialog while it stays open, where Escape still closes it. Each field
/// subscribes once; the subscriptions go when the dialog closes.
#[allow(clippy::too_many_arguments)]
pub fn watch(
    subscriptions: &mut HashMap<EntityId, Subscription>,
    state: &Entity<InputState>,
    focus: &FocusHandle,
    open: Open,
    submit: Action,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) {
    if subscriptions.contains_key(&state.entity_id()) {
        return;
    }
    let view = cx.entity().downgrade();
    let focus = focus.clone();
    let subscription = window.subscribe(state, cx, move |_, event: &InputEvent, window, cx| {
        let submit = submit.clone();
        let _ = view.update(cx, |this, cx| match event {
            InputEvent::PressEnter { .. } => {
                submit(this, window, cx);
                if open(this) {
                    focus.focus(window, cx);
                }
            }
            InputEvent::Change => cx.notify(),
            _ => {}
        });
    });
    subscriptions.insert(state.entity_id(), subscription);
}

/// What a secret field holds right now.
#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    /// A typed value, possibly empty.
    Text(String),
    /// A committed `SecretReference`.
    Reference(Value),
    /// A secret provider is picked without a valid reference for it.
    Invalid,
}

impl Key {
    pub fn value(&self) -> Value {
        match self {
            Key::Text(text) => json!(text.trim()),
            Key::Reference(reference) => reference.clone(),
            Key::Invalid => json!(""),
        }
    }
}

pub struct KeyField {
    pub element: AnyElement,
    pub key: Key,
    /// The fields to watch.
    pub inputs: Vec<Entity<InputState>>,
}

/// `SecretSourceInput` as these dialogs use it: a typed secret (`SecretInput`), or a reference
/// in a configured secret provider picked beside it.
#[allow(clippy::too_many_arguments)]
pub fn key_field(
    drafts: &mut Drafts,
    prefix: &str,
    provider: Option<&str>,
    initial_reference: &str,
    sources: &[SecretSource],
    configured: bool,
    on_provider: PickSource,
    window: &mut Window,
    cx: &mut App,
) -> KeyField {
    let theme = cx.theme().clone();
    let picker = (!(sources.is_empty() && provider.is_none())).then(|| {
        source_select(
            SharedString::from(format!("{prefix}-source")),
            provider.map(str::to_owned),
            sources,
            on_provider,
            cx,
        )
        .into_any_element()
    });
    let (value, key, inputs) = match provider {
        None => {
            let state = live(
                drafts,
                format!("{prefix}-value"),
                "",
                &if configured {
                    t("Stored secret, enter a new value to replace")
                } else {
                    t("Not set")
                },
                true,
                window,
                cx,
            );
            let text = state.read(cx).value().to_string();
            (
                input(&state, false, false, cx).into_any_element(),
                Key::Text(text),
                vec![state],
            )
        }
        Some(provider) => {
            let state = live(
                drafts,
                format!("{prefix}-reference-{provider}"),
                initial_reference,
                "op://vault/item/field",
                false,
                window,
                cx,
            );
            let text = state.read(cx).value().trim().to_owned();
            let valid = !text.is_empty() && is_one_password_reference(&text);
            let focused = state.read(cx).focus_handle(cx).is_focused(window);
            let rejected = !text.is_empty() && !valid && !focused;
            let element = v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(input(&state, rejected, true, cx))
                .when(rejected, |d| {
                    d.child(
                        div()
                            .tw_2xs()
                            .text_color(theme.danger)
                            .child(t_with(
                                "Use a 1Password reference like {example}.",
                                &[("example", "op://vault/item/field")],
                            )),
                    )
                })
                .into_any_element();
            let key = if valid {
                Key::Reference(json!({"provider": provider, "reference": text}))
            } else {
                Key::Invalid
            };
            (element, key, vec![state])
        }
    };
    let element = match picker {
        None => value,
        Some(picker) => h_flex()
            .w_full()
            .min_w_0()
            .items_start()
            .gap(px(6.))
            .child(picker)
            .child(div().flex_1().min_w_0().child(value))
            .into_any_element(),
    };
    KeyField {
        element,
        key,
        inputs,
    }
}

/// `SecretSourceSelect`: Value, or one of the configured secret providers.
pub fn source_select(
    id: SharedString,
    value: Option<String>,
    sources: &[SecretSource],
    on_pick: PickSource,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme().clone();
    let known = value.is_none() || sources.iter().any(|s| Some(&s.id) == value.as_ref());
    let icon = |kind: u8| -> AnyElement {
        match kind {
            0 => lucide(Lucide::Type).size(px(14.)).flex_none().into_any_element(),
            1 => one_password(14.).into_any_element(),
            _ => lucide(Lucide::KeyRound)
                .size(px(14.))
                .flex_none()
                .into_any_element(),
        }
    };
    let title = match &value {
        None => t_ctx("Value", "secret source: a value typed in directly"),
        Some(id) => sources
            .iter()
            .find(|s| &s.id == id)
            .map(|s| s.label.clone())
            .unwrap_or_else(|| id.clone()),
    };
    let accent = theme.accent;
    let trigger = h_flex()
        .id(SharedString::from(format!("{id}-trigger")))
        .h(px(28.))
        .flex_none()
        .pl(px(9.))
        .pr(px(5.))
        .gap(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(dialog::control_fill(cx))
        .shadow(kit::shadow_xs())
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(move |s| s.bg(accent.opacity(0.5)))
        .tooltip(tip(title))
        .child(icon(if value.is_none() {
            0
        } else if known {
            1
        } else {
            2
        }))
        .child(
            lucide(Lucide::ChevronDown)
                .size(px(14.))
                .text_color(theme.muted_foreground.opacity(0.7)),
        );
    let mut items: Vec<(Option<String>, String, u8)> = vec![(None, t_ctx("Value", "secret source: a value typed in directly"), 0)];
    items.extend(
        sources
            .iter()
            .map(|s| (Some(s.id.clone()), s.label.clone(), 1)),
    );
    if !known && let Some(value) = &value {
        items.push((Some(value.clone()), value.clone(), 2));
    }
    let items = Rc::new(items);
    Popover::new(SharedString::from(format!("{id}-popover")))
        .anchor(Anchor::TopLeft)
        .appearance(false)
        .trigger(popup::trigger(trigger))
        .content(move |_, _, cx| {
            let popover = cx.entity();
            let theme = cx.theme().clone();
            popup::surface(cx).min_w(px(160.)).p_1().children(
                items.iter().enumerate().map(|(index, (item, label, kind))| {
                    let (popover, on_pick, item) = (popover.clone(), on_pick.clone(), item.clone());
                    let current = item == value;
                    popup::item(SharedString::from(format!("source-{index}")), cx)
                        .when(current, |d| d.bg(theme.foreground.opacity(0.08)))
                        .child(
                            h_flex()
                                .min_w_0()
                                .gap(px(6.))
                                .child(icon(*kind))
                                .child(div().truncate().child(label.clone())),
                        )
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            on_pick(item.clone(), cx);
                        })
                }),
            )
        })
}

/// `OnePasswordIcon`.
pub fn one_password(size: f32) -> Icon {
    Icon::empty()
        .path("app-icons/OnePassword.svg")
        .size(px(size))
        .flex_none()
}

/// `AlertDialogPopup` with its header and a Cancel and destructive confirm footer.
#[allow(clippy::too_many_arguments)]
pub fn alert(
    id: &'static str,
    title: impl Into<SharedString>,
    body: Vec<AnyElement>,
    confirm: impl Into<SharedString>,
    on_cancel: Close,
    on_confirm: Close,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    dialog::popup(id, 512., cx)
        .child(
            v_flex()
                .gap_2()
                .p_6()
                .child(
                    div()
                        .tw(20., 27.5)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.into()),
                )
                .children(body),
        )
        .child(
            dialog::footer(cx)
                .child(
                    dialog::button("alert-cancel", None, t_jsx("Cancel"), Variant::Outline, cx).on_click(
                        cx.listener(move |this, _, window, cx| on_cancel(this, window, cx)),
                    ),
                )
                .child(
                    dialog::button("alert-confirm", None, confirm, Variant::Destructive, cx)
                        .on_click(cx.listener(move |this, _, window, cx| on_confirm(this, window, cx))),
                ),
        )
        .into_any_element()
}

/// `AlertDialogDescription`.
pub fn alert_description(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .tw_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
        .into_any_element()
}

/// The spinner inside a button, as `Spinner` sits beside a label.
pub fn button_spinner(cx: &App) -> AnyElement {
    layout::spinner(16., cx)
        .mx(px(-2.))
        .into_any_element()
}

/// `titleizeFieldKey`: `managementKey` reads "Management Key".
pub fn titleize(key: &str) -> String {
    let mut out = String::new();
    let mut previous: Option<char> = None;
    for c in key.chars() {
        if matches!(c, '-' | '_') {
            if !out.ends_with(' ') {
                out.push(' ');
            }
            previous = Some(' ');
            continue;
        }
        if c.is_ascii_uppercase()
            && previous.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
        {
            out.push(' ');
        }
        out.push(c);
        previous = Some(c);
    }
    let mut chars = out.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => out,
    }
}

#[cfg(test)]
mod tests {
    use super::titleize;

    #[test]
    fn field_keys_read_like_the_web() {
        assert_eq!(titleize("managementKey"), "Management Key");
        assert_eq!(titleize("apiKey"), "Api Key");
        assert_eq!(titleize("access_token"), "Access token");
    }
}
