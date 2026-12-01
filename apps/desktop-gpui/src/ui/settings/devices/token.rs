//! The token fields of the Expo and Simlock host editors: `SecretSourceInput` as
//! `EasDeviceHostEditor.tsx` and `SimlockTokenField` drive it, with the Clear button beside it.
//! A saved token arrives redacted, so only a replacement, a secret reference or a clear changes
//! it.

use crate::i18n::{t, t_with};
use crate::model::str_field;
use crate::state::Stores;
use crate::ui::settings::providers::form::{SecretSource, is_one_password_reference, sm_input};
use crate::ui::settings::providers::{layout, secret_fields};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::rc::Rc;

/// `SimlockTokenEntry`, which the Expo editor's token state matches: the environment's saved
/// token, a replacement or secret reference, or none.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Saved,
    New(Value),
    Cleared,
}

/// Which editor's rules the field follows when it is emptied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    /// Emptying returns to any saved token; dropping a reference clears it.
    Eas,
    /// Emptying or dropping a reference returns to a saved literal, never to a saved reference.
    Simlock,
}

pub fn is_reference(value: &Value) -> bool {
    value.is_object() && str_field(value, "provider").is_some() && str_field(value, "reference").is_some()
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::String(text) => !text.is_empty(),
        Value::Null => false,
        _ => true,
    }
}

/// The entry a field starts with: saved when the host holds a token.
pub fn initial_entry(saved: &Value) -> Entry {
    if truthy(saved) { Entry::Saved } else { Entry::Cleared }
}

/// What an emptied field or a dropped reference stands for.
fn fallback(flavor: Flavor, saved: &Value, dropped_reference: bool) -> Entry {
    let back = match flavor {
        Flavor::Eas => !dropped_reference && truthy(saved),
        Flavor::Simlock => saved.as_str().is_some_and(|s| !s.is_empty()),
    };
    if back { Entry::Saved } else { Entry::Cleared }
}

/// The token an entry saves: the saved one, a typed value (trimmed), a reference, or none.
pub fn entry_value(entry: &Entry, saved: &Value) -> Value {
    match entry {
        Entry::Saved => saved.clone(),
        Entry::New(Value::String(text)) => json!(text.trim()),
        Entry::New(value) => value.clone(),
        Entry::Cleared => json!(""),
    }
}

#[derive(Clone)]
enum Check {
    Checking,
    Resolved,
    Failed(String),
}

pub enum TokenEvent {
    /// The entry or its validity changed.
    Changed,
    /// Enter in the typed value, which submits the editor's form.
    Submit,
}

