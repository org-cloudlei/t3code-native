//! `ProviderModelsSection.tsx` and `CustomModelEditor.tsx`: built-in model visibility and
//! order, favorites, and custom models with the options the composer shows for them. The
//! queued custom model saves are `useCustomModelSaves` (`customModelSaves.logic.ts`).

use super::InstanceRow;
use super::form::sm_input;
use crate::i18n::t_jsx;
use crate::i18n::{t, t_ctx, t_with};
use super::layout;
use crate::model::str_field;
use crate::model::toast::Toast;
use crate::ui::dialog::Variant;
use crate::ui::popup;
use crate::ui::settings::SettingsView;
use crate::ui::settings::kit;
use crate::ui::settings::panes::{sm_button, xs_button};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// `FILTER_THRESHOLD`: more models than this get a filter field.
const FILTER_THRESHOLD: usize = 8;
/// `MAX_CUSTOM_MODEL_LENGTH`.
const MAX_CUSTOM_MODEL_LENGTH: usize = 256;

// ---------------------------------------------------------------------------------------------
// Controlled text fields.

type Change = Rc<dyn Fn(String, &mut Window, &mut App)>;
type Enter = Rc<dyn Fn(&mut Window, &mut App)>;

struct Live {
    state: Entity<InputState>,
    /// The value last set on or read from the field.
    last: Rc<RefCell<String>>,
    on_change: Rc<RefCell<Option<Change>>>,
    on_enter: Rc<RefCell<Option<Enter>>>,
    used: bool,
    _subscription: Subscription,
}

/// Fields whose every keystroke reaches their owner (a controlled `Input`), kept by key.
#[derive(Default)]
pub(crate) struct LiveInputs {
    map: HashMap<String, Live>,
    focus: Option<String>,
}

impl LiveInputs {
    #[allow(clippy::too_many_arguments)]
    pub fn input(
        &mut self,
        key: &str,
        value: &str,
        placeholder: &str,
        masked: bool,
        window: &mut Window,
        cx: &mut App,
        on_change: impl Fn(String, &mut Window, &mut App) + 'static,
        on_enter: Option<Enter>,
    ) -> Entity<InputState> {
        let live = self.map.entry(key.to_owned()).or_insert_with(|| {
            let placeholder = SharedString::from(placeholder.to_owned());
            let state = cx.new(|cx| {
                let mut state = InputState::new(window, cx)
                    .masked(masked)
                    .placeholder(placeholder);
                state.set_value(value.to_owned(), window, cx);
                state
            });
            let last = Rc::new(RefCell::new(value.to_owned()));
            let on_change: Rc<RefCell<Option<Change>>> = Rc::new(RefCell::new(None));
            let on_enter: Rc<RefCell<Option<Enter>>> = Rc::new(RefCell::new(None));
            let subscription = {
                let (last, on_change, on_enter) = (last.clone(), on_change.clone(), on_enter.clone());
                window.subscribe(&state, cx, move |state, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let next = state.read(cx).value().to_string();
                        if *last.borrow() == next {
                            return;
                        }
                        *last.borrow_mut() = next.clone();
                        let handler = on_change.borrow().clone();
                        if let Some(handler) = handler {
                            handler(next, window, cx);
                        }
                    }
                    InputEvent::PressEnter { .. } => {
                        let handler = on_enter.borrow().clone();
                        if let Some(handler) = handler {
                            handler(window, cx);
                        }
                    }
                    _ => {}
                })
            };
            Live {
                state,
                last,
                on_change,
                on_enter,
                used: true,
                _subscription: subscription,
            }
        });
        live.used = true;
        *live.on_change.borrow_mut() = Some(Rc::new(on_change));
        *live.on_enter.borrow_mut() = on_enter;
        if *live.last.borrow() != value {
            *live.last.borrow_mut() = value.to_owned();
            let value = value.to_owned();
            live.state.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        let state = live.state.clone();
        if self.focus.as_deref() == Some(key) {
            self.focus = None;
            let focus = state.clone();
            window.defer(cx, move |window, cx| {
                focus.update(cx, |s, cx| s.focus(window, cx));
            });
        }
        state
    }

    /// Moves focus to `key`'s field once it renders (`autoFocus`).
    pub fn focus_next(&mut self, key: impl Into<String>) {
        self.focus = Some(key.into());
    }

    pub fn mark(&mut self) {
        for live in self.map.values_mut() {
            live.used = false;
        }
    }

    pub fn sweep(&mut self) {
        self.map.retain(|_, live| live.used);
    }

    pub fn inputs(&self) -> Vec<Entity<InputState>> {
        self.map.values().map(|l| l.state.clone()).collect()
    }
}

/// `Input size="compact"`: 28px inside its border, 12px text, 6px corners.
pub(crate) fn compact_input(state: &Entity<InputState>, mono: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let frame = div()
        .min_w_0()
        .rounded(px(6.))
        .border_1()
        .border_color(theme.input)
        .bg(layout::control_bg(cx))
        .shadow(kit::shadow_xs());
    crate::ui::widgets::input_focus_ring(frame, &state.read(cx).focus_handle(cx), cx).child(
        Input::new(state)
            .appearance(false)
            .h(px(28.))
            .px(px(9.))
            .py_0()
            .text_size(px(12.))
            .when(mono, |i| i.font_family(theme.mono_font_family.clone())),
    )
}

