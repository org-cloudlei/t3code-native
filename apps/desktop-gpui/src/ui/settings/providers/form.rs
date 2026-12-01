//! The provider settings form (`ProviderSettingsForm.tsx` at `variant="settings"`), the local
//! ACP command's arguments, a driver's dedicated variables and the generic Variables list
//! (`ProviderInstanceCard.tsx`), and `SecretSourceInput.tsx`, which lets a secret come from a
//! configured 1Password account instead of being typed in.
//!
//! The parts are free functions over a [`FormHost`], so Settings and the Add provider dialog
//! both render them with their own state.

use super::drafts::{DraftOptions, Drafts};
use super::drivers::{self, Control, Driver, EnvField, Field};
use crate::i18n::t_jsx;
use super::layout;
use crate::i18n::{t, t_ctx, t_with};
use crate::model::str_field;
use crate::state::Stores;
use crate::ui::popup;
use crate::ui::settings::kit;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::rc::Rc;

/// A new config (`None` drops it).
pub type ConfigChange = Rc<dyn Fn(Option<Value>, &mut App)>;
/// A new environment variable list.
pub type EnvChange = Rc<dyn Fn(Vec<Value>, &mut App)>;
/// A typed value committed from a field.
pub type TextCommit = Rc<dyn Fn(String, &mut App)>;
/// A secret reference picked, or `None` to clear it.
pub type SecretChange = Rc<dyn Fn(Option<Value>, &mut App)>;
type SourcePick = Rc<dyn Fn(Option<String>, &mut App)>;

/// The view whose [`FormState`] the form's buttons change.
pub struct FormHost<T: 'static> {
    pub view: WeakEntity<T>,
    pub state: fn(&mut T) -> &mut FormState,
}

impl<T: 'static> Clone for FormHost<T> {
    fn clone(&self) -> Self {
        Self {
            view: self.view.clone(),
            state: self.state,
        }
    }
}

impl<T: 'static> FormHost<T> {
    fn update(&self, cx: &mut App, f: impl FnOnce(&mut FormState)) {
        let state = self.state;
        let _ = self.view.update(cx, |this, cx| {
            f(state(this));
            cx.notify();
        });
    }
}

#[derive(Default)]
pub struct FormState {
    env: HashMap<String, RowsDraft<EnvRow>>,
    args: HashMap<String, RowsDraft<String>>,
    secrets: HashMap<String, SecretField>,
    next_id: u64,
}

/// `RowsDraft`: editable rows seeded from a value, reseeded when it changes from outside.
struct RowsDraft<R> {
    rows: Vec<(String, R)>,
    seen: Value,
    last_published: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
struct EnvRow {
    name: String,
    /// A string, or a `SecretReference`.
    value: Value,
    sensitive: bool,
    redacted: Option<bool>,
}

#[derive(Default)]
struct SecretField {
    /// A provider picked here, applied once a reference for it is committed.
    pending: Option<String>,
    check: Option<(String, Check)>,
}

#[derive(Clone)]
enum Check {
    Checking,
    Resolved,
    Failed(String),
}

impl FormState {
    fn id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}{}", self.next_id)
    }
}

/// `SecretSource`: a configured secret provider a setting can point at.
#[derive(Clone, Debug)]
pub struct SecretSource {
    pub id: String,
    pub label: String,
}

/// `useSecretSources`: empty unless the server reads secret references.
pub fn secret_sources(stores: &Stores, cx: &App) -> Vec<SecretSource> {
    secret_sources_in(&stores.config.read(cx).config)
}

