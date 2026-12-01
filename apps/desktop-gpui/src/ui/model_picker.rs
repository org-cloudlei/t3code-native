//! The composer's model picker as `chat/ComposerControlsBar.tsx` docks it: the provider rail and
//! model list (`ModelPickerContent.tsx`, `ModelPickerSidebar.tsx`, `ModelListRow.tsx`), the effort
//! column and footer (`ComposerModelEffort.tsx`), and the permissions menu
//! (`ComposerPermissionsSection` in `ComposerFooterControls.tsx`, `ComposerContextPermissions.tsx`).

use super::popup;
use super::widgets::{Typography, control_base, lucide, provider_logo, tip};
use crate::model::config::{RUNTIME_MODES, ServerConfig};
use crate::i18n::{t, t_ctx, t_with};
use crate::i18n::t_jsx;
use crate::model::str_field;
use crate::state::Stores;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, Selectable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

const CONTEXT: &str = "ModelPicker";
const PERMISSIONS_CONTEXT: &str = "Permissions";
/// `max-w-90`: the rail and the list.
const LIST_WIDTH: f32 = 360.;
/// `w-11`.
const RAIL_WIDTH: f32 = 44.;
/// `w-48`.
const COLUMN_WIDTH: f32 = 192.;
/// `h-86.5`: one height for every model, so the popup never resizes.
const BODY_HEIGHT: f32 = 346.;
/// GPUI clips children square, so the panes in the popup's corners round themselves to its
/// inner radius (`rounded-[calc(var(--radius-lg)-1px)]`).
const INNER_RADIUS: f32 = 7.;
/// `MODEL_PICKER_JUMP_KEYBINDING_COMMANDS`.
const JUMP_COUNT: usize = 9;
const REASONING_IDS: [&str; 8] = [
    "reasoningEffort",
    "effort",
    "reasoning",
    "variant",
    "reasoning_effort",
    "thinking_level",
    "thought_level",
    "thinking",
];

actions!(
    model_picker,
    [
        Up,
        Down,
        Left,
        Right,
        Confirm,
        PreviousProvider,
        NextProvider
    ]
);

/// `modelPicker.jump.N`, bound from the server's keybindings (`ui::keys`).
#[derive(Clone, PartialEq, serde::Deserialize, Action)]
#[action(namespace = model_picker, no_json)]
pub struct Jump {
    pub index: usize,
}

/// The list's own keys. `modelPicker.*` commands come from the server's keybindings.
pub fn bind_keys(cx: &mut App) {
    let mut bindings = Vec::new();
    // The search field binds the same keys; a binding on `ModelPicker > Input` ties with its
    // own on depth, and the later binding wins.
    for context in [CONTEXT, "ModelPicker > Input"] {
        let context = Some(context);
        bindings.extend([
            KeyBinding::new("up", Up, context),
            KeyBinding::new("down", Down, context),
            KeyBinding::new("left", Left, context),
            KeyBinding::new("right", Right, context),
            KeyBinding::new("enter", Confirm, context),
        ]);
    }
    let permissions = Some(PERMISSIONS_CONTEXT);
    bindings.extend([
        KeyBinding::new("left", Left, permissions),
        KeyBinding::new("right", Right, permissions),
        KeyBinding::new("enter", Confirm, permissions),
        KeyBinding::new("space", Confirm, permissions),
    ]);
    cx.bind_keys(bindings);
}

/// `modelJumpLabelsByKey`: a row's `modelPicker.jump.N` chord while the picker is open.
fn jump_label(index: usize, cx: &App) -> Option<String> {
    let command = crate::model::keybindings::MODEL_PICKER_JUMP_COMMANDS.get(index)?;
    let context = super::keys::context()
        .set("terminalFocus", false)
        .set("modelPickerOpen", true);
    super::keys::label_in(command, context, cx)
}

fn filled(path: &'static str) -> Icon {
    Icon::empty().path(path)
}

fn mode_icon(mode: &str) -> Lucide {
    match mode {
        "approval-required" => Lucide::Lock,
        "auto-accept-edits" => Lucide::PenLine,
        "auto" => Lucide::ShieldCheck,
        _ => Lucide::ShieldOff,
    }
}

/// `resolveCompatibleRuntimeMode`: the provider's modes (all when it names none) and the mode a
/// thread really runs in.
fn compatible_modes(
    mode: &str,
    supported: Option<&[String]>,
) -> (
    Vec<&'static (&'static str, &'static str, &'static str)>,
    &'static str,
) {
    let modes: Vec<_> = RUNTIME_MODES
        .iter()
        .filter(|(id, _, _)| supported.is_none_or(|s| s.is_empty() || s.iter().any(|m| m == id)))
        .collect();
    let current = modes
        .iter()
        .find(|(id, _, _)| *id == mode)
        .or(modes.first())
        .map(|(id, _, _)| *id)
        .unwrap_or("full-access");
    (modes, current)
}

fn supported_modes(selection: Option<&Value>, config: &ServerConfig) -> Option<Vec<String>> {
    let instance = str_field(selection?, "instanceId")?;
    config.provider(instance)?.supported_runtime_modes.clone()
}

