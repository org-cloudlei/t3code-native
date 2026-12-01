//! `SecretsSettings.tsx` and `SecretProviderDialog.tsx`: the secret providers (1Password
//! accounts) that provider variables and other secret settings can read from by reference.

use super::drivers;
use crate::i18n::t_jsx;
use crate::i18n::{t, t_text, t_with};
use super::form::valid_account;
use super::secret_fields::{self, titleize};
use crate::model::str_field;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::panes::xs_button;
use crate::ui::settings::{SettingsView, kit, patch};
use crate::ui::widgets::{Typography, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Default)]
pub struct SecretsState {
    dialog: Option<Dialog>,
    /// The provider a Remove is asking about.
    removing: Option<String>,
    /// Providers whose account shows unblurred (`RedactedSensitiveText`).
    revealed: HashSet<String>,
    focus: Option<FocusHandle>,
    serial: u64,
    watched: HashMap<EntityId, Subscription>,
}

struct Dialog {
    serial: u64,
    /// The provider being edited: its id, label and account.
    existing: Option<(String, String, String)>,
    submitted: bool,
    autofocus: bool,
}

/// `classifySecretProvider`: a 1Password provider's account, or `None` for one this client
/// cannot edit (an unknown kind, or a config that no longer decodes).
pub fn one_password_account(provider: &Value) -> Option<String> {
    (str_field(provider, "kind") == Some("one_password"))
        .then(|| provider.pointer("/config/account").and_then(Value::as_str))
        .flatten()
        .filter(|account| valid_account(account))
        .map(str::to_owned)
}

/// `secretProviderIdFromName`: stable and readable, so re-adding a provider under the same
/// name restores its variables.
pub fn provider_id(name: &str) -> Option<String> {
    let mut slug = String::new();
    let mut in_run = false;
    for c in name.to_lowercase().chars() {
        let keep = c.is_ascii_lowercase() || c.is_ascii_digit();
        if keep {
            slug.push(c);
        } else if !in_run {
            slug.push('-');
        }
        in_run = !keep;
    }
    let slug = slug.trim_matches('-');
    let slug: String = slug.chars().take(64).collect();
    let slug = slug.trim_end_matches('-');
    (!slug.is_empty()).then(|| slug.to_owned())
}

/// The name's and the account's problems, one message each.
pub type DraftIssues = (Option<&'static str>, Option<&'static str>);

/// `secretProviderFromDraft`: the settings entry a draft adds or replaces, or each field's
/// problem.
pub fn provider_from_draft(
    name: &str,
    account: &str,
    existing: &Map<String, Value>,
    editing: Option<&str>,
) -> Result<(String, Value), DraftIssues> {
    let label = name.trim();
    let account = account.trim();
    let mut name_issue = None;
    let mut id = None;
    if label.is_empty() {
        name_issue = Some("Enter a name.");
    } else if label.chars().count() > 64 {
        name_issue = Some("Use at most 64 characters.");
    } else {
        id = match editing {
            Some(id) => Some(id.to_owned()),
            None => provider_id(label),
        };
        match &id {
            None => name_issue = Some("The name needs at least one letter or digit."),
            Some(id) if editing.is_none() && existing.contains_key(id) => {
                name_issue = Some("A secret provider with this name exists.")
            }
            _ => {}
        }
    }
    let account_issue = if account.is_empty() {
        Some("Enter the 1Password account.")
    } else if !valid_account(account) {
        Some("1Password account must be a shorthand, sign-in address, or ID with no spaces.")
    } else {
        None
    };
    match (id, name_issue, account_issue) {
        (Some(id), None, None) => Ok((
            id,
            json!({"kind": "one_password", "label": label, "config": {"account": account}}),
        )),
        (_, name, account) => Err((name, account)),
    }
}