/// `Switch size="sm"` at the `sm` breakpoint: a 26x16 track around a 12px thumb.
pub(crate) fn small_switch(
    id: impl Into<ElementId>,
    checked: bool,
    enabled: bool,
    on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let thumb = if !checked && theme.is_dark() {
        theme.muted_foreground
    } else {
        theme.background
    };
    div()
        .id(id.into())
        .flex_none()
        .w(px(26.))
        .h(px(16.))
        .p(px(2.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(if checked { theme.primary } else { theme.input })
        .when(checked, |d| d.justify_end())
        .child(div().size(px(12.)).rounded_full().bg(thumb))
        .map(|d| {
            if enabled {
                d.cursor_pointer()
                    .on_click(move |_, window, cx| on_toggle(!checked, window, cx))
            } else {
                d.opacity(0.64)
            }
        })
}

/// `Button size="icon-micro" variant="ghost-muted"`, or its disabled form.
pub(crate) fn micro(id: impl Into<ElementId>, icon: Icon, enabled: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (accent, foreground) = (theme.accent, theme.foreground);
    div()
        .id(id.into())
        .size(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .text_color(theme.muted_foreground)
        .map(|d| {
            if enabled {
                d.cursor_pointer()
                    .hover(move |s| s.bg(accent).text_color(foreground))
            } else {
                d.opacity(0.64)
            }
        })
        .child(icon.size(px(12.)))
}

/// One item of a [`small_select`]: its value, and what the trigger and the list show.
#[derive(Clone)]
pub(crate) struct Item {
    pub value: String,
    pub label: String,
    /// Shown muted after the label in the list (`code id` then the label).
    pub detail: Option<String>,
    pub mono: bool,
}

pub(crate) fn item(value: impl Into<String>, label: impl Into<String>) -> Item {
    Item {
        value: value.into(),
        label: label.into(),
        detail: None,
        mono: false,
    }
}

/// `SelectTrigger size="compact"` (28px, `text-xs`, 6px corners) or `size="xs"` (24px), with
/// its start- or end-aligned list.
#[allow(clippy::too_many_arguments)]
pub(crate) fn small_select(
    id: impl Into<SharedString>,
    items: Vec<Item>,
    current: &str,
    shown: impl Into<SharedString>,
    height: f32,
    width: Option<f32>,
    end: bool,
    enabled: bool,
    on_pick: impl Fn(String, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let id = id.into();
    let theme = cx.theme().clone();
    let accent = theme.accent;
    let trigger = h_flex()
        .id(SharedString::from(format!("{id}-trigger")))
        .h(px(height))
        .map(|d| match width {
            Some(width) => d.w(px(width)),
            None => d.min_w(px(48.)),
        })
        .flex_none()
        .pl(px(7.))
        .pr(px(5.))
        .gap_1()
        .rounded(px(6.))
        .border_1()
        .border_color(theme.input)
        .bg(layout::control_bg(cx))
        .shadow(kit::shadow_xs())
        .tw_xs()
        .text_color(theme.foreground)
        .child(div().flex_1().min_w_0().truncate().child(shown.into()))
        .child(
            lucide(Lucide::ChevronDown)
                .size(px(14.))
                .flex_none()
                .text_color(theme.muted_foreground.opacity(0.7)),
        );
    if !enabled {
        return div().opacity(0.64).child(trigger).into_any_element();
    }
    let trigger = trigger
        .cursor_pointer()
        .hover(move |s| s.bg(accent.opacity(0.5)));
    let (items, current, on_pick) = (Rc::new(items), current.to_owned(), Rc::new(on_pick));
    Popover::new(SharedString::from(format!("{id}-popover")))
        .anchor(if end { Anchor::TopRight } else { Anchor::TopLeft })
        .appearance(false)
        .trigger(popup::trigger(trigger))
        .content(move |_, _, cx| {
            let popover = cx.entity();
            let theme = cx.theme().clone();
            popup::surface(cx)
                .min_w(px(width.unwrap_or(120.).max(120.)))
                .p_1()
                .children(items.iter().enumerate().map(|(index, item)| {
                    let (popover, on_pick, value) = (popover.clone(), on_pick.clone(), item.value.clone());
                    popup::item(SharedString::from(format!("option-{index}")), cx)
                        .when(item.value == current, |d| d.bg(theme.foreground.opacity(0.08)))
                        .child(
                            h_flex()
                                .min_w_0()
                                .gap_2()
                                .items_baseline()
                                .child(
                                    div()
                                        .when(item.mono, |d| {
                                            d.font_family(theme.mono_font_family.clone()).tw_xs()
                                        })
                                        .child(item.label.clone()),
                                )
                                .children(item.detail.clone().map(|detail| {
                                    div().text_color(theme.muted_foreground).child(detail)
                                })),
                        )
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            on_pick(value.clone(), window, cx);
                        })
                }))
        })
        .into_any_element()
}

// ---------------------------------------------------------------------------------------------
// Custom models (`@t3tools/shared/model`).

/// `CustomModelDefinition`: `{slug, name, capabilities}` with `capabilities` null or
/// `{optionDescriptors}`.
pub(crate) fn read_custom_models(value: Option<&Value>) -> Vec<Value> {
    let Some(list) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for raw in list {
        let (slug, name, capabilities) = match raw {
            Value::String(slug) => (Some(slug.as_str()), None, None),
            Value::Object(_) => (
                str_field(raw, "slug"),
                str_field(raw, "name"),
                raw.get("capabilities"),
            ),
            _ => continue,
        };
        let Some(slug) = slug.map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if !seen.insert(slug.to_owned()) {
            continue;
        }
        let name = name
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(slug);
        let capabilities = capabilities
            .and_then(|c| c.get("optionDescriptors"))
            .and_then(Value::as_array)
            .map(|d| json!({"optionDescriptors": d}))
            .unwrap_or(Value::Null);
        entries.push(json!({"slug": slug, "name": name, "capabilities": capabilities}));
    }
    entries
}

fn descriptors_of(entry: &Value) -> Vec<Value> {
    entry
        .pointer("/capabilities/optionDescriptors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// `toCustomModelSetting`: a bare slug unless it has a name or options.
pub(crate) fn to_custom_model_setting(entry: &Value) -> Value {
    let slug = str_field(entry, "slug").unwrap_or_default();
    let descriptors = descriptors_of(entry);
    let name = str_field(entry, "name").filter(|n| *n != slug);
    if name.is_none() && descriptors.is_empty() {
        return json!(slug);
    }
    let mut setting = json!({"slug": slug});
    if let Some(name) = name {
        setting["name"] = json!(name);
    }
    if !descriptors.is_empty() {
        setting["capabilities"] = json!({"optionDescriptors": descriptors});
    }
    setting
}

/// `customModelsKey`: the list as the config stream reads it back.
fn custom_models_key(models: &[Value]) -> String {
    let settings: Vec<Value> = models.iter().map(to_custom_model_setting).collect();
    serde_json::to_string(&read_custom_models(Some(&Value::Array(settings)))).unwrap_or_default()
}

/// `CustomModelSave`.
#[derive(Clone, Debug, PartialEq)]
struct Save {
    id: u64,
    models: Vec<Value>,
    key: String,
    replied: bool,
    raced: bool,
}

/// `pendingCustomModelSaves`: an echo settles its save and every one before; any other change
/// drops replied saves and marks in-flight ones raced.
fn pending_saves(saves: &[Save], stored_key: &str) -> Vec<Save> {
    if let Some(echoed) = saves.iter().rposition(|s| s.key == stored_key) {
        return saves[echoed + 1..].to_vec();
    }
    saves
        .iter()
        .filter(|s| !s.replied)
        .map(|s| Save {
            raced: true,
            ..s.clone()
        })
        .collect()
}

/// `settleCustomModelSave`: a failed or raced save is dropped; a saved one waits for its echo.
fn settle_save(saves: &[Save], sent: u64, saved: bool) -> Vec<Save> {
    saves
        .iter()
        .filter_map(|s| {
            if s.id != sent {
                Some(s.clone())
            } else if saved && !s.raced {
                Some(Save {
                    replied: true,
                    ..s.clone()
                })
            } else {
                None
            }
        })
        .collect()
}

/// `deriveProviderModelsForDisplay`: the server's models, then custom models it does not list.
fn models_for_display(live: Option<&Value>, custom: &[Value]) -> Vec<Value> {
    let live_models: Vec<Value> = live
        .and_then(|p| p.get("models"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let is_custom = |m: &Value| m.get("isCustom").and_then(Value::as_bool) == Some(true);
    let server: Vec<Value> = live_models.iter().filter(|m| !is_custom(m)).cloned().collect();
    let mut out = server.clone();
    for entry in custom {
        let slug = str_field(entry, "slug").unwrap_or_default();
        if server.iter().any(|m| str_field(m, "slug") == Some(slug)) {
            continue;
        }
        let capabilities = match entry.get("capabilities") {
            Some(c) if !c.is_null() => c.clone(),
            _ => live_models
                .iter()
                .find(|m| is_custom(m) && str_field(m, "slug") == Some(slug))
                .and_then(|m| m.get("capabilities"))
                .cloned()
                .unwrap_or(Value::Null),
        };
        out.push(json!({
            "slug": slug,
            "name": str_field(entry, "name").unwrap_or(slug),
            "isCustom": true,
            "capabilities": capabilities,
        }));
    }
    out
}

/// A row of the list: the parts of `ServerProviderModel` it shows.
#[derive(Clone, Debug)]
struct ModelRow {
    slug: String,
    name: String,
    custom: bool,
    capabilities: Option<Value>,
}

impl ModelRow {
    fn from(model: &Value) -> Self {
        let slug = str_field(model, "slug").unwrap_or_default().to_owned();
        Self {
            name: str_field(model, "name").unwrap_or(&slug).to_owned(),
            custom: model.get("isCustom").and_then(Value::as_bool) == Some(true),
            capabilities: model.get("capabilities").filter(|c| !c.is_null()).cloned(),
            slug,
        }
    }

    fn descriptors(&self) -> Vec<Value> {
        self.capabilities
            .as_ref()
            .and_then(|c| c.get("optionDescriptors"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }
}

/// `REASONING_EFFORT_OPTION_IDS` and `thinking` (`modelTraits.ts`).
fn is_reasoning_control(descriptor: &Value) -> bool {
    (str_field(descriptor, "type") == Some("select") && str_field(descriptor, "role") == Some("reasoning"))
        || matches!(
            str_field(descriptor, "id"),
            Some("reasoningEffort" | "effort" | "reasoning" | "variant" | "thinking")
        )
}

/// `describeModelCapabilities`: fast mode, and the absence of reasoning where others have it.
fn capability_labels(model: &ModelRow, flag_missing_reasoning: bool) -> Vec<String> {
    let descriptors = model.descriptors();
    let mut labels = Vec::new();
    let fast = descriptors.iter().any(|d| {
        str_field(d, "id") == Some("fastMode")
            || (str_field(d, "id") == Some("serviceTier")
                && str_field(d, "type") == Some("select")
                && d.get("options").and_then(Value::as_array).is_some_and(|options| {
                    options
                        .iter()
                        .any(|o| str_field(o, "id") == Some("fast") || str_field(o, "label") == Some("Fast"))
                }))
    });
    if fast {
        labels.push(t("Fast mode"));
    }
    if flag_missing_reasoning
        && !model.custom
        && model.capabilities.is_some()
        && !matches!(model.slug.as_str(), "default" | "auto")
        && !descriptors.iter().any(is_reasoning_control)
    {
        labels.push(t("No reasoning"));
    }
    labels
}

/// `sortModelsForProviderInstance` with favorites grouped first.
fn sort_models(models: &[ModelRow], favorites: &HashSet<String>, order: &[String]) -> Vec<ModelRow> {
    let mut indexed: Vec<(usize, &ModelRow)> = models.iter().enumerate().collect();
    indexed.sort_by_key(|(index, model)| {
        (
            !favorites.contains(&model.slug),
            order.iter().position(|s| *s == model.slug).unwrap_or(usize::MAX),
            *index,
        )
    });
    indexed.into_iter().map(|(_, m)| m.clone()).collect()
}

/// `groupModelsForDisplay`: favorites, then shown models, then hidden ones.
fn group_models(
    models: &[ModelRow],
    favorites: &HashSet<String>,
    hidden: &HashSet<String>,
    order: &[String],
) -> Vec<ModelRow> {
    let ordered = sort_models(models, favorites, order);
    let is_hidden = |m: &ModelRow| !m.custom && hidden.contains(&m.slug);
    let mut out: Vec<ModelRow> = ordered.iter().filter(|m| favorites.contains(&m.slug)).cloned().collect();
    out.extend(ordered.iter().filter(|m| !favorites.contains(&m.slug) && !is_hidden(m)).cloned());
    out.extend(ordered.iter().filter(|m| !favorites.contains(&m.slug) && is_hidden(m)).cloned());
    out
}

/// `nextHiddenModelsForBulkToggle`: shows every built-in model if all are hidden, else hides them.
fn bulk_hidden(models: &[ModelRow], hidden: &[String]) -> Vec<String> {
    let built_in: Vec<&String> = models.iter().filter(|m| !m.custom).map(|m| &m.slug).collect();
    if built_in.iter().all(|slug| hidden.contains(slug)) {
        return hidden.iter().filter(|s| !built_in.contains(s)).cloned().collect();
    }
    let mut next: Vec<String> = hidden.to_vec();
    for slug in built_in {
        if !next.contains(slug) {
            next.push(slug.clone());
        }
    }
    next
}

/// `CUSTOM_MODEL_PLACEHOLDER_BY_KIND`.
fn custom_placeholder(driver: &str) -> &'static str {
    match driver {
        "codex" => "gpt-6.7-codex-ultra-preview",
        "claudeAgent" => "claude-sonnet-5",
        "cursor" => "claude-sonnet-4-6",
        "opencode" => "openai/gpt-5",
        "pi" => "anthropic/claude-sonnet-5",
        _ => "model-slug",
    }
}

/// `m(preset.label)`: a preset option's or choice's label in the UI language.
fn preset_text(label: &str) -> String {
    match label {
        "Reasoning" => t_ctx("Reasoning", "model option name"),
        "Speed" => t_ctx("Speed", "model option name"),
        "Fast Mode" => t_ctx("Fast Mode", "model option name"),
        "Thinking" => t_ctx("Thinking", "model option name"),
        "Agent" => t_ctx("Agent", "model option name"),
        "Off" => t_ctx("Off", "reasoning level"),
        "Minimal" => t_ctx("Minimal", "reasoning level"),
        "Low" => t_ctx("Low", "reasoning level"),
        "Medium" => t_ctx("Medium", "reasoning level"),
        "High" => t_ctx("High", "reasoning level"),
        "Extra High" => t_ctx("Extra High", "reasoning level"),
        "Max" => t_ctx("Max", "reasoning level"),
        "Standard" => t_ctx("Standard", "speed tier"),
        "Fast" => t_ctx("Fast", "speed tier"),
        "Build" => t_ctx("Build", "OpenCode agent name"),
        "Plan" => t_ctx("Plan", "OpenCode agent name"),
        _ => label.to_owned(),
    }
}

// ---------------------------------------------------------------------------------------------
// The custom model editor (`customModelEditor.logic.ts`).

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OptionType {
    Select,
    Boolean,
}

#[derive(Clone, Debug, PartialEq)]
struct EditorChoice {
    key: u64,
    id: String,
    label: String,
    is_default: bool,
    description: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct EditorDescriptor {
    key: u64,
    kind: OptionType,
    id: String,
    label: String,
    choices: Vec<EditorChoice>,
    current_boolean: Option<bool>,
    description: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct Draft {
    slug: String,
    name: String,
    descriptors: Vec<EditorDescriptor>,
}

struct Preset {
    id: &'static str,
    label: &'static str,
    kind: OptionType,
    choices: &'static [(&'static str, &'static str, bool)],
}

const EFFORT_CHOICES: &[(&str, &str, bool)] = &[
    ("low", "Low", false),
    ("medium", "Medium", true),
    ("high", "High", false),
    ("xhigh", "Extra High", false),
];

/// `DESCRIPTOR_PRESETS_BY_KIND`.
fn presets(driver: &str) -> &'static [Preset] {
    const CODEX: &[Preset] = &[
        Preset { id: "reasoningEffort", label: "Reasoning", kind: OptionType::Select, choices: EFFORT_CHOICES },
        Preset {
            id: "serviceTier",
            label: "Speed",
            kind: OptionType::Select,
            choices: &[("default", "Standard", true), ("fast", "Fast", false)],
        },
    ];
    const CLAUDE: &[Preset] = &[
        Preset {
            id: "effort",
            label: "Reasoning",
            kind: OptionType::Select,
            choices: &[
                ("low", "Low", false),
                ("medium", "Medium", false),
                ("high", "High", true),
                ("xhigh", "Extra High", false),
                ("max", "Max", false),
            ],
        },
        Preset { id: "fastMode", label: "Fast Mode", kind: OptionType::Boolean, choices: &[] },
        Preset { id: "thinking", label: "Thinking", kind: OptionType::Boolean, choices: &[] },
    ];
    const CURSOR: &[Preset] = &[
        Preset { id: "reasoning", label: "Reasoning", kind: OptionType::Select, choices: EFFORT_CHOICES },
        Preset { id: "fastMode", label: "Fast Mode", kind: OptionType::Boolean, choices: &[] },
        Preset { id: "thinking", label: "Thinking", kind: OptionType::Boolean, choices: &[] },
    ];
    const GROK: &[Preset] =
        &[Preset { id: "reasoningEffort", label: "Reasoning", kind: OptionType::Select, choices: EFFORT_CHOICES }];
    const PI: &[Preset] = &[Preset {
        id: "thinking",
        label: "Thinking",
        kind: OptionType::Select,
        choices: &[
            ("off", "Off", false),
            ("minimal", "Minimal", false),
            ("low", "Low", false),
            ("medium", "Medium", true),
            ("high", "High", false),
            ("xhigh", "Extra High", false),
            ("max", "Max", false),
        ],
    }];
    const OPENCODE: &[Preset] = &[
        Preset { id: "variant", label: "Reasoning", kind: OptionType::Select, choices: EFFORT_CHOICES },
        Preset {
            id: "agent",
            label: "Agent",
            kind: OptionType::Select,
            choices: &[("build", "Build", true), ("plan", "Plan", false)],
        },
    ];
    match driver {
        "codex" => CODEX,
        "claudeAgent" => CLAUDE,
        "cursor" => CURSOR,
        "grok" => GROK,
        "pi" => PI,
        "opencode" => OPENCODE,
        _ => &[],
    }
}

thread_local! {
    static NEXT_KEY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn new_key() -> u64 {
    NEXT_KEY.with(|k| {
        k.set(k.get() + 1);
        k.get()
    })
}

fn choice_from_preset(choice: &(&str, &str, bool)) -> EditorChoice {
    EditorChoice {
        key: new_key(),
        id: choice.0.into(),
        label: preset_text(choice.1),
        is_default: choice.2,
        description: None,
    }
}

fn descriptor_from_preset(preset: &Preset) -> EditorDescriptor {
    EditorDescriptor {
        key: new_key(),
        kind: preset.kind,
        id: preset.id.into(),
        label: preset_text(preset.label),
        choices: preset.choices.iter().map(choice_from_preset).collect(),
        current_boolean: None,
        description: None,
    }
}

fn empty_descriptor() -> EditorDescriptor {
    EditorDescriptor {
        key: new_key(),
        kind: OptionType::Select,
        id: String::new(),
        label: String::new(),
        choices: Vec::new(),
        current_boolean: None,
        description: None,
    }
}

fn empty_choice() -> EditorChoice {
    EditorChoice {
        key: new_key(),
        id: String::new(),
        label: String::new(),
        is_default: false,
        description: None,
    }
}

/// `descriptorToEditor`: prompt-injected choices have no runtime profile in a custom entry.
fn descriptor_to_editor(descriptor: &Value) -> EditorDescriptor {
    let select = str_field(descriptor, "type") == Some("select");
    let injected: Vec<&str> = descriptor
        .get("promptInjectedValues")
        .and_then(Value::as_array)
        .map(|v| v.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let choices: Vec<&Value> = if select {
        descriptor
            .get("options")
            .and_then(Value::as_array)
            .map(|o| {
                o.iter()
                    .filter(|o| !injected.contains(&str_field(o, "id").unwrap_or_default()))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let current = descriptor.get("currentValue");
    let default_index = choices
        .iter()
        .position(|o| current.and_then(Value::as_str).is_some() && o.get("id") == current)
        .or_else(|| choices.iter().position(|o| o.get("isDefault").and_then(Value::as_bool) == Some(true)));
    EditorDescriptor {
        key: new_key(),
        kind: if select { OptionType::Select } else { OptionType::Boolean },
        id: str_field(descriptor, "id").unwrap_or_default().into(),
        label: str_field(descriptor, "label").unwrap_or_default().into(),
        description: str_field(descriptor, "description").map(str::to_owned),
        current_boolean: (!select).then(|| current.and_then(Value::as_bool)).flatten(),
        choices: choices
            .iter()
            .enumerate()
            .map(|(index, option)| EditorChoice {
                key: new_key(),
                id: str_field(option, "id").unwrap_or_default().into(),
                label: str_field(option, "label").unwrap_or_default().into(),
                description: str_field(option, "description").map(str::to_owned),
                is_default: Some(index) == default_index,
            })
            .collect(),
    }
}

/// `draftFromDefinition`.
fn draft_from(entry: &Value) -> Draft {
    let slug = str_field(entry, "slug").unwrap_or_default().to_owned();
    let name = str_field(entry, "name").unwrap_or_default();
    Draft {
        name: if name == slug { String::new() } else { name.to_owned() },
        descriptors: descriptors_of(entry).iter().map(descriptor_to_editor).collect(),
        slug,
    }
}

/// `descriptorsFromCapabilities`: Claude's context choices need suffix mappings custom entries lack.
fn descriptors_from_capabilities(capabilities: Option<&Value>, driver: &str) -> Vec<EditorDescriptor> {
    capabilities
        .and_then(|c| c.get("optionDescriptors"))
        .and_then(Value::as_array)
        .map(|d| {
            d.iter()
                .filter(|d| driver != "claudeAgent" || str_field(d, "id") != Some("contextWindow"))
                .map(descriptor_to_editor)
                .collect()
        })
        .unwrap_or_default()
}

/// `validateDraft`.
fn validate(draft: &Draft) -> Option<String> {
    let mut seen = HashSet::new();
    for (index, descriptor) in draft.descriptors.iter().enumerate() {
        let position = crate::i18n::number(index + 1);
        let id = descriptor.id.trim();
        if id.is_empty() {
            return Some(t_with("Option {position} needs an id.", &[("position", &position)]));
        }
        if !seen.insert(id.to_owned()) {
            return Some(t_with(
                "Option {position}: id \"{id}\" is used twice.",
                &[("position", &position), ("id", id)],
            ));
        }
        if descriptor.label.trim().is_empty() {
            return Some(t_with("Option {position} needs a label.", &[("position", &position)]));
        }
        if descriptor.kind != OptionType::Select {
            continue;
        }
        if descriptor.choices.is_empty() {
            return Some(t_with("Option {position} needs at least one choice.", &[("position", &position)]));
        }
        let mut seen_choices = HashSet::new();
        for choice in &descriptor.choices {
            let choice_id = choice.id.trim();
            if choice_id.is_empty() {
                return Some(t_with("Option {position} has a choice without a value.", &[("position", &position)]));
            }
            if !seen_choices.insert(choice_id.to_owned()) {
                return Some(t_with(
                    "Option {position}: choice \"{choiceId}\" is used twice.",
                    &[("position", &position), ("choiceId", choice_id)],
                ));
            }
        }
    }
    None
}

/// `definitionFromDraft`.
fn definition_from(draft: &Draft) -> Value {
    let descriptors: Vec<Value> = draft
        .descriptors
        .iter()
        .map(|descriptor| {
            let id = descriptor.id.trim();
            let label = descriptor.label.trim();
            let mut out = json!({"id": id, "label": label});
            if let Some(description) = &descriptor.description {
                out["description"] = json!(description);
            }
            if descriptor.kind == OptionType::Boolean {
                out["type"] = json!("boolean");
                if let Some(current) = descriptor.current_boolean {
                    out["currentValue"] = json!(current);
                }
                return out;
            }
            out["type"] = json!("select");
            let options: Vec<Value> = descriptor
                .choices
                .iter()
                .map(|choice| {
                    let id = choice.id.trim();
                    let label = choice.label.trim();
                    let mut option = json!({"id": id, "label": if label.is_empty() { id } else { label }});
                    if let Some(description) = &choice.description {
                        option["description"] = json!(description);
                    }
                    if choice.is_default {
                        option["isDefault"] = json!(true);
                    }
                    option
                })
                .collect();
            let current = descriptor
                .choices
                .iter()
                .find(|c| c.is_default)
                .map(|c| c.id.trim().to_owned())
                .filter(|c| !c.is_empty());
            out["options"] = json!(options);
            if let Some(current) = current {
                out["currentValue"] = json!(current);
            }
            out
        })
        .collect();
    let name = draft.name.trim();
    json!({
        "slug": draft.slug,
        "name": if name.is_empty() { draft.slug.as_str() } else { name },
        "capabilities": if descriptors.is_empty() { Value::Null } else { json!({"optionDescriptors": descriptors}) },
    })
}

// ---------------------------------------------------------------------------------------------
// State.

/// The open instance's Models section; switching instances starts it over, as the web's
/// remount does.
#[derive(Default)]
struct Ui {
    instance: String,
    adding: bool,
    input: String,
    saving: bool,
    add_attempt: u64,
    error: Option<String>,
    filter: String,
    editing: Option<String>,
    edit_attempt: u64,
    editor: Option<Draft>,
    editor_error: Option<String>,
    /// A row toggled on its own keeps its group until a bulk toggle (`heldPlacements`).
    held: HashMap<String, bool>,
    saves: Vec<Save>,
    stored_key: Option<String>,
    next_save: u64,
}

#[derive(Default)]
pub struct ModelsState {
    ui: Ui,
    inputs: LiveInputs,
}

impl ModelsState {
    /// The fields the Models section owns, so "/" types into them.
    pub fn inputs(&self) -> Vec<Entity<InputState>> {
        self.inputs.inputs()
    }
}

/// The pieces of a model list's settings, read once per render.
struct Prefs {
    hidden: Vec<String>,
    order: Vec<String>,
    favorites: Vec<String>,
}

impl SettingsView {
    fn models_prefs(&self, instance_id: &str, cx: &App) -> Prefs {
        let settings = self.settings(cx);
        let list = |key: &str| -> Vec<String> {
            settings
                .pointer(&format!("/providerModelPreferences/{instance_id}/{key}"))
                .and_then(Value::as_array)
                .map(|v| v.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default()
        };
        Prefs {
            hidden: list("hiddenModels"),
            order: list("modelOrder"),
            favorites: self
                .stores
                .config
                .read(cx)
                .config
                .favorites()
                .into_iter()
                .filter(|(provider, _)| provider == instance_id)
                .map(|(_, model)| model)
                .collect(),
        }
    }

    /// The body of the instance's Models section.
    pub(crate) fn render_models_section(
        &mut self,
        row: &InstanceRow,
        live: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let id = row.instance_id.clone();
        let driver = row.driver.clone();
        let antigravity = driver == "antigravity";
        if self.providers.models.ui.instance != id {
            self.providers.models.ui = Ui {
                instance: id.clone(),
                ..Default::default()
            };
        }
        self.providers.models.inputs.mark();

        // `useCustomModelSaves`: edits start from the last list sent until the stream echoes it.
        let instance = row.instance();
        let stored = if antigravity {
            Vec::new()
        } else {
            read_custom_models(instance.pointer("/config/customModels"))
        };
        let stored_key = custom_models_key(&stored);
        {
            let ui = &mut self.providers.models.ui;
            if ui.stored_key.as_deref() != Some(&stored_key) {
                if ui.stored_key.is_some() {
                    ui.saves = pending_saves(&ui.saves, &stored_key);
                }
                ui.stored_key = Some(stored_key);
            }
        }
        let custom: Vec<Value> = self
            .providers
            .models
            .ui
            .saves
            .last()
            .map(|s| s.models.clone())
            .unwrap_or(stored);
        let models: Vec<ModelRow> = models_for_display(live, &custom).iter().map(ModelRow::from).collect();
        let prefs = self.models_prefs(&id, cx);
        let hidden_set: HashSet<String> = prefs.hidden.iter().cloned().collect();
        let favorite_set: HashSet<String> = prefs.favorites.iter().cloned().collect();
        let reported: HashSet<&str> = models.iter().map(|m| m.slug.as_str()).collect();
        let mut listed = models.clone();
        listed.extend(prefs.favorites.iter().filter(|s| !reported.contains(s.as_str())).map(|slug| ModelRow {
            slug: slug.clone(),
            name: slug.clone(),
            custom: false,
            capabilities: None,
        }));
        let held = self.providers.models.ui.held.clone();
        let placed_hidden: HashSet<String> = listed
            .iter()
            .filter(|m| held.get(&m.slug).copied().unwrap_or(hidden_set.contains(&m.slug)))
            .map(|m| m.slug.clone())
            .collect();
        let display = group_models(&listed, &favorite_set, &placed_hidden, &prefs.order);
        let favorite_count = display.iter().filter(|m| favorite_set.contains(&m.slug)).count();
        let hidden_count = display.iter().filter(|m| !m.custom && hidden_set.contains(&m.slug)).count();
        let flag_missing_reasoning = models.iter().any(|m| m.descriptors().iter().any(is_reasoning_control));
        let show_filter = models.len() > FILTER_THRESHOLD;
        let filter = self.providers.models.ui.filter.clone();
        let normalized_filter = filter.trim().to_lowercase();
        let filtering = show_filter && !normalized_filter.is_empty();
        let visible: Vec<ModelRow> = if filtering {
            display
                .iter()
                .filter(|m| {
                    m.name.to_lowercase().contains(&normalized_filter)
                        || m.slug.to_lowercase().contains(&normalized_filter)
                })
                .cloned()
                .collect()
        } else {
            display.clone()
        };
        let built_in: Vec<ModelRow> = models.iter().filter(|m| !m.custom).cloned().collect();
        let all_hidden = !built_in.is_empty() && built_in.iter().all(|m| prefs.hidden.contains(&m.slug));
        let group_of = |m: &ModelRow| -> u8 {
            if favorite_set.contains(&m.slug) {
                0
            } else if !m.custom && placed_hidden.contains(&m.slug) {
                2
            } else {
                1
            }
        };
        let view = cx.entity().downgrade();

        // The header: filter, bulk toggle, counts, and Add custom model.
        let filter_field = show_filter.then(|| {
            let view = view.clone();
            let input = self.providers.models.inputs.input(
                &format!("{id}-model-filter"),
                &filter,
                &t("Filter models"),
                false,
                window,
                cx,
                move |next, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.providers.models.ui.filter = next;
                        cx.notify();
                    });
                },
                None,
            );
            let clear = cx.entity().downgrade();
            div()
                .w(px(224.))
                .max_w_full()
                .flex()
                .capture_action(move |_: &Escape, _, cx| {
                    let _ = clear.update(cx, |this, cx| {
                        if !this.providers.models.ui.filter.is_empty() {
                            cx.stop_propagation();
                            this.providers.models.ui.filter.clear();
                            cx.notify();
                        }
                    });
                })
                .child(sm_input(&input, false, false, cx))
        });
        let count = |n: usize| crate::i18n::number(n);
        let mut counts = t_with(
            "{count, plural, one {{count} model} other {{count} models}}",
            &[("count", &count(models.len()))],
        );
        if favorite_count > 0 {
            let favorites = t_with(
                "{count, plural, one {{count} favorite} other {{count} favorites}}",
                &[("count", &count(favorite_count))],
            );
            counts.push_str(&format!(" · {favorites}"));
        }
        if hidden_count > 0 {
            let hidden = t_with("{count, plural, other {{count} hidden}}", &[("count", &count(hidden_count))]);
            counts.push_str(&format!(" · {hidden}"));
        }
        let bulk = (!built_in.is_empty()).then(|| {
            let (models, hidden, view, id) = (models.clone(), prefs.hidden.clone(), view.clone(), id.clone());
            let affected: Vec<String> = built_in.iter().map(|m| m.slug.clone()).collect();
            xs_button(
                SharedString::from(format!("{id}-models-bulk")),
                None,
                if all_hidden { t("Enable all") } else { t("Disable all") },
                Variant::GhostMuted,
                true,
                cx,
            )
            .on_click(move |_, _, cx| {
                let next = bulk_hidden(&models, &hidden);
                let (affected, id) = (affected.clone(), id.clone());
                let _ = view.update(cx, |this, cx| {
                    this.providers.models.ui.held.clear();
                    this.models_set_hidden(&id, &next, &affected, cx);
                });
            })
        });
        let add_button = (!antigravity && !self.providers.models.ui.adding).then(|| {
            let (view, id) = (view.clone(), id.clone());
            xs_button(
                SharedString::from(format!("{id}-add-custom-model")),
                Some(Lucide::Plus),
                t_jsx("Add custom model"),
                Variant::GhostMuted,
                true,
                cx,
            )
            .mr(px(-8.))
            .ml_auto()
            .on_click(move |_, _, cx| {
                let id = id.clone();
                let _ = view.update(cx, |this, cx| {
                    this.providers.models.ui.adding = true;
                    this.providers.models.inputs.focus_next(format!("{id}-custom-model"));
                    cx.notify();
                });
            })
        });
        let header = h_flex()
            .flex_wrap()
            .justify_between()
            .gap_2()
            .children(filter_field)
            .child(
                h_flex()
                    .gap_2()
                    .children(bulk)
                    .child(div().tw_xs().text_color(theme.muted_foreground).child(counts)),
            )
            .children(add_button);

        // The list, grouped under Favorites, All, and Hidden from picker.
        let editing = self.providers.models.ui.editing.clone();
        let mut list: Vec<AnyElement> = Vec::new();
        if visible.is_empty() {
            list.push(
                div()
                    .px_2()
                    .py_2()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(if filtering {
                        t("No models match.")
                    } else {
                        t("No models reported for this provider yet.")
                    })
                    .into_any_element(),
            );
        }
        for (index, model) in visible.iter().enumerate() {
            let group = group_of(model);
            let starts = index == 0 || group_of(&visible[index - 1]) != group;
            let label = match group {
                0 if favorite_count > 0 => Some(t("Favorites")),
                1 if favorite_count > 0 => Some(t_ctx("All", "group of all visible models")),
                2 => Some(t("Hidden from picker")),
                _ => None,
            };
            if starts && let Some(label) = label {
                list.push(
                    div()
                        .px_2()
                        .pb(px(6.))
                        .when(index == 0, |d| d.pt_1())
                        .when(index != 0, |d| d.pt_5())
                        .tw_2xs()
                        .text_color(theme.muted_foreground)
                        .child(label)
                        .into_any_element(),
                );
            }
            let position = display.iter().position(|m| m.slug == model.slug).unwrap_or(0);
            let can_up = !filtering && position > 0 && group_of(&display[position - 1]) == group;
            let can_down =
                !filtering && position + 1 < display.len() && group_of(&display[position + 1]) == group;
            list.push(self.models_row(
                &id,
                model,
                RowFlags {
                    hidden: !model.custom && hidden_set.contains(&model.slug),
                    favorite: group == 0,
                    can_up,
                    can_down,
                    filtering,
                    flag_missing_reasoning,
                },
                &display,
                &prefs,
                &custom,
                cx,
            ));
            if model.custom && editing.as_deref() == Some(model.slug.as_str()) {
                list.push(self.models_editor(&id, &driver, &built_in, &custom, window, cx));
            }
        }
        let wide = f32::from(window.viewport_size().width) >= 1024.;
        let list = div()
            .id(SharedString::from(format!("{id}-model-list")))
            .mt_2()
            .mx(px(-8.))
            .when(!wide, |d| d.max_h(px(256.)).overflow_y_scroll())
            .children(list);

        // Adding a custom model.
        let adder = (!antigravity && self.providers.models.ui.adding).then(|| {
            let (change_view, enter_view, add_view, cancel_view, escape_view) =
                (view.clone(), view.clone(), view.clone(), view.clone(), view.clone());
            let (enter_id, add_id) = (id.clone(), id.clone());
            let saving = self.providers.models.ui.saving;
            let input = self.providers.models.inputs.input(
                &format!("{id}-custom-model"),
                &self.providers.models.ui.input.clone(),
                custom_placeholder(&driver),
                false,
                window,
                cx,
                move |next, _, cx| {
                    let _ = change_view.update(cx, |this, cx| {
                        let ui = &mut this.providers.models.ui;
                        ui.input = next;
                        ui.error = None;
                        cx.notify();
                    });
                },
                Some(Rc::new(move |_, cx| {
                    let id = enter_id.clone();
                    let _ = enter_view.update(cx, |this, cx| this.models_add_custom(&id, cx));
                })),
            );
            h_flex()
                .mt_3()
                .gap_2()
                .capture_action(move |_: &Escape, _, cx| {
                    cx.stop_propagation();
                    let _ = escape_view.update(cx, |this, cx| this.models_cancel_add(cx));
                })
                .on_key_down(|event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                    }
                })
                .child(h_flex().flex_1().min_w_0().child(sm_input(&input, false, false, cx)))
                .child(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .child(
                            sm_button(SharedString::from(format!("{id}-custom-model-add")), t_ctx("Add", "verb, adds a custom model"), Variant::Outline, !saving, cx)
                                .when(!saving, |b| {
                                    b.on_click(move |_, _, cx| {
                                        let id = add_id.clone();
                                        let _ = add_view.update(cx, |this, cx| this.models_add_custom(&id, cx));
                                    })
                                }),
                        )
                        .child(
                            sm_button(SharedString::from(format!("{id}-custom-model-cancel")), t_jsx("Cancel"), Variant::Ghost, true, cx)
                                .on_click(move |_, _, cx| {
                                    let _ = cancel_view.update(cx, |this, cx| this.models_cancel_add(cx));
                                }),
                        ),
                )
        });
        let error = (!antigravity)
            .then(|| self.providers.models.ui.error.clone())
            .flatten()
            .map(|error| div().mt_2().tw_xs().text_color(theme.danger).child(error));
        self.providers.models.inputs.sweep();
        v_flex()
            .child(header)
            .child(list)
            .children(adder)
            .children(error)
            .into_any_element()
    }

    /// `ProviderModelRow`: star, name and slug, capability notes, reorder and edit buttons, and
    /// the picker switch.
    #[allow(clippy::too_many_arguments)]
    fn models_row(
        &self,
        instance_id: &str,
        model: &ModelRow,
        flags: RowFlags,
        display: &[ModelRow],
        prefs: &Prefs,
        custom: &[Value],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let view = cx.entity().downgrade();
        let key = format!("{instance_id}:{}", model.slug);
        let labels = capability_labels(model, flags.flag_missing_reasoning);
        let star: Icon = if flags.favorite {
            Icon::empty()
                .path("app-icons/StarFilled.svg")
                .text_color(extra.warning_foreground)
        } else {
            lucide(Lucide::Star)
        };
        let favorite = {
            let (view, instance, slug, favorite) =
                (view.clone(), instance_id.to_owned(), model.slug.clone(), flags.favorite);
            micro(SharedString::from(format!("{key}-favorite")), star, true, cx)
                .tooltip(tip(if flags.favorite {
                    t("Remove from favorites")
                } else {
                    t("Add to favorites")
                }))
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.models_set_favorites(&instance, &[(slug.clone(), !favorite)], cx));
                })
        };
        let name_tip = if model.name != model.slug {
            format!("{}\n{}", model.name, model.slug)
        } else {
            model.name.clone()
        };
        let name = h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .items_baseline()
            .child(
                h_flex()
                    .id(SharedString::from(format!("{key}-name")))
                    .min_w_0()
                    .gap_2()
                    .items_baseline()
                    .overflow_hidden()
                    .tooltip(tip(name_tip))
                    .child(
                        div()
                            .max_w_full()
                            .flex_none()
                            .truncate()
                            .tw_xs()
                            .text_color(if flags.hidden {
                                theme.muted_foreground
                            } else {
                                theme.foreground.opacity(0.9)
                            })
                            .child(model.name.clone()),
                    )
                    .when(model.name != model.slug, |d| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(theme.mono_font_family.clone())
                                .tw_2xs()
                                .text_color(theme.muted_foreground.opacity(0.7))
                                .child(model.slug.clone()),
                        )
                    }),
            )
            .when(model.custom, |d| {
                d.child(
                    div()
                        .flex_none()
                        .tw_2xs()
                        .text_color(theme.muted_foreground.opacity(0.7))
                        .child(t_ctx("custom", "badge, user-added model")),
                )
            });
        let caps = div()
            .flex_none()
            .tw_2xs()
            .text_color(theme.muted_foreground.opacity(0.7))
            .when(!labels.is_empty(), |d| d.child(labels.join(" · ")));
        let order: Vec<String> = display.iter().map(|m| m.slug.clone()).collect();
        let move_button = |direction: i64, enabled: bool, cx: &App| {
            let (view, instance, order, slug) = (view.clone(), instance_id.to_owned(), order.clone(), model.slug.clone());
            micro(
                SharedString::from(format!("{key}-move-{direction}")),
                lucide(if direction < 0 { Lucide::ArrowUp } else { Lucide::ArrowDown }),
                enabled,
                cx,
            )
            .tooltip(tip(if direction < 0 { t_jsx("Move up") } else { t_jsx("Move down") }))
            .when(enabled, |d| {
                d.on_click(move |_, _, cx| {
                    let Some(index) = order.iter().position(|s| *s == slug) else { return };
                    let next_index = index as i64 + direction;
                    if next_index < 0 || next_index as usize >= order.len() {
                        return;
                    }
                    let mut next = order.clone();
                    next.swap(index, next_index as usize);
                    let _ = view.update(cx, |this, cx| this.models_set_order(&instance, &next, cx));
                })
            })
        };
        let mut actions = h_flex().flex_none().min_w(px(88.)).justify_end().gap_0p5();
        if !flags.hidden && !flags.filtering {
            actions = actions
                .child(move_button(-1, flags.can_up, cx))
                .child(move_button(1, flags.can_down, cx));
        }
        if model.custom {
            let (edit_view, edit_slug, edit_custom) = (view.clone(), model.slug.clone(), custom.to_vec());
            let (remove_view, remove_slug, remove_instance) = (view.clone(), model.slug.clone(), instance_id.to_owned());
            let (remove_custom, remove_order, remove_favorites) =
                (custom.to_vec(), prefs.order.clone(), prefs.favorites.clone());
            actions = actions
                .child(
                    micro(SharedString::from(format!("{key}-edit")), lucide(Lucide::Pencil), true, cx)
                        .tooltip(tip(t_jsx("Edit name and options")))
                        .on_click(move |_, _, cx| {
                            let (slug, custom) = (edit_slug.clone(), edit_custom.clone());
                            let _ = edit_view.update(cx, |this, cx| this.models_toggle_editor(&slug, &custom, cx));
                        }),
                )
                .child(
                    micro(SharedString::from(format!("{key}-remove")), lucide(Lucide::X), true, cx)
                        .tooltip(tip(t_jsx("Remove custom model")))
                        .on_click(move |_, _, cx| {
                            let slug = remove_slug.clone();
                            let next: Vec<Value> = remove_custom
                                .iter()
                                .filter(|e| str_field(e, "slug") != Some(slug.as_str()))
                                .cloned()
                                .collect();
                            let order: Vec<String> = remove_order.iter().filter(|m| **m != slug).cloned().collect();
                            let unfavorite: Vec<(String, bool)> = remove_favorites
                                .iter()
                                .filter(|m| **m == slug)
                                .map(|m| (m.clone(), false))
                                .collect();
                            let instance = remove_instance.clone();
                            let _ = remove_view.update(cx, |this, cx| {
                                let ui = &mut this.providers.models.ui;
                                if ui.editing.as_deref() == Some(slug.as_str()) {
                                    ui.edit_attempt += 1;
                                    ui.editing = None;
                                    ui.editor = None;
                                }
                                ui.error = None;
                                this.models_save_custom(&instance, next, None, cx);
                                this.models_set_order(&instance, &order, cx);
                                if !unfavorite.is_empty() {
                                    this.models_set_favorites(&instance, &unfavorite, cx);
                                }
                            });
                        }),
                );
        }
        let toggle = {
            let (view, instance, slug, hidden) =
                (view.clone(), instance_id.to_owned(), model.slug.clone(), flags.hidden);
            let currently_hidden: Vec<String> = prefs.hidden.clone();
            div()
                .id(SharedString::from(format!("{key}-picker")))
                .flex_none()
                .flex()
                .items_center()
                .tooltip(tip(if model.custom {
                    t("Custom models are always shown in the picker")
                } else if flags.hidden {
                    t("Hidden from picker")
                } else {
                    t("Shown in picker")
                }))
                .child(small_switch(
                    SharedString::from(format!("{key}-shown")),
                    !flags.hidden,
                    !model.custom,
                    move |checked, _, cx| {
                        let next_hidden = !checked;
                        if next_hidden == hidden {
                            return;
                        }
                        let (slug, instance) = (slug.clone(), instance.clone());
                        let next: Vec<String> = if next_hidden {
                            let mut next = currently_hidden.clone();
                            next.push(slug.clone());
                            next
                        } else {
                            currently_hidden.iter().filter(|m| **m != slug).cloned().collect()
                        };
                        let _ = view.update(cx, |this, cx| {
                            this.providers
                                .models
                                .ui
                                .held
                                .entry(slug.clone())
                                .or_insert(hidden);
                            this.models_set_hidden(&instance, &next, &[slug], cx);
                        });
                    },
                    cx,
                ))
        };
        let hover = theme.muted.opacity(0.3);
        h_flex()
            .id(SharedString::from(format!("{key}-row")))
            .h(px(28.))
            .px_2()
            .gap_2()
            .rounded(px(6.))
            .hover(move |s| s.bg(hover))
            .when(flags.hidden, |d| d.opacity(0.5))
            .child(div().w(px(24.)).flex_none().child(favorite))
            .child(name)
            .child(caps)
            .child(actions)
            .child(toggle)
            .into_any_element()
    }

    /// `CustomModelEditor`: the custom model's display name and the options the composer shows.
    #[allow(clippy::too_many_arguments)]
    fn models_editor(
        &mut self,
        instance_id: &str,
        driver: &str,
        built_in: &[ModelRow],
        custom: &[Value],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let view = cx.entity().downgrade();
        let Some(draft) = self.providers.models.ui.editor.clone() else {
            return div().into_any_element();
        };
        let presets = presets(driver);
        let prefix = format!("{instance_id}-cm-{}", draft.slug);
        let edit = |view: &WeakEntity<Self>| {
            let view = view.clone();
            move |cx: &mut App, f: Box<dyn FnOnce(&mut Draft)>| {
                let _ = view.update(cx, |this, cx| {
                    let ui = &mut this.providers.models.ui;
                    ui.edit_attempt += 1;
                    ui.editor_error = None;
                    if let Some(draft) = ui.editor.as_mut() {
                        f(draft);
                    }
                    cx.notify();
                });
            }
        };
        let save = {
            let (view, instance, custom) = (view.clone(), instance_id.to_owned(), custom.to_vec());
            Rc::new(move |_: &mut Window, cx: &mut App| {
                let (instance, custom) = (instance.clone(), custom.clone());
                let _ = view.update(cx, |this, cx| this.models_save_edit(&instance, &custom, cx));
            })
        };
        let cancel_view = view.clone();
        let name_edit = edit(&view);
        let name_input = self.providers.models.inputs.input(
            &format!("{prefix}-name"),
            &draft.name,
            &draft.slug,
            false,
            window,
            cx,
            move |next, _, cx| name_edit(cx, Box::new(move |d| d.name = next)),
            Some(save.clone()),
        );
        let start_from: Vec<ModelRow> = built_in.iter().filter(|m| !m.descriptors().is_empty()).cloned().collect();
        let copy = (!start_from.is_empty()).then(|| {
            let copy_edit = edit(&view);
            let (models, driver) = (start_from.clone(), driver.to_owned());
            small_select(
                format!("{prefix}-copy"),
                start_from.iter().map(|m| item(m.slug.clone(), m.name.clone())).collect(),
                "",
                t_jsx("Copy from…"),
                28.,
                Some(176.),
                true,
                true,
                move |slug, _, cx| {
                    let Some(model) = models.iter().find(|m| m.slug == slug) else { return };
                    let descriptors = descriptors_from_capabilities(model.capabilities.as_ref(), &driver);
                    copy_edit(cx, Box::new(move |d| d.descriptors = descriptors));
                },
                cx,
            )
        });
        let mut descriptors: Vec<AnyElement> = Vec::new();
        for (index, descriptor) in draft.descriptors.iter().enumerate() {
            descriptors.push(self.models_descriptor_editor(&prefix, index, descriptor, presets, &edit(&view), save.clone(), window, cx));
        }
        let mut add_buttons: Vec<AnyElement> = Vec::new();
        for (index, preset) in presets
            .iter()
            .filter(|p| !draft.descriptors.iter().any(|d| d.id == p.id))
            .enumerate()
        {
            let add = edit(&view);
            let preset_id = preset.id;
            add_buttons.push(
                xs_button(
                    SharedString::from(format!("{prefix}-add-{preset_id}")),
                    Some(Lucide::Plus),
                    preset_text(preset.label),
                    Variant::GhostMuted,
                    true,
                    cx,
                )
                .when(index > 0, |b| b.ml(px(-8.)))
                .on_click(move |_, _, cx| {
                    let Some(preset) = presets.iter().find(|p| p.id == preset_id) else { return };
                    let descriptor = descriptor_from_preset(preset);
                    add(cx, Box::new(move |d| d.descriptors.push(descriptor)));
                })
                .into_any_element(),
            );
        }
        let add_custom = edit(&view);
        add_buttons.push(
            xs_button(
                SharedString::from(format!("{prefix}-add-custom")),
                Some(Lucide::Plus),
                t_jsx("Custom option"),
                Variant::GhostMuted,
                true,
                cx,
            )
            .on_click(move |_, _, cx| {
                let descriptor = empty_descriptor();
                add_custom(cx, Box::new(move |d| d.descriptors.push(descriptor)));
            })
            .into_any_element(),
        );
        let error = self.providers.models.ui.editor_error.clone();
        let (save_click, cancel_click) = (save.clone(), cancel_view.clone());
        v_flex()
            .mx_2()
            .mt_1()
            .mb_2()
            .gap_3()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted.opacity(0.2))
            .p_3()
            .capture_action(move |_: &Escape, _, cx| {
                cx.stop_propagation();
                let _ = cancel_view.update(cx, |this, cx| this.models_close_editor(cx));
            })
            .on_key_down(|event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                }
            })
            .child(
                v_flex()
                    .gap_1()
                    .child(div().tw_xs().text_color(theme.muted_foreground).child(t_jsx("Display name")))
                    .child(h_flex().w(px(288.)).child(sm_input(&name_input, false, false, cx))),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(t_jsx("Options shown in the composer")),
                            )
                            .children(copy),
                    )
                    .when(draft.descriptors.is_empty(), |d| {
                        d.child(
                            div()
                                .tw_xs()
                                .text_color(theme.muted_foreground.opacity(0.7))
                                .child(t_jsx("No custom options. The composer uses the provider's default options.")),
                        )
                    })
                    .children(descriptors)
                    .child(h_flex().flex_wrap().gap_1().children(add_buttons)),
            )
            .children(error.map(|e| div().tw_xs().text_color(theme.danger).child(e)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        sm_button(SharedString::from(format!("{prefix}-save")), t_ctx("Save", "verb"), Variant::Outline, true, cx)
                            .on_click(move |_, window, cx| save_click(window, cx)),
                    )
                    .child(
                        sm_button(SharedString::from(format!("{prefix}-cancel")), t_jsx("Cancel"), Variant::Ghost, true, cx)
                            .on_click(move |_, _, cx| {
                                let _ = cancel_click.update(cx, |this, cx| this.models_close_editor(cx));
                            }),
                    ),
            )
            .into_any_element()
    }

    /// One option of the custom model editor: its id (a preset or custom), label, type and, for
    /// choices, each value, label and default.
    #[allow(clippy::too_many_arguments)]
    fn models_descriptor_editor(
        &mut self,
        prefix: &str,
        index: usize,
        descriptor: &EditorDescriptor,
        presets: &'static [Preset],
        edit: &(impl Fn(&mut App, Box<dyn FnOnce(&mut Draft)>) + Clone + 'static),
        save: Enter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let key = descriptor.key;
        let dprefix = format!("{prefix}-d{key}");
        let update = {
            let edit = edit.clone();
            move |cx: &mut App, f: Box<dyn FnOnce(&mut EditorDescriptor)>| {
                edit(
                    cx,
                    Box::new(move |draft| {
                        if let Some(d) = draft.descriptors.iter_mut().find(|d| d.key == key) {
                            f(d);
                        }
                    }),
                )
            }
        };
        let is_preset = presets.iter().any(|p| p.id == descriptor.id);
        let mut header = h_flex()
            .flex_wrap()
            .gap_2()
            .child(
                div()
                    .w(px(56.))
                    .flex_none()
                    .tw_2xs()
                    .text_color(theme.muted_foreground)
                    .child(t_with("Option {number}", &[("number", &crate::i18n::number(index + 1))])),
            );
        if !presets.is_empty() {
            let pick = update.clone();
            let mut items: Vec<Item> = presets
                .iter()
                .map(|p| Item {
                    value: p.id.into(),
                    label: p.id.into(),
                    detail: Some(preset_text(p.label)),
                    mono: true,
                })
                .collect();
            items.push(item("__custom__", t_jsx("Custom…")));
            header = header.child(small_select(
                format!("{dprefix}-preset"),
                items,
                if is_preset { descriptor.id.as_str() } else { "__custom__" },
                if is_preset { descriptor.id.clone() } else { t("Custom…") },
                28.,
                Some(160.),
                false,
                true,
                move |value, _, cx| {
                    if value == "__custom__" {
                        pick(cx, Box::new(|d| d.id = String::new()));
                        return;
                    }
                    let Some(preset) = presets.iter().find(|p| p.id == value) else { return };
                    let choices: Vec<EditorChoice> = preset.choices.iter().map(choice_from_preset).collect();
                    let (id, label, kind) = (preset.id.to_owned(), preset_text(preset.label), preset.kind);
                    pick(
                        cx,
                        Box::new(move |d| {
                            d.id = id;
                            d.label = label;
                            d.kind = kind;
                            d.choices = choices;
                            d.current_boolean = None;
                            d.description = None;
                        }),
                    );
                },
                cx,
            ));
        }
        if !is_preset {
            let set = update.clone();
            let input = self.providers.models.inputs.input(
                &format!("{dprefix}-id"),
                &descriptor.id,
                "optionId",
                false,
                window,
                cx,
                move |next, _, cx| set(cx, Box::new(move |d| d.id = next)),
                Some(save.clone()),
            );
            header = header.child(compact_input(&input, true, cx).w(px(144.)).flex_none());
        }
        let set_label = update.clone();
        let label_input = self.providers.models.inputs.input(
            &format!("{dprefix}-label"),
            &descriptor.label,
            &t_ctx("Label", "noun, display name"),
            false,
            window,
            cx,
            move |next, _, cx| set_label(cx, Box::new(move |d| d.label = next)),
            Some(save.clone()),
        );
        let set_type = update.clone();
        let remove_edit = edit.clone();
        header = header
            .child(compact_input(&label_input, false, cx).flex_1())
            .child(small_select(
                format!("{dprefix}-type"),
                vec![
                    item("select", t_jsx("Choices")),
                    item("boolean", t_ctx("Toggle", "noun, on/off option type")),
                ],
                if descriptor.kind == OptionType::Boolean { "boolean" } else { "select" },
                if descriptor.kind == OptionType::Boolean {
                    t_ctx("Toggle", "noun, on/off option type")
                } else {
                    t("Choices")
                },
                28.,
                Some(96.),
                true,
                true,
                move |value, _, cx| {
                    let kind = if value == "boolean" { OptionType::Boolean } else { OptionType::Select };
                    set_type(cx, Box::new(move |d| d.kind = kind));
                },
                cx,
            ))
            .child(
                micro(SharedString::from(format!("{dprefix}-remove")), lucide(Lucide::X), true, cx)
                    .tooltip(tip(t_with("Remove option {number}", &[("number", &crate::i18n::number(index + 1))])))
                    .on_click(move |_, _, cx| {
                        remove_edit(cx, Box::new(move |draft| draft.descriptors.retain(|d| d.key != key)));
                    }),
            );
        let choices = (descriptor.kind == OptionType::Select).then(|| {
            let mut rows: Vec<AnyElement> = Vec::new();
            for choice in &descriptor.choices {
                let ckey = choice.key;
                let cprefix = format!("{dprefix}-c{ckey}");
                let update_choice = {
                    let update = update.clone();
                    move |cx: &mut App, f: Box<ChoiceEdit>| {
                        update(
                            cx,
                            Box::new(move |d| {
                                let mut default_set = false;
                                if let Some(choice) = d.choices.iter_mut().find(|c| c.key == ckey) {
                                    default_set = f(choice);
                                }
                                if default_set {
                                    for other in d.choices.iter_mut().filter(|c| c.key != ckey) {
                                        other.is_default = false;
                                    }
                                }
                            }),
                        )
                    }
                };
                let (set_id, set_label, set_default) =
                    (update_choice.clone(), update_choice.clone(), update_choice.clone());
                let id_input = self.providers.models.inputs.input(
                    &format!("{cprefix}-id"),
                    &choice.id,
                    &t_ctx("value", "placeholder for a choice's stored value"),
                    false,
                    window,
                    cx,
                    move |next, _, cx| {
                        set_id(
                            cx,
                            Box::new(move |c: &mut EditorChoice| {
                                c.id = next;
                                false
                            }),
                        )
                    },
                    Some(save.clone()),
                );
                let label_input = self.providers.models.inputs.input(
                    &format!("{cprefix}-label"),
                    &choice.label,
                    &t_ctx("Label", "noun, display name"),
                    false,
                    window,
                    cx,
                    move |next, _, cx| {
                        set_label(
                            cx,
                            Box::new(move |c: &mut EditorChoice| {
                                c.label = next;
                                false
                            }),
                        )
                    },
                    Some(save.clone()),
                );
                let remove = update.clone();
                rows.push(
                    h_flex()
                        .gap_2()
                        .child(compact_input(&id_input, true, cx).w(px(112.)).flex_none())
                        .child(compact_input(&label_input, false, cx).flex_1())
                        .child(
                            h_flex()
                                .flex_none()
                                .gap(px(6.))
                                .tw_2xs()
                                .text_color(theme.muted_foreground)
                                .child(small_switch(
                                    SharedString::from(format!("{cprefix}-default")),
                                    choice.is_default,
                                    true,
                                    move |checked, _, cx| {
                                        set_default(
                                            cx,
                                            Box::new(move |c: &mut EditorChoice| {
                                                c.is_default = checked;
                                                checked
                                            }),
                                        )
                                    },
                                    cx,
                                ))
                                .child(t_ctx("Default", "marks the default choice")),
                        )
                        .child(
                            micro(SharedString::from(format!("{cprefix}-remove")), lucide(Lucide::X), true, cx)
                                .tooltip(tip(t("Remove choice")))
                                .on_click(move |_, _, cx| {
                                    remove(cx, Box::new(move |d| d.choices.retain(|c| c.key != ckey)));
                                }),
                        )
                        .into_any_element(),
                );
            }
            let add = update.clone();
            v_flex()
                .gap(px(6.))
                .pl_16()
                .children(rows)
                .child(
                    div().ml(px(-8.)).flex().child(
                        xs_button(
                            SharedString::from(format!("{dprefix}-add-choice")),
                            Some(Lucide::Plus),
                            t_jsx("Add choice"),
                            Variant::GhostMuted,
                            true,
                            cx,
                        )
                        .on_click(move |_, _, cx| {
                            let choice = empty_choice();
                            add(cx, Box::new(move |d| d.choices.push(choice)));
                        }),
                    ),
                )
        });
        v_flex()
            .gap_2()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border.opacity(0.6))
            .bg(theme.background.opacity(0.4))
            .p(px(10.))
            .child(header)
            .children(choices)
            .into_any_element()
    }

    fn models_toggle_editor(&mut self, slug: &str, custom: &[Value], cx: &mut Context<Self>) {
        let instance = self.providers.models.ui.instance.clone();
        let ui = &mut self.providers.models.ui;
        ui.edit_attempt += 1;
        ui.editor_error = None;
        if ui.editing.as_deref() == Some(slug) {
            ui.editing = None;
            ui.editor = None;
        } else if let Some(entry) = custom.iter().find(|e| str_field(e, "slug") == Some(slug)) {
            ui.editing = Some(slug.to_owned());
            ui.editor = Some(draft_from(entry));
            self.providers
                .models
                .inputs
                .focus_next(format!("{instance}-cm-{slug}-name"));
        }
        cx.notify();
    }

    fn models_close_editor(&mut self, cx: &mut Context<Self>) {
        let ui = &mut self.providers.models.ui;
        ui.edit_attempt += 1;
        ui.editing = None;
        ui.editor = None;
        ui.editor_error = None;
        cx.notify();
    }

    /// `handleSave`: validates, then saves the edited entry; a later edit keeps the editor open.
    fn models_save_edit(&mut self, instance_id: &str, custom: &[Value], cx: &mut Context<Self>) {
        let Some(draft) = self.providers.models.ui.editor.clone() else { return };
        if let Some(problem) = validate(&draft) {
            self.providers.models.ui.editor_error = Some(problem);
            cx.notify();
            return;
        }
        let next_entry = definition_from(&draft);
        let next: Vec<Value> = custom
            .iter()
            .map(|e| {
                if str_field(e, "slug") == Some(draft.slug.as_str()) {
                    next_entry.clone()
                } else {
                    e.clone()
                }
            })
            .collect();
        self.providers.models.ui.edit_attempt += 1;
        let attempt = self.providers.models.ui.edit_attempt;
        self.models_save_custom(instance_id, next, Some(SaveFollowUp::Edit(attempt)), cx);
    }

    /// `handleAdd`.
    fn models_add_custom(&mut self, instance_id: &str, cx: &mut Context<Self>) {
        let driver = self
            .models_driver(instance_id, cx)
            .unwrap_or_default();
        if driver == "antigravity" || self.providers.models.ui.saving {
            return;
        }
        let normalized = self.providers.models.ui.input.trim().to_owned();
        let live = self.live_provider(instance_id, cx);
        let built_in: Vec<String> = live
            .as_ref()
            .and_then(|p| p.get("models"))
            .and_then(Value::as_array)
            .map(|m| {
                m.iter()
                    .filter(|m| m.get("isCustom").and_then(Value::as_bool) != Some(true))
                    .filter_map(|m| str_field(m, "slug"))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let custom = self.models_current_custom(instance_id, cx);
        let error = if normalized.is_empty() {
            Some(t("Enter a model slug."))
        } else if built_in.contains(&normalized) {
            Some(t("That model is already built in."))
        } else if normalized.len() > MAX_CUSTOM_MODEL_LENGTH {
            Some(t_with(
                "Model slugs must be {max} characters or less.",
                &[("max", &crate::i18n::number(MAX_CUSTOM_MODEL_LENGTH))],
            ))
        } else if custom.iter().any(|e| str_field(e, "slug") == Some(normalized.as_str())) {
            Some(t("That custom model is already saved."))
        } else {
            None
        };
        if let Some(error) = error {
            self.providers.models.ui.error = Some(error);
            cx.notify();
            return;
        }
        let ui = &mut self.providers.models.ui;
        ui.add_attempt += 1;
        ui.saving = true;
        let attempt = ui.add_attempt;
        let mut next = custom;
        next.push(json!({"slug": normalized, "name": normalized, "capabilities": null}));
        self.models_save_custom(instance_id, next, Some(SaveFollowUp::Add(attempt)), cx);
        cx.notify();
    }

    fn models_cancel_add(&mut self, cx: &mut Context<Self>) {
        let ui = &mut self.providers.models.ui;
        ui.add_attempt += 1;
        ui.input.clear();
        ui.error = None;
        ui.adding = false;
        cx.notify();
    }

    fn models_driver(&self, instance_id: &str, cx: &App) -> Option<String> {
        self.settings(cx)
            .pointer(&format!("/providerInstances/{instance_id}/driver"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| self.live_provider(instance_id, cx).and_then(|p| str_field(&p, "driver").map(str::to_owned)))
            .or_else(|| super::drivers::driver(instance_id).map(|d| d.kind.to_owned()))
    }

    /// The custom models edits start from: the last list sent, else the saved one.
    fn models_current_custom(&self, instance_id: &str, cx: &App) -> Vec<Value> {
        if let Some(save) = self.providers.models.ui.saves.last()
            && self.providers.models.ui.instance == instance_id
        {
            return save.models.clone();
        }
        read_custom_models(
            self.settings(cx)
                .pointer(&format!("/providerInstances/{instance_id}/config/customModels")),
        )
    }

    /// `useCustomModelSaves`'s update: sends the whole list as the instance's `customModels`,
    /// and settles the queue when the server replies.
    fn models_save_custom(
        &mut self,
        instance_id: &str,
        next: Vec<Value>,
        follow_up: Option<SaveFollowUp>,
        cx: &mut Context<Self>,
    ) {
        let instance = self
            .settings(cx)
            .pointer(&format!("/providerInstances/{instance_id}"))
            .cloned()
            .unwrap_or_else(|| {
                json!({"driver": self.models_driver(instance_id, cx).unwrap_or_else(|| instance_id.to_owned())})
            });
        let mut config = instance
            .get("config")
            .filter(|c| c.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        config["customModels"] = Value::Array(next.iter().map(to_custom_model_setting).collect());
        let mut updated = instance.clone();
        updated["config"] = config;
        let ui = &mut self.providers.models.ui;
        ui.next_save += 1;
        let sent = ui.next_save;
        ui.saves.push(Save {
            id: sent,
            key: custom_models_key(&next),
            models: next,
            replied: false,
            raced: false,
        });
        let reply = self.stores.client.call_with_reply(
            "server.updateSettings",
            json!({
                "patch": {},
                "providerInstanceMutation": {"operation": "upsert", "instanceId": instance_id, "instance": updated},
            }),
        );
        let instance_id = instance_id.to_owned();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let saved = matches!(result, Ok(Ok(_)));
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(error)) = &result {
                    this.stores.show_toast(
                        Toast::error(t("Could not update provider instance")).error_description(error.clone()),
                        cx,
                    );
                }
                let ui = &mut this.providers.models.ui;
                if ui.instance != instance_id {
                    return;
                }
                ui.saves = settle_save(&ui.saves, sent, saved);
                match follow_up {
                    Some(SaveFollowUp::Add(attempt)) => {
                        ui.saving = false;
                        if saved && attempt == ui.add_attempt {
                            ui.filter.clear();
                            ui.input.clear();
                            ui.error = None;
                            ui.adding = false;
                        }
                    }
                    Some(SaveFollowUp::Edit(attempt)) if saved && attempt == ui.edit_attempt => {
                        ui.editing = None;
                        ui.editor = None;
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `setModelsHidden` for `affected`, shown at once and confirmed by the settings stream.
    fn models_set_hidden(&mut self, instance_id: &str, next: &[String], affected: &[String], cx: &mut Context<Self>) {
        let hidden: HashSet<&String> = next.iter().collect();
        let changes: Vec<Value> = affected
            .iter()
            .map(|model| json!({"provider": instance_id, "model": model, "hidden": hidden.contains(model)}))
            .collect();
        self.models_patch_preferences(instance_id, "hiddenModels", json!(next), cx);
        self.stores
            .client
            .call("server.updateSettings", json!({"patch": {"setModelsHidden": changes}}));
        cx.notify();
    }

    /// `setProviderModelOrder`.
    fn models_set_order(&mut self, instance_id: &str, order: &[String], cx: &mut Context<Self>) {
        self.models_patch_preferences(instance_id, "modelOrder", json!(order), cx);
        self.stores.client.call(
            "server.updateSettings",
            json!({"patch": {"setProviderModelOrder": {"provider": instance_id, "modelOrder": order}}}),
        );
        cx.notify();
    }

    /// `setModelFavorites` with the desired states, as the model picker sends them.
    fn models_set_favorites(&mut self, instance_id: &str, changes: &[(String, bool)], cx: &mut Context<Self>) {
        self.stores.config.update(cx, |store, cx| {
            for (model, favorite) in changes {
                store.config.set_favorite(instance_id, model, *favorite);
            }
            cx.notify();
        });
        let changes: Vec<Value> = changes
            .iter()
            .map(|(model, favorite)| json!({"provider": instance_id, "model": model, "favorite": favorite}))
            .collect();
        self.stores
            .client
            .call("server.updateSettings", json!({"patch": {"setModelFavorites": changes}}));
        cx.notify();
    }

    /// Applies a preference locally until the settings stream confirms it.
    fn models_patch_preferences(&mut self, instance_id: &str, key: &str, value: Value, cx: &mut Context<Self>) {
        let (instance_id, key) = (instance_id.to_owned(), key.to_owned());
        self.stores.config.update(cx, |store, cx| {
            let Some(settings) = store.config.settings.as_object_mut() else { return };
            let preferences = settings
                .entry("providerModelPreferences")
                .or_insert_with(|| json!({}));
            if !preferences.is_object() {
                *preferences = json!({});
            }
            let entry = preferences
                .as_object_mut()
                .unwrap()
                .entry(instance_id)
                .or_insert_with(|| json!({"hiddenModels": [], "modelOrder": []}));
            entry[key] = value;
            cx.notify();
        });
    }

    pub(super) fn render_models_dialog(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // The custom model editor opens inline in the list, as the web's does.
        None
    }
}

#[derive(Clone, Copy)]
struct RowFlags {
    hidden: bool,
    favorite: bool,
    can_up: bool,
    can_down: bool,
    filtering: bool,
    flag_missing_reasoning: bool,
}

/// Changes a choice; `true` makes it the option's only default.
type ChoiceEdit = dyn FnOnce(&mut EditorChoice) -> bool;

/// What a custom model save closes once the server takes it.
#[derive(Clone, Copy)]
enum SaveFollowUp {
    Add(u64),
    Edit(u64),
}

#[cfg(test)]
mod tests {
    use super::{
        Draft, EditorChoice, EditorDescriptor, ModelRow, OptionType, Save, bulk_hidden, custom_models_key,
        definition_from, draft_from, group_models, models_for_display, pending_saves, read_custom_models,
        settle_save, to_custom_model_setting, validate,
    };
    use serde_json::json;
    use std::collections::HashSet;

    fn row(slug: &str, custom: bool) -> ModelRow {
        ModelRow {
            slug: slug.into(),
            name: slug.into(),
            custom,
            capabilities: None,
        }
    }

    #[test]
    fn custom_models_round_trip_through_settings() {
        let entries = read_custom_models(Some(&json!(["a", " a ", {"slug": "b", "name": "B"}, 3])));
        assert_eq!(entries.len(), 2);
        assert_eq!(to_custom_model_setting(&entries[0]), json!("a"));
        assert_eq!(to_custom_model_setting(&entries[1]), json!({"slug": "b", "name": "B"}));
        assert_eq!(custom_models_key(&entries), custom_models_key(&read_custom_models(Some(&json!(["a", {"slug": "b", "name": "B"}])))));
    }

    #[test]
    fn saves_settle_on_their_echo() {
        let save = |id: u64, key: &str| Save {
            id,
            models: vec![],
            key: key.into(),
            replied: false,
            raced: false,
        };
        let saves = vec![save(1, "x"), save(2, "y")];
        assert_eq!(pending_saves(&saves, "x"), vec![save(2, "y")]);
        let raced = pending_saves(&saves, "other");
        assert!(raced.iter().all(|s| s.raced));
        let settled = settle_save(&saves, 1, true);
        assert!(settled[0].replied);
        assert_eq!(settle_save(&saves, 1, false).len(), 1);
        assert_eq!(pending_saves(&settled, "other").len(), 1, "a replied save waits no longer");
    }

    #[test]
    fn models_group_favorites_then_shown_then_hidden() {
        let models = vec![row("a", false), row("b", false), row("c", false), row("d", true)];
        let favorites: HashSet<String> = ["c".to_owned()].into();
        let hidden: HashSet<String> = ["a".to_owned(), "d".to_owned()].into();
        let order = vec!["b".to_owned()];
        let slugs: Vec<String> = group_models(&models, &favorites, &hidden, &order)
            .into_iter()
            .map(|m| m.slug)
            .collect();
        assert_eq!(slugs, ["c", "b", "d", "a"]);
        assert_eq!(bulk_hidden(&models, &[]), ["a", "b", "c"]);
        assert!(bulk_hidden(&models, &["a".into(), "b".into(), "c".into()]).is_empty());
    }

    #[test]
    fn display_lists_custom_models_the_server_does_not() {
        let live = json!({"models": [{"slug": "a", "name": "A"}, {"slug": "x", "name": "x", "isCustom": true, "capabilities": {"optionDescriptors": [{"id": "effort"}]}}]});
        let custom = read_custom_models(Some(&json!(["a", "x"])));
        let shown = models_for_display(Some(&live), &custom);
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[1]["capabilities"]["optionDescriptors"][0]["id"], "effort");
    }

    #[test]
    fn drafts_validate_and_build_definitions() {
        let entry = json!({"slug": "m", "name": "m", "capabilities": {"optionDescriptors": [
            {"id": "effort", "label": "Reasoning", "type": "select", "currentValue": "high",
             "options": [{"id": "low", "label": "Low"}, {"id": "high", "label": "High"}, {"id": "ultra", "label": "Ultra"}],
             "promptInjectedValues": ["ultra"]}
        ]}});
        let draft = draft_from(&entry);
        assert_eq!(draft.name, "");
        assert_eq!(draft.descriptors[0].choices.len(), 2);
        assert!(draft.descriptors[0].choices[1].is_default);
        let definition = definition_from(&draft);
        assert_eq!(definition["name"], "m");
        assert_eq!(definition["capabilities"]["optionDescriptors"][0]["currentValue"], "high");
        let bad = Draft {
            slug: "m".into(),
            name: String::new(),
            descriptors: vec![EditorDescriptor {
                key: 1,
                kind: OptionType::Select,
                id: "x".into(),
                label: "X".into(),
                choices: vec![
                    EditorChoice { key: 2, id: "a".into(), label: String::new(), is_default: false, description: None },
                    EditorChoice { key: 3, id: "a".into(), label: String::new(), is_default: false, description: None },
                ],
                current_boolean: None,
                description: None,
            }],
        };
        assert_eq!(validate(&bad).as_deref(), Some("Option 1: choice \"a\" is used twice."));
    }
}