/// [`secret_sources`] for one environment's config.
pub fn secret_sources_in(config: &crate::model::config::ServerConfig) -> Vec<SecretSource> {
    let supported = config
        .raw
        .pointer("/featureFlags/secretProviders")
        .and_then(Value::as_bool)
        == Some(true)
        && config.raw.get("secretReferences").and_then(Value::as_bool) == Some(true);
    if !supported {
        return Vec::new();
    }
    config
        .settings
        .get("secretProviders")
        .and_then(Value::as_object)
        .map(|providers| {
            providers
                .iter()
                .filter(|(_, p)| {
                    str_field(p, "kind") == Some("one_password")
                        && p.pointer("/config/account")
                            .and_then(Value::as_str)
                            .is_some_and(valid_account)
                })
                .map(|(id, p)| SecretSource {
                    id: id.clone(),
                    label: str_field(p, "label").unwrap_or(id).to_owned(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `OnePasswordAccount`.
pub fn valid_account(account: &str) -> bool {
    account.len() <= 253
        && account.starts_with(|c: char| c.is_ascii_alphanumeric())
        && account
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The 1Password definition's `isReference`: `op://vault/item/field`, optionally a section,
/// and one query attribute.
pub fn is_one_password_reference(reference: &str) -> bool {
    if reference.len() > 1024 {
        return false;
    }
    let Some(rest) = reference.strip_prefix("op://") else {
        return false;
    };
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (rest, None),
    };
    let name = |part: &str| {
        let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
        !part.is_empty()
            && part.starts_with(ok)
            && part.ends_with(ok)
            && part.chars().all(|c| ok(c) || c == ' ')
    };
    let parts: Vec<&str> = path.split('/').collect();
    let query_ok = query.is_none_or(|q| {
        q.split_once('=').is_some_and(|(key, value)| {
            !key.is_empty()
                && key.chars().all(|c| c.is_ascii_lowercase() || c == '-')
                && !value.is_empty()
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        })
    });
    (3..=4).contains(&parts.len()) && parts.iter().all(|p| name(p)) && query_ok
}

fn is_reference(value: &Value) -> bool {
    value.is_object() && str_field(value, "provider").is_some() && str_field(value, "reference").is_some()
}

/// A `size="sm"` text field that grows to fill its row.
pub fn sm_input(state: &Entity<InputState>, mono: bool, invalid: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let frame = div()
        .flex_1()
        .min_w_0()
        .rounded(px(8.))
        .border_1()
        .border_color(if invalid {
            theme.danger.opacity(0.36)
        } else {
            theme.input
        })
        .bg(layout::control_bg(cx))
        .shadow(kit::shadow_xs());
    crate::ui::widgets::input_focus_ring(frame, &state.read(cx).focus_handle(cx), cx).child(
        Input::new(state)
            .appearance(false)
            .h(px(26.))
            .px(px(9.))
            .py_0()
            .text_size(px(14.))
            .when(mono, |i| i.font_family(theme.mono_font_family.clone())),
    )
}

/// `SecretInput`: a password field whose saved value never shows.
#[allow(clippy::too_many_arguments)]
fn secret_input(
    drafts: &mut Drafts,
    key: String,
    configured: bool,
    placeholder: Option<&str>,
    mono: bool,
    on_commit: TextCommit,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let placeholder = if configured {
        t("Stored secret, enter a new value to replace")
    } else {
        placeholder.map_or_else(|| t("Not set"), str::to_owned)
    };
    let state = drafts.input(
        key,
        "",
        &placeholder,
        DraftOptions {
            masked: true,
            ..Default::default()
        },
        window,
        cx,
        move |next, _, cx| {
            if !(configured && next.is_empty()) {
                on_commit(next, cx);
            }
            true
        },
    );
    sm_input(&state, mono, false, cx).into_any_element()
}

/// What `SecretSourceInput` places: the source picker, if there is anything to pick, and the
/// value or reference field.
pub struct SecretParts {
    pub source: Option<AnyElement>,
    pub value: AnyElement,
}

pub struct SecretSpec<'a> {
    pub key: String,
    pub label: &'a str,
    /// A typed string, or a `SecretReference`.
    pub value: &'a Value,
    pub configured: bool,
    pub placeholder: Option<&'a str>,
    pub mono: bool,
    pub on_commit: TextCommit,
    pub on_secret: SecretChange,
}

/// `SecretSourceInput`.
#[allow(clippy::too_many_arguments)]
pub fn secret_source_input<T: 'static>(
    host: &FormHost<T>,
    drafts: &mut Drafts,
    state: &mut FormState,
    sources: &[SecretSource],
    stores: &Stores,
    spec: SecretSpec,
    window: &mut Window,
    cx: &mut App,
) -> SecretParts {
    let theme = cx.theme().clone();
    let field = state.secrets.entry(spec.key.clone()).or_default();
    let secret = is_reference(spec.value).then(|| spec.value.clone());
    let provider = field
        .pending
        .clone()
        .or_else(|| secret.as_ref().and_then(|s| str_field(s, "provider")).map(str::to_owned));
    let reference = secret
        .as_ref()
        .filter(|s| str_field(s, "provider") == provider.as_deref())
        .and_then(|s| str_field(s, "reference"))
        .unwrap_or_default()
        .to_owned();
    let source = (!(sources.is_empty() && provider.is_none())).then(|| {
        let host = host.clone();
        let (key, on_secret) = (spec.key.clone(), spec.on_secret.clone());
        let saved = secret
            .as_ref()
            .and_then(|s| str_field(s, "provider"))
            .map(str::to_owned);
        source_select(
            SharedString::from(format!("{}-source", spec.key)),
            provider.clone(),
            sources,
            Rc::new(move |next: Option<String>, cx: &mut App| {
                let saved = saved.clone();
                let on_secret = on_secret.clone();
                let key = key.clone();
                let clear = next.is_none() && saved.is_some();
                host.update(cx, |state| {
                    let field = state.secrets.entry(key).or_default();
                    field.pending = match &next {
                        Some(next) if Some(next) != saved.as_ref() => Some(next.clone()),
                        _ => None,
                    };
                });
                if clear {
                    on_secret(None, cx);
                }
            }),
            cx,
        )
        .into_any_element()
    });
    let value = match provider.clone() {
        None => secret_input(
            drafts,
            format!("{}-value", spec.key),
            spec.configured,
            spec.placeholder,
            spec.mono,
            spec.on_commit.clone(),
            window,
            cx,
        ),
        Some(provider) => {
            let reference_key = format!("{}-reference-{provider}", spec.key);
            let pending = field.pending.is_some();
            let had_secret = secret.is_some();
            let (host_commit, key) = (host.clone(), spec.key.clone());
            let on_secret = spec.on_secret.clone();
            let commit_provider = provider.clone();
            let input = drafts.input(
                reference_key.clone(),
                &reference,
                "op://vault/item/field",
                DraftOptions::default(),
                window,
                cx,
                move |next, _, cx| {
                    let next = next.trim().to_owned();
                    if next.is_empty() {
                        if !pending && had_secret {
                            on_secret(None, cx);
                        }
                        return true;
                    }
                    if !is_one_password_reference(&next) {
                        return false;
                    }
                    let key = key.clone();
                    host_commit.update(cx, |state| {
                        state.secrets.entry(key).or_default().pending = None;
                    });
                    on_secret(Some(json!({"provider": commit_provider, "reference": next})), cx);
                    true
                },
            );
            let rejected = drafts.rejected(&reference_key);
            let check = (secret.is_some() && !pending && !rejected).then(|| {
                check_button(host, field, stores, &spec.key, secret.clone().unwrap(), spec.label, cx)
            });
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    h_flex()
                        .min_w_0()
                        .gap(px(6.))
                        .child(sm_input(&input, true, rejected, cx))
                        .children(check.flatten()),
                )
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
                .into_any_element()
        }
    };
    SecretParts { source, value }
}

/// `SecretSourceInput` in its own row layout: the picker before the field.
pub fn secret_source_row(parts: SecretParts) -> AnyElement {
    match parts.source {
        None => parts.value,
        Some(source) => h_flex()
            .flex_1()
            .min_w_0()
            .items_start()
            .gap(px(6.))
            .child(source)
            .child(parts.value)
            .into_any_element(),
    }
}

/// `SecretSourceSelect`: Value, or one of the configured secret providers.
fn source_select(
    id: SharedString,
    value: Option<String>,
    sources: &[SecretSource],
    on_pick: SourcePick,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme().clone();
    let known = value.is_none() || sources.iter().any(|s| Some(&s.id) == value.as_ref());
    let icon = |kind: u8| -> AnyElement {
        match kind {
            0 => lucide(Lucide::Type).size(px(14.)).flex_none().into_any_element(),
            1 => Icon::empty()
                .path("app-icons/OnePassword.svg")
                .size(px(14.))
                .flex_none()
                .into_any_element(),
            _ => lucide(Lucide::KeyRound).size(px(14.)).flex_none().into_any_element(),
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
        .bg(layout::control_bg(cx))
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
    items.extend(sources.iter().map(|s| (Some(s.id.clone()), s.label.clone(), 1)));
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
            popup::surface(cx)
                .min_w(px(160.))
                .p_1()
                .children(items.iter().enumerate().map(|(index, (item, label, kind))| {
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
                }))
        })
}

/// `SecretCheckButton`: asks the server to resolve the committed reference.
fn check_button<T: 'static>(
    host: &FormHost<T>,
    field: &SecretField,
    stores: &Stores,
    key: &str,
    secret: Value,
    label: &str,
    cx: &App,
) -> Option<AnyElement> {
    let config = &stores.config.read(cx).config;
    if !config.capability("secretSourceCheck") {
        return None;
    }
    let theme = cx.theme().clone();
    let extra = crate::theme::extra(cx);
    let secret_key = format!(
        "{}\u{0}{}",
        str_field(&secret, "provider").unwrap_or_default(),
        str_field(&secret, "reference").unwrap_or_default()
    );
    let state = field
        .check
        .as_ref()
        .filter(|(k, _)| *k == secret_key)
        .map(|(_, s)| s.clone());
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
    let checking = matches!(state, Some(Check::Checking));
    let (host, stores, key) = (host.clone(), stores.clone(), key.to_owned());
    let _ = label;
    let (accent, foreground) = (theme.accent, theme.foreground);
    Some(
        div()
            .id(SharedString::from(format!("{key}-check")))
            .size(px(20.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .text_color(theme.muted_foreground)
            .when(!checking, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(accent).text_color(foreground))
            })
            .when(checking, |d| d.opacity(0.64))
            .child(icon)
            .tooltip(tip(description))
            .when(!checking, |d| {
                d.on_click(move |_, _, cx| {
                    let key = key.clone();
                    let secret_key = secret_key.clone();
                    host.update(cx, |state| {
                        state.secrets.entry(key.clone()).or_default().check =
                            Some((secret_key.clone(), Check::Checking));
                    });
                    let reply = stores
                        .client
                        .call_with_reply("server.checkSecretSource", json!({"source": secret}));
                    let host = host.clone();
                    cx.spawn(async move |cx| {
                        let result = reply.recv().await;
                        let next = match result {
                            Ok(Ok(value)) if str_field(&value, "_tag") == Some("Resolved") => {
                                Check::Resolved
                            }
                            Ok(Ok(value)) => Check::Failed(
                                str_field(&value, "detail")
                                    .unwrap_or("Could not resolve the secret")
                                    .to_owned(),
                            ),
                            _ => Check::Failed(t("Could not reach the server")),
                        };
                        cx.update(|cx| {
                            host.update(cx, |state| {
                                let field = state.secrets.entry(key).or_default();
                                if matches!(&field.check, Some((k, Check::Checking)) if *k == secret_key)
                                {
                                    field.check = Some((secret_key, next));
                                }
                            })
                        });
                    })
                    .detach();
                })
            })
            .into_any_element(),
    )
}

/// One `ProviderSettingsFieldRow` at `variant="settings"`, for each field the config shows.
#[allow(clippy::too_many_arguments)]
pub fn settings_form<T: 'static>(
    host: &FormHost<T>,
    drafts: &mut Drafts,
    state: &mut FormState,
    stores: &Stores,
    prefix: &str,
    driver: &Driver,
    config: Option<&Value>,
    on_change: ConfigChange,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let empty = json!({});
    let shown = config.unwrap_or(&empty);
    let fields = drivers::fields(driver, Some(shown));
    let sources = secret_sources(stores, cx);
    let mut rows: Vec<AnyElement> = fields
        .iter()
        .map(|field| {
            field_row(
                host, drafts, state, stores, &sources, prefix, field, config, on_change.clone(), window,
                cx,
            )
        })
        .collect();
    if driver.kind == "acpRegistry" && drivers::raw_string(config, "source") == "local" {
        rows.push(command_arguments(
            host,
            drafts,
            state,
            prefix,
            config,
            on_change,
            window,
            cx,
        ));
    }
    rows
}

#[allow(clippy::too_many_arguments)]
fn field_row<T: 'static>(
    host: &FormHost<T>,
    drafts: &mut Drafts,
    state: &mut FormState,
    stores: &Stores,
    sources: &[SecretSource],
    prefix: &str,
    field: &Field,
    config: Option<&Value>,
    on_change: ConfigChange,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let id = format!("{prefix}-{}", field.key);
    let owned_config = config.cloned();
    let field_copy = *field;
    let control: AnyElement = match field.control {
        Control::Select => {
            let fallback = field.options.first().map(|(v, _)| *v).unwrap_or_default();
            let on_change = on_change.clone();
            kit::select(
                SharedString::from(id.clone()),
                field
                    .options
                    .iter()
                    .map(|(value, label)| kit::choice(*value, drivers::field_text(label)))
                    .collect(),
                drivers::select_value(config, field),
                move |next, _, cx| {
                    let value = if next.as_ref() == fallback { "" } else { next.as_ref() };
                    on_change(drivers::config_with_text(owned_config.as_ref(), &field_copy, value), cx);
                },
            )
            .width(224.)
            .menu_width(224.)
            .into_any_element()
        }
        _ if field.accepts_reference || field.secret => {
            let saved = config.and_then(|c| c.get(field.key)).cloned().unwrap_or(Value::Null);
            let reference = is_reference(&saved);
            let configured = reference || saved.as_str().is_some_and(|s| !s.is_empty());
            let (commit_change, secret_change, clear_change) =
                (on_change.clone(), on_change.clone(), on_change.clone());
            let (commit_config, secret_config, clear_config) =
                (owned_config.clone(), owned_config.clone(), owned_config.clone());
            let empty = Value::String(String::new());
            let placeholder = field.placeholder.map(drivers::field_text);
            let parts = secret_source_input(
                host,
                drafts,
                state,
                sources,
                stores,
                SecretSpec {
                    key: id.clone(),
                    label: field.label,
                    value: if reference { &saved } else { &empty },
                    configured: !reference && configured,
                    placeholder: placeholder.as_deref(),
                    mono: false,
                    on_commit: Rc::new(move |next, cx| {
                        commit_change(
                            drivers::config_with_text(commit_config.as_ref(), &field_copy, &next),
                            cx,
                        )
                    }),
                    on_secret: Rc::new(move |secret, cx| {
                        secret_change(
                            match secret {
                                Some(secret) => Some(drivers::config_with_reference(
                                    secret_config.as_ref(),
                                    &field_copy,
                                    secret,
                                )),
                                None => drivers::config_with_text(secret_config.as_ref(), &field_copy, ""),
                            },
                            cx,
                        )
                    }),
                },
                window,
                cx,
            );
            h_flex()
                .w(px(if field.accepts_reference { 320. } else { 224. }))
                .min_w_0()
                .items_start()
                .gap_2()
                .child(secret_source_row(parts))
                .when(configured, |d| {
                    d.child(
                        layout::ghost_destructive_icon(
                            SharedString::from(format!("{id}-clear")),
                            Lucide::X,
                            28.,
                            14.,
                            cx,
                        )
                        .tooltip(tip(t_with("Clear {field}", &[("field", &drivers::field_text(field_copy.label))])))
                        .on_click(move |_, _, cx| {
                            clear_change(
                                drivers::config_with_text(clear_config.as_ref(), &field_copy, ""),
                                cx,
                            )
                        }),
                    )
                })
                .into_any_element()
        }
        _ => {
            let value = drivers::raw_string(config, field.key).to_owned();
            let on_change = on_change.clone();
            let input = drafts.input(
                id.clone(),
                &value,
                &field.placeholder.map(drivers::field_text).unwrap_or_default(),
                DraftOptions {
                    masked: field.control == Control::Password,
                    ..Default::default()
                },
                window,
                cx,
                move |next, _, cx| {
                    let clears = !field_copy.persist_empty && next.trim().is_empty();
                    if !clears && field_copy.accepts.is_some_and(|accepts| !accepts(&next)) {
                        return false;
                    }
                    on_change(drivers::config_with_text(owned_config.as_ref(), &field_copy, &next), cx);
                    true
                },
            );
            let rejected = drafts.rejected(&id);
            v_flex()
                .w(px(224.))
                .gap_1()
                .child(h_flex().w_full().child(sm_input(&input, false, rejected, cx)))
                .when(rejected, |d| {
                    d.child(
                        div()
                            .tw_2xs()
                            .text_color(theme.danger)
                            .child(t_jsx("Enter a valid value. It was not saved.")),
                    )
                })
                .into_any_element()
        }
    };
    let mut row = kit::row(id, drivers::field_text(field.label)).control(control);
    if let Some(description) = field.description {
        row = row.desc(super::super::panes::pretty(drivers::field_text(description)));
    }
    row.into_any_element()
}