/// The draft issues the web translates; the others are schema messages, shown as authored.
fn issue_text(issue: &str) -> String {
    match issue {
        "Enter a name." => t("Enter a name."),
        "The name needs at least one letter or digit." => t("The name needs at least one letter or digit."),
        "A secret provider with this name exists." => t("A secret provider with this name exists."),
        "Enter the 1Password account." => t("Enter the 1Password account."),
        _ => issue.to_owned(),
    }
}

/// The references in `value`'s top-level fields, and in its keyed records, to `provider`, as
/// (field, key) pairs (`secretReferencesInSettings`).
fn references(value: &Value, provider: &str) -> Vec<(String, Option<String>)> {
    let is_ours = |v: &Value| {
        v.is_object()
            && str_field(v, "provider") == Some(provider)
            && str_field(v, "reference").is_some()
    };
    let Some(fields) = value.as_object() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (field, v) in fields {
        if is_ours(v) {
            out.push((field.clone(), None));
        } else if let Some(record) = v.as_object().filter(|_| v.get("provider").is_none()) {
            for (key, entry) in record {
                if is_ours(entry) {
                    out.push((field.clone(), Some(key.clone())));
                }
            }
        }
    }
    out
}

/// `secretProviderUses`: what reads from `provider`, one readable name per field.
pub fn provider_uses(settings: &Value, provider: &str) -> Vec<String> {
    let map = |key: &str| -> Map<String, Value> {
        settings
            .get(key)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    };
    let named = |owner: &str, value: &Value, label: &dyn Fn(&str) -> String| -> Vec<String> {
        references(value, provider)
            .into_iter()
            .map(|(field, key)| format!("{owner} · {}", key.unwrap_or_else(|| label(&field))))
            .collect()
    };
    let mut uses = Vec::new();
    for (instance_id, instance) in map("providerInstances") {
        let driver = drivers::driver(str_field(&instance, "driver").unwrap_or_default());
        let owner = str_field(&instance, "displayName")
            .map(str::to_owned)
            .or_else(|| driver.map(|d| d.label.to_owned()))
            .unwrap_or_else(|| instance_id.clone());
        if let (Some(driver), Some(config)) = (driver, instance.get("config")) {
            uses.extend(named(&owner, config, &|field| {
                driver
                    .fields
                    .iter()
                    .find(|f| f.key == field)
                    .map(|f| drivers::field_text(f.label))
                    .unwrap_or_else(|| titleize(field))
            }));
        }
        for variable in instance
            .get("environment")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let value = variable.get("value").unwrap_or(&Value::Null);
            if value.is_object() && str_field(value, "provider") == Some(provider) {
                uses.push(format!(
                    "{owner} · {}",
                    str_field(variable, "name").unwrap_or_default()
                ));
            }
        }
    }
    for (kind, host) in map("sourceControlHosts") {
        uses.extend(named(&kind, &host, &|field| titleize(field)));
    }
    for (_, source) in map("usageLimitSources") {
        let owner = str_field(&source, "label")
            .or(str_field(&source, "url"))
            .unwrap_or_default()
            .to_owned();
        uses.extend(named(&owner, &source, &|field| titleize(field)));
    }
    for (_, generator) in map("textGenerators") {
        let owner = str_field(&generator, "label")
            .or(str_field(&generator, "baseUrl"))
            .unwrap_or_default()
            .to_owned();
        uses.extend(named(&owner, &generator, &|field| titleize(field)));
    }
    for key in ["easDeviceHosts", "simlockDeviceHosts"] {
        for host in settings
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let owner = str_field(host, "label").unwrap_or_default().to_owned();
            uses.extend(named(&owner, host, &|field| titleize(field)));
        }
    }
    let credentials = settings.get("cloudSpeechCredentials");
    for (id, label) in [
        ("openai", "OpenAI"),
        ("xai", "Grok Voice Transcribe"),
        ("openrouter", "OpenRouter"),
    ] {
        let credential = credentials.and_then(|c| c.get(id)).unwrap_or(&Value::Null);
        if credential.is_object() && str_field(credential, "provider") == Some(provider) {
            uses.push(t_with("Voice · {provider}", &[("provider", label)]));
        }
    }
    uses
}

