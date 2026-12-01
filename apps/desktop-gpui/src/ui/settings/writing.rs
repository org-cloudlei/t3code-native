//! What "Commits & pull requests" lacked (`SourceControlWritingSettings.tsx`): the custom
//! instructions, review guide instructions and model, and the writer model. The instruction
//! fields keep a draft until they lose focus, so they are views of their own.

use crate::i18n::t;
use super::kit;
use super::{SettingsView, patch};
use crate::state::Stores;
use crate::ui::widgets::Typography;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex};
use gpui_kit::*;
use serde_json::{Value, json};

/// A server text setting edited in a four-row textarea, saved trimmed on blur.
pub struct Instructions {
    stores: Stores,
    input: Entity<TextareaState>,
    pointer: &'static str,
    save: fn(String) -> Value,
    edited: bool,
    placeholder: &'static str,
    /// The locale the placeholder is in.
    locale: &'static str,
    _subscriptions: Vec<Subscription>,
}

fn saved(stores: &Stores, pointer: &str, cx: &App) -> String {
    stores
        .config
        .read(cx)
        .config
        .settings
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

impl Instructions {
    fn new(
        pointer: &'static str,
        placeholder: &'static str,
        save: fn(String) -> Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = Stores::get(cx);
        let initial = saved(&stores, pointer, cx);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 4)
                .placeholder(placeholder)
                .default_value(initial)
        });
        let subscriptions = vec![
            cx.subscribe(&input, |this, state, event: &InputEvent, cx| match event {
                InputEvent::Change => this.edited = true,
                InputEvent::Blur => {
                    let value = state.read(cx).value().trim().to_owned();
                    if this.edited && value != saved(&this.stores, this.pointer, cx) {
                        patch(&this.stores, (this.save)(value));
                    }
                    this.edited = false;
                }
                _ => {}
            }),
            cx.observe_in(&stores.config, window, |this, _, window, cx| {
                let value = saved(&this.stores, this.pointer, cx);
                let focused = this.input.read(cx).focus_handle(cx).is_focused(window);
                if !focused && this.input.read(cx).value().as_ref() != value {
                    this.input
                        .update(cx, |state, cx| state.set_value(value, window, cx));
                    this.edited = false;
                }
            }),
        ];
        Self {
            stores,
            input,
            pointer,
            save,
            edited: false,
            placeholder,
            locale: "en",
            _subscriptions: subscriptions,
        }
    }
}

impl Render for Instructions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.locale != crate::i18n::locale() {
            self.locale = crate::i18n::locale();
            let placeholder = t(self.placeholder);
            self.input.update(cx, |state, cx| state.set_placeholder(placeholder, window, cx));
        }
        let theme = cx.theme().clone();
        let frame = div()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.input)
            .bg(crate::ui::dialog::control_fill(cx))
            .shadow(crate::ui::dialog::control_shadow())
            // `px-[11px] py-[5px]`, less the 4px and 2px the xsmall editor keeps.
            .px(px(7.))
            .py(px(3.));
        div().mt_3().max_w(px(672.)).pb(px(14.)).child(
            crate::ui::widgets::input_focus_ring(frame, &self.input.read(cx).focus_handle(cx), cx)
                .tw_sm()
                .child(Textarea::new(&self.input).appearance(false).xsmall().w_full()),
        )
    }
}

struct Fields {
    custom: Entity<Instructions>,
    review: Entity<Instructions>,
}

impl Global for Fields {}

pub(super) fn init(window: &mut Window, cx: &mut App) {
    if cx.has_global::<Fields>() {
        return;
    }
    let custom = cx.new(|cx| {
        Instructions::new(
            "/sourceControlWritingStyle/customInstructions",
            "Keep commit subjects under 60 characters. Keep pull request descriptions short and plain.",
            |value| json!({"sourceControlWritingStyle": {"customInstructions": value}}),
            window,
            cx,
        )
    });
    let review = cx.new(|cx| {
        Instructions::new(
            "/reviewGuideInstructions",
            "Show service interfaces before implementations. Skip test files unless they change behavior. Keep summaries to two sentences.",
            |value| json!({"reviewGuideInstructions": value}),
            window,
            cx,
        )
    });
    cx.set_global(Fields { custom, review });
}

pub(super) fn custom_instructions(cx: &App) -> AnyElement {
    cx.global::<Fields>().custom.clone().into_any_element()
}

impl SettingsView {
    /// A model that stays off (null) until switched on, which starts it from the text
    /// generation model, as the writer and review guide models do.
    fn optional_model_row(
        &self,
        id: &'static str,
        title: &'static str,
        description: &'static str,
        key: &'static str,
        switch_label: &'static str,
        cx: &App,
    ) -> AnyElement {
        let value = self.server(key, cx);
        let on = !value.is_null();
        let seed = self.server("textGenerationModelSelection", cx);
        let stores = self.stores.clone();
        kit::row(id, t(title))
            .desc(t(description))
            .control(
                h_flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .when(on, |d| d.child(self.model_pills(id, key, cx)))
                    .child(
                        div()
                            .id(SharedString::from(format!("{id}-toggle")))
                            .tooltip(crate::ui::widgets::tip(t(switch_label)))
                            .child(kit::switch(
                                SharedString::from(format!("{id}-switch")),
                                on,
                                true,
                                move |checked, _, _| {
                                    patch(
                                        &stores,
                                        json!({ key: if checked { seed.clone() } else { Value::Null } }),
                                    )
                                },
                                cx,
                            )),
                    ),
            )
            .into_any_element()
    }

    /// The review guide rows that show while review guides are on.
    pub(super) fn review_guide_rows(&self, cx: &App) -> Vec<AnyElement> {
        if self.server("reviewGuidesEnabled", cx) != json!(true) {
            return Vec::new();
        }
        let instructions = self.server("reviewGuideInstructions", cx);
        let reset = self.stores.clone();
        vec![
            self.optional_model_row(
                "review-guide-model",
                "Review guide model",
                "Must be a coding agent: it reads the pull request over many steps. Off uses the writer model, or Codex or Claude if that model is a text generator.",
                "reviewGuideModelSelection",
                "Use a separate review guide model",
                cx,
            ),
            kit::row("review-guide-instructions", t("Review guide instructions"))
                .desc(t("Your preferences for review guides: what to show first, dwell on, or skip. The guide's format and coverage stay the same."))
                .reset(
                    instructions.as_str().is_some_and(|s| !s.is_empty()),
                    move |_, _| patch(&reset, json!({"reviewGuideInstructions": ""})),
                )
                .child(cx.global::<Fields>().review.clone())
                .into_any_element(),
        ]
    }

    pub(super) fn writer_model_row(&self, cx: &App) -> AnyElement {
        self.optional_model_row(
            "source-control-writer-model",
            "Source control writer model",
            "Model for commit messages, pull request text, and branch or bookmark names. When disabled, use the text generation model configured for this environment.",
            "sourceControlWriterModelSelection",
            "Use a separate source control writer model",
            cx,
        )
    }
}

use gpui_kit::prelude::FluentBuilder;