/// `ProviderCommandArguments`: one literal argument per row.
#[allow(clippy::too_many_arguments)]
fn command_arguments<T: 'static>(
    host: &FormHost<T>,
    drafts: &mut Drafts,
    state: &mut FormState,
    prefix: &str,
    config: Option<&Value>,
    on_change: ConfigChange,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let args: Vec<String> = config
        .and_then(|c| c.get("commandArgs"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default();
    let incoming = json!(args);
    let key = format!("{prefix}-args");
    let fresh = |state: &mut FormState, args: &[String]| -> Vec<(String, String)> {
        args.iter()
            .map(|a| (state.id("provider-argument-"), a.clone()))
            .collect()
    };
    if !state.args.contains_key(&key) {
        let rows = fresh(state, &args);
        state.args.insert(
            key.clone(),
            RowsDraft {
                rows,
                seen: incoming.clone(),
                last_published: None,
            },
        );
    }
    let reseed = {
        let draft = &state.args[&key];
        draft.seen != incoming && draft.last_published.as_ref() != Some(&incoming)
    };
    if reseed {
        let rows = fresh(state, &args);
        let draft = state.args.get_mut(&key).unwrap();
        draft.rows = rows;
    }
    let draft = state.args.get_mut(&key).unwrap();
    if draft.seen != incoming {
        draft.seen = incoming;
        draft.last_published = None;
    }
    let rows = draft.rows.clone();
    let publish = {
        let (host, key, config, on_change) = (host.clone(), key.clone(), config.cloned(), on_change.clone());
        Rc::new(move |rows: Vec<(String, String)>, cx: &mut App| {
            let next: Vec<String> = rows.iter().map(|(_, v)| v.clone()).collect();
            let key = key.clone();
            let published = json!(next);
            host.update(cx, |state| {
                if let Some(draft) = state.args.get_mut(&key) {
                    draft.rows = rows;
                    draft.last_published = Some(published);
                }
            });
            let mut base = config.clone().filter(|c| c.is_object()).unwrap_or(json!({}));
            base["commandArgs"] = json!(next);
            on_change(Some(base), cx);
        })
    };
    let add = {
        let (publish, rows, host) = (publish.clone(), rows.clone(), host.clone());
        let _ = host;
        let id = state.id("provider-argument-");
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let mut next = rows.clone();
            next.push((id.clone(), String::new()));
            publish(next, cx);
        }
    };
    let mut list = Vec::new();
    for (index, (id, value)) in rows.iter().enumerate() {
        let (publish_edit, rows_edit, row_id) = (publish.clone(), rows.clone(), id.clone());
        let input = drafts.input(
            format!("{key}-{id}"),
            value,
            "",
            DraftOptions::default(),
            window,
            cx,
            move |next, _, cx| {
                let rows = rows_edit
                    .iter()
                    .map(|(id, v)| (id.clone(), if *id == row_id { next.clone() } else { v.clone() }))
                    .collect();
                publish_edit(rows, cx);
                true
            },
        );
        let (publish_remove, rows_remove, remove_id) = (publish.clone(), rows.clone(), id.clone());
        list.push(
            h_flex()
                .min_w_0()
                .gap(px(6.))
                .child(sm_input(&input, true, false, cx))
                .child(
                    layout::ghost_destructive_icon(
                        SharedString::from(format!("{key}-remove-{index}")),
                        Lucide::X,
                        20.,
                        12.,
                        cx,
                    )
                    .tooltip(tip(t_with("Remove argument {number}", &[("number", &crate::i18n::number(index + 1))])))
                    .on_click(move |_, _, cx| {
                        let rows = rows_remove
                            .iter()
                            .filter(|(id, _)| *id != remove_id)
                            .cloned()
                            .collect();
                        publish_remove(rows, cx);
                    }),
                )
                .into_any_element(),
        );
    }
    kit::row(format!("{prefix}-arguments"), t("Arguments"))
        .desc(t("One literal argument per row, in launch order."))
        .control(
            kit::outline_button(
                SharedString::from(format!("{prefix}-add-argument")),
                Some(Lucide::Plus),
                t_jsx("Add argument"),
                true,
                cx,
            )
            .on_click(add),
        )
        .when(!list.is_empty(), |row| {
            row.child(v_flex().mt_3().min_w_0().gap_2().pb_2().children(list))
        })
        .into_any_element()
}