pub struct TokenField {
    flavor: Flavor,
    saved: Value,
    pub entry: Entry,
    /// Whether the selected source and committed reference can be saved.
    pub valid: bool,
    placeholder: Option<String>,
    sources: Vec<SecretSource>,
    /// A provider picked here, applied once a reference for it is committed.
    pending: Option<String>,
    /// A reference the provider would not accept, kept in the field.
    rejected: Option<String>,
    value: Entity<InputState>,
    reference: Entity<InputState>,
    /// Text the reference field takes on its next render, after a source pick.
    reference_reset: Option<String>,
    check: Option<(String, Check)>,
    pub disabled: bool,
    /// The environment the token is saved on, which checks its references; the app's own when
    /// unset.
    pub environment: Option<crate::environment::EnvId>,
    id: SharedString,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TokenEvent> for TokenField {}

impl TokenField {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: impl Into<SharedString>,
        flavor: Flavor,
        saved: Value,
        placeholder: Option<String>,
        sources: Vec<SecretSource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let entry = initial_entry(&saved);
        let configured = entry == Entry::Saved && saved.is_string();
        let placeholder_text = if configured {
            t("Stored secret, enter a new value to replace")
        } else {
            placeholder.clone().unwrap_or_else(|| t("Not set"))
        };
        let value = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(placeholder_text));
        let shown_reference = if is_reference(&saved) {
            str_field(&saved, "reference").unwrap_or_default().to_owned()
        } else {
            String::new()
        };
        let reference = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("op://vault/item/field")
                .default_value(shown_reference)
        });
        let subscriptions = vec![
            cx.subscribe(&value, |this, state, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    let text = state.read(cx).value().to_string();
                    this.entry = if text.is_empty() {
                        fallback(this.flavor, &this.saved, false)
                    } else {
                        Entry::New(json!(text))
                    };
                    cx.emit(TokenEvent::Changed);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => cx.emit(TokenEvent::Submit),
                _ => {}
            }),
            cx.subscribe(&reference, |this, state, event: &InputEvent, cx| match event {
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    let text = state.read(cx).value().to_string();
                    this.commit_reference(&text, cx);
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        Self {
            flavor,
            saved,
            entry,
            valid: true,
            placeholder,
            sources,
            pending: None,
            rejected: None,
            value,
            reference,
            reference_reset: None,
            check: None,
            disabled: false,
            environment: None,
            id: id.into(),
            _subscriptions: subscriptions,
        }
    }

    /// The `value` `SecretSourceInput` shows: a replacement, else a saved reference.
    fn shown(&self) -> Value {
        match &self.entry {
            Entry::New(value) => value.clone(),
            Entry::Saved if is_reference(&self.saved) => self.saved.clone(),
            _ => json!(""),
        }
    }

    fn secret(&self) -> Option<Value> {
        Some(self.shown()).filter(is_reference)
    }

    fn provider(&self) -> Option<String> {
        self.pending
            .clone()
            .or_else(|| self.secret().and_then(|s| str_field(&s, "provider").map(str::to_owned)))
    }

    fn set_validity(&mut self, valid: bool, cx: &mut Context<Self>) {
        self.valid = valid;
        cx.emit(TokenEvent::Changed);
    }

    /// `onSecretChange`.
    fn secret_changed(&mut self, secret: Option<Value>, cx: &mut Context<Self>) {
        self.entry = match secret {
            Some(secret) => Entry::New(secret),
            None => fallback(self.flavor, &self.saved, true),
        };
        cx.emit(TokenEvent::Changed);
    }

    fn pick_source(&mut self, next: Option<String>, cx: &mut Context<Self>) {
        self.rejected = None;
        let secret = self.secret();
        let committed = secret.as_ref().and_then(|s| str_field(s, "provider")).map(str::to_owned);
        match next {
            None => {
                self.pending = None;
                self.set_validity(true, cx);
                if secret.is_some() {
                    self.secret_changed(None, cx);
                }
            }
            Some(next) => {
                let same = Some(&next) == committed.as_ref();
                self.set_validity(same, cx);
                self.pending = (!same).then_some(next);
            }
        }
        let reference = self
            .secret()
            .filter(|s| str_field(s, "provider").map(str::to_owned) == self.provider())
            .and_then(|s| str_field(&s, "reference").map(str::to_owned))
            .unwrap_or_default();
        self.reference_reset = Some(reference);
        cx.notify();
    }

    /// The reference field's `onCommit`.
    fn commit_reference(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(provider) = self.provider() else {
            return;
        };
        let secret = self.secret();
        let next = text.trim();
        if next.is_empty() {
            self.rejected = None;
            let keep_valid = self.pending.is_none() && secret.is_some();
            self.set_validity(keep_valid, cx);
            if keep_valid {
                self.secret_changed(None, cx);
            }
            cx.notify();
            return;
        }
        if !is_one_password_reference(next) {
            self.rejected = Some(text.to_owned());
            self.set_validity(false, cx);
            cx.notify();
            return;
        }
        self.rejected = None;
        self.pending = None;
        self.set_validity(true, cx);
        self.secret_changed(Some(json!({"provider": provider, "reference": next})), cx);
        cx.notify();
    }

    /// The Clear button: no token, and fresh fields.
    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.entry = Entry::Cleared;
        self.valid = true;
        self.pending = None;
        self.rejected = None;
        self.check = None;
        self.value.update(cx, |state, cx| {
            state.set_value("", window, cx);
            state.set_placeholder(self.placeholder.clone().unwrap_or_else(|| t("Not set")), window, cx);
        });
        self.reference.update(cx, |state, cx| state.set_value("", window, cx));
        cx.emit(TokenEvent::Changed);
        cx.notify();
    }

    /// `SecretCheckButton`: asks the server to resolve the committed reference.
    fn check_button(&self, secret: &Value, cx: &mut Context<Self>) -> Option<AnyElement> {
        let stores = Stores::get(cx);
        let config = match &self.environment {
            Some(env) => stores.config_for(env, cx),
            None => stores.config.clone(),
        };
        if !config.read(cx).config.capability("secretSourceCheck") {
            return None;
        }
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let secret_key = format!(
            "{}\u{0}{}",
            str_field(secret, "provider").unwrap_or_default(),
            str_field(secret, "reference").unwrap_or_default()
        );
        let state = self.check.as_ref().filter(|(k, _)| *k == secret_key).map(|(_, s)| s.clone());
        let description = match &state {
            None => t("Check that the secret resolves"),
            Some(Check::Checking) => t("Checking the secret"),
            Some(Check::Resolved) => t("Secret resolved"),
            Some(Check::Failed(detail)) => detail.clone(),
        };
        let icon: AnyElement = match &state {
            Some(Check::Checking) => layout::spinner(12., cx).into_any_element(),
            Some(Check::Resolved) => lucide(Lucide::Check)
                .size(px(12.))
                .text_color(extra.success_foreground)
                .into_any_element(),
            Some(Check::Failed(_)) => lucide(Lucide::TriangleAlert)
                .size(px(12.))
                .text_color(theme.danger)
                .into_any_element(),
            None => lucide(Lucide::RefreshCw).size(px(12.)).into_any_element(),
        };
        let enabled = !matches!(state, Some(Check::Checking)) && !self.disabled;
        let (accent, foreground) = (theme.accent, theme.foreground);
        let secret = secret.clone();
        Some(
            div()
                .id(SharedString::from(format!("{}-check", self.id)))
                .size(px(20.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .text_color(theme.muted_foreground)
                .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(accent).text_color(foreground)))
                .when(!enabled, |d| d.opacity(0.64))
                .child(icon)
                .tooltip(tip(description))
                .when(enabled, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        let key = secret_key.clone();
                        this.check = Some((key.clone(), Check::Checking));
                        cx.notify();
                        let client = match &this.environment {
                            Some(env) => Stores::get(cx).client.on(env),
                            None => Stores::get(cx).client,
                        };
                        let reply = client.call_with_reply("server.checkSecretSource", json!({"source": secret}));
                        cx.spawn(async move |this, cx| {
                            let next = match reply.recv().await {
                                Ok(Ok(value)) if str_field(&value, "_tag") == Some("Resolved") => Check::Resolved,
                                Ok(Ok(value)) => Check::Failed(
                                    str_field(&value, "detail").unwrap_or("Could not resolve the secret").to_owned(),
                                ),
                                _ => Check::Failed(t("Could not reach the server")),
                            };
                            let _ = this.update(cx, |this, cx| {
                                if matches!(&this.check, Some((k, Check::Checking)) if *k == key) {
                                    this.check = Some((key, next));
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                    }))
                })
                .into_any_element(),
        )
    }
}

