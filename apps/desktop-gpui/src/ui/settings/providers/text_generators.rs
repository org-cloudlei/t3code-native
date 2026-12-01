//! `TextGeneratorsSettings.tsx` with `textGenerators.ts`: model APIs that only generate text
//! (thread titles, commit messages, transcript cleanup) without starting a coding agent. Each is
//! added through a two-step wizard: Connect checks the settings by listing the service's models
//! and saves the generator; Use it shows each text task's model picker.

use super::drivers;
use super::form;
use crate::i18n::t_jsx;
use crate::i18n::{t, t_ctx, t_text, t_with};
use super::layout;
use super::secret_fields::{self, Key};
use crate::model::str_field;
use crate::ui::dialog::{self, Variant};
use crate::ui::popup;
use crate::ui::settings::panes::xs_button;
use crate::ui::settings::{SettingsView, kit, patch, server_default};
use crate::ui::widgets::{Typography, lucide, provider_logo, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::rc::Rc;

/// `TEXT_GENERATOR_PRESETS`: (id, label, kind, base URL).
const PRESETS: [(&str, &str, &str, &str); 4] = [
    ("openai", "OpenAI", "openaiCompatible", "https://api.openai.com/v1"),
    (
        "openrouter",
        "OpenRouter",
        "openaiCompatible",
        "https://openrouter.ai/api/v1",
    ),
    ("anthropic", "Anthropic", "anthropic", "https://api.anthropic.com/v1"),
    ("custom", "Custom (OpenAI-compatible)", "openaiCompatible", ""),
];

/// `resolve(preset.label)`: only the custom preset's label is a message; the others are names.
fn preset_label(label: &str) -> String {
    match label {
        "Custom (OpenAI-compatible)" => t("Custom (OpenAI-compatible)"),
        _ => label.to_owned(),
    }
}

/// A text task's label in the UI language (`TASKS`).
fn task_label(label: &str) -> String {
    match label {
        "Thread titles and other generated text" => t("Thread titles and other generated text"),
        "Commit messages, pull requests, and branch names" => t("Commit messages, pull requests, and branch names"),
        "Voice transcript cleanup" => t("Voice transcript cleanup"),
        _ => label.to_owned(),
    }
}

/// Text tasks a generator can write, in the order the settings pages show them.
const TASKS: [(&str, &str); 3] = [
    (
        "textGenerationModelSelection",
        "Thread titles and other generated text",
    ),
    (
        "sourceControlWriterModelSelection",
        "Commit messages, pull requests, and branch names",
    ),
    ("speechPostProcessingModelSelection", "Voice transcript cleanup"),
];

/// A picker group's name and its (instance, slug, name) models.
type ModelGroup = (SharedString, Vec<(String, String, String)>);

#[derive(Default)]
pub struct TextGeneratorsState {
    wizard: Option<Wizard>,
    viewing: Option<Viewing>,
    removing: Option<String>,
    focus: Option<FocusHandle>,
    serial: u64,
    watched: HashMap<EntityId, Subscription>,
    /// Each generator's models, with the connection settings they were listed for.
    models: HashMap<String, (String, Listing)>,
    /// Each text task's last test: the selection it tried, and its error, if any.
    tests: HashMap<&'static str, (String, Test)>,
}

#[derive(Clone)]
enum Listing {
    Loading,
    Ready(Vec<(String, String)>),
    Failed(String),
}

#[derive(Clone)]
enum Test {
    Running,
    Passed,
    Failed(String),
}

struct Wizard {
    serial: u64,
    /// The generator being edited.
    existing: Option<(String, Value)>,
    step: usize,
    preset: usize,
    /// What the Base URL field shows until it is edited: the preset's URL, or the saved one.
    base_url: String,
    provider: Option<String>,
    reference: String,
    checking: bool,
    check_error: Option<String>,
    model_count: usize,
    /// Fixed once saved, so editing the form again after Back updates the same generator.
    saved_id: Option<String>,
    autofocus: bool,
}

struct Viewing {
    id: String,
    config: Value,
    serial: u64,
    refreshing: bool,
}

/// `textGeneratorDisplayName`.
pub fn display_name(config: &Value) -> String {
    if let Some(label) = str_field(config, "label").filter(|l| !l.is_empty()) {
        return label.to_owned();
    }
    let base_url = str_field(config, "baseUrl").unwrap_or_default();
    let kind = str_field(config, "kind").unwrap_or_default();
    if let Some((_, label, ..)) = PRESETS
        .iter()
        .find(|(_, _, k, url)| *url == base_url && *k == kind)
    {
        return preset_label(label);
    }
    match url::Url::parse(base_url) {
        Ok(url) => match (url.host_str(), url.port()) {
            (Some(host), Some(port)) => format!("{host}:{port}"),
            (Some(host), None) => host.to_owned(),
            _ => base_url.to_owned(),
        },
        Err(_) => base_url.to_owned(),
    }
}

/// `textGeneratorBrand`: the service a generator reaches, which picks its icon.
pub fn brand(kind: &str, base_url: &str) -> &'static str {
    if kind == "anthropic" {
        return "anthropic";
    }
    let url = url::Url::parse(base_url).ok();
    let host = url
        .as_ref()
        .and_then(|u| u.host_str())
        .unwrap_or_default()
        .to_owned();
    if host == "openrouter.ai" || host.ends_with(".openrouter.ai") {
        return "openrouter";
    }
    if host == "api.openai.com" {
        return "openai";
    }
    if url.as_ref().and_then(|u| u.port()) == Some(11434) || host.contains("ollama") {
        return "ollama";
    }
    "openaiCompatible"
}

fn config_brand(config: &Value) -> &'static str {
    brand(
        str_field(config, "kind").unwrap_or_default(),
        str_field(config, "baseUrl").unwrap_or_default(),
    )
}

/// `nextTextGeneratorId`: not a configured instance, a driver's default instance, a live
/// provider, or another generator, since selections name both by the same id.
pub fn next_id(base: &str, settings: &Value, providers: &[String]) -> String {
    let keys = |key: &str| -> Vec<String> {
        settings
            .get(key)
            .and_then(Value::as_object)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    };
    let mut taken = keys("providerInstances");
    taken.extend(keys("textGenerators"));
    taken.extend(providers.iter().cloned());
    taken.extend(drivers::DRIVERS.iter().map(|d| d.kind.to_owned()));
    let mut id = base.to_owned();
    let mut suffix = 2;
    while taken.contains(&id) {
        id = format!("{base}-{suffix}");
        suffix += 1;
    }
    id
}