/// `getDisplayModelName`: the name without its sub-provider prefix.
fn display_name(name: &str, qualifier: Option<&str>) -> String {
    let Some(qualifier) = qualifier.map(str::trim).filter(|q| !q.is_empty()) else {
        return name.to_owned();
    };
    let Some(head) = name.get(..qualifier.len()) else {
        return name.to_owned();
    };
    if !head.eq_ignore_ascii_case(qualifier) {
        return name.to_owned();
    }
    let rest = &name[qualifier.len()..];
    let trimmed = rest.trim_start();
    let after = match trimmed.strip_prefix(['.', ':', '/', '-']) {
        Some(after) => after,
        None if trimmed.len() < rest.len() => trimmed,
        None => return name.to_owned(),
    };
    match after.trim() {
        "" => name.to_owned(),
        stripped => stripped.to_owned(),
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Tab {
    Favorites,
    Instance(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Zone {
    List,
    /// Keyboard focus is in the effort column; `visible` when the keyboard put it there.
    Column {
        visible: bool,
    },
}

/// A model the list can offer.
#[derive(Clone, Debug)]
struct Item {
    instance: String,
    slug: String,
    name: String,
    short_name: Option<String>,
    sub_provider: Option<String>,
    driver: String,
    provider: String,
    favorite: bool,
    legacy: bool,
    new: bool,
}

#[derive(Clone, Debug)]
enum Row {
    Model(Item),
    /// The toggle for a provider's older models, after the list.
    More {
        instance: String,
        expanded: bool,
    },
}

/// Every pickable model, by provider in rail order.
fn items(config: &ServerConfig) -> Vec<Item> {
    let favorites = config.favorites();
    let mut out = Vec::new();
    for provider in config
        .picker_providers()
        .into_iter()
        .filter(|p| p.picker_ready)
    {
        for model in config.model_options(provider) {
            out.push(Item {
                instance: provider.instance_id.clone(),
                slug: model.slug.clone(),
                name: model.name.clone(),
                short_name: model.short_name.clone(),
                sub_provider: model.sub_provider.clone(),
                driver: provider.driver.clone(),
                provider: provider.display_name.clone(),
                favorite: favorites
                    .iter()
                    .any(|(p, m)| *p == provider.instance_id && *m == model.slug),
                legacy: model.is_legacy,
                new: model.is_new,
            });
        }
    }
    out
}

/// The list for a tab, or the ranked search results across every provider.
fn rows(items: &[Item], tab: &Tab, query: &str, expanded: &HashSet<String>) -> Vec<Row> {
    if !query.trim().is_empty() {
        return rank(items, query).into_iter().map(Row::Model).collect();
    }
    match tab {
        Tab::Favorites => items
            .iter()
            .filter(|i| i.favorite)
            .cloned()
            .map(Row::Model)
            .collect(),
        Tab::Instance(id) => {
            let mut models: Vec<&Item> = items.iter().filter(|i| i.instance == *id).collect();
            models.sort_by_key(|i| !i.favorite);
            let (legacy, current): (Vec<&Item>, Vec<&Item>) =
                models.into_iter().partition(|i| i.legacy && !i.favorite);
            let open = expanded.contains(id);
            let mut rows: Vec<Row> = current.into_iter().cloned().map(Row::Model).collect();
            if !legacy.is_empty() {
                if open {
                    rows.extend(legacy.into_iter().cloned().map(Row::Model));
                }
                rows.push(Row::More {
                    instance: id.clone(),
                    expanded: open,
                });
            }
            rows
        }
    }
}

/// `hasProviderSetup`: the server can install or sign in this provider, or it is Antigravity.
fn has_setup(provider: &crate::model::config::Provider) -> bool {
    provider.driver == "antigravity"
        || provider.raw.pointer("/setup/canAuthenticate").and_then(Value::as_bool) == Some(true)
        || provider.raw.pointer("/setup/canInstall").and_then(Value::as_bool) == Some(true)
}

/// `shouldOfferModelPickerSetup`: an enabled instance Providers can still set up, because it
/// is not ready, not installed, signed out, or offers no model.
fn offers_setup(provider: &crate::model::config::Provider, config: &ServerConfig) -> bool {
    provider.enabled
        && provider.status != "disabled"
        && has_setup(provider)
        && (!provider.picker_ready
            || !provider.installed
            || provider.raw.pointer("/auth/status").and_then(Value::as_str) == Some("unauthenticated")
            || config.model_options(provider).is_empty())
}

fn normalize(text: &str) -> String {
    text.trim().to_lowercase()
}

/// `scoreSubsequenceMatch` with `ignorePosition`.
fn subsequence(value: &str, query: &str) -> Option<i32> {
    let query: Vec<char> = query.chars().collect();
    if query.is_empty() {
        return Some(0);
    }
    let mut next = 0;
    let mut first = None;
    let mut previous: Option<usize> = None;
    let mut gaps = 0;
    for (index, c) in value.chars().enumerate() {
        if c != query[next] {
            continue;
        }
        let start = *first.get_or_insert(index);
        if let Some(previous) = previous {
            gaps += index - previous - 1;
        }
        previous = Some(index);
        next += 1;
        if next == query.len() {
            let span = index + 1 - start - query.len();
            return Some((gaps * 3 + span) as i32);
        }
    }
    None
}

/// `scoreModelPickerSearchToken` (`packages/client-runtime/src/modelSearch.ts`).
fn token_score(field: &str, token: &str, base: i32) -> Option<i32> {
    if field.is_empty() || token.is_empty() {
        return None;
    }
    if field == token {
        return Some(base);
    }
    if field.starts_with(token) {
        return Some(base + 2);
    }
    if [" ", "-", "_", "/"]
        .iter()
        .any(|marker| field.contains(&format!("{marker}{token}")))
    {
        return Some(base + 4);
    }
    if field.contains(token) {
        return Some(base + 6);
    }
    if token.chars().count() >= 3 {
        return subsequence(field, token).map(|score| base + 100 + score);
    }
    None
}

/// `scoreModelPickerSearch`: lower is better, `None` is no match.
fn search_score(item: &Item, query: &str) -> Option<i32> {
    let normalized = normalize(query);
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    if tokens.is_empty() {
        return Some(0);
    }
    let collapse = |text: &str| {
        normalize(text)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let joined = tokens.join(" ");
    if joined == collapse(&item.name) || item.short_name.as_deref().map(collapse) == Some(joined) {
        return Some(-1000);
    }
    let parts: Vec<&str> = [
        Some(item.name.as_str()),
        item.short_name.as_deref(),
        item.sub_provider.as_deref(),
        Some(item.driver.as_str()),
        Some(item.provider.as_str()),
    ]
    .into_iter()
    .flatten()
    .filter(|part| !part.is_empty())
    .collect();
    let fields: Vec<String> = [
        Some(normalize(&item.name)),
        item.short_name.as_deref().map(normalize),
        item.sub_provider.as_deref().map(normalize),
        Some(normalize(&item.driver)),
        Some(normalize(&item.provider)),
        Some(normalize(&parts.join(" "))),
        Some(normalize(&item.slug)),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut score = 0;
    for token in tokens {
        score += fields
            .iter()
            .enumerate()
            .filter_map(|(index, field)| token_score(field, token, index as i32 * 10))
            .min()?;
    }
    Some(if item.favorite { score - 24 } else { score })
}

/// `rankModelPickerSearch`.
fn rank(items: &[Item], query: &str) -> Vec<Item> {
    let mut ranked: Vec<(i32, usize, &Item)> = items
        .iter()
        .enumerate()
        .filter_map(|(order, item)| Some((search_score(item, query)?, order, item)))
        .collect();
    ranked.sort_by_key(|(score, order, item)| (*score, !item.favorite, *order));
    ranked
        .into_iter()
        .map(|(_, _, item)| item.clone())
        .collect()
}

#[derive(Clone, Debug)]
struct Choice {
    id: String,
    label: String,
    description: Option<String>,
    default: bool,
}

/// One `ProviderOptionDescriptor` with the value the selection gives it.
#[derive(Clone, Debug)]
enum Control {
    Select {
        id: String,
        label: String,
        reasoning_role: bool,
        /// The choices a picker offers; prompt-injected levels such as Ultrathink are left out.
        choices: Vec<Choice>,
        value: Option<String>,
        value_label: Option<String>,
    },
    Toggle {
        id: String,
        label: String,
        value: Option<bool>,
    },
}

impl Control {
    /// `getProviderOptionDescriptors` for one descriptor, including the composer's implicit
    /// `fastMode: false`.
    fn parse(descriptor: &Value, selected: Option<&Vec<Value>>) -> Option<Self> {
        let id = str_field(descriptor, "id")?.to_owned();
        let label = str_field(descriptor, "label").unwrap_or(&id).to_owned();
        let raw = selected
            .and_then(|options| options.iter().find(|o| str_field(o, "id") == Some(&id)))
            .and_then(|o| o.get("value"));
        match str_field(descriptor, "type")? {
            "boolean" => Some(Self::Toggle {
                value: raw.and_then(Value::as_bool).or_else(|| {
                    if id == "fastMode" {
                        Some(false)
                    } else {
                        descriptor.get("currentValue").and_then(Value::as_bool)
                    }
                }),
                id,
                label,
            }),
            "select" => {
                let all: Vec<Choice> = descriptor
                    .get("options")
                    .and_then(Value::as_array)
                    .map(|options| {
                        options
                            .iter()
                            .filter_map(|o| {
                                Some(Choice {
                                    id: str_field(o, "id")?.to_owned(),
                                    label: str_field(o, "label")?.to_owned(),
                                    description: str_field(o, "description").map(str::to_owned),
                                    default: o.get("isDefault").and_then(Value::as_bool)
                                        == Some(true),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let injected: Vec<&str> = descriptor
                    .get("promptInjectedValues")
                    .and_then(Value::as_array)
                    .map(|v| v.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let marked_default = all.iter().find(|c| c.default).map(|c| c.id.clone());
                let fallback = str_field(descriptor, "currentValue")
                    .map(str::to_owned)
                    .or_else(|| marked_default.clone());
                let listed = |raw: &str| all.iter().any(|c| c.id == raw);
                let value = match raw.and_then(Value::as_str).map(str::trim) {
                    None | Some("") => fallback,
                    Some(raw) if all.is_empty() => Some(raw.to_owned()),
                    Some(raw) if injected.contains(&raw) && listed(raw) => marked_default,
                    Some(raw) if listed(raw) => Some(raw.to_owned()),
                    Some(_) => fallback,
                };
                let value_label = value
                    .as_ref()
                    .and_then(|v| all.iter().find(|c| c.id == *v))
                    .map(|c| c.label.clone());
                Some(Self::Select {
                    reasoning_role: str_field(descriptor, "role") == Some("reasoning"),
                    choices: all
                        .into_iter()
                        .filter(|c| !injected.contains(&c.id.as_str()))
                        .collect(),
                    value,
                    value_label,
                    id,
                    label,
                })
            }
            _ => None,
        }
    }

    fn id(&self) -> &str {
        match self {
            Self::Select { id, .. } | Self::Toggle { id, .. } => id,
        }
    }

    fn label(&self) -> &str {
        match self {
            Self::Select { label, .. } | Self::Toggle { label, .. } => label,
        }
    }

    /// `isReasoningControl`.
    fn is_reasoning(&self) -> bool {
        matches!(
            self,
            Self::Select {
                reasoning_role: true,
                ..
            }
        ) || REASONING_IDS.contains(&self.id())
    }

    fn value(&self) -> Option<Value> {
        match self {
            Self::Select { value, .. } => value.clone().map(Value::String),
            Self::Toggle { value, .. } => value.map(Value::Bool),
        }
    }

    fn on(&self) -> bool {
        matches!(
            self,
            Self::Toggle {
                value: Some(true),
                ..
            }
        )
    }

    /// The current value as a row names it (`getProviderOptionCurrentLabel`).
    fn current_label(&self) -> Option<String> {
        match self {
            Self::Select { value_label, .. } => value_label.clone(),
            Self::Toggle { value, .. } => value.map(|on| if on { "On" } else { "Off" }.to_owned()),
        }
    }
}

/// A row the keyboard reaches in the effort column.
#[derive(Clone, Debug, PartialEq)]
enum Level {
    Choice { id: String, value: String },
    Flag { id: String, value: bool },
}

/// The selected model's options (`useTraitsSelection` for the docked picker).
struct Traits {
    controls: Vec<Control>,
}

impl Traits {
    fn new(config: &ServerConfig, selection: Option<&Value>) -> Option<Self> {
        let selection = selection?;
        let model = config
            .provider(str_field(selection, "instanceId")?)?
            .model(str_field(selection, "model")?)?;
        let selected = selection.get("options").and_then(Value::as_array);
        Some(Self {
            controls: model
                .options
                .iter()
                .filter_map(|d| Control::parse(d, selected))
                .collect(),
        })
    }

    fn select(&self, id: &str) -> Option<&Control> {
        self.controls
            .iter()
            .find(|c| matches!(c, Control::Select { .. }) && c.id() == id)
    }

    fn toggle(&self, id: &str) -> Option<&Control> {
        self.controls
            .iter()
            .find(|c| matches!(c, Control::Toggle { .. }) && c.id() == id)
    }

    /// `splitSpeed` and `columnControls`: speed and Ultracode sit in the footer, the reasoning
    /// control heads the column and other options follow it.
    fn column(&self) -> (Option<&Control>, Vec<&Control>) {
        let footer = ["serviceTier", "fastMode", "ultracode"];
        let in_footer = |c: &&Control| match c {
            Control::Select { id, .. } => id == footer[0],
            Control::Toggle { id, .. } => footer[1..].contains(&id.as_str()),
        };
        let mut controls: Vec<&Control> = self
            .controls
            .iter()
            .filter(|c| matches!(c, Control::Select { .. }))
            .chain(
                self.controls
                    .iter()
                    .filter(|c| matches!(c, Control::Toggle { .. })),
            )
            .filter(|c| !in_footer(c))
            .collect();
        let effort = controls
            .iter()
            .position(|c| c.is_reasoning())
            .map(|index| controls.remove(index));
        (effort, controls)
    }

    /// `buildProviderOptionSelectionsFromDescriptors` after one descriptor takes `value`.
    fn options_with(&self, id: &str, value: Value) -> Value {
        Value::Array(
            self.controls
                .iter()
                .filter_map(|c| {
                    let value = if c.id() == id {
                        value.clone()
                    } else {
                        c.value()?
                    };
                    Some(json!({"id": c.id(), "value": value}))
                })
                .collect(),
        )
    }

    fn levels(&self) -> Vec<Level> {
        let (effort, others) = self.column();
        let mut levels = Vec::new();
        match effort {
            Some(Control::Select { id, choices, .. }) => {
                levels.extend(choices.iter().map(|c| Level::Choice {
                    id: id.clone(),
                    value: c.id.clone(),
                }));
            }
            Some(Control::Toggle { id, .. }) => {
                levels.extend([true, false].map(|value| Level::Flag {
                    id: id.clone(),
                    value,
                }));
            }
            None => {}
        }
        for other in others {
            if let Control::Toggle { id, .. } = other {
                levels.push(Level::Flag {
                    id: id.clone(),
                    value: !other.on(),
                });
            }
        }
        levels
    }

    /// The column's tab stop: the selected level, else the first.
    fn selected_level(&self) -> usize {
        match self.column().0 {
            Some(Control::Select { choices, value, .. }) => choices
                .iter()
                .position(|c| Some(&c.id) == value.as_ref())
                .unwrap_or(0),
            Some(Control::Toggle { value, .. }) => usize::from(*value != Some(true)),
            None => 0,
        }
    }

    /// What the trigger shows after the model name (`describeComposerEffort`): the effort's
    /// word, or bars when Effort display asks for them.
    fn suffix(&self, bars: bool) -> Suffix {
        let reasoning = self.column().0;
        let glyph = match reasoning {
            Some(Control::Select { choices, value, .. }) => {
                effort_glyph(choices, value.as_deref())
            }
            _ => None,
        };
        let word = match (&glyph, reasoning) {
            // Workflow levels such as Max always show their name; the setting names every level.
            (Some(glyph), _) => glyph
                .special
                .clone()
                .or_else(|| (!bars).then(|| glyph.label.clone())),
            (None, None) => None,
            (None, Some(Control::Toggle { label, value, .. })) => Some(if *value == Some(true) {
                t_with("{option} On", &[("option", label)])
            } else {
                t_with("{option} Off", &[("option", label)])
            }),
            (None, Some(effort @ Control::Select { id, label, .. })) => effort
                .current_label()
                .or_else(|| (id == "thinking").then(|| label.clone())),
        };
        let glyph = glyph
            .filter(|_| word.is_none())
            .map(|glyph| (glyph.count, glyph.filled));
        let fast = self.toggle("fastMode").is_some_and(Control::on)
            || self
                .select("serviceTier")
                .and_then(Control::current_label)
                .is_some_and(|label| label == "Fast" || label == "Ultrafast");
        Suffix {
            word,
            glyph,
            fast,
            ultracode: self.toggle("ultracode").is_some_and(Control::on),
            context_window: self
                .select("contextWindow")
                .and_then(Control::current_label),
        }
    }
}

struct Suffix {
    word: Option<String>,
    /// `EffortGlyph`: the bar count and how many are filled.
    glyph: Option<(usize, usize)>,
    fast: bool,
    ultracode: bool,
    context_window: Option<String>,
}

/// `resolveEffortGlyph`'s result.
#[derive(Debug, PartialEq)]
struct EffortGlyph {
    count: usize,
    filled: usize,
    /// A level that keeps its name (Max, Default, Ultra, Ultracode).
    special: Option<String>,
    label: String,
}

/// `resolveEffortGlyph`: one bar per ordinary level, filled up to the current one, with an off
/// level as none filled. `choices` already leaves out prompt-injected levels.
fn effort_glyph(choices: &[Choice], current: Option<&str>) -> Option<EffortGlyph> {
    const NAMED: [&str; 4] = ["ultracode", "max", "default", "ultra"];
    const OFF: [&str; 2] = ["off", "none"];
    const MAX_BARS: usize = 7;
    let listed: Vec<&Choice> = choices
        .iter()
        .filter(|c| !NAMED.contains(&c.id.as_str()))
        .collect();
    let current = current?;
    if listed.len() < 2 || listed.len() > MAX_BARS {
        return None;
    }
    // ACP agents may list levels high to low; an off level last marks that order.
    let mut levels = listed;
    if OFF.contains(&levels[levels.len() - 1].id.as_str()) {
        levels.reverse();
    }
    let starts_at_off = OFF.contains(&levels[0].id.as_str());
    let count = levels.len() - usize::from(starts_at_off);
    if NAMED.contains(&current) {
        let label = choices
            .iter()
            .find(|c| c.id == current)
            .map_or_else(|| current.to_owned(), |c| c.label.clone());
        return Some(EffortGlyph {
            count,
            filled: count,
            special: Some(label.clone()),
            label,
        });
    }
    let index = levels.iter().position(|c| c.id == current)?;
    Some(EffortGlyph {
        count,
        filled: if starts_at_off { index } else { index + 1 },
        special: None,
        label: levels[index].label.clone(),
    })
}

/// `effortBarHeights`: bars rising by one whole-pixel step from about half height to `max`.
fn effort_bar_heights(count: usize, max: f32) -> Vec<f32> {
    let step = (max / 2. / (count.saturating_sub(1)).max(1) as f32).round().max(1.);
    (0..count)
        .map(|index| max - (count - 1 - index) as f32 * step)
        .collect()
}

/// `EffortGlyph` at the trigger's size: 2px bars 4px apart on whole pixels, sitting 2px above
/// the 14px box's bottom, which puts their base on the text baseline. They follow the text.
fn effort_bars(count: usize, filled: usize, color: Hsla, hover: Hsla) -> Stateful<Div> {
    const HEIGHT: f32 = 14.;
    const STEP: f32 = 4.;
    let max = HEIGHT - 2.;
    let mut glyph = div()
        .id("effort-glyph")
        .relative()
        .flex_none()
        .w(px(STEP * count as f32 - 2.))
        .h(px(HEIGHT));
    for (index, height) in effort_bar_heights(count, max).into_iter().enumerate() {
        let alpha = if index < filled { 1. } else { 0.4 };
        glyph = glyph.child(
            div()
                .id(("effort-bar", index))
                .absolute()
                .left(px(index as f32 * STEP))
                .top(px(max - height))
                .w(px(2.))
                .h(px(height))
                .bg(color.opacity(alpha))
                .group_hover("model-trigger", move |s| s.bg(hover.opacity(alpha))),
        );
    }
    glyph
}

type SelectHandler = Rc<dyn Fn(Value, &mut Window, &mut App)>;
type PickHandler = Rc<dyn Fn(String, &mut Window, &mut App)>;
type PreviewHandler = Rc<dyn Fn(Option<String>, &mut App)>;

/// What the composer hands the picker each frame.
struct Props {
    selection: Option<Value>,
    runtime_mode: String,
    on_select: SelectHandler,
    on_runtime_mode: PickHandler,
}

impl Props {
    fn active(&self) -> Option<(&str, &str)> {
        let selection = self.selection.as_ref()?;
        Some((
            str_field(selection, "instanceId")?,
            str_field(selection, "model")?,
        ))
    }

    fn is_active(&self, instance: &str, slug: &str) -> bool {
        self.active() == Some((instance, slug))
    }
}

/// The picker state that outlives a frame; it resets each time the picker opens.
struct PickerState {
    search: Entity<InputState>,
    query: String,
    open: bool,
    tab: Option<Tab>,
    highlighted: usize,
    zone: Zone,
    level: Option<usize>,
    expanded: HashSet<String>,
    /// Options last used per model this session (`stickyOptionsByModelByProvider`).
    remembered: HashMap<(String, String), Value>,
    permissions_focus: FocusHandle,
    permissions_preview: Option<String>,
    scroll: ScrollHandle,
    _search: Subscription,
}

impl PickerState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search models...")));
        let subscription = cx.subscribe(&search, |this, search, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                let query = search.read(cx).value().to_string();
                if query != this.query {
                    this.query = query;
                    this.highlighted = 0;
                    this.zone = Zone::List;
                    this.scroll.scroll_to_item(0);
                    cx.notify();
                }
            }
        });
        Self {
            search,
            query: String::new(),
            open: false,
            tab: None,
            highlighted: 0,
            zone: Zone::List,
            level: None,
            expanded: HashSet::new(),
            remembered: HashMap::new(),
            permissions_focus: cx.focus_handle(),
            permissions_preview: None,
            scroll: ScrollHandle::new(),
            _search: subscription,
        }
    }

    /// Favorites when one can be picked, else the selected model's provider (`ModelPickerContent`'s
    /// initial tab); the selected model highlighted and its older-models section open.
    fn reset(
        &mut self,
        props: &Props,
        items: &[Item],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = props.active();
        let active_item = active.and_then(|(instance, slug)| {
            items
                .iter()
                .find(|i| i.instance == instance && i.slug == slug)
        });
        let config = &Stores::get(cx).config.read(cx).config;
        let needs_setup = active
            .and_then(|(instance, _)| config.provider(instance))
            .filter(|p| offers_setup(p, config))
            .map(|p| p.instance_id.clone());
        self.tab = Some(if let Some(instance) = needs_setup {
            Tab::Instance(instance)
        } else if items.iter().any(|i| i.favorite) {
            Tab::Favorites
        } else {
            active
                .map(|(instance, _)| instance.to_owned())
                .filter(|instance| items.iter().any(|i| i.instance == *instance))
                .or_else(|| items.first().map(|i| i.instance.clone()))
                .map(Tab::Instance)
                .unwrap_or(Tab::Favorites)
        });
        self.expanded.clear();
        if let Some(item) = active_item.filter(|i| i.legacy && !i.favorite) {
            self.expanded.insert(item.instance.clone());
        }
        self.query.clear();
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.highlight_active(props, items);
        self.zone = Zone::List;
        self.level = None;
        self.permissions_preview = None;
        self.open = true;
        cx.notify();
    }

    fn highlight_active(&mut self, props: &Props, items: &[Item]) {
        let tab = self.tab.clone().unwrap_or(Tab::Favorites);
        self.highlighted = rows(items, &tab, &self.query, &self.expanded)
            .iter()
            .position(|row| matches!(row, Row::Model(i) if props.is_active(&i.instance, &i.slug)))
            .unwrap_or(0);
        self.scroll.scroll_to_item(self.highlighted);
    }
}

/// One frame of the open picker, shared by its listeners.
#[derive(Clone)]
struct Frame {
    props: Rc<Props>,
    state: Entity<PickerState>,
    items: Rc<Vec<Item>>,
    rows: Rc<Vec<Row>>,
    tabs: Rc<Vec<Tab>>,
    tab: Tab,
    traits: Rc<Option<Traits>>,
}

impl Frame {
    fn jumps(&self) -> Vec<&Item> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                Row::Model(item) => Some(item),
                Row::More { .. } => None,
            })
            .take(JUMP_COUNT)
            .collect()
    }

    /// `handleModelSelect` then, docked, focus on the new model's levels. A re-pick keeps the
    /// model's options.
    fn pick(&self, item: &Item, keyboard: bool, window: &mut Window, cx: &mut App) {
        if !self.props.is_active(&item.instance, &item.slug) {
            let current = self.props.active().zip(
                self.props
                    .selection
                    .as_ref()
                    .and_then(|s| s.get("options"))
                    .cloned(),
            );
            if let Some(((instance, slug), options)) = current {
                let key = (instance.to_owned(), slug.to_owned());
                self.state.update(cx, |state, _| {
                    state.remembered.insert(key, options);
                });
            }
            let mut selection = json!({"instanceId": item.instance, "model": item.slug});
            if let Some(options) = self
                .state
                .read(cx)
                .remembered
                .get(&(item.instance.clone(), item.slug.clone()))
                .filter(|o| o.as_array().is_some_and(|o| !o.is_empty()))
            {
                selection["options"] = options.clone();
            }
            (self.props.on_select)(selection, window, cx);
        }
        self.state.update(cx, |state, cx| {
            state.zone = Zone::Column { visible: keyboard };
            state.level = None;
            cx.notify();
        });
    }

    fn set_option(&self, id: &str, value: Value, window: &mut Window, cx: &mut App) {
        let (Some(traits), Some(selection)) = (self.traits.as_ref(), &self.props.selection) else {
            return;
        };
        let options = traits.options_with(id, value);
        let mut selection = selection.clone();
        selection["options"] = options.clone();
        if let Some((instance, slug)) = self.props.active() {
            let key = (instance.to_owned(), slug.to_owned());
            self.state.update(cx, |state, _| {
                state.remembered.insert(key, options);
            });
        }
        (self.props.on_select)(selection, window, cx);
    }

    fn apply(&self, level: &Level, window: &mut Window, cx: &mut App) {
        match level {
            Level::Choice { id, value } => self.set_option(id, json!(value), window, cx),
            Level::Flag { id, value } => self.set_option(id, json!(value), window, cx),
        }
    }

    fn toggle_more(&self, instance: &str, cx: &mut App) {
        self.state.update(cx, |state, cx| {
            if !state.expanded.remove(instance) {
                state.expanded.insert(instance.to_owned());
            }
            cx.notify();
        });
    }

    fn select_tab(&self, tab: Tab, window: &mut Window, cx: &mut App) {
        let props = self.props.clone();
        let items = self.items.clone();
        self.state.update(cx, |state, cx| {
            state.tab = Some(tab);
            if !state.query.is_empty() {
                state.query.clear();
                state
                    .search
                    .update(cx, |search, cx| search.set_value("", window, cx));
            }
            state.zone = Zone::List;
            state.highlight_active(&props, &items);
            cx.notify();
        });
    }

    /// `adjacentModelPickerProvider`.
    fn step_tab(&self, direction: isize, window: &mut Window, cx: &mut App) {
        let count = self.tabs.len() as isize;
        let next = match self.tabs.iter().position(|t| *t == self.tab) {
            Some(index) => (index as isize + direction).rem_euclid(count),
            None if direction > 0 => 0,
            None => count - 1,
        };
        if let Some(tab) = self.tabs.get(next as usize) {
            self.select_tab(tab.clone(), window, cx);
        }
    }

    fn step(&self, delta: isize, cx: &mut App) {
        let count = self.rows.len() as isize;
        let levels = self.traits.as_ref().as_ref().map(Traits::levels);
        let selected_level = self
            .traits
            .as_ref()
            .as_ref()
            .map_or(0, Traits::selected_level);
        self.state.update(cx, |state, cx| {
            match state.zone {
                Zone::List if count > 0 => {
                    state.highlighted =
                        (state.highlighted as isize + delta).rem_euclid(count) as usize;
                    state.scroll.scroll_to_item(state.highlighted);
                }
                Zone::Column { .. } => {
                    let last = levels.map_or(0, |l| l.len().saturating_sub(1)) as isize;
                    let current = state.level.unwrap_or(selected_level) as isize;
                    state.level = Some((current + delta).clamp(0, last) as usize);
                    state.zone = Zone::Column { visible: true };
                }
                Zone::List => {}
            }
            cx.notify();
        });
    }

    fn confirm(&self, window: &mut Window, cx: &mut App) {
        let state = self.state.read(cx);
        let (zone, highlighted, level) = (state.zone, state.highlighted, state.level);
        match zone {
            Zone::List => match self.rows.get(highlighted).cloned() {
                Some(Row::Model(item)) => self.pick(&item, true, window, cx),
                Some(Row::More { instance, .. }) => self.toggle_more(&instance, cx),
                None => {}
            },
            Zone::Column { .. } => {
                let Some(traits) = self.traits.as_ref() else {
                    return;
                };
                let index = level.unwrap_or_else(|| traits.selected_level());
                if let Some(level) = traits.levels().get(index) {
                    self.apply(level, window, cx);
                }
            }
        }
    }

    /// Right at the end of the search text picks the highlighted model, or moves to the levels.
    fn right(&self, window: &mut Window, cx: &mut App) {
        let state = self.state.read(cx);
        let search = state.search.read(cx);
        let at_end = search.cursor() >= search.value().len();
        let (zone, highlighted) = (state.zone, state.highlighted);
        if zone != Zone::List || !at_end {
            cx.propagate();
            return;
        }
        match self.rows.get(highlighted).cloned() {
            Some(Row::Model(item)) if !self.props.is_active(&item.instance, &item.slug) => {
                self.pick(&item, true, window, cx)
            }
            _ => self.state.update(cx, |state, cx| {
                state.zone = Zone::Column { visible: true };
                state.level = None;
                cx.notify();
            }),
        }
    }

    fn left(&self, cx: &mut App) {
        if self.state.read(cx).zone == Zone::List {
            cx.propagate();
            return;
        }
        self.state.update(cx, |state, cx| {
            state.zone = Zone::List;
            cx.notify();
        });
    }

    /// Adds or removes a favorite, showing it before the settings stream confirms it.
    fn toggle_favorite(&self, item: &Item, cx: &mut App) {
        let stores = Stores::get(cx);
        let favorite = !item.favorite;
        stores.config.update(cx, |store, cx| {
            store
                .config
                .set_favorite(&item.instance, &item.slug, favorite);
            cx.notify();
        });
        stores.client.call(
            "server.updateSettings",
            json!({"patch": {"setModelFavorites": [
                {"provider": item.instance, "model": item.slug, "favorite": favorite}
            ]}}),
        );
    }
}

/// A popover trigger that keeps its hover fill while its popup is open
/// (`data-popup-open:bg-foreground/[0.09] data-popup-open:text-foreground`).
#[derive(IntoElement)]
struct Pressed {
    element: Stateful<Div>,
    open: bool,
}

impl Selectable for Pressed {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Pressed {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let foreground = cx.theme().foreground;
        self.element.when(self.open, |e| {
            e.bg(foreground.opacity(0.09)).text_color(foreground)
        })
    }
}

/// The composer's model and effort trigger with the docked picker.
#[derive(IntoElement)]
pub struct ModelPicker {
    props: Props,
    open_now: bool,
}

impl ModelPicker {
    pub fn new(
        selection: Option<Value>,
        runtime_mode: String,
        on_select: impl Fn(Value, &mut Window, &mut App) + 'static,
        on_runtime_mode: impl Fn(String, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            props: Props {
                selection,
                runtime_mode,
                on_select: Rc::new(on_select),
                on_runtime_mode: Rc::new(on_runtime_mode),
            },
            open_now: false,
        }
    }

    /// Opens the picker on this render, as the composer's `/model` does.
    pub fn open_now(mut self, open: bool) -> Self {
        self.open_now = open;
        self
    }
}

/// Closes the open picker (`modelPicker.toggle` from inside it).
type Dismiss = Rc<dyn Fn(&mut Window, &mut App)>;

/// What opening the picker does, from its trigger or from `/model`.
fn opened(props: &Props, state: &Entity<PickerState>, window: &mut Window, cx: &mut App) {
    let stores = Stores::get(cx);
    let config = &stores.view_config(cx).read(cx).config;
    // Asks the server for newly released models; an older server would probe every provider
    // instead.
    if config.capability("modelCatalogRefresh") {
        stores
            .client
            .call("server.refreshProviders", json!({"modelCatalogOnly": true}));
    }
    let items = items(config);
    state.update(cx, |state, cx| state.reset(props, &items, window, cx));
    // The popup's own focus lands before the input is in the tree.
    let search = state.read(cx).search.clone();
    super::widgets::sync_placeholder(&search, t("Search models..."), window, cx);

    window.on_next_frame(move |window, cx| {
        search.update(cx, |search, cx| search.focus(window, cx))
    });
}

impl RenderOnce for ModelPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state("model-picker-state", cx, PickerState::new);
        let props = Rc::new(self.props);
        let open_now = self.open_now && !state.read(cx).open;
        if open_now {
            opened(&props, &state, window, cx);
        }
        let stores = Stores::get(cx);
        let config = &stores.view_config(cx).read(cx).config;
        let open = state.read(cx).open;
        let search_focus = state.read(cx).search.read(cx).focus_handle(cx);
        let trigger = render_trigger(&props, config, open, cx);
        Popover::new("model-picker")
            .appearance(false)
            .anchor(Anchor::BottomRight)
            .track_focus(&search_focus)
            .when(open_now, |popover| popover.open(true))
            .on_open_change({
                let state = state.clone();
                let props = props.clone();
                move |open, window, cx| {
                    if !*open {
                        state.update(cx, |state, cx| {
                            state.open = false;
                            cx.notify();
                        });
                        return;
                    }
                    opened(&props, &state, window, cx);
                }
            })
            .trigger(popup::trigger(trigger))
            .content(move |_, window, cx| {
                let popover = cx.entity();
                let dismiss: Dismiss =
                    Rc::new(move |window, cx| popover.update(cx, |p, cx| p.dismiss(window, cx)));
                render_popup(&props, &state, dismiss, window, cx)
            })
    }
}

fn render_trigger(props: &Props, config: &ServerConfig, open: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let foreground = theme.foreground;
    let muted = theme.muted_foreground;
    let accent = theme.accent;
    let driver = props
        .active()
        .and_then(|(instance, _)| config.provider(instance))
        .map(|p| p.driver.clone())
        .unwrap_or_default();
    let label = props
        .selection
        .as_ref()
        .map(|s| config.model_label(s))
        .unwrap_or_else(|| t("Choose model"));
    let bars = crate::ui::settings::client_value(
        &Stores::get(cx).prefs.read(cx).prefs,
        "effortDisplay",
    ) == json!("bars");
    let suffix = Traits::new(config, props.selection.as_ref())
        .map(|t| t.suffix(bars))
        .filter(|s| {
            s.word.is_some()
                || s.glyph.is_some()
                || s.fast
                || s.ultracode
                || s.context_window.is_some()
        });
    let suffix_color = if open { foreground } else { muted };
    // `triggerTooltipContent`: the model, then the `modelPicker.toggle` chord.
    let tooltip = [Some(label.clone()), super::keys::label("modelPicker.toggle", cx)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    control_base("model-picker", cx)
        .group("model-trigger")
        .when(!open, |b| b.tooltip(tip(tooltip)))
        .min_w(px(52.))
        .border_1()
        .border_color(transparent_black())
        .when(open, |b| b.text_color(foreground))
        .hover(move |s| s.bg(accent).text_color(foreground))
        .when(!driver.is_empty(), |b| {
            b.child(provider_logo(&driver, 16., cx))
        })
        .child(div().min_w_0().max_w(px(224.)).truncate().child(label))
        .when_some(suffix, |b, suffix| {
            b.child(
                // Stateful so the group's hover reaches the text's layout.
                h_flex()
                    .id("model-trigger-suffix")
                    .flex_none()
                    .gap_1p5()
                    .ml(px(-2.))
                    .text_color(suffix_color)
                    .group_hover("model-trigger", move |s| s.text_color(foreground))
                    .when_some(suffix.word, |h, word| {
                        h.child(div().max_w(px(96.)).truncate().child(word))
                    })
                    .when_some(suffix.glyph, |h, (count, filled)| {
                        h.child(effort_bars(count, filled, suffix_color, foreground))
                    })
                    .when(suffix.fast, |h| {
                        h.child(filled("app-icons/ZapFilled.svg").size(px(12.)))
                    })
                    .when(suffix.ultracode, |h| {
                        h.child(lucide(Lucide::Workflow).size(px(12.)))
                    })
                    .when_some(suffix.context_window, |h, window| {
                        h.child(div().max_w(px(96.)).truncate().tw_xs().child(window))
                    }),
            )
        })
}

fn render_popup(
    props: &Rc<Props>,
    state: &Entity<PickerState>,
    dismiss: Dismiss,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let stores = Stores::get(cx);
    let config = &stores.view_config(cx).read(cx).config;
    let items = Rc::new(items(config));
    let s = state.read(cx);
    let tab = s.tab.clone().unwrap_or(Tab::Favorites);
    let mut tabs = vec![Tab::Favorites];
    tabs.extend(
        config
            .picker_providers()
            .into_iter()
            .filter(|p| p.picker_ready || offers_setup(p, config))
            .map(|p| Tab::Instance(p.instance_id.clone())),
    );
    let frame = Frame {
        props: props.clone(),
        state: state.clone(),
        rows: Rc::new(rows(&items, &tab, &s.query, &s.expanded)),
        items,
        tabs: Rc::new(tabs),
        tab,
        traits: Rc::new(Traits::new(config, props.selection.as_ref())),
    };
    let searching = !s.query.trim().is_empty();
    let dismiss_list = dismiss.clone();
    popup::surface(cx)
        .w(px(LIST_WIDTH + COLUMN_WIDTH + 2.))
        // `modelPickerOpen` for the keybindings' `when` clauses.
        .key_context("ModelPicker modelPickerOpen")
        // `modelPicker.toggle` from inside the open picker closes it.
        .on_action(move |_: &super::keys::ToggleModelPicker, window, cx| dismiss(window, cx))
        // Rows keep focus in the search field, as the web's list items do.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_action({
            let frame = frame.clone();
            move |_: &Up, _, cx| frame.step(-1, cx)
        })
        .on_action({
            let frame = frame.clone();
            move |_: &Down, _, cx| frame.step(1, cx)
        })
        .on_action({
            let frame = frame.clone();
            move |_: &Left, _, cx| frame.left(cx)
        })
        .on_action({
            let frame = frame.clone();
            move |_: &Right, window, cx| frame.right(window, cx)
        })
        .on_action({
            let frame = frame.clone();
            move |_: &Confirm, window, cx| frame.confirm(window, cx)
        })
        .on_action({
            let frame = frame.clone();
            move |_: &PreviousProvider, window, cx| frame.step_tab(-1, window, cx)
        })
        .on_action({
            let frame = frame.clone();
            move |_: &NextProvider, window, cx| frame.step_tab(1, window, cx)
        })
        .on_action({
            let frame = frame.clone();
            move |jump: &Jump, window, cx| {
                if let Some(item) = frame.jumps().get(jump.index).map(|i| (*i).clone()) {
                    frame.pick(&item, true, window, cx);
                }
            }
        })
        .child(
            h_flex()
                .h(px(BODY_HEIGHT))
                .items_start()
                .child(
                    h_flex()
                        .w(px(LIST_WIDTH))
                        .h_full()
                        .flex_none()
                        .when(!searching, |h| h.child(render_rail(&frame, config, cx)))
                        .child(render_list(&frame, searching, dismiss_list, window, cx)),
                )
                .child(render_column(&frame, config, cx)),
        )
        .child(render_footer(&frame, config, cx))
        .into_any_element()
}

fn rail_button(id: impl Into<ElementId>, enabled: bool, selected: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let hover = theme.foreground.opacity(0.1);
    let primary = theme.primary;
    div()
        .id(id)
        .relative()
        .w_full()
        .h(px(RAIL_WIDTH - 8.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .map(|b| {
            if enabled {
                b.cursor_pointer().hover(move |s| s.bg(hover))
            } else {
                b.opacity(0.5)
            }
        })
        .when(selected, |b| {
            b.child(
                div()
                    .absolute()
                    .right_0()
                    .top(px(8.))
                    .w(px(3.))
                    .h(px(20.))
                    .rounded_full()
                    .bg(primary),
            )
        })
}

fn render_rail(frame: &Frame, config: &ServerConfig, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let mut column = v_flex().p_1().gap_1().child(
        rail_button("rail-favorites", true, frame.tab == Tab::Favorites, cx)
            .tooltip(tip(t("Favorites")))
            .child(
                filled("app-icons/StarFilled.svg")
                    .size(px(20.))
                    .text_color(theme.foreground),
            )
            .on_click({
                let frame = frame.clone();
                move |_, window, cx| frame.select_tab(Tab::Favorites, window, cx)
            }),
    );
    column = column.child(
        div()
            .flex_none()
            .w_full()
            .h(px(1.))
            .bg(theme.border.opacity(0.7)),
    );
    for provider in config.picker_providers() {
        let tab = Tab::Instance(provider.instance_id.clone());
        let ready = provider.picker_ready || offers_setup(provider, config);
        column = column.child(
            rail_button(
                SharedString::from(format!("rail-{}", provider.instance_id)),
                ready,
                frame.tab == tab,
                cx,
            )
            .tooltip(tip(if provider.picker_ready {
                provider.display_name.clone()
            } else {
                provider.unavailable_label()
            }))
            .child(provider_logo(&provider.driver, 20., cx))
            .when(ready, |b| {
                let frame = frame.clone();
                b.on_click(move |_, window, cx| frame.select_tab(tab.clone(), window, cx))
            }),
        );
    }
    div()
        .id("model-picker-rail")
        .w(px(RAIL_WIDTH))
        .h_full()
        .flex_none()
        .overflow_y_scroll()
        .rounded_tl(px(INNER_RADIUS))
        .bg(theme.muted.opacity(0.3))
        .child(column)
        .into_any_element()
}

fn render_list(frame: &Frame, searching: bool, dismiss: Dismiss, window: &Window, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let state = frame.state.read(cx);
    let search = state.search.clone();
    let focused = search.read(cx).focus_handle(cx).is_focused(window);
    let jumps: Vec<(String, String)> = frame
        .jumps()
        .into_iter()
        .map(|i| (i.instance.clone(), i.slug.clone()))
        .collect();
    let search_row = div().flex_none().px_3().pt(px(10.)).child(
        div()
            .relative()
            .top(px(-1.))
            .pb(px(6.))
            .border_b_1()
            .border_color(if focused {
                theme.ring
            } else {
                theme.border.opacity(0.7)
            })
            .child(
                lucide(Lucide::Search)
                    .size(px(16.))
                    .absolute()
                    .top(px(6.))
                    .left_0()
                    .text_color(theme.muted_foreground.opacity(0.55)),
            )
            .child(
                Input::new(&search)
                    .appearance(false)
                    .h(px(26.))
                    .p_0()
                    .pl(px(20.))
                    .tw(14., 26.),
            ),
    );
    let mut list = div()
        .id("model-picker-list")
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .overflow_y_scroll()
        .track_scroll(&state.scroll)
        .pt(px(10.))
        .pb(px(10.))
        .px(px(12.));
    for (index, row) in frame.rows.iter().enumerate() {
        let highlighted = index == state.highlighted;
        let element = match row {
            Row::Model(item) => {
                let jump = jumps
                    .iter()
                    .position(|(instance, slug)| *instance == item.instance && *slug == item.slug);
                render_model_row(frame, index, item, highlighted, jump, searching, cx)
            }
            Row::More { instance, expanded } => {
                render_more_row(frame, index, instance, *expanded, highlighted, cx)
            }
        };
        list = list.child(element);
    }
    let config = &Stores::get(cx).config.read(cx).config;
    // `providerSetupEntries`: the selected provider when it needs setup, or on Favorites with
    // nothing to list, every provider that does.
    let setup: Vec<(String, String, String)> = if searching {
        Vec::new()
    } else {
        config
            .picker_providers()
            .into_iter()
            .filter(|p| offers_setup(p, config))
            .filter(|p| match &frame.tab {
                Tab::Instance(id) => *id == p.instance_id,
                Tab::Favorites => frame.rows.is_empty(),
            })
            .map(|p| {
                (
                    p.instance_id.clone(),
                    p.display_name.clone(),
                    super::banner_lane::provider_message(p),
                )
            })
            .collect()
    };
    let empty = (frame.rows.is_empty() && setup.is_empty()).then(|| {
        div()
            .p_2()
            .text_center()
            .tw_sm()
            .text_color(theme.muted_foreground)
            .child(if frame.tab == Tab::Favorites && !searching {
                t("No favorites yet")
            } else {
                t("No models found")
            })
    });
    let several = setup.len() > 1;
    let notices = (!setup.is_empty()).then(|| {
        let foreground = theme.foreground;
        div()
            .id("model-picker-setup")
            .flex_none()
            .max_h(px(176.))
            .overflow_y_scroll()
            .border_t_1()
            .border_color(theme.border.opacity(0.7))
            .p_2()
            .children(setup.into_iter().map(|(instance, name, message)| {
                let dismiss = dismiss.clone();
                let open = instance.clone();
                div()
                    .px_1()
                    .py(px(6.))
                    .tw_xs()
                    .line_height(px(16.5))
                    .child(
                        div()
                            .line_clamp(3)
                            .text_color(theme.muted_foreground)
                            .child(message),
                    )
                    .child(
                        h_flex().mt_1().child(
                            div()
                                .id(SharedString::from(format!("model-picker-setup-{instance}")))
                                .flex_none()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(foreground)
                                .cursor_pointer()
                                .hover(|d| d.underline())
                                .child(if several {
                                    t_with("Set up {provider}", &[("provider", &name)])
                                } else {
                                    t("Open provider setup")
                                })
                                .on_click(move |_, window, cx| {
                                    dismiss(window, cx);
                                    super::settings::providers::open_provider_setup(&open, cx);
                                }),
                        ),
                    )
            }))
    });
    v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(theme.muted.opacity(0.4))
        .map(|v| {
            if searching {
                v.rounded_tl(px(INNER_RADIUS))
            } else {
                v.border_l_1().border_color(theme.border.opacity(0.7))
            }
        })
        .child(search_row)
        .children(empty)
        .when(!frame.rows.is_empty(), |v| v.child(list))
        .when(frame.rows.is_empty() && notices.is_some(), |v| v.child(div().flex_1()))
        .children(notices)
        .into_any_element()
}

/// `ModelListRow`.
fn render_model_row(
    frame: &Frame,
    index: usize,
    item: &Item,
    highlighted: bool,
    jump: Option<usize>,
    searching: bool,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let foreground = theme.foreground;
    let accent = theme.accent;
    let selected = frame.props.is_active(&item.instance, &item.slug);
    // In Favorites every row is starred, so the star shows only on the highlighted row there.
    let star_on_hover = frame.tab == Tab::Favorites && !searching;
    let show_star = highlighted || (item.favorite && !star_on_hover);
    let star = if item.favorite {
        filled("app-icons/StarFilled.svg").text_color(rgb(0xfe9a00))
    } else {
        lucide(Lucide::Star)
    };
    h_flex()
        .id(("model-row", index))
        .w_full()
        .flex_none()
        .min_h(px(28.))
        .px_2()
        .py_1()
        .gap_2()
        .rounded(px(4.))
        .text_color(foreground)
        .cursor_pointer()
        .when(highlighted, |r| r.bg(foreground.opacity(0.09)))
        .on_hover({
            let state = frame.state.clone();
            move |hovered, _, cx| {
                if *hovered {
                    state.update(cx, |state, cx| {
                        if state.highlighted != index {
                            state.highlighted = index;
                            cx.notify();
                        }
                    });
                }
            }
        })
        .on_click({
            let frame = frame.clone();
            let item = item.clone();
            move |_, window, cx| frame.pick(&item, false, window, cx)
        })
        .child(provider_logo(&item.driver, 16., cx))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .tw(14., 19.25)
                        .child(display_name(&item.name, item.sub_provider.as_deref())),
                )
                .when(selected, |h| {
                    h.child(lucide(Lucide::Check).size(px(14.)).text_color(muted))
                })
                .when_some(item.sub_provider.clone(), |h, sub| {
                    h.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .tw_xs()
                            .text_color(muted.opacity(0.7))
                            .child(sub),
                    )
                })
                .when(item.new, |h| {
                    let update: Hsla = if theme.is_dark() {
                        rgb(0x51a2ff).into()
                    } else {
                        theme.primary
                    };
                    h.child(
                        div()
                            .flex_none()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(theme.primary.opacity(0.35))
                            .bg(theme.primary.opacity(0.15))
                            .px(px(2.))
                            .py(px(1.))
                            .tw(10., 10.)
                            .font_weight(FontWeight::BOLD)
                            .text_color(update)
                            .child(super::tracked::tracked(
                                t_ctx("New", "badge on a newly added model").to_uppercase(),
                                0.025,
                            )),
                    )
                }),
        )
        .child(
            h_flex()
                .flex_none()
                .gap_1p5()
                .child(
                    div()
                        .id(("favorite", index))
                        .size(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .text_color(muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(accent).text_color(foreground))
                        .tooltip(tip(if item.favorite {
                            t("Remove from favorites")
                        } else {
                            t("Add to favorites")
                        }))
                        .when(show_star, |b| b.child(star.size(px(12.))))
                        .on_click({
                            let frame = frame.clone();
                            let item = item.clone();
                            move |_, _, cx| {
                                cx.stop_propagation();
                                frame.toggle_favorite(&item, cx);
                            }
                        }),
                )
                .when_some(jump.and_then(|jump| jump_label(jump, cx)), |h, label| {
                    h.child(
                        div()
                            .h(px(20.))
                            .min_w(px(20.))
                            .px_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .bg(foreground.opacity(0.07))
                            .tw_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(muted)
                            .child(label),
                    )
                }),
        )
        .into_any_element()
}

fn render_more_row(
    frame: &Frame,
    index: usize,
    instance: &str,
    expanded: bool,
    highlighted: bool,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let foreground = theme.foreground;
    div()
        .id(("model-row", index))
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .min_h(px(28.))
        .px_2()
        .py_1()
        .rounded(px(4.))
        .tw(14., 19.25)
        .cursor_pointer()
        .map(|r| {
            if highlighted {
                r.bg(foreground.opacity(0.09)).text_color(foreground)
            } else {
                r.text_color(theme.muted_foreground)
            }
        })
        .on_hover({
            let state = frame.state.clone();
            move |hovered, _, cx| {
                if *hovered {
                    state.update(cx, |state, cx| {
                        if state.highlighted != index {
                            state.highlighted = index;
                            cx.notify();
                        }
                    });
                }
            }
        })
        .on_click({
            let frame = frame.clone();
            let instance = instance.to_owned();
            move |_, _, cx| frame.toggle_more(&instance, cx)
        })
        .child(if expanded {
            t_ctx("Show less", "collapses the list of older models")
        } else {
            t_ctx("Show more", "expands the list of older models")
        })
        .into_any_element()
}

/// The effort column (`ComposerEffortColumn`).
fn render_column(frame: &Frame, config: &ServerConfig, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let border = theme.border.opacity(0.7);
    let (effort, others) = match frame.traits.as_ref() {
        Some(traits) => traits.column(),
        None => (None, Vec::new()),
    };
    let heading = match (effort, others.is_empty()) {
        (Some(effort), _) => effort.label().to_owned(),
        (None, false) => t_ctx("Options", "heading for model options"),
        (None, true) => t_ctx("Effort", "heading for reasoning effort levels"),
    };
    let model_label = frame
        .props
        .selection
        .as_ref()
        .map(|s| config.model_label(s))
        .unwrap_or_default();
    let state = frame.state.read(cx);
    let keyboard_level = match state.zone {
        Zone::Column { visible: true } => Some(state.level.unwrap_or_else(|| {
            frame
                .traits
                .as_ref()
                .as_ref()
                .map_or(0, Traits::selected_level)
        })),
        _ => None,
    };
    let header = div().flex_none().px_3().pt(px(10.)).child(
        h_flex()
            .relative()
            .top(px(-1.))
            .h(px(33.))
            .gap_2()
            .pb(px(6.))
            .border_b_1()
            .border_color(border)
            .tw_sm()
            .child(div().flex_none().text_color(muted).child(heading))
            .child(
                div()
                    .ml_auto()
                    .min_w_0()
                    .truncate()
                    .tw_xs()
                    .text_color(muted)
                    .child(model_label),
            ),
    );
    let mut body = div()
        .id("model-picker-levels")
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .overflow_y_scroll()
        .px_2()
        .pt(px(10.))
        .pb(px(6.));
    let mut level = 0;
    match effort {
        Some(Control::Select {
            id, choices, value, ..
        }) => {
            for choice in choices {
                let pick = Level::Choice {
                    id: id.clone(),
                    value: choice.id.clone(),
                };
                body = body.child(
                    column_row(
                        frame,
                        level,
                        &choice.label,
                        Some(&choice.id) == value.as_ref(),
                        choice.default,
                        keyboard_level == Some(level),
                        pick,
                        cx,
                    )
                    .when_some(choice.description.clone(), |r, d| r.tooltip(tip(d))),
                );
                level += 1;
            }
        }
        Some(Control::Toggle { id, value, .. }) => {
            for on in [true, false] {
                let pick = Level::Flag {
                    id: id.clone(),
                    value: on,
                };
                body = body.child(column_row(
                    frame,
                    level,
                    &if on { t_ctx("On", "option state") } else { t_ctx("Off", "option state") },
                    (*value == Some(true)) == on,
                    false,
                    keyboard_level == Some(level),
                    pick,
                    cx,
                ));
                level += 1;
            }
        }
        None if others.is_empty() => {
            body = body.child(
                div()
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .px_2()
                    .tw_sm()
                    .text_color(muted)
                    .child(t_jsx("No effort levels")),
            );
        }
        None => {}
    }
    if !others.is_empty() {
        let mut group = v_flex().gap(px(2.)).when(effort.is_some(), |g| {
            g.mt_1().border_t_1().border_color(border).pt_1()
        });
        for other in others {
            match other {
                Control::Toggle { id, label, .. } => {
                    let on = other.on();
                    group = group.child(switch_row(
                        frame,
                        id,
                        label,
                        on,
                        keyboard_level == Some(level),
                        cx,
                    ));
                    level += 1;
                }
                Control::Select { .. } => group = group.child(option_menu_row(frame, other, cx)),
            }
        }
        body = body.child(group);
    }
    v_flex()
        .w(px(COLUMN_WIDTH))
        .h_full()
        .flex_none()
        .border_l_1()
        .border_color(border)
        .bg(theme.muted.opacity(0.4))
        .rounded_tr(px(INNER_RADIUS))
        .child(header)
        .child(body)
        .into_any_element()
}

/// `ColumnRow`: one reasoning level.
#[allow(clippy::too_many_arguments)]
fn column_row(
    frame: &Frame,
    index: usize,
    label: &str,
    selected: bool,
    default: bool,
    highlighted: bool,
    level: Level,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let hover = theme.foreground.opacity(0.09);
    h_flex()
        .id(("level", index))
        .h(px(32.))
        .w_full()
        .flex_none()
        .px_2()
        .gap_2()
        .rounded(px(4.))
        .tw_sm()
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .when(highlighted, |r| r.bg(hover))
        .child(div().flex_1().min_w_0().truncate().child(label.to_owned()))
        .map(|r| {
            if selected {
                r.child(lucide(Lucide::Check).size(px(14.)))
            } else if default {
                r.child(
                    div()
                        .tw_xs()
                        .text_color(theme.muted_foreground.opacity(0.7))
                        .child(t_ctx("Default", "marks the default option")),
                )
            } else {
                r
            }
        })
        .on_click({
            let frame = frame.clone();
            move |_, window, cx| frame.apply(&level, window, cx)
        })
}

/// An option's name over its current value (`OptionRowText`).
fn option_text(label: &str, value: String, cx: &App) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .truncate()
                .tw_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label.to_owned()),
        )
        .child(div().truncate().tw_sm().child(value))
}

