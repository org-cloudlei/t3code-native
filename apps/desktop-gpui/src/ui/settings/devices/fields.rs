//! What the Expo and Simlock host editors share: `<label className="block space-y-1.5">`
//! fields, `type="number"` limits, the dialog frame, and host ids the server accepts.

use crate::ui::dialog;
use crate::ui::settings::form;
use crate::ui::widgets::Typography;
use gpui_kit::component::input::InputState;
use gpui_kit::component::v_flex;
use gpui_kit::*;
use serde_json::Value;

/// A label's text over its control, `space-y-1.5` in the dialog's `text-sm`.
pub fn field(label: impl Into<SharedString>, control: impl IntoElement) -> Div {
    v_flex().min_w_0().gap_1p5().tw_sm().child(div().child(label.into())).child(control)
}

/// A limit's field: its label over a number input.
pub fn limit(label: impl Into<SharedString>, state: &Entity<InputState>, cx: &App) -> Div {
    field(label, form::input(state, cx)).flex_1()
}

/// `valueAsNumber` of a `type="number"` input: `None` for NaN.
pub fn number(state: &Entity<InputState>, cx: &App) -> Option<f64> {
    state.read(cx).value().trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

/// A whole number within `min..=max`, as `Schema.Int.check(isBetween)` accepts.
pub fn int_between(value: Option<&Value>, min: i64, max: i64) -> bool {
    value
        .and_then(Value::as_f64)
        .is_some_and(|n| n.fract() == 0. && n >= min as f64 && n <= max as f64)
}

/// A number's JSON: an integer when it is whole, as the web's `valueAsNumber` serializes.
pub fn number_json(value: Option<f64>) -> Value {
    match value {
        Some(n) if n.fract() == 0. && n.abs() < 1e15 => Value::from(n as i64),
        Some(n) => serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number),
        None => Value::Null,
    }
}

/// The text a saved limit starts with.
pub fn number_text(value: Option<&Value>) -> String {
    value.map(|v| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string())).unwrap_or_default()
}

/// `ConfiguredDeviceHostId`.
pub fn valid_host_id(id: &str) -> bool {
    let id = id.trim();
    !id.is_empty()
        && id.chars().count() <= 128
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && id != "local"
}

/// `TrimmedNonEmptyString`.
pub fn non_empty(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty())
}

/// `SettingsSecretValue`: a string, or a secret reference.
pub fn secret_value(value: Option<&Value>) -> bool {
    value.is_some_and(|v| v.is_string() || super::token::is_reference(v))
}

/// The editor's panel, scrolling when the window is short.
pub fn panel() -> Stateful<Div> {
    v_flex()
        .id("device-source-editor-panel")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px_6()
        .pt_1()
        .pb_6()
        .gap_4()
}

/// The muted note under a group of fields.
pub fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    form::note(text, cx)
}

/// The text-xs alert that says why Save is off.
pub fn problem(text: impl Into<SharedString>, cx: &App) -> Div {
    div().tw_xs().text_color(gpui_kit::component::ActiveTheme::theme(cx).danger).child(text.into())
}

/// The dialog's default-size popup.
pub fn popup(id: &'static str, cx: &App) -> Stateful<Div> {
    dialog::popup(id, 512., cx)
}