impl Render for TokenField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(text) = self.reference_reset.take() {
            self.reference.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        let theme = cx.theme().clone();
        let provider = self.provider();
        let secret = self.secret();
        let picker = (!(self.sources.is_empty() && provider.is_none())).then(|| {
            let view = cx.entity().downgrade();
            secret_fields::source_select(
                SharedString::from(format!("{}-source", self.id)),
                provider.clone(),
                &self.sources,
                Rc::new(move |next, cx| {
                    let _ = view.update(cx, |this, cx| this.pick_source(next, cx));
                }),
                cx,
            )
            .into_any_element()
        });
        let value = match &provider {
            None => secret_fields::input(&self.value, false, false, cx).into_any_element(),
            Some(_) => {
                let rejected = self.rejected.is_some()
                    && !self.reference.read(cx).focus_handle(cx).is_focused(window);
                let check = secret
                    .as_ref()
                    .filter(|_| self.pending.is_none() && self.rejected.is_none())
                    .and_then(|secret| self.check_button(secret, cx));
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(6.))
                            .child(sm_input(&self.reference, true, rejected, cx))
                            .children(check),
                    )
                    .when(self.rejected.is_some(), |d| {
                        d.child(div().tw_2xs().text_color(theme.danger).child(t_with(
                            "Use a 1Password reference like {example}.",
                            &[("example", "op://vault/item/field")],
                        )))
                    })
                    .into_any_element()
            }
        };
        let field = match picker {
            None => value,
            Some(picker) => h_flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .gap(px(6.))
                .child(picker)
                .child(value)
                .into_any_element(),
        };
        div().flex_1().min_w_0().when(self.disabled, |d| d.opacity(0.64)).child(field)
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, Flavor, entry_value, fallback, initial_entry};
    use serde_json::json;

    #[test]
    fn an_emptied_field_returns_to_the_token_its_editor_keeps() {
        let reference = json!({"provider": "op", "reference": "op://v/i/f"});
        assert_eq!(initial_entry(&json!("")), Entry::Cleared);
        assert_eq!(initial_entry(&json!("<redacted>")), Entry::Saved);
        assert_eq!(initial_entry(&reference), Entry::Saved);
        assert_eq!(fallback(Flavor::Eas, &reference, false), Entry::Saved);
        assert_eq!(fallback(Flavor::Eas, &reference, true), Entry::Cleared);
        assert_eq!(fallback(Flavor::Simlock, &reference, false), Entry::Cleared);
        assert_eq!(fallback(Flavor::Simlock, &json!("<redacted>"), true), Entry::Saved);
        assert_eq!(entry_value(&Entry::New(json!(" tok ")), &json!("")), json!("tok"));
        assert_eq!(entry_value(&Entry::Saved, &json!("<redacted>")), json!("<redacted>"));
        assert_eq!(entry_value(&Entry::Cleared, &json!("<redacted>")), json!(""));
    }
}