fn close_dialog(this: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>) {
    this.providers.secrets.dialog = None;
    this.providers.secrets.watched.clear();
    this.focus.focus(window, cx);
    cx.notify();
}

fn close_removing(this: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>) {
    this.providers.secrets.removing = None;
    this.focus.focus(window, cx);
    cx.notify();
}

fn confirm_removing(this: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>) {
    if let Some(id) = this.providers.secrets.removing.take() {
        patch(&this.stores, json!({"secretProviders": { id: null }}));
    }
    close_removing(this, window, cx);
}

impl SettingsView {
    /// Whether the server offers secret providers (`featureFlags.secretProviders`), which shows
    /// the Secrets page.
    pub(crate) fn secrets_enabled(&self, cx: &App) -> bool {
        self.stores
            .config
            .read(cx)
            .config
            .raw
            .pointer("/featureFlags/secretProviders")
            .and_then(Value::as_bool)
            == Some(true)
    }

    fn secret_providers(&self, cx: &App) -> Map<String, Value> {
        self.settings(cx)
            .get("secretProviders")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    fn open_secret_dialog(&mut self, existing: Option<(String, String, String)>, window: &mut Window, cx: &mut Context<Self>) {
        let secrets = &mut self.providers.secrets;
        secrets.serial += 1;
        secrets.dialog = Some(Dialog {
            serial: secrets.serial,
            existing,
            submitted: false,
            autofocus: true,
        });
        let focus = secrets.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        focus.focus(window, cx);
        cx.notify();
    }

    fn secret_fields(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(
        Entity<gpui_kit::component::input::InputState>,
        Entity<gpui_kit::component::input::InputState>,
    )> {
        let dialog = self.providers.secrets.dialog.as_ref()?;
        let prefix = format!("secret-provider-{}", dialog.serial);
        let (label, account) = dialog
            .existing
            .as_ref()
            .map(|(_, label, account)| (label.clone(), account.clone()))
            .unwrap_or_default();
        let drafts = &mut self.providers.drafts;
        let name = secret_fields::live(drafts, format!("{prefix}-name"), &label, &t("Personal"), false, window, cx);
        let account = secret_fields::live(
            drafts,
            format!("{prefix}-account"),
            &account,
            "my.1password.com",
            false,
            window,
            cx,
        );
        Some((name, account))
    }

    fn save_secret_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, account)) = self.secret_fields(window, cx) else {
            return;
        };
        let providers = self.secret_providers(cx);
        let Some(dialog) = self.providers.secrets.dialog.as_mut() else {
            return;
        };
        dialog.submitted = true;
        let editing = dialog.existing.as_ref().map(|(id, ..)| id.clone());
        let result = provider_from_draft(
            &name.read(cx).value(),
            &account.read(cx).value(),
            &providers,
            editing.as_deref(),
        );
        match result {
            Ok((id, config)) => {
                patch(&self.stores, json!({"secretProviders": { id: config }}));
                close_dialog(self, window, cx);
            }
            Err(_) => cx.notify(),
        }
    }

    /// `SecretsSettingsPanel`: the Secret providers section.
    pub(crate) fn render_secrets(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let _ = window;
        let connected =
            self.stores.shell.read(cx).connection == crate::state::Connection::Connected;
        let config = &self.stores.config.read(cx).config;
        let has_config = !config.raw.is_null();
        let settings_supported =
            config.raw.get("secretProviderSettings").and_then(Value::as_bool) == Some(true);
        let message = |text: String| {
            kit::section(t("Secret providers"))
                .child(
                    div()
                        .px_4()
                        .py_3()
                        .tw_sm()
                        .text_color(theme.muted_foreground)
                        .child(text),
                )
                .into_any_element()
        };
        if connected && has_config && !settings_supported {
            return vec![message(t_text(
                "Update T3 Code on {1} to manage its secret providers.",
                &[&self.environment_label(cx)],
                None,
            ))];
        }
        if !connected {
            return vec![message(t_jsx(
                "Connect an environment to manage the secret providers its provider variables read from.",
            ))];
        }
        let providers = self.secret_providers(cx);
        let rows: Vec<AnyElement> = if providers.is_empty() {
            vec![kit::row("secret-providers-empty", t("No secret providers configured."))
                .desc(t("Add a 1Password account, then pick it as the source of a provider variable."))
                .into_any_element()]
        } else {
            providers
                .iter()
                .map(|(id, provider)| {
                    let label = str_field(provider, "label").unwrap_or(id).to_owned();
                    let account = one_password_account(provider);
                    let title = h_flex()
                        .min_w_0()
                        .gap_2()
                        .when(account.is_some(), |d| {
                            d.child(
                                div()
                                    .opacity(0.8)
                                    .text_color(theme.foreground)
                                    .child(secret_fields::one_password(18.)),
                            )
                        })
                        .child(div().min_w_0().child(label.clone()));
                    let description: AnyElement = match &account {
                        Some(account) => {
                            let revealed = self.providers.secrets.revealed.contains(id);
                            let reveal_id = id.clone();
                            h_flex()
                                .min_w_0()
                                .gap_1()
                                .child(div().flex_none().child("1Password ·"))
                                .child(
                                    div()
                                        .id(SharedString::from(format!("secret-provider-{id}-account")))
                                        .min_w_0()
                                        .truncate()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_size(px(11.))
                                        .text_color(theme.muted_foreground)
                                        .cursor_pointer()
                                        .hover(|s| s.text_color(theme.foreground))
                                        .tooltip(tip(if revealed {
                                            t("Click to hide account")
                                        } else {
                                            t("Click to reveal account")
                                        }))
                                        .child(if revealed {
                                            account.clone()
                                        } else {
                                            drivers::redacted(account)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let revealed = &mut this.providers.secrets.revealed;
                                            if !revealed.remove(&reveal_id) {
                                                revealed.insert(reveal_id.clone());
                                            }
                                            cx.notify();
                                        })),
                                )
                                .into_any_element()
                        }
                        None => div()
                            .child(t_with(
                                "Unsupported provider ({kind})",
                                &[("kind", str_field(provider, "kind").unwrap_or_default())],
                            ))
                            .into_any_element(),
                    };
                    let edit = account.clone().map(|account| {
                        let existing = (id.clone(), label.clone(), account);
                        xs_button(
                            SharedString::from(format!("edit-secret-provider-{id}")),
                            None,
                            t_jsx("Edit"),
                            Variant::Ghost,
                            true,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_secret_dialog(Some(existing.clone()), window, cx)
                        }))
                    });
                    let remove_id = id.clone();
                    let remove = xs_button(
                        SharedString::from(format!("remove-secret-provider-{id}")),
                        None,
                        t_jsx("Remove"),
                        Variant::Ghost,
                        true,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.providers.secrets.removing = Some(remove_id.clone());
                        let focus = this
                            .providers
                            .secrets
                            .focus
                            .get_or_insert_with(|| cx.focus_handle())
                            .clone();
                        focus.focus(window, cx);
                        cx.notify();
                    }));
                    kit::row(format!("secret-provider-{id}"), title)
                        .desc(description)
                        .control(h_flex().gap_1().children(edit).child(remove))
                        .into_any_element()
                })
                .collect()
        };
        let add = xs_button(
            "add-secret-provider",
            Some(Lucide::Plus),
            t_jsx("Add provider"),
            Variant::Outline,
            true,
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.open_secret_dialog(None, window, cx)));
        vec![
            kit::section(t("Secret providers"))
                .header_action(add)
                .children(rows)
                .into_any_element(),
        ]
    }

    /// The Secrets page's open dialog: adding or editing a provider, or confirming a removal.
    pub(crate) fn render_secrets_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.pane != crate::ui::settings::Pane::Secrets {
            return None;
        }
        let theme = cx.theme().clone();
        let focus = self.providers.secrets.focus.clone()?;
        if let Some(id) = self.providers.secrets.removing.clone() {
            let label = self
                .secret_providers(cx)
                .get(&id)
                .and_then(|p| str_field(p, "label").map(str::to_owned))
                .unwrap_or_else(|| id.clone());
            let uses = provider_uses(self.settings(cx), &id);
            let body = if uses.is_empty() {
                vec![secret_fields::alert_description(
                    t_text("Nothing reads from {1}. The secrets themselves are untouched.", &[&label], None),
                    cx,
                )]
            } else {
                vec![
                    secret_fields::alert_description(
                        t_text(
                            "These read from {1} and will be unset. The secrets themselves are untouched.",
                            &[&label],
                            None,
                        ),
                        cx,
                    ),
                    v_flex()
                        .id("secret-provider-uses")
                        .max_h(px(192.))
                        .overflow_y_scroll()
                        .pl_5()
                        .gap_0p5()
                        .tw_sm()
                        .children(uses.into_iter().map(|use_| {
                            h_flex()
                                .items_start()
                                .gap_2()
                                .child(div().ml(px(-12.)).child("•"))
                                .child(div().min_w_0().child(use_))
                        }))
                        .into_any_element(),
                ]
            };
            let popup = secret_fields::alert(
                "remove-secret-provider",
                t_text("Remove {1}?", &[&label], None),
                body,
                t_jsx("Remove provider"),
                close_removing,
                confirm_removing,
                cx,
            );
            return Some(secret_fields::overlay(
                "secret-provider-remove-dialog",
                &focus,
                close_removing,
                popup,
                cx,
            ));
        }
        let (name, account) = self.secret_fields(window, cx)?;
        let providers = self.secret_providers(cx);
        let dialog = self.providers.secrets.dialog.as_mut()?;
        if std::mem::take(&mut dialog.autofocus) {
            name.update(cx, |s, cx| s.focus(window, cx));
        }
        let editing = dialog.existing.clone();
        let submitted = dialog.submitted;
        let result = provider_from_draft(
            &name.read(cx).value(),
            &account.read(cx).value(),
            &providers,
            editing.as_ref().map(|(id, ..)| id.as_str()),
        );
        let (name_error, account_error) = match (&result, submitted) {
            (Err((name, account)), true) => (*name, *account),
            _ => (None, None),
        };
        let submit: secret_fields::Action =
            Rc::new(|this, window, cx| this.save_secret_provider(window, cx));
        let mut watched = std::mem::take(&mut self.providers.secrets.watched);
        for state in [&name, &account] {
            secret_fields::watch(
                &mut watched,
                state,
                &focus,
                |this| this.providers.secrets.dialog.is_some(),
                submit.clone(),
                window,
                cx,
            );
        }
        self.providers.secrets.watched = watched;
        let error = |text: Option<&'static str>| {
            text.map(|text| div().tw_xs().text_color(theme.danger).child(issue_text(text)))
        };
        let environment = self.environment_label(cx);
        let blocked = submitted && result.is_err();
        let popup = dialog::popup("secret-provider-popup", 448., cx)
            .child(secret_fields::header(
                match &editing {
                    Some((_, label, _)) => t_with("Edit {label}", &[("label", label)]),
                    None => t("Add a 1Password provider"),
                },
                Some(
                    div()
                        .child(t_text(
                            "Provider variables on {1} can read values from it by name. Values are read with the op CLI on that server when a provider starts.",
                            &[&environment],
                            None,
                        ))
                        .into_any_element(),
                ),
                None,
                cx,
            ))
            .child(
                secret_fields::panel()
                    .child(
                        secret_fields::field(
                            t_jsx("Name"),
                            secret_fields::input(&name, name_error.is_some(), false, cx),
                            cx,
                        )
                        .children(error(name_error)),
                    )
                    .child(
                        secret_fields::field(
                            t_jsx("Account"),
                            secret_fields::input(&account, account_error.is_some(), false, cx),
                            cx,
                        )
                        .children(error(account_error))
                        .child(div().tw_xs().text_color(theme.muted_foreground).child(t_jsx(
                            "The account shorthand, sign-in address without https://, or ID that op account list shows.",
                        ))),
                    ),
            )
            .child(
                secret_fields::bare_footer()
                    .child(
                        dialog::button("secret-provider-cancel", None, t_jsx("Cancel"), Variant::Outline, cx)
                            .on_click(cx.listener(|this, _, window, cx| close_dialog(this, window, cx))),
                    )
                    .child(
                        dialog::button_with(
                            "secret-provider-save",
                            None,
                            if editing.is_some() {
                                t("Save changes")
                            } else {
                                t("Add provider")
                            },
                            Variant::Primary,
                            !blocked,
                            cx,
                        )
                        .when(!blocked, |b| {
                            b.on_click(cx.listener(|this, _, window, cx| this.save_secret_provider(window, cx)))
                        }),
                    ),
            )
            .child(
                dialog::close_button("secret-provider-close", cx)
                    .on_click(cx.listener(|this, _, window, cx| close_dialog(this, window, cx))),
            );
        Some(secret_fields::overlay(
            "secret-provider-dialog",
            &focus,
            close_dialog,
            popup,
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{provider_from_draft, provider_id, provider_uses};
    use serde_json::{Map, Value, json};

    #[test]
    fn ids_are_readable_slugs_of_the_name() {
        assert_eq!(provider_id("Personal").as_deref(), Some("personal"));
        assert_eq!(provider_id("  Work / Team 1 ").as_deref(), Some("work-team-1"));
        assert_eq!(provider_id("!!!"), None);
    }

    #[test]
    fn drafts_report_each_field_once() {
        let mut existing: Map<String, Value> = Map::new();
        assert_eq!(
            provider_from_draft("Personal", "my.1password.com", &existing, None),
            Ok((
                "personal".into(),
                json!({"kind": "one_password", "label": "Personal", "config": {"account": "my.1password.com"}})
            ))
        );
        existing.insert("personal".into(), json!({}));
        assert_eq!(
            provider_from_draft("Personal", "", &existing, None),
            Err((
                Some("A secret provider with this name exists."),
                Some("Enter the 1Password account.")
            ))
        );
        assert!(provider_from_draft("Personal", "my.1password.com", &existing, Some("personal")).is_ok());
        assert_eq!(
            provider_from_draft("", "bad account", &existing, None),
            Err((
                Some("Enter a name."),
                Some("1Password account must be a shorthand, sign-in address, or ID with no spaces.")
            ))
        );
    }

    #[test]
    fn uses_name_every_reading_field() {
        let reference = json!({"provider": "personal", "reference": "op://v/i/f"});
        let settings = json!({
            "providerInstances": {
                "opencode": {"driver": "opencode", "config": {"serverPassword": reference}},
                "claudeAgent": {"driver": "claudeAgent", "displayName": "Work", "environment": [
                    {"name": "ANTHROPIC_API_KEY", "value": reference, "sensitive": true}
                ]}
            },
            "textGenerators": {"openai": {"baseUrl": "https://api.openai.com/v1", "apiKey": reference}},
            "cloudSpeechCredentials": {"xai": reference},
        });
        assert_eq!(
            provider_uses(&settings, "personal"),
            [
                "OpenCode · Server password",
                "Work · ANTHROPIC_API_KEY",
                "https://api.openai.com/v1 · Api Key",
                "Voice · Grok Voice Transcribe",
            ]
        );
        assert!(provider_uses(&settings, "other").is_empty());
    }
}