fn env_variable(environment: &[Value], name: &str) -> Option<Value> {
    environment
        .iter()
        .find(|v| str_field(v, "name") == Some(name))
        .cloned()
}

/// `ProviderEnvironmentFieldRow`s: a driver's dedicated variables, such as `CURSOR_API_KEY`.
#[allow(clippy::too_many_arguments)]
pub fn env_field_rows<T: 'static>(
    host: &FormHost<T>,
    drafts: &mut Drafts,
    state: &mut FormState,
    stores: &Stores,
    prefix: &str,
    fields: &[EnvField],
    environment: &[Value],
    on_change: EnvChange,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let sources = secret_sources(stores, cx);
    fields
        .iter()
        .map(|field| {
            let id = format!("{prefix}-environment-{}", field.name);
            let variable = env_variable(environment, field.name);
            let redacted = variable
                .as_ref()
                .and_then(|v| v.get("valueRedacted"))
                .and_then(Value::as_bool)
                == Some(true);
            let value = if redacted {
                Value::String(String::new())
            } else {
                variable
                    .as_ref()
                    .and_then(|v| v.get("value"))
                    .cloned()
                    .unwrap_or(Value::String(String::new()))
            };
            let name = field.name;
            let others = |environment: &[Value]| -> Vec<Value> {
                environment
                    .iter()
                    .filter(|v| str_field(v, "name") != Some(name))
                    .cloned()
                    .collect()
            };
            let (commit_env, secret_env, clear_env) =
                (environment.to_vec(), environment.to_vec(), environment.to_vec());
            let (commit_change, secret_change, clear_change) =
                (on_change.clone(), on_change.clone(), on_change.clone());
            let parts = secret_source_input(
                host,
                drafts,
                state,
                &sources,
                stores,
                SecretSpec {
                    key: id.clone(),
                    label: field.label,
                    value: &value,
                    configured: redacted,
                    placeholder: Some(field.placeholder),
                    mono: false,
                    on_commit: Rc::new(move |next, cx| {
                        let trimmed = next.trim().to_owned();
                        let mut env: Vec<Value> = Vec::new();
                        let mut found = false;
                        for variable in &commit_env {
                            if str_field(variable, "name") != Some(name) {
                                env.push(variable.clone());
                                continue;
                            }
                            found = true;
                            if !trimmed.is_empty() {
                                env.push(json!({"name": name, "value": trimmed, "sensitive": true}));
                            }
                        }
                        if !found && !trimmed.is_empty() {
                            env.push(json!({"name": name, "value": trimmed, "sensitive": true}));
                        }
                        commit_change(env, cx);
                    }),
                    on_secret: Rc::new(move |secret, cx| {
                        let mut env = others(&secret_env);
                        if let Some(secret) = secret {
                            env.push(json!({"name": name, "value": secret, "sensitive": true}));
                        }
                        secret_change(env, cx);
                    }),
                },
                window,
                cx,
            );
            let clear = variable.is_some().then(|| {
                layout::ghost_destructive_icon(
                    SharedString::from(format!("{id}-clear")),
                    Lucide::X,
                    28.,
                    14.,
                    cx,
                )
                .tooltip(tip(t_with("Clear {field}", &[("field", field.label)])))
                .on_click(move |_, _, cx| {
                    let env = clear_env
                        .iter()
                        .filter(|v| str_field(v, "name") != Some(name))
                        .cloned()
                        .collect();
                    clear_change(env, cx);
                })
            });
            kit::row(id, field.label)
                .desc(super::super::panes::pretty(field.description))
                .control(
                    h_flex()
                        .w(px(224.))
                        .min_w_0()
                        .gap_2()
                        .child(secret_source_row(parts))
                        .children(clear),
                )
                .into_any_element()
        })
        .collect()
}