/// `TextGeneratorBaseUrl`: an `http(s)` URL with no credentials, query or fragment.
pub fn valid_base_url(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 2048
        && url::Url::parse(value).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none_or(str::is_empty)
                && url.fragment().is_none_or(str::is_empty)
        })
}

/// The connection settings a model list was read for (`ModelsKey`).
fn models_key(config: &Value) -> String {
    format!(
        "{}|{}|{}",
        str_field(config, "kind").unwrap_or_default(),
        str_field(config, "baseUrl").unwrap_or_default(),
        config.get("apiKey").cloned().unwrap_or(Value::Null)
    )
}

fn parse_models(value: &Value) -> Vec<(String, String)> {
    value
        .get("models")
        .and_then(Value::as_array)
        .map(|models| {
            models
                .iter()
                .filter_map(|m| {
                    let id = str_field(m, "id")?.to_owned();
                    let name = str_field(m, "name").unwrap_or(&id).to_owned();
                    Some((id, name))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `ProviderInstanceIcon` for a generator's service: the brand's logo, or for a custom
/// OpenAI-compatible endpoint, a tile with its initials marked with the protocol.
fn generator_icon(brand: &str, name: &str, size: f32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    if brand != "openaiCompatible" {
        return provider_logo(brand, size, cx);
    }
    // Below about 18px the tile keeps one letter and drops the protocol mark.
    let small = size < 18.;
    let initials = drivers::initials(name);
    let initials = if small {
        initials.chars().take(1).collect()
    } else {
        initials
    };
    let card = crate::theme::extra(cx).card;
    div()
        .relative()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .bg(card)
        .text_size(px(8.))
        .line_height(px(8.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.foreground)
        .child(initials)
        .when(!small, |d| d.child(
            div()
                .absolute()
                .right(px(-5.))
                .bottom(px(-5.))
                .size(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(layout::card_bg(cx))
                .bg(card)
                .child(provider_logo("openai", 8., cx)),
        ))
        .into_any_element()
}

fn close_wizard(this: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>) {
    this.providers.text_generators.wizard = None;
    this.providers.text_generators.watched.clear();
    this.focus.focus(window, cx);
    cx.notify();
}

fn close_viewing(this: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>) {
    this.providers.text_generators.viewing = None;
    this.providers.text_generators.watched.clear();
    this.focus.focus(window, cx);
    cx.notify();
}

fn close_removing(this: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>) {
    this.providers.text_generators.removing = None;
    this.focus.focus(window, cx);
    cx.notify();
}

fn confirm_removing(this: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>) {
    if let Some(id) = this.providers.text_generators.removing.take() {
        patch(&this.stores, json!({"textGenerators": { id: null }}));
    }
    close_removing(this, window, cx);
}

/// The wizard's form as it stands.
struct Form {
    base_url: Option<Entity<gpui_kit::component::input::InputState>>,
    label: Entity<gpui_kit::component::input::InputState>,
    key: secret_fields::KeyField,
}

impl SettingsView {
    fn text_generators(&self, cx: &App) -> Map<String, Value> {
        self.settings(cx)
            .get("textGenerators")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    fn generator_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self
            .providers
            .text_generators
            .focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        focus.focus(window, cx);
        cx.notify();
    }

    fn open_generator_wizard(&mut self, existing: Option<(String, Value)>, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.providers.text_generators;
        state.serial += 1;
        let base_url = existing
            .as_ref()
            .and_then(|(_, c)| str_field(c, "baseUrl"))
            .unwrap_or(PRESETS[0].3)
            .to_owned();
        let reference = existing
            .as_ref()
            .and_then(|(_, c)| c.get("apiKey"))
            .filter(|k| k.is_object())
            .cloned();
        state.wizard = Some(Wizard {
            serial: state.serial,
            step: 0,
            preset: 0,
            base_url,
            provider: reference
                .as_ref()
                .and_then(|r| str_field(r, "provider"))
                .map(str::to_owned),
            reference: reference
                .as_ref()
                .and_then(|r| str_field(r, "reference"))
                .unwrap_or_default()
                .to_owned(),
            checking: false,
            check_error: None,
            model_count: 0,
            saved_id: existing.as_ref().map(|(id, _)| id.clone()),
            existing,
            autofocus: true,
        });
        self.generator_focus(window, cx);
    }

    /// Lists a saved generator's models once per connection setting, as the pickers share them.
    fn ensure_generator_models(&mut self, id: &str, config: &Value, cx: &mut Context<Self>) {
        let key = models_key(config);
        if self
            .providers
            .text_generators
            .models
            .get(id)
            .is_some_and(|(k, _)| *k == key)
        {
            return;
        }
        self.providers
            .text_generators
            .models
            .insert(id.to_owned(), (key.clone(), Listing::Loading));
        let reply = self
            .stores
            .client
            .call_with_reply("server.listTextGeneratorModels", json!({"id": id}));
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let listing = match result {
                Ok(Ok(value)) => Listing::Ready(parse_models(&value)),
                Ok(Err(error)) => Listing::Failed(error),
                Err(error) => Listing::Failed(error.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                let models = &mut this.providers.text_generators.models;
                if models.get(&id).is_some_and(|(k, _)| *k == key) {
                    models.insert(id, (key, listing));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `rereadTextGeneratorModels`: open pickers ask the server again.
    fn reread_generator_models(&mut self, id: &str) {
        self.providers.text_generators.models.remove(id);
    }

    /// `TextGeneratorsSettings`: the Text generators section.
    pub(crate) fn render_text_generators(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // The open dialog's fields join the draft pool during this render, so they outlive it.
        let _ = self.generator_form(window, cx);
        let _ = self.models_search(window, cx);
        let theme = cx.theme().clone();
        let generators = self.text_generators(cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        if generators.is_empty() {
            rows.push(
                kit::row("text-generators-empty", t("No text generators yet"))
                    .desc(super::super::panes::pretty(t(
                        "Add a model API to write thread titles, commit messages, and other short text without starting a coding agent.",
                    )))
                    .into_any_element(),
            );
        }
        for (id, config) in &generators {
            let name = display_name(config);
            let enabled = config.get("enabled").and_then(Value::as_bool) != Some(false);
            let base_url = str_field(config, "baseUrl").unwrap_or_default();
            let shown_url = base_url
                .strip_prefix("https://")
                .or_else(|| base_url.strip_prefix("http://"))
                .unwrap_or(base_url);
            let description = if enabled { shown_url.to_owned() } else { format!("{}{shown_url}", t("Off · ")) };
            let (toggle_id, toggle_config, stores) = (id.clone(), config.clone(), self.stores.clone());
            let toggle = kit::switch(
                SharedString::from(format!("enable-text-generator-{id}")),
                enabled,
                true,
                move |enabled, _, _| {
                    let mut next = toggle_config.clone();
                    next["enabled"] = json!(enabled);
                    patch(&stores, json!({"textGenerators": { toggle_id.clone(): next }}));
                },
                cx,
            );
            rows.push(
                kit::row(
                    format!("text-generator-{id}"),
                    h_flex()
                        .gap(px(10.))
                        .child(generator_icon(config_brand(config), &name, 20., cx))
                        .child(name.clone()),
                )
                .desc(div().pl(px(30.)).truncate().child(description))
                .control(
                    h_flex()
                        .gap_2()
                        .child(self.generator_menu(id, config, &name, cx))
                        .child(toggle),
                )
                .into_any_element(),
            );
        }
        let _ = theme;
        let add = xs_button(
            "add-text-generator",
            Some(Lucide::Plus),
            t_jsx("Add generator"),
            Variant::Outline,
            true,
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.open_generator_wizard(None, window, cx)));
        Some(
            kit::section(t("Text generators"))
                .header_action(add)
                .children(rows)
                .into_any_element(),
        )
    }

    /// The row's More actions menu: Edit, Show models and Remove.
    fn generator_menu(&self, id: &str, config: &Value, name: &str, cx: &mut Context<Self>) -> AnyElement {
        let trigger = kit::ghost_icon_button(
            SharedString::from(format!("text-generator-actions-{id}")),
            Lucide::EllipsisVertical,
            28.,
            16.,
            cx,
        )
        .tooltip(tip(t_with("More actions for {name}", &[("name", name)])));
        let view = cx.entity().downgrade();
        let (id, config) = (id.to_owned(), config.clone());
        let enabled = config.get("enabled").and_then(Value::as_bool) != Some(false);
        Popover::new(SharedString::from(format!("text-generator-menu-{id}")))
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(popup::trigger(trigger))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let theme = cx.theme().clone();
                let item = |key: &'static str,
                            label: String,
                            on: Option<secret_fields::Action>,
                            cx: &App| {
                    let (popover, view) = (popover.clone(), view.clone());
                    popup::item(key, cx)
                        .child(label)
                        .map(|d| match on {
                            Some(on) => d.on_click(move |_, window, cx| {
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                                let on = on.clone();
                                let _ = view.update(cx, |this, cx| on(this, window, cx));
                            }),
                            None => d.opacity(0.64).cursor_default(),
                        })
                };
                let (edit_id, edit_config) = (id.clone(), config.clone());
                let (view_id, view_config) = (id.clone(), config.clone());
                let remove_id = id.clone();
                popup::menu(cx)
                    .child(item(
                        "edit",
                        t_jsx("Edit"),
                        Some(Rc::new(move |this, window, cx| {
                            this.open_generator_wizard(Some((edit_id.clone(), edit_config.clone())), window, cx)
                        })),
                        cx,
                    ))
                    .child(item(
                        "show-models",
                        t_jsx("Show models"),
                        enabled.then(|| {
                            Rc::new(move |this: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>| {
                                let state = &mut this.providers.text_generators;
                                state.serial += 1;
                                state.viewing = Some(Viewing {
                                    id: view_id.clone(),
                                    config: view_config.clone(),
                                    serial: state.serial,
                                    refreshing: false,
                                });
                                this.generator_focus(window, cx);
                            }) as secret_fields::Action
                        }),
                        cx,
                    ))
                    .child(
                        item(
                            "remove",
                            t_jsx("Remove"),
                            Some(Rc::new(move |this, window, cx| {
                                this.providers.text_generators.removing = Some(remove_id.clone());
                                this.generator_focus(window, cx);
                            })),
                            cx,
                        )
                        .text_color(theme.danger),
                    )
            })
            .into_any_element()
    }

    /// The wizard's fields, kept in the draft pool while it is open.
    fn generator_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Form> {
        let wizard = self.providers.text_generators.wizard.as_ref()?;
        let prefix = format!("text-generator-{}", wizard.serial);
        let existing = wizard.existing.as_ref().map(|(_, c)| c.clone());
        let preset = PRESETS[wizard.preset];
        let show_base_url = match &existing {
            None => preset.0 == "custom",
            Some(config) => !matches!(config_brand(config), "openai" | "anthropic" | "openrouter"),
        };
        let base_url_value = wizard.base_url.clone();
        let (provider, reference) = (wizard.provider.clone(), wizard.reference.clone());
        let stored_key = existing
            .as_ref()
            .and_then(|c| c.get("apiKey"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let label_value = existing
            .as_ref()
            .and_then(|c| str_field(c, "label"))
            .unwrap_or_default()
            .to_owned();
        let label_placeholder = match &existing {
            Some(config) => display_name(config),
            None if preset.0 == "custom" => t("e.g. My local model"),
            None => preset_label(preset.1),
        };
        let sources = form::secret_sources(&self.stores, cx);
        let drafts = &mut self.providers.drafts;
        let base_url = show_base_url.then(|| {
            secret_fields::live(
                drafts,
                format!("{prefix}-url"),
                &base_url_value,
                "http://localhost:11434/v1",
                false,
                window,
                cx,
            )
        });
        let view = cx.entity().downgrade();
        let key = secret_fields::key_field(
            drafts,
            &format!("{prefix}-key"),
            provider.as_deref(),
            &reference,
            &sources,
            !stored_key.is_empty(),
            Rc::new(move |next, cx| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(wizard) = &mut this.providers.text_generators.wizard {
                        wizard.provider = next;
                        wizard.check_error = None;
                    }
                    cx.notify();
                });
            }),
            window,
            cx,
        );
        let label = secret_fields::live(
            drafts,
            format!("{prefix}-label"),
            &label_value,
            &label_placeholder,
            false,
            window,
            cx,
        );
        Some(Form {
            base_url,
            label,
            key,
        })
    }

    /// The config the form makes, whether Connect can run, and whether the key is required.
    fn generator_draft(&self, form: &Form, cx: &App) -> (Option<Value>, bool, bool) {
        let Some(wizard) = self.providers.text_generators.wizard.as_ref() else {
            return (None, false, false);
        };
        let existing = wizard.existing.as_ref().map(|(_, c)| c);
        let preset = PRESETS[wizard.preset];
        let base_url = match &form.base_url {
            Some(input) => input.read(cx).value().trim().to_owned(),
            None => wizard.base_url.trim().to_owned(),
        };
        let label = form.label.read(cx).value().trim().to_owned();
        let stored = existing
            .and_then(|c| c.get("apiKey"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let api_key = match &form.key.key {
            Key::Text(text) if text.trim().is_empty() => json!(stored),
            other => other.value(),
        };
        let kind = existing
            .and_then(|c| str_field(c, "kind"))
            .unwrap_or(preset.2);
        let enabled = existing
            .and_then(|c| c.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let config = valid_base_url(&base_url).then(|| {
            let mut config = json!({"kind": kind, "baseUrl": base_url, "apiKey": api_key, "enabled": enabled});
            if !label.is_empty() {
                config["label"] = json!(label);
            }
            config
        });
        let key_required = existing.is_none() && preset.0 != "custom";
        let can_connect = form.key.key != Key::Invalid
            && config.is_some()
            && (!key_required || api_key != json!(""));
        (config, can_connect, key_required)
    }

    /// Connect: lists the models the unsaved settings reach, then saves the generator.
    fn connect_generator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.generator_form(window, cx) else {
            return;
        };
        let (config, can_connect, _) = self.generator_draft(&form, cx);
        let (Some(config), true) = (config, can_connect) else {
            return;
        };
        let settings = self.settings(cx).clone();
        let providers: Vec<String> = self
            .stores
            .config
            .read(cx)
            .config
            .providers
            .iter()
            .map(|p| p.instance_id.clone())
            .collect();
        let Some(wizard) = self.providers.text_generators.wizard.as_mut() else {
            return;
        };
        if wizard.checking {
            return;
        }
        let id = wizard
            .saved_id
            .clone()
            .unwrap_or_else(|| next_id(PRESETS[wizard.preset].0, &settings, &providers));
        wizard.checking = true;
        wizard.check_error = None;
        let serial = wizard.serial;
        let reply = self.stores.client.call_with_reply(
            "server.listTextGeneratorModels",
            json!({"id": id, "config": config}),
        );
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let still_open = this
                    .providers
                    .text_generators
                    .wizard
                    .as_ref()
                    .is_some_and(|w| w.serial == serial);
                if !still_open {
                    return;
                }
                match result {
                    Ok(Ok(value)) => {
                        patch(&this.stores, json!({"textGenerators": { id.clone(): config }}));
                        this.reread_generator_models(&id);
                        if let Some(wizard) = &mut this.providers.text_generators.wizard {
                            wizard.checking = false;
                            wizard.saved_id = Some(id);
                            wizard.model_count = parse_models(&value).len();
                            wizard.step = 1;
                        }
                    }
                    Ok(Err(error)) => {
                        if let Some(wizard) = &mut this.providers.text_generators.wizard {
                            wizard.checking = false;
                            wizard.check_error = Some(error);
                        }
                    }
                    Err(error) => {
                        if let Some(wizard) = &mut this.providers.text_generators.wizard {
                            wizard.checking = false;
                            wizard.check_error = Some(error.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The Show models dialog's search field, while the list is long enough to need one.
    fn models_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<gpui_kit::component::input::InputState>> {
        let viewing = self.providers.text_generators.viewing.as_ref()?;
        let (id, serial) = (viewing.id.clone(), viewing.serial);
        let long = matches!(
            self.providers.text_generators.models.get(&id),
            Some((_, Listing::Ready(models))) if models.len() > 8
        );
        long.then(|| {
            secret_fields::live(
                &mut self.providers.drafts,
                format!("text-generator-models-{serial}-search"),
                "",
                &t("Search models"),
                false,
                window,
                cx,
            )
        })
    }

    pub(super) fn render_text_generator_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let focus = self.providers.text_generators.focus.clone()?;
        if let Some(id) = self.providers.text_generators.removing.clone() {
            let name = self
                .text_generators(cx)
                .get(&id)
                .map(display_name)
                .unwrap_or_default();
            let environment = self.environment_label(cx);
            let popup = secret_fields::alert(
                "remove-text-generator",
                t_text("Remove {1}?", &[&name], None),
                vec![secret_fields::alert_description(
                    t_text(
                        "This deletes the API key stored on {1}. Anything set to use this generator falls back to the text generation model.",
                        &[&environment],
                        None,
                    ),
                    cx,
                )],
                t_jsx("Remove"),
                close_removing,
                confirm_removing,
                cx,
            );
            return Some(secret_fields::overlay(
                "text-generator-remove-dialog",
                &focus,
                close_removing,
                popup,
                cx,
            ));
        }
        if self.providers.text_generators.viewing.is_some() {
            let popup = self.render_generator_models(window, cx)?;
            return Some(secret_fields::overlay(
                "text-generator-models-dialog",
                &focus,
                close_viewing,
                popup,
                cx,
            ));
        }
        self.providers.text_generators.wizard.as_ref()?;
        let popup = self.render_generator_wizard(window, cx)?;
        Some(secret_fields::overlay(
            "text-generator-wizard",
            &focus,
            close_wizard,
            popup,
            cx,
        ))
    }

    /// `TextGeneratorWizard`.
    fn render_generator_wizard(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let focus = self.providers.text_generators.focus.clone()?;
        let theme = cx.theme().clone();
        let dark = theme.is_dark();
        let form = self.generator_form(window, cx);
        let wizard = self.providers.text_generators.wizard.as_mut()?;
        let step = wizard.step;
        let form = form.filter(|_| step == 0);
        let existing = wizard.existing.clone();
        let checking = wizard.checking;
        let check_error = wizard.check_error.clone();
        let preset_index = wizard.preset;
        let model_count = wizard.model_count;
        if let Some(form) = &form
            && std::mem::take(&mut wizard.autofocus)
        {
            match (&form.base_url, &form.key.inputs.first()) {
                (Some(url), _) => url.update(cx, |s, cx| s.focus(window, cx)),
                (None, Some(key)) => key.update(cx, |s, cx| s.focus(window, cx)),
                _ => {}
            }
        }
        if let Some(form) = &form {
            let submit: secret_fields::Action =
                Rc::new(|this, window, cx| this.connect_generator(window, cx));
            let mut watched = std::mem::take(&mut self.providers.text_generators.watched);
            for state in form
                .base_url
                .iter()
                .chain(std::iter::once(&form.label))
                .chain(form.key.inputs.iter())
            {
                secret_fields::watch(
                    &mut watched,
                    state,
                    &focus,
                    |this| this.providers.text_generators.wizard.is_some(),
                    submit.clone(),
                    window,
                    cx,
                );
            }
            self.providers.text_generators.watched = watched;
        }
        let (config, can_connect, key_required) = match &form {
            Some(form) => self.generator_draft(form, cx),
            None => (None, false, false),
        };
        let name = match &config {
            Some(config) => display_name(config),
            None => preset_label(PRESETS[preset_index].1),
        };
        let title = match &existing {
            Some((_, config)) => t_with("Edit {name}", &[("name", &display_name(config))]),
            None => t("Add a text generator"),
        };
        let steps = wizard_steps(step, cx);
        let mut body = v_flex().gap_4();
        match form {
            Some(form) => {
                if existing.is_none() {
                    let cells = PRESETS.iter().enumerate().map(|(index, preset)| {
                        let selected = index == preset_index;
                        let accent = theme.accent;
                        let foreground = theme.foreground;
                        v_flex()
                            .id(SharedString::from(format!("text-generator-preset-{}", preset.0)))
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .rounded(px(8.))
                            .border_1()
                            .px_2()
                            .py_3()
                            .tw_sm()
                            .map(|d| {
                                if selected {
                                    d.border_color(theme.primary)
                                        .bg(theme.background.blend(theme.primary.opacity(0.05)))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.foreground)
                                        .shadow(vec![BoxShadow {
                                            color: theme.primary,
                                            offset: point(px(0.), px(0.)),
                                            blur_radius: px(0.),
                                            spread_radius: px(1.),
                                            inset: true,
                                        }])
                                } else {
                                    d.border_color(theme.border)
                                        .bg(theme.background)
                                        .text_color(theme.muted_foreground)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(accent.opacity(0.5)).text_color(foreground))
                                }
                            })
                            .child(if preset.0 == "custom" {
                                lucide(Lucide::Server).size(px(20.)).into_any_element()
                            } else {
                                generator_icon(brand(preset.2, preset.3), preset.1, 20., cx)
                            })
                            // A long label overflows into the padding, as the web's button lets it.
                            .child(div().whitespace_nowrap().child(if preset.0 == "custom" {
                                t("Custom")
                            } else {
                                preset.1.to_owned()
                            }))
                            .when(!selected && !checking, |d| {
                                d.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(wizard) = &mut this.providers.text_generators.wizard {
                                        wizard.preset = index;
                                        wizard.base_url = PRESETS[index].3.to_owned();
                                        wizard.check_error = None;
                                    }
                                    cx.notify();
                                }))
                            })
                    });
                    body = body.child(
                        v_flex()
                            .gap(px(6.))
                            .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(t_jsx("Service")))
                            .child(h_flex().gap_2().children(cells)),
                    );
                }
                if let Some(url) = &form.base_url {
                    body = body.child(secret_fields::field(
                        t_jsx("Base URL"),
                        secret_fields::input(url, false, false, cx),
                        cx,
                    ));
                }
                body = body
                    .child(secret_fields::field(
                        if key_required { t("API key") } else { t("API key (optional)") },
                        form.key.element,
                        cx,
                    ))
                    .child(secret_fields::field(
                        t_jsx("Name (optional)"),
                        secret_fields::input(&form.label, false, false, cx),
                        cx,
                    ))
                    .children(check_error.map(|error| {
                        div().tw_sm().text_color(theme.danger).child(error)
                    }));
            }
            None => {
                body = body
                    .child(div().tw_sm().text_color(theme.muted_foreground).child(t_with(
                        "{count, plural, one {{name} is connected and lists {count} model. Switch any of these to it, or keep what they use now.} other {{name} is connected and lists {count} models. Switch any of these to it, or keep what they use now.}}",
                        &[("name", &name), ("count", &crate::i18n::number(model_count))],
                    )))
                    .child(self.render_task_pickers(cx));
            }
        }
        let panel_ring = if dark {
            white().opacity(0.05)
        } else {
            black().opacity(0.05)
        };
        let panel = div()
            .px_6()
            .py_5()
            .bg(if dark {
                white().opacity(0.02)
            } else {
                theme.background.opacity(0.8)
            })
            .border_t_1()
            .border_b_1()
            .border_color(panel_ring)
            .child(body);
        let footer = if step == 0 {
            secret_fields::bare_footer()
                .child(
                    dialog::button("text-generator-cancel", None, t_jsx("Cancel"), Variant::Outline, cx)
                        .on_click(cx.listener(|this, _, window, cx| close_wizard(this, window, cx))),
                )
                .child(
                    dialog::button_with(
                        "text-generator-connect",
                        None,
                        "",
                        Variant::Primary,
                        can_connect && !checking,
                        cx,
                    )
                    .when(checking, |b| b.child(secret_fields::button_spinner(cx)))
                    .child(if checking {
                        t("Connecting")
                    } else if existing.is_some() {
                        t("Save and continue")
                    } else {
                        t("Connect")
                    })
                    .when(can_connect && !checking, |b| {
                        b.on_click(cx.listener(|this, _, window, cx| this.connect_generator(window, cx)))
                    }),
                )
        } else {
            secret_fields::bare_footer()
                .justify_between()
                .child(
                    dialog::button("text-generator-back", None, t_jsx("Back"), Variant::Ghost, cx).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(wizard) = &mut this.providers.text_generators.wizard {
                                wizard.step = 0;
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    dialog::button("text-generator-done", None, t_jsx("Done"), Variant::Primary, cx)
                        .on_click(cx.listener(|this, _, window, cx| close_wizard(this, window, cx))),
                )
        };
        Some(
            dialog::popup("text-generator-wizard-popup", 576., cx)
                .child(
                    v_flex()
                        .id("text-generator-wizard-scroll")
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(secret_fields::header(
                            title,
                            Some(
                                div()
                                    .child(t("Writes thread titles, commit messages, and other short text without starting a coding agent. Your API key is stored on this environment."))
                                    .into_any_element(),
                            ),
                            Some(steps),
                            cx,
                        ))
                        .child(panel)
                        .child(footer),
                )
                .child(
                    dialog::close_button("text-generator-close", cx)
                        .on_click(cx.listener(|this, _, window, cx| close_wizard(this, window, cx))),
                )
                .into_any_element(),
        )
    }

    /// Use it: each text task's model picker, and a Test for a generator's model.
    fn render_task_pickers(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let generators = self.text_generators(cx);
        for (id, config) in &generators {
            if config.get("enabled").and_then(Value::as_bool) != Some(false) {
                self.ensure_generator_models(id, config, cx);
            }
        }
        let fallback = self.server("textGenerationModelSelection", cx);
        let fallback = if fallback.is_null() {
            server_default("textGenerationModelSelection")
        } else {
            fallback
        };
        let selections: Vec<(&'static str, &'static str, Value, bool)> = TASKS
            .iter()
            .map(|(key, label)| {
                let own = self.settings(cx).get(*key).cloned().unwrap_or(Value::Null);
                let follows = own.is_null();
                let selection = if follows { fallback.clone() } else { own };
                (*key, *label, selection, follows)
            })
            .collect();
        let any_testable = selections
            .iter()
            .any(|(_, _, s, _)| generators.contains_key(str_field(s, "instanceId").unwrap_or_default()));
        let rows = selections.into_iter().map(|(key, label, selection, follows)| {
            let instance = str_field(&selection, "instanceId").unwrap_or_default().to_owned();
            let model = str_field(&selection, "model").unwrap_or_default().to_owned();
            let test_key = format!("{instance}:{model}");
            let test = self
                .providers
                .text_generators
                .tests
                .get(key)
                .filter(|(k, _)| *k == test_key)
                .map(|(_, t)| t.clone());
            let status = match &test {
                Some(Test::Failed(error)) => Some(div().tw_xs().text_color(theme.danger).child(error.clone())),
                Some(Test::Passed) => Some(
                    div()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(t_text("{1} answered. It works.", &[&model], None)),
                ),
                _ if follows => Some(
                    div()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("Follows the text generation model")),
                ),
                _ => None,
            };
            let testable = generators.contains_key(&instance);
            let running = matches!(test, Some(Test::Running));
            let test_button = testable.then(|| {
                let (instance, model, test_key) = (instance.clone(), model.clone(), test_key.clone());
                kit::outline_button_xs(SharedString::from(format!("test-{key}")), None, "", !running, cx)
                    .relative()
                    .child(div().when(running, |d| d.text_color(transparent_black())).child(t_jsx("Test")))
                    .when(running, |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(layout::spinner(14., cx)),
                        )
                    })
                    .when(!running, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.test_generator_model(key, &instance, &model, &test_key, cx)
                        }))
                    })
            });
            h_flex()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .pr_2()
                        .child(div().tw_sm().child(task_label(label)))
                        .children(status),
                )
                .child(self.task_picker(key, &selection, cx))
                .when(any_testable, |d| {
                    d.child(h_flex().w(px(42.)).flex_none().justify_end().children(test_button))
                })
                .into_any_element()
        });
        v_flex().gap_4().children(rows).into_any_element()
    }

    fn test_generator_model(&mut self, key: &'static str, instance: &str, model: &str, test_key: &str, cx: &mut Context<Self>) {
        self.providers
            .text_generators
            .tests
            .insert(key, (test_key.to_owned(), Test::Running));
        let reply = self.stores.client.call_with_reply(
            "server.listTextGeneratorModels",
            json!({"id": instance, "test": true, "model": model}),
        );
        let test_key = test_key.to_owned();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let outcome = match result {
                Ok(Ok(_)) => Test::Passed,
                Ok(Err(error)) => Test::Failed(error),
                Err(error) => Test::Failed(error.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.providers.text_generators.tests.insert(key, (test_key, outcome));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `TextGenerationTaskPicker`'s picker: the settings model pill, listing the providers that
    /// write text and the enabled generators.
    fn task_picker(&self, key: &'static str, selection: &Value, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let config = &self.stores.config.read(cx).config;
        let generators = self.text_generators(cx);
        let instance = str_field(selection, "instanceId").unwrap_or_default().to_owned();
        let model = str_field(selection, "model").unwrap_or_default().to_owned();
        let listing = |id: &str| -> Vec<(String, String)> {
            match self.providers.text_generators.models.get(id) {
                Some((_, Listing::Ready(models))) => models.clone(),
                _ => Vec::new(),
            }
        };
        let (logo, label): (AnyElement, String) = match generators.get(&instance) {
            Some(generator) => (
                generator_icon(config_brand(generator), &display_name(generator), 16., cx),
                listing(&instance)
                    .into_iter()
                    .find(|(id, _)| *id == model)
                    .map(|(_, name)| name)
                    .unwrap_or_else(|| model.clone()),
            ),
            None => (
                provider_logo(
                    config.provider(&instance).map(|p| p.driver.as_str()).unwrap_or_default(),
                    16.,
                    cx,
                ),
                config.model_label(selection),
            ),
        };
        let accent = theme.accent;
        let trigger = h_flex()
            .id(SharedString::from(format!("{key}-picker")))
            .h(px(28.))
            .min_w_0()
            .px(px(9.))
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.input)
            .bg(layout::control_bg(cx))
            .shadow(kit::shadow_xs())
            .tw_sm()
            .text_color(theme.foreground)
            .cursor_pointer()
            .hover(move |s| s.bg(accent.opacity(0.5)))
            .child(div().size(px(16.)).flex().items_center().justify_center().child(logo))
            .child(div().truncate().child(label));
        let mut groups: Vec<ModelGroup> = config
            .picker_providers()
            .into_iter()
            .filter(|p| p.raw.get("supportsTextGeneration").and_then(Value::as_bool) != Some(false))
            .filter(|p| !generators.contains_key(&p.instance_id))
            .map(|p| {
                (
                    SharedString::from(p.display_name.clone()),
                    p.models
                        .iter()
                        .filter(|m| !m.is_legacy)
                        .map(|m| (p.instance_id.clone(), m.slug.clone(), m.name.clone()))
                        .collect(),
                )
            })
            .collect();
        for (id, generator) in &generators {
            if generator.get("enabled").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            let mut models: Vec<(String, String, String)> = listing(id)
                .into_iter()
                .map(|(slug, name)| (id.clone(), slug, name))
                .collect();
            if *id == instance && !models.iter().any(|(_, slug, _)| *slug == model) && !model.is_empty() {
                models.push((id.clone(), model.clone(), model.clone()));
            }
            groups.push((SharedString::from(display_name(generator)), models));
        }
        let groups = Rc::new(groups);
        let stores = self.stores.clone();
        let current = selection.clone();
        Popover::new(SharedString::from(format!("{key}-picker-menu")))
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(popup::trigger(trigger))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let theme = cx.theme().clone();
                popup::menu(cx)
                    .id("text-task-model-menu")
                    .min_w(px(260.))
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .children(groups.iter().flat_map(|(name, models)| {
                        let header = popup::label(name.clone(), cx).into_any_element();
                        let items = models.iter().map(|(instance, slug, label)| {
                            let selected = str_field(&current, "instanceId") == Some(instance.as_str())
                                && str_field(&current, "model") == Some(slug.as_str());
                            let (stores, popover, current) = (stores.clone(), popover.clone(), current.clone());
                            let (instance, slug) = (instance.clone(), slug.clone());
                            popup::item(SharedString::from(format!("{instance}/{slug}")), cx)
                                .when(selected, |d| d.bg(theme.foreground.opacity(0.08)))
                                .child(label.clone())
                                .on_click(move |_, window, cx| {
                                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                                    if !selected {
                                        let _ = &current;
                                        patch(
                                            &stores,
                                            json!({ key: {"instanceId": instance, "model": slug} }),
                                        );
                                    }
                                })
                                .into_any_element()
                        });
                        std::iter::once(header).chain(items).collect::<Vec<_>>()
                    }))
            })
            .into_any_element()
    }

    /// `TextGeneratorModelsDialog`: a saved generator's models, with a refresh.
    fn render_generator_models(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let focus = self.providers.text_generators.focus.clone()?;
        let theme = cx.theme().clone();
        let search = self.models_search(window, cx);
        let viewing = self.providers.text_generators.viewing.as_ref()?;
        let (id, config, refreshing) = (viewing.id.clone(), viewing.config.clone(), viewing.refreshing);
        self.ensure_generator_models(&id, &config, cx);
        let name = display_name(&config);
        let listing = self
            .providers
            .text_generators
            .models
            .get(&id)
            .map(|(_, l)| l.clone())
            .unwrap_or(Listing::Loading);
        if let Some(search) = &search {
            let mut watched = std::mem::take(&mut self.providers.text_generators.watched);
            secret_fields::watch(
                &mut watched,
                search,
                &focus,
                |this| this.providers.text_generators.viewing.is_some(),
                Rc::new(|_, _, _| {}),
                window,
                cx,
            );
            self.providers.text_generators.watched = watched;
        }
        let description = match &listing {
            Listing::Loading => t("Loading the model list."),
            Listing::Failed(_) => t("The model list couldn't load."),
            Listing::Ready(models) => t_with(
                "{count, plural, one {{count} model available. Pick one in a text generation model picker.} other {{count} models available. Pick one in a text generation model picker.}}",
                &[("count", &crate::i18n::number(models.len()))],
            ),
        };
        let body: AnyElement = match listing {
            Listing::Failed(error) => div().tw_sm().text_color(theme.danger).child(error).into_any_element(),
            Listing::Loading => layout::spinner(16., cx).into_any_element(),
            Listing::Ready(models) => {
                let needle = search
                    .as_ref()
                    .map(|s| s.read(cx).value().trim().to_lowercase())
                    .unwrap_or_default();
                let shown: Vec<&(String, String)> = models
                    .iter()
                    .filter(|(id, name)| {
                        needle.is_empty()
                            || id.to_lowercase().contains(&needle)
                            || name.to_lowercase().contains(&needle)
                    })
                    .collect();
                let rows: Vec<AnyElement> = if shown.is_empty() {
                    vec![div()
                        .px_3()
                        .py_2()
                        .tw_sm()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("No models match."))
                        .into_any_element()]
                } else {
                    shown
                        .into_iter()
                        .map(|(id, name)| {
                            v_flex()
                                .min_w_0()
                                .px_3()
                                .py_2()
                                .tw_sm()
                                .child(div().truncate().child(name.clone()))
                                .when(name != id, |d| {
                                    d.child(
                                        layout::code(id.clone(), cx)
                                            .truncate()
                                            .tw_xs()
                                            .text_color(theme.muted_foreground),
                                    )
                                })
                                .into_any_element()
                        })
                        .collect()
                };
                let divider = theme.border.opacity(0.6);
                v_flex()
                    .gap_2()
                    .children(search.as_ref().map(|s| secret_fields::input(s, false, false, cx)))
                    .child(
                        v_flex()
                            .id("text-generator-model-list")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme.border)
                            .children(rows.into_iter().enumerate().map(|(index, row)| {
                                div()
                                    .when(index > 0, |d| d.border_t_1().border_color(divider))
                                    .child(row)
                            })),
                    )
                    .into_any_element()
            }
        };
        let refresh_id = id.clone();
        Some(
            dialog::popup("text-generator-models-popup", 448., cx)
                .child(secret_fields::header(
                    t_with("{name} models", &[("name", &name)]),
                    Some(div().child(description).into_any_element()),
                    None,
                    cx,
                ))
                .child(secret_fields::panel().child(body))
                .child(
                    secret_fields::bare_footer()
                        .child(
                            dialog::button_with(
                                "text-generator-models-refresh",
                                Some(Lucide::RefreshCw),
                                t_jsx("Refresh"),
                                Variant::Outline,
                                !refreshing,
                                cx,
                            )
                            .when(!refreshing, |b| {
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.refresh_generator_models(&refresh_id, cx)
                                }))
                            }),
                        )
                        .child(
                            dialog::button("text-generator-models-done", None, t_jsx("Done"), Variant::Primary, cx)
                                .on_click(cx.listener(|this, _, window, cx| close_viewing(this, window, cx))),
                        ),
                )
                .child(
                    dialog::close_button("text-generator-models-close", cx)
                        .on_click(cx.listener(|this, _, window, cx| close_viewing(this, window, cx))),
                )
                .into_any_element(),
        )
    }

    /// `refreshTextGeneratorModels`: asks the API again, skipping the server's cache.
    fn refresh_generator_models(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(viewing) = self.providers.text_generators.viewing.as_mut() else {
            return;
        };
        viewing.refreshing = true;
        let name = display_name(&viewing.config);
        let reply = self.stores.client.call_with_reply(
            "server.listTextGeneratorModels",
            json!({"id": id, "refresh": true}),
        );
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                if let Some(viewing) = &mut this.providers.text_generators.viewing {
                    viewing.refreshing = false;
                }
                this.reread_generator_models(&id);
                let error = match result {
                    Ok(Ok(_)) => None,
                    Ok(Err(error)) => Some(error),
                    Err(error) => Some(error.to_string()),
                };
                if let Some(error) = error {
                    this.stores.show_toast(
                        crate::model::toast::Toast::error(t_with("Couldn't load {name} models", &[("name", &name)]))
                            .description(error),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// `WizardSteps`: Connect, then Use it. Only finished steps can be revisited.
fn wizard_steps(current: usize, cx: &mut Context<SettingsView>) -> AnyElement {
    let theme = cx.theme().clone();
    let dark = theme.is_dark();
    let card = crate::theme::extra(cx).card;
    let ring = if dark {
        white().opacity(0.05)
    } else {
        black().opacity(0.05)
    };
    let steps = [t_ctx("Connect", "wizard step"), t("Use it")].into_iter().enumerate().map(|(index, label)| {
        let done = index < current;
        let active = index == current;
        let circle = div()
            .size(px(20.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .tw(14., 20.)
            .font_weight(FontWeight::MEDIUM)
            .map(|d| {
                if done {
                    d.bg(theme.primary)
                        .border_color(theme.primary)
                        .text_color(theme.primary_foreground)
                        .child(lucide(Lucide::Check).size(px(16.)))
                } else if active {
                    d.bg(theme.background.blend(theme.primary.opacity(0.1)))
                        .border_color(theme.primary.opacity(0.3))
                        .text_color(theme.primary)
                        .child((index + 1).to_string())
                } else {
                    d.bg(if dark { white().opacity(0.05) } else { card })
                        .border_color(if dark {
                            white().opacity(0.1)
                        } else {
                            black().opacity(0.1)
                        })
                        .text_color(theme.muted_foreground)
                        .child((index + 1).to_string())
                }
            });
        h_flex()
            .id(SharedString::from(format!("text-generator-step-{index}")))
            .flex_1()
            .min_w_0()
            .gap_2()
            .rounded(px(8.))
            .border_1()
            .border_color(if active { ring } else { transparent_black() })
            .px(px(10.))
            .py_2()
            .when(active, |d| d.bg(card).when(!dark, |d| d.shadow(kit::shadow_xs())))
            .when(done, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(card))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(wizard) = &mut this.providers.text_generators.wizard {
                            wizard.step = index;
                        }
                        cx.notify();
                    }))
            })
            .child(circle)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    })
                    .child(label),
            )
    });
    h_flex()
        .gap_1()
        .rounded(px(12.))
        .bg(if dark {
            white().opacity(0.04)
        } else {
            theme.background
        })
        .border_1()
        .border_color(ring)
        .p_1()
        .children(steps)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{brand, display_name, next_id, valid_base_url};
    use serde_json::json;

    #[test]
    fn generators_name_and_brand_their_service() {
        assert_eq!(
            display_name(&json!({"kind": "openaiCompatible", "baseUrl": "https://api.openai.com/v1"})),
            "OpenAI"
        );
        assert_eq!(
            display_name(&json!({"kind": "openaiCompatible", "baseUrl": "http://localhost:11434/v1"})),
            "localhost:11434"
        );
        assert_eq!(display_name(&json!({"label": "Mine", "baseUrl": "x"})), "Mine");
        assert_eq!(brand("openaiCompatible", "http://localhost:11434/v1"), "ollama");
        assert_eq!(brand("openaiCompatible", "https://openrouter.ai/api/v1"), "openrouter");
        assert_eq!(brand("anthropic", ""), "anthropic");
        assert_eq!(brand("openaiCompatible", "https://llm.example.com/v1"), "openaiCompatible");
    }

    #[test]
    fn new_ids_skip_every_taken_name() {
        let settings = json!({"providerInstances": {"openai": {}}, "textGenerators": {"openai-2": {}}});
        assert_eq!(next_id("openai", &settings, &[]), "openai-3");
        assert_eq!(next_id("codex", &json!({}), &[]), "codex-2");
        assert_eq!(next_id("custom", &json!({}), &["custom".into()]), "custom-2");
    }

    #[test]
    fn base_urls_are_plain_http_endpoints() {
        assert!(valid_base_url("https://api.openai.com/v1"));
        assert!(!valid_base_url("https://key@api.openai.com/v1"));
        assert!(!valid_base_url("https://api.openai.com/v1?x=1"));
        assert!(!valid_base_url("api.openai.com"));
        assert!(!valid_base_url(""));
    }
}