/// `OptionSwitchRow`: a two-state option toggles in place.
fn switch_row(
    frame: &Frame,
    id: &str,
    label: &str,
    on: bool,
    highlighted: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let hover = theme.foreground.opacity(0.09);
    let thumb = if theme.is_dark() && !on {
        theme.muted_foreground
    } else {
        theme.background
    };
    h_flex()
        .id(SharedString::from(format!("option-{id}")))
        .w_full()
        .flex_none()
        .px_2()
        .py_1()
        .gap_2()
        .rounded(px(4.))
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .when(highlighted, |r| r.bg(hover))
        .child(option_text(
            label,
            if on { t_ctx("On", "option state") } else { t_ctx("Off", "option state") },
            cx,
        ))
        .child(
            div()
                .flex_none()
                .w(px(26.))
                .h(px(16.))
                .p(px(2.))
                .rounded_full()
                .bg(if on { theme.primary } else { theme.input })
                .child(
                    div()
                        .size(px(12.))
                        .rounded_full()
                        .bg(thumb)
                        .when(on, |t| t.ml(px(10.))),
                ),
        )
        .on_click({
            let frame = frame.clone();
            let id = id.to_owned();
            move |_, window, cx| frame.set_option(&id, json!(!on), window, cx)
        })
}

/// `OptionMenuRow`: a select besides reasoning names its choice and opens the rest beside the
/// column.
fn option_menu_row(frame: &Frame, control: &Control, cx: &App) -> AnyElement {
    let Control::Select {
        id,
        label,
        choices,
        value,
        ..
    } = control
    else {
        return div().into_any_element();
    };
    let theme = cx.theme();
    let hover = theme.foreground.opacity(0.09);
    let current = choices
        .iter()
        .find(|c| Some(&c.id) == value.as_ref())
        .map(|c| c.label.clone())
        .unwrap_or_default();
    let row = h_flex()
        .id(SharedString::from(format!("option-{id}")))
        .w_full()
        .px_2()
        .py_1()
        .gap_2()
        .rounded(px(4.))
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(option_text(label, current, cx))
        .child(
            lucide(Lucide::ChevronRight)
                .size(px(14.))
                .mr(px(-4.))
                .text_color(theme.muted_foreground),
        );
    let frame = frame.clone();
    let id = id.clone();
    let choices = choices.clone();
    let value = value.clone();
    Popover::new(SharedString::from(format!("option-menu-{id}")))
        .appearance(false)
        .anchor(Anchor::LeftCenter)
        .offset(px(6.))
        .trigger(Pressed {
            element: row,
            open: false,
        })
        .content(move |_, _, cx| {
            let popover = cx.entity();
            let theme = cx.theme();
            let mut menu = popup::menu(cx).max_w(px(288.));
            for choice in &choices {
                let selected = Some(&choice.id) == value.as_ref();
                menu = menu.child(
                    popup::item(SharedString::from(format!("choice-{}", choice.id)), cx)
                        .gap_3()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().child(choice.label.clone()))
                                .when_some(choice.description.clone(), |v, d| {
                                    v.child(
                                        div().tw_xs().text_color(theme.muted_foreground).child(d),
                                    )
                                }),
                        )
                        .when(choice.default, |r| {
                            r.child(
                                div()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground.opacity(0.7))
                                    .child(t_ctx("Default", "marks the default option")),

                            )
                        })
                        .child(
                            div()
                                .size(px(16.))
                                .flex_none()
                                .when(selected, |d| d.child(lucide(Lucide::Check).size(px(16.)))),
                        )
                        .on_click({
                            let frame = frame.clone();
                            let popover = popover.clone();
                            let id = id.clone();
                            let choice = choice.id.clone();
                            move |_, window, cx| {
                                if !selected {
                                    frame.set_option(&id, json!(choice), window, cx);
                                }
                                popover.update(cx, |p, cx| p.dismiss(window, cx));
                            }
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

const FOOTER_SEGMENT_HEIGHT: f32 = 24.;

/// `FOOTER_SEGMENT`: one segment of the speed or Ultracode control.
fn footer_segment(
    id: impl Into<ElementId>,
    first: bool,
    last: bool,
    checked: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let foreground = theme.foreground;
    h_flex()
        .id(id)
        .h(px(FOOTER_SEGMENT_HEIGHT))
        .px_2()
        .gap_1()
        .justify_center()
        .tw_xs()
        .cursor_pointer()
        .when(first, |s| s.rounded_l(px(6.)))
        .when(last, |s| s.rounded_r(px(6.)))
        .map(|s| {
            if checked {
                s.bg(theme.input.opacity(0.72)).text_color(foreground)
            } else {
                s.text_color(theme.muted_foreground)
                    .hover(move |s| s.text_color(foreground))
            }
        })
}

fn segment_group(cx: &App) -> Div {
    h_flex()
        .flex_none()
        .rounded(px(8.))
        .bg(cx.theme().input.opacity(0.4))
        .p(px(2.))
}

/// `ComposerPickerFooter`: speed one click away, permissions one menu deeper.
fn render_footer(frame: &Frame, config: &ServerConfig, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let traits = frame.traits.as_ref().as_ref();
    let mut footer = h_flex()
        .w_full()
        .flex_wrap()
        .gap_2()
        .border_t_1()
        .border_color(theme.border.opacity(0.7))
        .bg(theme.muted.opacity(0.4))
        .rounded_b(px(INNER_RADIUS))
        .px_3()
        .py_2();
    let speed = traits.and_then(|t| t.select("serviceTier"));
    let fast = traits.and_then(|t| t.toggle("fastMode"));
    if let Some(Control::Select {
        id, choices, value, ..
    }) = speed
    {
        let count = choices.len();
        let mut group = segment_group(cx);
        for (index, choice) in choices.iter().enumerate() {
            let checked = Some(&choice.id) == value.as_ref();
            let bolt = choice.label == "Fast" || choice.label == "Ultrafast";
            group = group.child(
                footer_segment(
                    SharedString::from(format!("speed-{}", choice.id)),
                    index == 0,
                    index + 1 == count,
                    checked,
                    cx,
                )
                .when(bolt, |s| {
                    s.child(filled("app-icons/ZapFilled.svg").size(px(12.)))
                })
                .child(choice.label.clone())
                .when_some(choice.description.clone(), |s, d| s.tooltip(tip(d)))
                .on_click({
                    let frame = frame.clone();
                    let id = id.clone();
                    let choice = choice.id.clone();
                    move |_, window, cx| frame.set_option(&id, json!(choice), window, cx)
                }),
            );
        }
        footer = footer.child(group);
    } else if let Some(fast) = fast {
        let on = fast.on();
        let id = fast.id().to_owned();
        let mut group = segment_group(cx);
        for (index, value) in [false, true].into_iter().enumerate() {
            group = group.child(
                footer_segment(("speed", index), index == 0, index == 1, on == value, cx)
                    .when(value, |s| {
                        s.child(filled("app-icons/ZapFilled.svg").size(px(12.)))
                    })
                    .child(if value {
                        t_ctx("Fast", "response speed")
                    } else {
                        t_ctx("Standard", "response speed")
                    })
                    .on_click({
                        let frame = frame.clone();
                        let id = id.clone();
                        move |_, window, cx| frame.set_option(&id, json!(value), window, cx)
                    }),
            );
        }
        footer = footer.child(group);
    }
    if let Some(ultracode) = traits.and_then(|t| t.toggle("ultracode")) {
        let on = ultracode.on();
        let id = ultracode.id().to_owned();
        footer = footer.child(
            segment_group(cx).child(
                footer_segment("ultracode", true, true, on, cx)
                    .child(lucide(Lucide::Workflow).size(px(12.)))
                    .child(ultracode.label().to_owned())
                    .on_click({
                        let frame = frame.clone();
                        move |_, window, cx| frame.set_option(&id, json!(!on), window, cx)
                    }),
            ),
        );
    }
    footer
        .child(render_footer_permissions(frame, config, cx))
        .into_any_element()
}

/// `PermissionsMenu`: the footer names the mode and nests the choice in a menu.
fn render_footer_permissions(frame: &Frame, config: &ServerConfig, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let foreground = theme.foreground;
    let hover = foreground.opacity(0.09);
    let supported = supported_modes(frame.props.selection.as_ref(), config);
    let (_, current) = compatible_modes(&frame.props.runtime_mode, supported.as_deref());
    let state = frame.state.read(cx);
    let trigger = h_flex()
        .id("model-picker-permissions")
        .h(px(28.))
        .gap_1p5()
        .rounded(px(6.))
        .px_2()
        .tw_xs()
        .text_color(theme.muted_foreground)
        .cursor_pointer()
        .hover(move |s| s.bg(hover).text_color(foreground))
        .child(lucide(mode_icon(current)).size(px(14.)))
        .child(crate::model::config::runtime_mode_title(current))
        .child(lucide(Lucide::ChevronUp).size(px(12.)));

    let picker = frame.state.clone();
    let props = frame.props.clone();
    let focus = state.permissions_focus.clone();
    div()
        .ml_auto()
        .child(
            Popover::new("model-picker-permissions-menu")
                .appearance(false)
                .anchor(Anchor::BottomRight)
                .track_focus(&focus)
                .on_open_change({
                    let picker = picker.clone();
                    move |_, _, cx| {
                        picker.update(cx, |state, cx| {
                            state.permissions_preview = None;
                            cx.notify();
                        })
                    }
                })
                .trigger(Pressed {
                    element: trigger,
                    open: false,
                })
                .content(move |_, _, cx| {
                    let popover = cx.entity();
                    let stores = Stores::get(cx);
                    let config = &stores.view_config(cx).read(cx).config;
                    let supported = supported_modes(props.selection.as_ref(), config);
                    let preview = picker.read(cx).permissions_preview.clone();
                    let set_preview = {
                        let picker = picker.clone();
                        move |mode: Option<String>, cx: &mut App| {
                            picker.update(cx, |state, cx| {
                                if state.permissions_preview != mode {
                                    state.permissions_preview = mode;
                                    cx.notify();
                                }
                            })
                        }
                    };
                    let on_pick = {
                        let props = props.clone();
                        move |mode: String, window: &mut Window, cx: &mut App| {
                            (props.on_runtime_mode)(mode, window, cx);
                            popover.update(cx, |p, cx| p.dismiss(window, cx));
                        }
                    };
                    popup::menu(cx).child(permissions_section(
                        &props.runtime_mode,
                        supported.as_deref(),
                        preview,
                        &focus,
                        Rc::new(set_preview),
                        Rc::new(on_pick),
                        cx,
                    ))
                }),
        )
        .into_any_element()
}

/// `ComposerPermissionsSection`: the modes as one horizontal toggle with the shown mode named
/// below. Hover or the arrow keys preview a mode before a pick.
fn permissions_section(
    runtime_mode: &str,
    supported: Option<&[String]>,
    preview: Option<String>,
    focus: &FocusHandle,
    set_preview: PreviewHandler,
    on_pick: PickHandler,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let foreground = theme.foreground;
    let muted = theme.muted_foreground;
    let (modes, current) = compatible_modes(runtime_mode, supported);
    let ids: Rc<Vec<&'static str>> = Rc::new(modes.iter().map(|(id, _, _)| *id).collect());
    let shown_id = preview
        .as_deref()
        .filter(|p| ids.contains(p))
        .unwrap_or(current);
    let shown = modes
        .iter()
        .find(|(id, _, _)| *id == shown_id)
        .copied()
        .unwrap_or(&RUNTIME_MODES[0]);
    let count = modes.len();
    let mut toggle = h_flex()
        .rounded(px(8.))
        .bg(theme.input.opacity(0.4))
        .p(px(2.));
    for (index, (id, _, _)) in modes.iter().enumerate() {
        let checked = *id == current;
        let highlighted = preview.as_deref() == Some(*id) && !checked;
        toggle =
            toggle.child(
                h_flex()
                    .id(*id)
                    .h(px(24.))
                    .flex_1()
                    .justify_center()
                    .cursor_pointer()
                    .when(index == 0, |s| s.rounded_l(px(6.)))
                    .when(index + 1 == count, |s| s.rounded_r(px(6.)))
                    .when(checked, |s| s.bg(theme.input.opacity(0.72)))
                    .when(highlighted, |s| s.bg(theme.accent))
                    .tooltip(tip(crate::model::config::runtime_mode_title(id)))
                    .child(lucide(mode_icon(id)).size(px(14.)).text_color(
                        if checked || highlighted {
                            foreground
                        } else {
                            muted
                        },
                    ))
                    .on_hover({
                        let set_preview = set_preview.clone();
                        let id = *id;
                        move |hovered, _, cx| {
                            set_preview(hovered.then(|| id.to_owned()), cx);
                        }
                    })
                    .on_click({
                        let on_pick = on_pick.clone();
                        let id = *id;
                        move |_, window, cx| on_pick(id.to_owned(), window, cx)
                    }),
            );
    }
    let step = {
        let ids = ids.clone();
        let preview = preview.clone();
        let set_preview = set_preview.clone();
        move |delta: isize, cx: &mut App| {
            let from = preview.as_deref().unwrap_or(current);
            let index = ids.iter().position(|id| *id == from).unwrap_or(0) as isize;
            let next = (index + delta).clamp(0, ids.len() as isize - 1) as usize;
            set_preview(ids.get(next).map(|id| (*id).to_owned()), cx);
        }
    };
    v_flex()
        .id("permissions")
        .track_focus(focus)
        .key_context(PERMISSIONS_CONTEXT)
        .w(px(288.))
        .gap(px(6.))
        .px_2()
        .py(px(6.))
        .on_action({
            let step = step.clone();
            move |_: &Left, _, cx| step(-1, cx)
        })
        .on_action(move |_: &Right, _, cx| step(1, cx))
        .on_action({
            let pick = preview.clone().unwrap_or_else(|| current.to_owned());
            move |_: &Confirm, window, cx| on_pick(pick.clone(), window, cx)
        })
        .child(
            div()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(t_jsx("Permissions")),
        )
        .child(toggle)
        .child(
            v_flex()
                .gap(px(2.))
                .child(
                    div()
                        .tw_sm()
                        .text_color(if shown_id == current {
                            foreground
                        } else {
                            muted
                        })
                        .child(crate::model::config::runtime_mode_title(shown.0)),
                )
                .child(
                    div()
                        .min_h(px(32.))
                        .tw_xs()
                        .text_color(muted)
                        .child(crate::model::config::runtime_mode_description(shown.0)),
                ),
        )
}

struct PermissionsState {
    focus: FocusHandle,
    preview: Option<String>,
}

/// The context strip's permissions chip (`ComposerContextPermissions`).
#[derive(IntoElement)]
pub struct PermissionsMenu {
    selection: Option<Value>,
    runtime_mode: String,
    trigger: Stateful<Div>,
    on_change: PickHandler,
    open_now: bool,
}

impl PermissionsMenu {
    /// `trigger` is the chip; it is given the mode's icon and label.
    pub fn new(
        selection: Option<Value>,
        runtime_mode: String,
        trigger: Stateful<Div>,
        on_change: impl Fn(String, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            selection,
            runtime_mode,
            trigger,
            on_change: Rc::new(on_change),
            open_now: false,
        }
    }

    /// Opens the menu on this render (`composer.mode`).
    pub fn open_now(mut self, open: bool) -> Self {
        self.open_now = open;
        self
    }
}

impl RenderOnce for PermissionsMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state =
            window.use_keyed_state("permissions-menu-state", cx, |_, cx| PermissionsState {
                focus: cx.focus_handle(),
                preview: None,
            });
        let stores = Stores::get(cx);
        let supported = supported_modes(self.selection.as_ref(), &stores.view_config(cx).read(cx).config);
        let (_, current) = compatible_modes(&self.runtime_mode, supported.as_deref());
        let focus = state.read(cx).focus.clone();
        let runtime_mode = self.runtime_mode;
        let on_change = self.on_change;
        // `ComposerContextPermissions`: "Permissions · ⇧⌘A".
        let tooltip = match super::keys::label("composer.mode", cx) {
            Some(shortcut) => format!("{} · {shortcut}", t_jsx("Permissions")),
            None => t_jsx("Permissions"),
        };
        Popover::new("permissions-menu")
            .appearance(false)
            .anchor(Anchor::BottomRight)
            .track_focus(&focus)
            .when(self.open_now, |popover| popover.open(true))
            .on_open_change({
                let state = state.clone();
                move |_, _, cx| {
                    state.update(cx, |state, cx| {
                        state.preview = None;
                        cx.notify();
                    })
                }
            })
            .trigger(popup::trigger(
                self.trigger
                    .tooltip(tip(tooltip))
                    .child(lucide(mode_icon(current)).size(px(12.)))
                    .child(crate::model::config::runtime_mode_title(current)),

            ))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let set_preview = {
                    let state = state.clone();
                    move |mode: Option<String>, cx: &mut App| {
                        state.update(cx, |state, cx| {
                            if state.preview != mode {
                                state.preview = mode;
                                cx.notify();
                            }
                        })
                    }
                };
                let on_pick = {
                    let on_change = on_change.clone();
                    move |mode: String, window: &mut Window, cx: &mut App| {
                        on_change(mode, window, cx);
                        popover.update(cx, |p, cx| p.dismiss(window, cx));
                    }
                };
                popup::menu(cx).child(permissions_section(
                    &runtime_mode,
                    supported.as_deref(),
                    state.read(cx).preview.clone(),
                    &focus,
                    Rc::new(set_preview),
                    Rc::new(on_pick),
                    cx,
                ))
            })
    }
}