fn env_rows_of(state: &mut FormState, environment: &Value) -> Vec<(String, EnvRow)> {
    environment
        .as_array()
        .map(|list| {
            list.iter()
                .enumerate()
                .map(|(index, v)| {
                    (
                        format!("{index}:{}", str_field(v, "name").unwrap_or_default()),
                        EnvRow {
                            name: str_field(v, "name").unwrap_or_default().to_owned(),
                            value: v.get("value").cloned().unwrap_or(json!("")),
                            sensitive: v.get("sensitive").and_then(Value::as_bool).unwrap_or(true),
                            redacted: v.get("valueRedacted").and_then(Value::as_bool),
                        },
                    )
                })
                .collect()
        })
        .unwrap_or_else(|| {
            let _ = state;
            Vec::new()
        })
}

fn valid_env_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `environmentRowBlocksPublish`: an untouched new row is skipped; any other row with a bad
/// name holds back every edit.
fn blocks_publish(row: &EnvRow) -> bool {
    let name = row.name.trim();
    if valid_env_name(name) {
        return false;
    }
    !name.is_empty() || row.value != json!("") || !row.sensitive || row.redacted.is_some()
}

fn published(rows: &[(String, EnvRow)]) -> Option<Vec<Value>> {
    let mut out = Vec::new();
    for (_, row) in rows {
        if blocks_publish(row) {
            return None;
        }
        let name = row.name.trim();
        if !valid_env_name(name) {
            continue;
        }
        let mut variable = json!({"name": name, "value": row.value, "sensitive": row.sensitive});
        if let Some(redacted) = row.redacted {
            variable["valueRedacted"] = json!(redacted);
        }
        out.push(variable);
    }
    Some(out)
}