/// `getDisplayModelName`, for a chip naming a model.
pub(crate) fn model_display_name(name: &str, sub_provider: Option<&str>) -> String {
    display_name(name, sub_provider)
}

/// A model the composer's `@` menu offers (`matchComposerModelItems`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MentionModel {
    pub instance: String,
    pub slug: String,
    pub driver: String,
    pub label: String,
    pub description: String,
}

/// `COMPOSER_MODEL_MENTION_LIMIT`.
const MENTION_LIMIT: usize = 8;

/// `rankComposerModelMentions`: every word must start a word of the model's names; a bare `@`
/// or one letter matches none.
pub(crate) fn mention_models(config: &ServerConfig, query: &str) -> Vec<MentionModel> {
    let spaced = query
        .split([':', '/'])
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_owned();
    let unhyphenated = spaced
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_owned();
    if unhyphenated.chars().filter(|c| !c.is_whitespace()).count() < 2 {
        return Vec::new();
    }
    let queries = if unhyphenated == spaced {
        vec![spaced]
    } else {
        vec![spaced, unhyphenated]
    };
    // The picker hides legacy models by default; they would fill the result cap.
    let candidates: Vec<Item> = items(config)
        .into_iter()
        .filter(|item| !item.legacy)
        .map(|item| Item {
            favorite: false,
            ..item
        })
        .collect();
    let word_start = |haystack: &str, token: &str| {
        haystack.match_indices(token).any(|(at, _)| {
            haystack[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric())
        })
    };
    for words in queries {
        let tokens: Vec<String> = words
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let literal: Vec<Item> = candidates
            .iter()
            .filter(|item| {
                let haystack = [
                    Some(item.name.as_str()),
                    item.short_name.as_deref(),
                    item.sub_provider.as_deref(),
                    Some(item.driver.as_str()),
                    Some(item.provider.as_str()),
                ]
                .map(|part| part.unwrap_or(""))
                .join(" ")
                .to_lowercase();
                tokens.iter().all(|token| word_start(&haystack, token))
            })
            .cloned()
            .collect();
        // The composer searches names, not slugs; the instance, which no field scores, carries
        // each candidate's place back.
        let searchable: Vec<Item> = literal
            .iter()
            .enumerate()
            .map(|(index, item)| Item {
                instance: index.to_string(),
                slug: String::new(),
                ..item.clone()
            })
            .collect();
        let ranked = rank(&searchable, &words);
        if ranked.is_empty() {
            continue;
        }
        return ranked
            .into_iter()
            .take(MENTION_LIMIT)
            .filter_map(|ranked| {
                let original = literal.get(ranked.instance.parse::<usize>().ok()?)?;
                Some(MentionModel {
                    instance: original.instance.clone(),
                    slug: original.slug.clone(),
                    driver: original.driver.clone(),
                    label: display_name(&original.name, original.sub_provider.as_deref()),
                    description: original
                        .sub_provider
                        .clone()
                        .unwrap_or_else(|| original.provider.clone()),
                })
            })
            .collect();
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::{
        Choice, Control, Item, Level, Row, Tab, Traits, display_name, effort_bar_heights,
        effort_glyph, offers_setup, rank, rows, search_score,
    };
    use crate::model::config::ServerConfig;
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn setup_is_offered_for_providers_that_still_need_it() {
        let mut config = ServerConfig::default();
        let model = json!([{"slug": "m", "name": "M"}]);
        config.apply(&json!({"type": "snapshot", "config": {"settings": {}, "providers": [
            {"instanceId": "cursor", "driver": "cursor", "status": "warning", "installed": true,
             "auth": {"status": "unauthenticated"}, "setup": {"canAuthenticate": true}, "models": []},
            {"instanceId": "claudeAgent", "driver": "claudeAgent", "status": "ready", "installed": true,
             "auth": {"status": "authenticated"}, "setup": {"canAuthenticate": true}, "models": model},
            {"instanceId": "grok", "driver": "grok", "status": "error", "installed": false,
             "auth": {"status": "unknown"}, "models": []},
        ]}}));
        let offered: Vec<&str> = config
            .providers
            .iter()
            .filter(|p| offers_setup(p, &config))
            .map(|p| p.instance_id.as_str())
            .collect();
        assert_eq!(offered, ["cursor"], "a ready provider, or one without setup, is not offered");
    }

    fn item(instance: &str, slug: &str, name: &str) -> Item {
        Item {
            instance: instance.into(),
            slug: slug.into(),
            name: name.into(),
            short_name: None,
            sub_provider: None,
            driver: instance.into(),
            provider: instance.into(),
            favorite: false,
            legacy: false,
            new: false,
        }
    }

    fn slugs(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                Row::Model(item) => item.slug.clone(),
                Row::More { expanded, .. } => format!("more:{expanded}"),
            })
            .collect()
    }

    #[test]
    fn tabs_group_favorites_and_fold_older_models() {
        let mut opus = item("claude", "opus", "Claude Opus");
        let mut old = item("claude", "old", "Claude Old");
        old.legacy = true;
        let mut older = item("claude", "older", "Claude Older");
        older.legacy = true;
        older.favorite = true;
        opus.favorite = false;
        let gpt = item("codex", "gpt", "GPT-6");
        let items = vec![opus, old, older, gpt];
        let mut expanded = HashSet::new();
        let tab = Tab::Instance("claude".into());
        assert_eq!(
            slugs(&rows(&items, &tab, "", &expanded)),
            ["older", "opus", "more:false"]
        );
        expanded.insert("claude".into());
        assert_eq!(
            slugs(&rows(&items, &tab, "", &expanded)),
            ["older", "opus", "old", "more:true"]
        );
        assert_eq!(
            slugs(&rows(&items, &Tab::Favorites, "", &expanded)),
            ["older"]
        );
    }

    #[test]
    fn search_ranks_across_providers() {
        let mut sonnet = item("claude", "sonnet", "Claude Sonnet 5.5");
        sonnet.short_name = Some("Sonnet 5.5".into());
        let opus = item("claude", "opus", "Claude Opus 5.5");
        let gpt = item("codex", "gpt", "GPT-6");
        let items = vec![opus, sonnet, gpt];
        let ranked: Vec<String> = rank(&items, "sonnet").into_iter().map(|i| i.slug).collect();
        assert_eq!(ranked, ["sonnet"]);
        assert_eq!(search_score(&items[1], "sonnet 5.5"), Some(-1000));
        let ranked: Vec<String> = rank(&items, "5.5").into_iter().map(|i| i.slug).collect();
        assert_eq!(ranked, ["opus", "sonnet"]);
        assert_eq!(search_score(&items[2], "zzz"), None);
        assert!(search_score(&items[0], "cop").is_some());
    }

    #[test]
    fn display_names_drop_the_sub_provider() {
        assert_eq!(display_name("Bedrock: Claude", Some("Bedrock")), "Claude");
        assert_eq!(display_name("bedrock Claude", Some("Bedrock")), "Claude");
        assert_eq!(
            display_name("BedrockClaude", Some("Bedrock")),
            "BedrockClaude"
        );
        assert_eq!(display_name("Claude", None), "Claude");
    }

    #[test]
    fn effort_glyphs_follow_resolve_effort_glyph() {
        let choices = |ids: &[&str]| -> Vec<Choice> {
            ids.iter()
                .map(|id| Choice {
                    id: (*id).into(),
                    label: id.to_uppercase(),
                    description: None,
                    default: false,
                })
                .collect()
        };
        let levels = choices(&["low", "medium", "high", "max"]);
        let glyph = effort_glyph(&levels, Some("medium")).unwrap();
        assert_eq!((glyph.count, glyph.filled, glyph.special), (3, 2, None));
        // Max sits above the scale and keeps its name.
        let max = effort_glyph(&levels, Some("max")).unwrap();
        assert_eq!((max.count, max.filled, max.special.as_deref()), (3, 3, Some("MAX")));
        // High-to-low lists with an off level read bottom up, and off fills none.
        let acp = choices(&["high", "low", "off"]);
        let off = effort_glyph(&acp, Some("off")).unwrap();
        assert_eq!((off.count, off.filled), (2, 0));
        assert_eq!(effort_glyph(&acp, Some("high")).unwrap().filled, 2);
        assert_eq!(effort_glyph(&choices(&["only"]), Some("only")), None);
        assert_eq!(effort_bar_heights(3, 12.), [6., 9., 12.]);
        assert_eq!(effort_bar_heights(7, 12.), [6., 7., 8., 9., 10., 11., 12.]);
    }

    #[test]
    fn options_follow_the_selection_and_fill_defaults() {
        let descriptors = [
            json!({"id": "effort", "label": "Reasoning", "type": "select", "promptInjectedValues": ["ultrathink"], "options": [
                {"id": "low", "label": "Low"}, {"id": "medium", "label": "Medium", "isDefault": true},
                {"id": "ultrathink", "label": "Ultrathink"}
            ]}),
            json!({"id": "fastMode", "label": "Fast Mode", "type": "boolean"}),
            json!({"id": "ultracode", "label": "Ultracode", "type": "boolean"}),
            json!({"id": "contextWindow", "label": "Context", "type": "select", "options": [
                {"id": "200k", "label": "200K", "isDefault": true}, {"id": "1m", "label": "1M"}
            ]}),
        ];
        let selected = vec![json!({"id": "effort", "value": "low"})];
        let traits = Traits {
            controls: descriptors
                .iter()
                .filter_map(|d| Control::parse(d, Some(&selected)))
                .collect(),
        };
        let (effort, others) = traits.column();
        let Some(Control::Select { choices, value, .. }) = effort else {
            panic!("effort heads the column");
        };
        assert_eq!(choices.len(), 2);
        assert_eq!(value.as_deref(), Some("low"));
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].id(), "contextWindow");
        assert_eq!(traits.selected_level(), 0);
        assert_eq!(
            traits.options_with("effort", json!("medium")),
            json!([
                {"id": "effort", "value": "medium"},
                {"id": "fastMode", "value": false},
                {"id": "contextWindow", "value": "200k"},
            ])
        );
        assert_eq!(
            traits.levels()[1],
            Level::Choice {
                id: "effort".into(),
                value: "medium".into()
            }
        );
        let suffix = traits.suffix(false);
        assert_eq!(suffix.word.as_deref(), Some("Low"));
        // Bars name nothing: Low fills the first of two (Ultrathink is prompt-injected).
        let bars = traits.suffix(true);
        assert_eq!((bars.word, bars.glyph), (None, Some((2, 1))));
        assert!(!suffix.fast && !suffix.ultracode);
        assert_eq!(suffix.context_window.as_deref(), Some("200K"));
    }
}