/// `ProviderEnvironmentSection`: the generic Variables list.
#[allow(clippy::too_many_arguments)]
pub fn env_section<T: 'static>(
    host: &FormHost<T>,
    drafts: &mut Drafts,
    state: &mut FormState,
    stores: &Stores,
    key: &str,
    environment: &[Value],
    on_change: EnvChange,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let incoming = Value::Array(environment.to_vec());
    if !state.env.contains_key(key) {
        let rows = env_rows_of(state, &incoming);
        state.env.insert(
            key.to_owned(),
            RowsDraft {
                rows,
                seen: incoming.clone(),
                last_published: None,
            },
        );
    }
    let changed = state.env[key].seen != incoming;
    if changed {
        let echo = state.env[key].last_published.as_ref() == Some(&incoming);
        let mut rows = if echo {
            state.env[key].rows.clone()
        } else {
            env_rows_of(state, &incoming)
        };
        if !echo {
            // Keep rows the server never acknowledged, even across an external reseed.
            let acknowledged: Vec<String> = state.env[key]
                .seen
                .as_array()
                .map(|l| l.iter().filter_map(|v| str_field(v, "name")).map(str::to_owned).collect())
                .unwrap_or_default();
            let unpublished: Vec<(String, EnvRow)> = state.env[key]
                .rows
                .iter()
                .filter(|(id, row)| {
                    id.starts_with("provider-env-")
                        && !acknowledged.contains(&row.name)
                        && !rows.iter().any(|(_, incoming)| incoming.name == row.name)
                })
                .cloned()
                .collect();
            rows.extend(unpublished);
        }
        let draft = state.env.get_mut(key).unwrap();
        draft.rows = rows;
        draft.seen = incoming;
        draft.last_published = None;
    }
    let rows = state.env[key].rows.clone();
    let sources = secret_sources(stores, cx);
    let set_rows = {
        let (host, key) = (host.clone(), key.to_owned());
        Rc::new(move |rows: Vec<(String, EnvRow)>, cx: &mut App| {
            let key = key.clone();
            host.update(cx, |state| {
                if let Some(draft) = state.env.get_mut(&key) {
                    draft.rows = rows;
                }
            });
        })
    };
    let publish = {
        let (host, key, on_change, set_rows) =
            (host.clone(), key.to_owned(), on_change.clone(), set_rows.clone());
        Rc::new(move |rows: Vec<(String, EnvRow)>, cx: &mut App| {
            set_rows(rows.clone(), cx);
            let Some(list) = published(&rows) else { return };
            let key = key.clone();
            let value = Value::Array(list.clone());
            host.update(cx, |state| {
                if let Some(draft) = state.env.get_mut(&key) {
                    draft.last_published = Some(value);
                }
            });
            on_change(list, cx);
        })
    };
    let update = {
        let (rows, publish) = (rows.clone(), publish.clone());
        Rc::new(move |id: &str, patch: &dyn Fn(&mut EnvRow), cx: &mut App| {
            let next = rows
                .iter()
                .map(|(row_id, row)| {
                    let mut row = row.clone();
                    if row_id == id {
                        patch(&mut row);
                    }
                    (row_id.clone(), row)
                })
                .collect();
            publish(next, cx);
        })
    };
    let mut list: Vec<AnyElement> = Vec::new();
    for (index, (id, row)) in rows.iter().enumerate() {
        let number = index + 1;
        let label = if row.name.is_empty() {
            number.to_string()
        } else {
            row.name.clone()
        };
        let locked = row.redacted == Some(true);
        let name_key = format!("{key}-env-{id}-name");
        let (update_name, name_id) = (update.clone(), id.clone());
        let name_input = drafts.input(
            name_key.clone(),
            &row.name,
            "VARIABLE_NAME",
            DraftOptions::default(),
            window,
            cx,
            move |next, _, cx| {
                let next = next.trim().to_owned();
                update_name(&name_id, &|row| row.name = next.clone(), cx);
                true
            },
        );
        if locked {
            name_input.update(cx, |s, cx| s.set_disabled(true, cx));
        }
        let invalid = !locked && blocks_publish(row);
        let name_field = sm_input(&name_input, true, invalid, cx).when(locked, |d| d.opacity(0.64));
        let (remove_rows, remove_id, remove_publish) = (rows.clone(), id.clone(), publish.clone());
        let remove = layout::ghost_destructive_icon(
            SharedString::from(format!("{key}-env-{id}-remove")),
            Lucide::X,
            20.,
            12.,
            cx,
        )
        .tooltip(tip(t_with("Remove environment variable {name}", &[("name", &label)])))
        .on_click(move |_, _, cx| {
            let next = remove_rows
                .iter()
                .filter(|(id, _)| *id != remove_id)
                .cloned()
                .collect();
            remove_publish(next, cx);
        });
        let toggle = row.value.is_string().then(|| {
            let (update_toggle, toggle_id, sensitive, redacted) =
                (update.clone(), id.clone(), row.sensitive, row.redacted);
            kit::micro_button(
                SharedString::from(format!("{key}-env-{id}-sensitive")),
                if row.sensitive {
                    Lucide::Lock
                } else {
                    Lucide::LockOpen
                },
                cx,
            )
            .tooltip(tip(if row.sensitive {
                t("Sensitive, stored separately")
            } else {
                t("Plain text")
            }))
            .when(locked, |d| d.opacity(0.64))
            .when(!locked, |d| {
                d.on_click(move |_, _, cx| {
                    let next = !sensitive;
                    update_toggle(
                        &toggle_id,
                        &|row| {
                            row.sensitive = next;
                            if !(next && redacted.is_none()) {
                                row.redacted = if next { redacted } else { Some(false) };
                            }
                        },
                        cx,
                    );
                })
            })
        });
        let layout_row = |source: Option<AnyElement>, value: AnyElement, cx: &App| {
            v_flex()
                .min_w_0()
                .gap(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(cx.theme().border)
                .p_2()
                .child(
                    h_flex()
                        .min_w_0()
                        .gap(px(6.))
                        .child(name_field)
                        .children(source)
                        .child(remove),
                )
                .child(
                    h_flex()
                        .min_w_0()
                        .items_start()
                        .gap(px(6.))
                        .child(value)
                        .children(toggle),
                )
                .into_any_element()
        };
        let value_key = format!("{key}-env-{id}");
        if row.sensitive {
            let (update_value, value_id) = (update.clone(), id.clone());
            let (secret_rows, secret_id, secret_publish) = (rows.clone(), id.clone(), publish.clone());
            let value = if locked { json!("") } else { row.value.clone() };
            let label = t_with("Environment variable value {number}", &[("number", &crate::i18n::number(number))]);
            let placeholder = t_ctx("value", "placeholder for an environment variable value");
            let parts = secret_source_input(
                host,
                drafts,
                state,
                &sources,
                stores,
                SecretSpec {
                    key: value_key,
                    label: &label,
                    value: &value,
                    configured: locked,
                    placeholder: Some(&placeholder),
                    mono: true,
                    on_commit: Rc::new(move |next, cx| {
                        update_value(
                            &value_id,
                            &|row| {
                                row.value = json!(next);
                                row.redacted = Some(false);
                            },
                            cx,
                        )
                    }),
                    on_secret: Rc::new(move |secret, cx| {
                        let next = secret_rows
                            .iter()
                            .map(|(id, row)| {
                                let mut row = row.clone();
                                if *id == secret_id {
                                    row.redacted = None;
                                    row.value = secret.clone().unwrap_or(json!(""));
                                }
                                (id.clone(), row)
                            })
                            .collect();
                        secret_publish(next, cx);
                    }),
                },
                window,
                cx,
            );
            list.push(layout_row(parts.source, parts.value, cx));
        } else {
            let (update_value, value_id) = (update.clone(), id.clone());
            let shown = if locked {
                String::new()
            } else {
                row.value.as_str().unwrap_or_default().to_owned()
            };
            let input = drafts.input(
                format!("{value_key}-plain"),
                &shown,
                &t_ctx("value", "placeholder for an environment variable value"),
                DraftOptions::default(),
                window,
                cx,
                move |next, _, cx| {
                    update_value(
                        &value_id,
                        &|row| {
                            row.value = json!(next);
                            row.redacted = Some(false);
                        },
                        cx,
                    );
                    true
                },
            );
            list.push(layout_row(None, sm_input(&input, true, false, cx).into_any_element(), cx));
        }
    }
    let note = if rows.iter().any(|(_, row)| row.redacted == Some(true)) {
        t("Sensitive values are stored separately and never returned to the app. Enter a new value to rename a saved one or make it plain text.")
    } else {
        t("Sensitive values are stored separately and never returned to the app.")
    };
    let add = {
        let (rows, set_rows) = (rows.clone(), set_rows.clone());
        let id = state.id("provider-env-");
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let mut next = rows.clone();
            next.push((
                id.clone(),
                EnvRow {
                    name: String::new(),
                    value: json!(""),
                    sensitive: true,
                    redacted: None,
                },
            ));
            set_rows(next, cx);
        }
    };
    kit::row(format!("{key}-variables"), t("Variables"))
        .desc(t("API keys, base URLs, and other per-instance CLI settings."))
        .control(
            kit::outline_button(
                SharedString::from(format!("{key}-add-variable")),
                None,
                "",
                true,
                cx,
            )
            .child(lucide(Lucide::Plus).size(px(12.)).mx(px(-2.)).text_color(theme.muted_foreground))
            .child(t_jsx("Add variable"))
            .on_click(add),
        )
        .when(!rows.is_empty(), |row| {
            row.child(
                v_flex()
                    .mt_3()
                    .min_w_0()
                    .gap_2()
                    .pb_2()
                    .children(list)
                    .child(div().tw_xs().text_color(theme.muted_foreground).child(note)),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{EnvRow, is_one_password_reference, published, valid_account};
    use serde_json::json;

    #[test]
    fn one_password_references_follow_the_definition() {
        assert!(is_one_password_reference("op://Private/GitHub/token"));
        assert!(is_one_password_reference("op://Private/Git Hub/section/token?attribute=otp"));
        assert!(!is_one_password_reference("op://Private/token"));
        assert!(!is_one_password_reference("op://Private/ GitHub/token"));
        assert!(!is_one_password_reference("vault/item/field"));
        assert!(valid_account("my.1password.com"));
        assert!(!valid_account("-flag"));
    }

    #[test]
    fn variables_publish_only_valid_rows() {
        let row = |name: &str, value: &str| EnvRow {
            name: name.into(),
            value: json!(value),
            sensitive: true,
            redacted: None,
        };
        let fresh = ("provider-env-1".to_owned(), row("", ""));
        let named = ("0:API_KEY".to_owned(), row("API_KEY", "secret"));
        assert_eq!(
            published(&[named.clone(), fresh]),
            Some(vec![json!({"name": "API_KEY", "value": "secret", "sensitive": true})])
        );
        assert_eq!(published(&[named, ("x".into(), row("1BAD", "v"))]), None);
    }
}
