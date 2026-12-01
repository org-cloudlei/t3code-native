//! What a source control provider's row opens to on Source control & issues
//! (`SourceControlSettings.tsx`'s `hostSettingsPanel`): signing in through the host's app
//! (`SourceControlAppSignInSettings.tsx`), a saved token (`SourceControlTokenSettings.tsx`), the
//! CLI login each host uses (`SourceControlAccountSettings.tsx`), and for hosts without those,
//! their settings form (`SourceControlHostSettings.tsx`).

use crate::i18n::{t, t_text, t_with};
use crate::ui::settings::kit::jsx;
use super::providers::drafts::{DraftOptions, Drafts};
use super::providers::drivers::{Control, Driver, Field};
use super::providers::form::{self, FormHost, FormState, SecretSpec};
use super::{SettingsView, kit};
use crate::ui::dialog::Variant;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

/// `Button size="xs"` in a variant.
fn xs(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    variant: Variant,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    super::panes::xs_button(id, None, label, variant, enabled, cx)
}

static APP_ICON: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../web/../../assets/prod/t3-black-web-apple-touch-180.png"
));

/// `SourceControlHostCredentials` of the hosts that have them.
pub(super) struct Credentials {
    pub cli_name: &'static str,
    pub cli_label: &'static str,
    pub login_command: &'static str,
    pub token_env_var: &'static str,
    pub token_access: &'static str,
    pub new_token_url: fn(&str) -> String,
    pub public_host: &'static str,
    pub app_sign_in: Option<AppSignIn>,
}

/// `SourceControlAppSignIn`.
pub(super) struct AppSignIn {
    pub app_name: &'static str,
    pub hosts: &'static [&'static str],
    pub install_url: &'static str,
    pub revoke_url: &'static str,
}

fn github_token_url(host: &str) -> String {
    format!("https://{host}/settings/personal-access-tokens/new")
}

fn tanstack_token_url(host: &str) -> String {
    format!("https://{host}/settings/tokens")
}

pub(super) fn credentials(kind: &str) -> Option<Credentials> {
    match kind {
        "github" => Some(Credentials {
            cli_name: "gh",
            cli_label: "GitHub CLI",
            login_command: "gh auth login",
            token_env_var: "GH_TOKEN",
            token_access: "read and write access to pull requests and contents",
            new_token_url: github_token_url,
            public_host: "github.com",
            app_sign_in: Some(AppSignIn {
                app_name: "T3 Code for GitHub",
                hosts: &["github.com"],
                install_url: "https://github.com/apps/t3-code-for-github/installations/new",
                revoke_url: "https://github.com/settings/apps/authorizations",
            }),
        }),
        "tanstack-source" => Some(Credentials {
            cli_name: "src",
            cli_label: "TanStack Source CLI",
            login_command: "src auth login --web",
            token_env_var: "SRC_TOKEN",
            token_access: "read and write access to repositories, issues and pull requests",
            new_token_url: tanstack_token_url,
            public_host: "source.tanstack.com",
            app_sign_in: None,
        }),
        _ => None,
    }
}

const fn secret_field(key: &'static str, label: &'static str, description: &'static str) -> Field {
    Field {
        key,
        control: Control::Password,
        label,
        description: Some(description),
        placeholder: None,
        persist_empty: false,
        secret: true,
        accepts_reference: true,
        options: &[],
        visible_when: None,
        accepts: None,
    }
}

const BITBUCKET_FIELDS: &[Field] = &[
    secret_field(
        "accessToken",
        "Access token",
        "Scoped to one repository, project, or workspace. Create it in that item's Bitbucket settings.",
    ),
    Field {
        key: "email",
        control: Control::Text,
        label: "Atlassian account email",
        description: Some("With an API token instead of an access token."),
        placeholder: Some("you@example.com"),
        persist_empty: false,
        secret: false,
        accepts_reference: false,
        options: &[],
        visible_when: None,
        accepts: None,
    },
    secret_field(
        "apiToken",
        "API token",
        "Reaches every repository your Atlassian account can. Give it read and write access to repositories and pull requests, plus read:user:bitbucket and read:workspace:bitbucket.",
    ),
];

const GITCAFE_FIELDS: &[Field] = &[secret_field(
    "token",
    "Token",
    "A git.cafe token, used before CAFE_TOKEN and the cafe login, so GitCafe works without the CLI signed in.",
)];

/// The hosts whose `settings` show the generic form, as a provider driver the form can read.
fn settings_driver(kind: &str) -> Option<&'static Driver> {
    static BITBUCKET: Driver = Driver {
        kind: "bitbucket",
        label: "Bitbucket",
        fields: BITBUCKET_FIELDS,
        environment_fields: &[],
        has_default_instance: false,
        badge: None,
        featured: false,
        acp_registry_agent_ids: &[],
    };
    static GITCAFE: Driver = Driver {
        kind: "gitcafe",
        label: "GitCafe",
        fields: GITCAFE_FIELDS,
        environment_fields: &[],
        has_default_instance: false,
        badge: None,
        featured: false,
        acp_registry_agent_ids: &[],
    };
    match kind {
        "bitbucket" => Some(&BITBUCKET),
        "gitcafe" => Some(&GITCAFE),
        _ => None,
    }
}

/// Whether a provider row has details to open.
pub(super) fn has_host_settings(kind: &str) -> bool {
    credentials(kind).is_some() || settings_driver(kind).is_some()
}

/// `SignInState`.
#[derive(Clone)]
pub(super) enum SignIn {
    Idle,
    Starting,
    Waiting(Value),
    Failed(String),
}

pub(super) struct IntegrationsState {
    pub expanded: HashSet<String>,
    pub drafts: Drafts,
    pub form: FormState,
    /// The token form's host, per provider kind; the public host until edited.
    hosts: HashMap<String, String>,
    /// A typed token or picked secret reference, per kind, against the host and saved value
    /// it was typed for (`pending.key === sourceKey`).
    tokens: HashMap<String, (String, Value)>,
    saving: HashSet<String>,
    revealed: HashSet<String>,
    sign_in: HashMap<String, SignIn>,
    copied: Option<String>,
}

impl IntegrationsState {
    pub fn new(focus: FocusHandle) -> Self {
        Self {
            expanded: HashSet::new(),
            drafts: Drafts::new(focus),
            form: FormState::default(),
            hosts: HashMap::new(),
            tokens: HashMap::new(),
            saving: HashSet::new(),
            revealed: HashSet::new(),
            sign_in: HashMap::new(),
            copied: None,
        }
    }
}

fn host_form(cx: &mut Context<SettingsView>) -> FormHost<SettingsView> {
    FormHost {
        view: cx.entity().downgrade(),
        state: |this: &mut SettingsView| &mut this.integrations.form,
    }
}

/// `redactedPlaceholder`: the same characters, scrambled, so a hidden login keeps its shape.
pub(super) fn redacted(value: &str) -> String {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut state: u32 = 0x811c9dc5;
    for unit in value.encode_utf16() {
        state ^= u32::from(unit);
        state = state.wrapping_mul(0x01000193);
    }
    value
        .chars()
        .map(|ch| {
            if matches!(ch, '@' | '.' | '-' | '_') {
                return ch;
            }
            state = (state ^ (state >> 13)).wrapping_mul(0x85ebca6b);
            state = (state ^ (state >> 16)).wrapping_mul(0xc2b2ae35);
            let index = (state as i32).unsigned_abs() as usize % ALPHABET.len();
            ALPHABET[index] as char
        })
        .collect()
}

/// A setting holds a saved token: a non-empty string, or a secret reference.
fn has_token(value: Option<&Value>) -> bool {
    match value {
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Null) | None => false,
        Some(_) => true,
    }
}

fn is_reference(value: &Value) -> bool {
    value.get("provider").is_some() && value.get("reference").is_some()
}

/// `InlineButton` as an external link: the label and a 12px arrow.
pub(super) fn external_link(id: impl Into<ElementId>, label: impl Into<SharedString>, url: String, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    h_flex()
        .id(id.into())
        .flex_none()
        .gap(px(2.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(|s| s.underline())
        .on_click(move |_, _, cx| cx.open_url(&url))
        .child(label.into())
        .child(lucide(Lucide::ExternalLink).size(px(12.)))
}

impl SettingsView {
    pub(super) fn integrations_revealed(&self, key: &str) -> bool {
        self.integrations.revealed.contains(key)
    }

    pub(super) fn toggle_integrations_revealed(&mut self, key: String) {
        if !self.integrations.revealed.remove(&key) {
            self.integrations.revealed.insert(key);
        }
    }

    /// `readHostCredentialSettings`: the saved `hosts`, `tokens` and `signIns` of a host.
    fn host_credentials(&self, kind: &str, cx: &App) -> (Value, Value, Value) {
        let saved = self
            .settings(cx)
            .pointer(&format!("/sourceControlHosts/{kind}"))
            .cloned()
            .unwrap_or(Value::Null);
        let field = |key: &str| saved.get(key).cloned().unwrap_or(json!({}));
        (field("hosts"), field("tokens"), field("signIns"))
    }

    fn save_host_settings(&mut self, kind: String, patch: Value, done: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        self.integrations.saving.insert(kind.clone());
        let reply = self.stores.client.call_with_reply(
            "server.updateSettings",
            json!({"patch": {"sourceControlHosts": { kind.as_str(): patch }}}),
        );
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.integrations.saving.remove(&kind);
                let ok = match result {
                    Ok(_) => true,
                    Err(error) => {
                        this.stores
                            .notify_error(crate::model::vcs::error_message(&error), cx);
                        false
                    }
                };
                done(this, ok, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The panel a provider row opens to, or none for hosts with nothing to set.
    pub(super) fn render_host_panel(
        &mut self,
        item: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let kind = item.get("kind").and_then(Value::as_str)?.to_owned();
        if let Some(credentials) = credentials(&kind) {
            let mut parts: Vec<AnyElement> = Vec::new();
            let app = credentials
                .app_sign_in
                .as_ref()
                .filter(|_| item.get("appSignIn") == Some(&json!(true)));
            if let Some(app) = app {
                let account = super::diagnostics::some(item.pointer("/auth/account"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                parts.push(self.render_app_sign_in(&kind, app, account, cx));
                let theme = cx.theme();
                parts.push(
                    h_flex()
                        .gap_3()
                        .tw_2xs()
                        .text_color(theme.muted_foreground)
                        .child(div().h(px(1.)).flex_1().bg(theme.border))
                        .child(jsx("Or use your own credentials"))
                        .child(div().h(px(1.)).flex_1().bg(theme.border))
                        .into_any_element(),
                );
            }
            parts.push(self.render_token_form(&kind, &credentials, item, window, cx));
            if item.get("status").and_then(Value::as_str) == Some("available") {
                parts.push(self.render_accounts(&kind, &credentials, item, cx));
            }
            return Some(v_flex().gap_6().children(parts).into_any_element());
        }
        let driver = settings_driver(&kind)?;
        Some(self.render_generic_host_settings(&kind, driver, window, cx))
    }

    fn render_generic_host_settings(
        &mut self,
        kind: &str,
        driver: &'static Driver,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let saved = self
            .settings(cx)
            .pointer(&format!("/sourceControlHosts/{kind}"))
            .cloned()
            .unwrap_or(json!({}));
        let has_saved = saved
            .as_object()
            .is_some_and(|fields| fields.values().any(|v| v != &json!("")));
        let host = host_form(cx);
        let stores = self.stores.clone();
        let view = cx.entity().downgrade();
        let save_kind = kind.to_owned();
        let previous = saved.clone();
        let on_change: form::ConfigChange = Rc::new(move |next, cx| {
            let fields = next.unwrap_or(json!({}));
            let mut patch = serde_json::Map::new();
            if let Some(map) = fields.as_object() {
                for (key, value) in map {
                    if previous.get(key) != Some(value) {
                        patch.insert(key.clone(), value.clone());
                    }
                }
            }
            if let Some(map) = previous.as_object() {
                for key in map.keys() {
                    if fields.get(key).is_none() {
                        patch.insert(key.clone(), json!(""));
                    }
                }
            }
            let kind = save_kind.clone();
            let _ = view.update(cx, |this, cx| {
                this.save_host_settings(kind, Value::Object(patch), |_, _, _| {}, cx)
            });
        });
        let IntegrationsStateParts { drafts, form } = self.integrations.parts();
        let rows = form::settings_form(
            &host,
            drafts,
            form,
            &stores,
            &format!("source-control-{kind}"),
            driver,
            Some(&saved),
            on_change,
            window,
            cx,
        );
        let remove = has_saved.then(|| {
            let kind = kind.to_owned();
            let keys: Vec<String> = saved
                .as_object()
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default();
            h_flex().justify_end().pt_2().child(
                xs(SharedString::from(format!("{kind}-remove")), jsx("Remove"), Variant::Outline, true, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let patch: serde_json::Map<String, Value> =
                            keys.iter().map(|k| (k.clone(), json!(""))).collect();
                        this.save_host_settings(kind.clone(), Value::Object(patch), |_, _, _| {}, cx);
                    })),
            )
        });
        v_flex()
            .children(rows)
            .children(remove)
            .into_any_element()
    }

    /// `SourceControlTokenSettings`.
    fn render_token_form(
        &mut self,
        kind: &str,
        credentials: &Credentials,
        item: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let label = item.get("label").and_then(Value::as_str).unwrap_or(kind).to_owned();
        let (_, tokens, _) = self.host_credentials(kind, cx);
        let host = self
            .integrations
            .hosts
            .get(kind)
            .cloned()
            .unwrap_or_else(|| credentials.public_host.to_owned());
        let normalized = host.trim().to_lowercase();
        let saved_token = tokens.get(&normalized).cloned();
        let is_saved = has_token(saved_token.as_ref());
        let saved_hosts: Vec<String> = tokens
            .as_object()
            .map(|map| {
                map.iter()
                    .filter(|(_, v)| has_token(Some(v)))
                    .map(|(k, _)| k.clone())
                    .collect()
            })
            .unwrap_or_default();
        let source_key = format!(
            "{normalized}\u{0}{}",
            saved_token.as_ref().map(Value::to_string).unwrap_or_default()
        );
        let draft = match self.integrations.tokens.get(kind) {
            Some((key, draft)) if *key == source_key => draft.clone(),
            _ => match &saved_token {
                Some(value) if is_reference(value) => value.clone(),
                _ => json!(""),
            },
        };
        let submission = match &draft {
            Value::String(text) => json!(text.trim()),
            other => other.clone(),
        };
        let saving = self.integrations.saving.contains(kind);
        let can_save = !normalized.is_empty() && submission != json!("") && !saving;
        let default_host = credentials.public_host;
        let link_host = if normalized.is_empty() {
            default_host.to_owned()
        } else {
            normalized.clone()
        };
        let access = t(credentials.token_access);
        let intro = v_flex()
            .items_start()
            .max_w(px(672.))
            .tw(12., 19.5)
            .text_color(theme.muted_foreground)
            .child(div().w_full().child(kit::rich(
                SharedString::from(format!("{kind}-token-intro")),
                "A token saved here is used before <code>{2}</code> and the <code>{4}</code> login, so {5} works without the {6}. Give it {7}.",
                &["", credentials.token_env_var, "", credentials.cli_name, &label, credentials.cli_label, &access],
                theme.muted_foreground,
                |_, _, _| {},
                cx,
            )))
            .child(external_link(
                SharedString::from(format!("{kind}-new-token")),
                jsx("Create a token"),
                (credentials.new_token_url)(&link_host),
                cx,
            ));
        let kind_owned = kind.to_owned();
        let host_kind = kind_owned.clone();
        let view = cx.entity().downgrade();
        let host_input = self.integrations.drafts.input(
            format!("{kind}-token-host"),
            &host,
            default_host,
            DraftOptions::default(),
            window,
            cx,
            move |next, _, cx| {
                let kind = host_kind.clone();
                let _ = view.update(cx, |this, cx| {
                    this.integrations.hosts.insert(kind, next);
                    cx.notify();
                });
                true
            },
        );
        let host_ref = host_form(cx);
        let stores = self.stores.clone();
        let sources = form::secret_sources(&stores, cx);
        let (commit_view, secret_view) = (cx.entity().downgrade(), cx.entity().downgrade());
        let (commit_kind, secret_kind) = (kind_owned.clone(), kind_owned.clone());
        let (commit_key, secret_key) = (source_key.clone(), source_key.clone());
        let IntegrationsStateParts { drafts, form } = self.integrations.parts();
        let parts = form::secret_source_input(
            &host_ref,
            drafts,
            form,
            &sources,
            &stores,
            SecretSpec {
                key: format!("{kind}-token"),
                label: &format!("{label} token"),
                value: &draft,
                configured: is_saved && !saved_token.as_ref().is_some_and(is_reference),
                placeholder: None,
                mono: false,
                on_commit: Rc::new(move |next, cx| {
                    let (kind, key) = (commit_kind.clone(), commit_key.clone());
                    let _ = commit_view.update(cx, |this, cx| {
                        this.integrations.tokens.insert(kind, (key, json!(next)));
                        cx.notify();
                    });
                }),
                on_secret: Rc::new(move |secret, cx| {
                    let (kind, key) = (secret_kind.clone(), secret_key.clone());
                    let _ = secret_view.update(cx, |this, cx| {
                        this.integrations
                            .tokens
                            .insert(kind, (key, secret.unwrap_or(json!(""))));
                        cx.notify();
                    });
                }),
            },
            window,
            cx,
        );
        let label_text = |text: String| {
            div()
                .tw(14., 16.)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(text)
        };
        let fields = h_flex()
            .items_start()
            .gap_3()
            .child(
                v_flex()
                    .w(px(192.))
                    .flex_none()
                    .gap(px(6.))
                    .child(label_text(jsx("Host")))
                    .child(form::sm_input(&host_input, false, false, cx).w_full()),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .child(label_text(jsx("Token")))
                    .child(form::secret_source_row(parts)),
            );
        let status = if saved_hosts.is_empty() {
            t_with(
                "No token saved; the server uses {envVar} or the {cliName} login.",
                &[("envVar", credentials.token_env_var), ("cliName", credentials.cli_name)],
            )
        } else {
            t_with("Saved for {hosts}.", &[("hosts", &saved_hosts.join(", "))])
        };
        let tokens_for_save = tokens.clone();
        let remove = is_saved.then(|| {
            let (kind, host, tokens) = (kind_owned.clone(), normalized.clone(), tokens.clone());
            xs(SharedString::from(format!("{kind}-token-remove")), jsx("Remove"), Variant::Outline, !saving, cx)
                .when(!saving, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        this.save_token(kind.clone(), &tokens, host.clone(), json!(""), cx)
                    }))
                })
        });
        let (save_kind, save_host) = (kind_owned.clone(), normalized.clone());
        let footer = h_flex()
            .justify_between()
            .gap_3()
            .child(div().tw_xs().text_color(theme.muted_foreground).child(status))
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .children(remove)
                    .child(
                        xs(SharedString::from(format!("{kind}-token-save")), t("Save"), Variant::Primary, can_save, cx)
                            .when(can_save, |b| {
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.save_token(
                                        save_kind.clone(),
                                        &tokens_for_save,
                                        save_host.clone(),
                                        submission.clone(),
                                        cx,
                                    )
                                }))
                            }),
                    ),
            );
        v_flex()
            .gap_3()
            .when(saving, |d| d.opacity(0.64))
            .child(intro)
            .child(fields)
            .child(footer)
            .into_any_element()
    }

    /// Saves the whole token map; other tokens' redaction markers keep their values.
    fn save_token(&mut self, kind: String, tokens: &Value, host: String, token: Value, cx: &mut Context<Self>) {
        let mut next = tokens.as_object().cloned().unwrap_or_default();
        next.insert(host, token);
        let done_kind = kind.clone();
        self.save_host_settings(
            kind,
            json!({"tokens": Value::Object(next)}),
            move |this, ok, cx| {
                if ok {
                    this.integrations.tokens.remove(&done_kind);
                    this.discover(cx);
                }
            },
            cx,
        );
    }

    /// `SourceControlAccountSettings`: which CLI login each host uses, or the host turned off.
    fn render_accounts(
        &mut self,
        kind: &str,
        credentials: &Credentials,
        item: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let label = item.get("label").and_then(Value::as_str).unwrap_or(kind).to_owned();
        let (hosts, _, _) = self.host_credentials(kind, cx);
        let accounts = item
            .pointer("/auth/accounts")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let groups = group_accounts(&accounts);
        if groups.is_empty() {
            return div()
                .tw_xs()
                .child(kit::rich(
                    SharedString::from(format!("{kind}-sign-in-hint")),
                    "Sign in with <code>{2}</code> on the server host, then rescan to choose accounts here.",
                    &["", credentials.login_command],
                    theme.muted_foreground,
                    |_, _, _| {},
                    cx,
                ))
                .into_any_element();
        }
        let revealed = self.integrations.revealed.contains(kind);
        let saving = self.integrations.saving.contains(kind);
        let reveal_kind = kind.to_owned();
        let mono = theme.mono_font_family.clone();
        let login = move |account: &str, revealed: bool| {
            div()
                .min_w_0()
                .truncate()
                .font_family(mono.clone())
                .tw_2xs()
                .child(if revealed {
                    account.to_owned()
                } else {
                    redacted(account)
                })
        };
        let mut rows = vec![
            h_flex()
                .justify_between()
                .gap_3()
                .child(
                    div().max_w(px(672.)).tw(12., 19.5).child(kit::rich(
                        SharedString::from(format!("{kind}-accounts-intro")),
                        "Choose which <code>{2}</code> login each {3} host uses, or turn a host off.",
                        &["", credentials.cli_name, &label],
                        theme.muted_foreground,
                        |_, _, _| {},
                        cx,
                    )),
                )
                .child(
                    kit::ghost_icon_button(
                        SharedString::from(format!("{kind}-reveal")),
                        if revealed { Lucide::EyeOff } else { Lucide::Eye },
                        24.,
                        14.,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let revealed = &mut this.integrations.revealed;
                        if !revealed.remove(&reveal_kind) {
                            revealed.insert(reveal_kind.clone());
                        }
                        cx.notify();
                    })),
                )
                .into_any_element(),
        ];
        for group in groups {
            let choice = hosts.get(&group.host).cloned().unwrap_or(Value::Null);
            let enabled = choice.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            let pinned = choice.get("account").and_then(Value::as_str).map(str::to_owned);
            let stale = pinned
                .as_ref()
                .is_some_and(|account| !group.selectable.contains(account));
            let current = pinned.clone().filter(|_| !stale);
            let (toggle_kind, toggle_host, toggle_hosts) =
                (kind.to_owned(), group.host.clone(), hosts.clone());
            let mut block = v_flex().gap_2().child(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .tw_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(group.host.clone()),
                            )
                            .when(group.selectable.len() == 1, |d| {
                                d.child(
                                    h_flex()
                                        .min_w_0()
                                        .gap_1()
                                        .tw_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(jsx("Signed in as"))
                                        .child(login(&group.selectable[0], revealed)),
                                )
                            }),
                    )
                    .child(kit::switch(
                        SharedString::from(format!("{kind}-host-{}", group.host)),
                        enabled,
                        !saving,
                        {
                            let view = cx.entity().downgrade();
                            move |checked, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.save_account_choice(
                                        toggle_kind.clone(),
                                        &toggle_hosts,
                                        &toggle_host,
                                        Some(checked),
                                        None,
                                        cx,
                                    )
                                });
                            }
                        },
                        cx,
                    )),
            );
            if group.selectable.len() > 1 {
                let active = group
                    .active
                    .as_ref()
                    .map(|account| {
                        let login = if revealed { account.clone() } else { redacted(account) };
                        let mut text = String::new();
                        for part in crate::i18n::t_parts("Active {1} account (<RedactedLogin/>)") {
                            match part {
                                crate::i18n::Rich::Text(piece) => text.push_str(&piece),
                                crate::i18n::Rich::Value(_) => text.push_str(credentials.cli_name),
                                crate::i18n::Rich::Element { .. } => text.push_str(&login),
                            }
                        }
                        text
                    })
                    .unwrap_or_else(|| t_text("Active {1} account", &[credentials.cli_name], None));
                let mut choices = vec![kit::choice("active cli account", active)];
                choices.extend(group.selectable.iter().map(|account| {
                    kit::choice(
                        account.clone(),
                        if revealed {
                            account.clone()
                        } else {
                            redacted(account)
                        },
                    )
                }));
                let (pick_kind, pick_host, pick_hosts) =
                    (kind.to_owned(), group.host.clone(), hosts.clone());
                block = block.child(
                    h_flex()
                        .justify_between()
                        .gap_3()
                        .child(div().tw_xs().text_color(theme.muted_foreground).child(t("Account")))
                        .child(
                            kit::select(
                                SharedString::from(format!("{kind}-account-{}", group.host)),
                                choices,
                                current.clone().unwrap_or_else(|| "active cli account".into()),
                                {
                                    let view = cx.entity().downgrade();
                                    move |value: SharedString, _, cx| {
                                        let account = (value.as_ref() != "active cli account")
                                            .then(|| value.to_string());
                                        let _ = view.update(cx, |this, cx| {
                                            this.save_account_choice(
                                                pick_kind.clone(),
                                                &pick_hosts,
                                                &pick_host,
                                                None,
                                                Some(account),
                                                cx,
                                            )
                                        });
                                    }
                                },
                            )
                            .width(256.)
                            .enabled(!saving && enabled),
                        ),
                );
            }
            if stale {
                let (use_kind, use_host, use_hosts) =
                    (kind.to_owned(), group.host.clone(), hosts.clone());
                block = block.child(
                    h_flex()
                        .justify_between()
                        .gap_3()
                        .child(div().tw_xs().text_color(extra.warning).child(t_text(
                            "The chosen login is no longer signed in, so the active {1} login is used.",
                            &[credentials.cli_name],
                            None,
                        )))
                        .child(
                            xs(SharedString::from(format!("{kind}-use-active-{}", group.host)), jsx("Use active login"), Variant::Outline, !saving, cx)
                                .when(!saving, |b| {
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.save_account_choice(
                                            use_kind.clone(),
                                            &use_hosts,
                                            &use_host,
                                            None,
                                            Some(None),
                                            cx,
                                        )
                                    }))
                                }),
                        ),
                );
            }
            for (account, error) in &group.broken {
                block = block.child(
                    h_flex()
                        .flex_wrap()
                        .min_w_0()
                        .gap_1()
                        .tw_xs()
                        .text_color(theme.muted_foreground.opacity(0.7))
                        .child(login(account, revealed))
                        .child(
                            match error {
                                Some(error) => t_text(
                                    "<RedactedLogin/> <span>can't be used: {3}</span>",
                                    &["", "", error.as_str()],
                                    None,
                                ),
                                None => t_text(
                                    "<RedactedLogin/> <span>can't be used: {3} reports this login as invalid.</span>",
                                    &["", "", credentials.cli_name],
                                    None,
                                ),
                            }
                            .trim()
                            .to_owned(),
                        ),
                );
            }
            if let Some(variable) = &group.environment_variable {
                block = block.child(div().tw_xs().text_color(extra.warning).child(t_text(
                    "{1} is set on the server, so it overrides the account chosen here until it is unset.",
                    &[variable],
                    None,
                )));
            }
            rows.push(block.into_any_element());
        }
        v_flex().gap_4().children(rows).into_any_element()
    }

    /// `nextHostAccountChoices`, saved.
    fn save_account_choice(
        &mut self,
        kind: String,
        hosts: &Value,
        host: &str,
        enabled: Option<bool>,
        account: Option<Option<String>>,
        cx: &mut Context<Self>,
    ) {
        let next = next_host_choices(hosts, host, enabled, account);
        self.save_host_settings(
            kind,
            json!({"hosts": next}),
            |this, ok, cx| {
                if ok {
                    this.discover(cx);
                }
            },
            cx,
        );
    }

    /// `SourceControlAppSignInSettings`: the device-code sign-in through the host's app.
    fn render_app_sign_in(
        &mut self,
        kind: &str,
        app: &AppSignIn,
        account: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let host = app.hosts.first().copied().unwrap_or_default().to_owned();
        let (_, tokens, sign_ins) = self.host_credentials(kind, cx);
        let signed_in = sign_ins
            .get(&host)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        let token_overrides = has_token(tokens.get(&host));
        let can_sign_in = self.panes.access.can("source-control:write");
        let state = self
            .integrations
            .sign_in
            .get(kind)
            .cloned()
            .unwrap_or(SignIn::Idle);
        let waiting = match (&state, signed_in) {
            (SignIn::Waiting(prompt), false) => Some(prompt.clone()),
            _ => None,
        };
        let failed = match (&state, signed_in) {
            (SignIn::Failed(message), false) => Some(message.clone()),
            _ => None,
        };
        let revealed = self.integrations.revealed.contains(&format!("{kind}-app"));
        let mono = theme.mono_font_family.clone();
        let subtitle: AnyElement = if signed_in {
            match (&account, token_overrides) {
                (Some(account), false) => {
                    let reveal = format!("{kind}-app");
                    h_flex()
                        .min_w_0()
                        .gap_1()
                        .child(jsx("Signed in as"))
                        .child(
                            div()
                                .id(SharedString::from(format!("{kind}-app-account")))
                                .min_w_0()
                                .truncate()
                                .font_family(mono.clone())
                                .tw_2xs()
                                .cursor_pointer()
                                .tooltip(tip(t(if revealed { "Hide account" } else { "Show account" })))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let set = &mut this.integrations.revealed;
                                    if !set.remove(&reveal) {
                                        set.insert(reveal.clone());
                                    }
                                    cx.notify();
                                }))
                                .child(if revealed {
                                    account.clone()
                                } else {
                                    redacted(account)
                                }),
                        )
                        .into_any_element()
                }
                (_, true) => t("Signed in, but the token saved below is used while it can be read.")
                    .into_any_element(),
                _ => t("Signed in").into_any_element(),
            }
        } else if waiting.is_some() {
            t("Approve the app on GitHub to finish signing in.").into_any_element()
        } else {
            t("A far higher GitHub API rate limit than a personal token or gh login.")
                .into_any_element()
        };
        let action: AnyElement = if signed_in {
            let (kind, host, sign_ins) = (kind.to_owned(), host.clone(), sign_ins.clone());
            xs(SharedString::from(format!("{kind}-sign-out")), jsx("Sign out"), Variant::Outline, can_sign_in, cx)
                .when(can_sign_in, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        this.sign_out(kind.clone(), &sign_ins, host.clone(), cx)
                    }))
                })
                .into_any_element()
        } else if waiting.is_some() {
            let (kind, host) = (kind.to_owned(), host.clone());
            xs(SharedString::from(format!("{kind}-sign-in-cancel")), t("Cancel"), Variant::Ghost, true, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.integrations.sign_in.insert(kind.clone(), SignIn::Idle);
                    this.stores.client.call(
                        "sourceControl.signInCancel",
                        json!({"provider": kind, "host": host}),
                    );
                    cx.notify();
                }))
                .into_any_element()
        } else {
            let starting = matches!(state, SignIn::Starting);
            let enabled = can_sign_in && !starting;
            let (kind, host) = (kind.to_owned(), host.clone());
            xs(
                SharedString::from(format!("{kind}-sign-in")),
                t(if matches!(state, SignIn::Failed(_)) {
                    "Try again"
                } else {
                    "Sign in with GitHub"
                }),
                Variant::Primary,
                enabled,
                cx,
            )
            .when(enabled, |b| {
                b.on_click(cx.listener(move |this, _, _, cx| this.start_sign_in(kind.clone(), host.clone(), cx)))
            })
            .into_any_element()
        };
        let icon = img(Arc::new(Image::from_bytes(ImageFormat::Png, APP_ICON.to_vec()))).size_full();
        let mark = div()
            .relative()
            .size(px(40.))
            .flex_none()
            .child(icon)
            .when(signed_in, |d| {
                d.child(
                    div()
                        .absolute()
                        .right(px(-4.))
                        .bottom(px(-4.))
                        .size(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_2()
                        .border_color(extra.card)
                        .bg(super::diagnostics::success())
                        .text_color(white())
                        .child(lucide(Lucide::Check).size(px(10.))),
                )
            });
        let muted_strip = theme.background.blend(extra.card).blend(theme.muted.opacity(0.4));
        let copied = self.integrations.copied.as_deref() == Some(kind);
        v_flex()
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(if failed.is_some() {
                theme.danger.opacity(0.4)
            } else {
                theme.border
            })
            .bg(theme.background.blend(extra.card))
            .child(
                h_flex()
                    .gap_3()
                    .p_3()
                    .child(mark)
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap(px(2.))
                            .child(
                                div()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(app.app_name),
                            )
                            .child(div().tw_xs().text_color(theme.muted_foreground).child(subtitle)),
                    )
                    .child(div().flex_none().child(action)),
            )
            .children(waiting.map(|prompt| {
                let code_text = prompt
                    .get("userCode")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let uri = prompt
                    .get("verificationUri")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let expires = prompt.get("expiresAt").and_then(Value::as_i64);
                let cells = h_flex()
                    .gap_1()
                    .font_family(theme.mono_font_family.clone())
                    .tw_lg()
                    .font_weight(FontWeight::MEDIUM)
                    .children(code_text.chars().map(|ch| {
                        if ch == '-' {
                            div()
                                .px(px(2.))
                                .text_color(theme.muted_foreground)
                                .child("–")
                                .into_any_element()
                        } else {
                            div()
                                .h(px(40.))
                                .w(px(32.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.background)
                                .shadow(kit::shadow_xs())
                                .child(ch.to_string())
                                .into_any_element()
                        }
                    }));
                let (copy_code, open_code, open_kind, copy_kind) =
                    (code_text.clone(), code_text.clone(), kind.to_owned(), kind.to_owned());
                h_flex()
                    .gap_6()
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(muted_strip)
                    .px_3()
                    .py_4()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(cells)
                            .child(
                                kit::ghost_icon_button(
                                    SharedString::from(format!("{kind}-copy-code")),
                                    if copied { Lucide::Check } else { Lucide::Copy },
                                    24.,
                                    14.,
                                    cx,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_sign_in_code(copy_kind.clone(), copy_code.clone(), cx)
                                })),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .items_end()
                            .gap_2()
                            .child(
                                super::panes::sm_button(
                                    SharedString::from(format!("{kind}-open-github")),
                                    jsx("Copy code & open GitHub"),
                                    Variant::Primary,
                                    true,
                                    cx,
                                )
                                .child(lucide(Lucide::ExternalLink).size(px(14.)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_sign_in_code(open_kind.clone(), open_code.clone(), cx);
                                    cx.open_url(&uri);
                                })),
                            )
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(div().size(px(6.)).rounded_full().bg(extra.warning))
                                    .child(t_text(
                                        "Waiting for approval · code expires at {1}",
                                        &[&crate::ui::timeline::short_time(expires, cx)],
                                        None,
                                    )),
                            ),
                    )
            }))
            .when(signed_in, |d| {
                d.child(
                    h_flex()
                        .flex_wrap()
                        .gap_x_3()
                        .gap_y_1()
                        .border_t_1()
                        .border_color(theme.border)
                        .bg(muted_strip)
                        .px_3()
                        .py_2()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(jsx("Reaches repositories in accounts and organizations that installed the app.")),
                        )
                        .child(external_link(
                            SharedString::from(format!("{kind}-install-app")),
                            jsx("Install on an organization"),
                            app.install_url.to_owned(),
                            cx,
                        ))
                        .child(external_link(
                            SharedString::from(format!("{kind}-manage-app")),
                            jsx("Manage on GitHub"),
                            app.revoke_url.to_owned(),
                            cx,
                        )),
                )
            })
            .children(failed.map(|message| {
                div()
                    .border_t_1()
                    .border_color(theme.danger.opacity(0.2))
                    .bg(theme.background.blend(extra.card).blend(theme.danger.opacity(0.05)))
                    .px_3()
                    .py_2()
                    .tw_xs()
                    .text_color(theme.danger)
                    .child(message)
            }))
            .into_any_element()
    }

    fn copy_sign_in_code(&mut self, kind: String, code: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(code));
        self.integrations.copied = Some(kind.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1_500))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.integrations.copied.as_deref() == Some(kind.as_str()) {
                    this.integrations.copied = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn start_sign_in(&mut self, kind: String, host: String, cx: &mut Context<Self>) {
        self.integrations.sign_in.insert(kind.clone(), SignIn::Starting);
        let input = json!({"provider": kind, "host": host});
        let start = self
            .stores
            .client
            .call_with_reply("sourceControl.signInStart", input.clone());
        let client = self.stores.client.clone();
        cx.spawn(async move |this, cx| {
            let started = start
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let prompt = match started {
                Ok(prompt) => prompt,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.integrations.sign_in.insert(
                            kind.clone(),
                            SignIn::Failed(crate::model::vcs::error_message(&error)),
                        );
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.integrations
                    .sign_in
                    .insert(kind.clone(), SignIn::Waiting(prompt.clone()));
                cx.notify();
            });
            let finished = client
                .call_with_reply("sourceControl.signInWait", input)
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                // A newer attempt, a cancel, or a sign-out owns the state by now.
                let current = matches!(
                    this.integrations.sign_in.get(&kind),
                    Some(SignIn::Waiting(p)) if *p == prompt
                );
                if !current {
                    return;
                }
                match finished {
                    Ok(_) => {
                        this.integrations.sign_in.insert(kind.clone(), SignIn::Idle);
                        this.discover(cx);
                    }
                    Err(error) => {
                        this.integrations.sign_in.insert(
                            kind.clone(),
                            SignIn::Failed(crate::model::vcs::error_message(&error)),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Clears this host's session; other hosts' redaction markers keep theirs.
    fn sign_out(&mut self, kind: String, sign_ins: &Value, host: String, cx: &mut Context<Self>) {
        self.integrations.sign_in.insert(kind.clone(), SignIn::Idle);
        let mut next = sign_ins.as_object().cloned().unwrap_or_default();
        next.insert(host, json!(""));
        self.save_host_settings(
            kind,
            json!({"signIns": Value::Object(next)}),
            |this, ok, cx| {
                if ok {
                    this.discover(cx);
                }
            },
            cx,
        );
    }
}

/// Split borrows of the drafts and form state the providers form writes into.
pub(super) struct IntegrationsStateParts<'a> {
    pub drafts: &'a mut Drafts,
    pub form: &'a mut FormState,
}

impl IntegrationsState {
    pub fn parts(&mut self) -> IntegrationsStateParts<'_> {
        IntegrationsStateParts {
            drafts: &mut self.drafts,
            form: &mut self.form,
        }
    }
}

/// `groupHostAccounts`.
struct HostAccounts {
    host: String,
    active: Option<String>,
    selectable: Vec<String>,
    broken: Vec<(String, Option<String>)>,
    environment_variable: Option<String>,
}

fn group_accounts(accounts: &[Value]) -> Vec<HostAccounts> {
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
    let mut hosts: Vec<String> = Vec::new();
    for account in accounts {
        if let Some(host) = text(account, "host")
            && !hosts.contains(&host)
        {
            hosts.push(host);
        }
    }
    hosts
        .into_iter()
        .map(|host| {
            let entries: Vec<&Value> = accounts
                .iter()
                .filter(|a| text(a, "host").as_deref() == Some(host.as_str()))
                .collect();
            let stored: Vec<&Value> = entries
                .iter()
                .copied()
                .filter(|a| a.get("environmentVariable").is_none())
                .collect();
            let selectable: Vec<&Value> = stored
                .iter()
                .copied()
                .filter(|a| a.get("authenticated") == Some(&json!(true)))
                .collect();
            HostAccounts {
                active: selectable
                    .iter()
                    .find(|a| a.get("active") == Some(&json!(true)))
                    .or(selectable.first())
                    .and_then(|a| text(a, "account")),
                selectable: selectable.iter().filter_map(|a| text(a, "account")).collect(),
                broken: stored
                    .iter()
                    .filter(|a| a.get("authenticated") != Some(&json!(true)))
                    .filter_map(|a| Some((text(a, "account")?, text(a, "error"))))
                    .collect(),
                environment_variable: entries.iter().find_map(|a| text(a, "environmentVariable")),
                host,
            }
        })
        .collect()
}

/// `nextHostAccountChoices`: an enabled host on the active login needs no entry.
fn next_host_choices(
    current: &Value,
    host: &str,
    enabled: Option<bool>,
    account: Option<Option<String>>,
) -> Value {
    let previous = current.get(host).cloned().unwrap_or(Value::Null);
    let enabled = enabled
        .or_else(|| previous.get("enabled").and_then(Value::as_bool))
        .unwrap_or(true);
    let account = match account {
        None => previous
            .get("account")
            .and_then(Value::as_str)
            .map(str::to_owned),
        Some(next) => next,
    };
    let mut rest = current.as_object().cloned().unwrap_or_default();
    rest.remove(host);
    if !(enabled && account.is_none()) {
        let mut choice = serde_json::Map::new();
        choice.insert("enabled".into(), json!(enabled));
        if let Some(account) = account {
            choice.insert("account".into(), json!(account));
        }
        rest.insert(host.to_owned(), Value::Object(choice));
    }
    Value::Object(rest)
}

#[cfg(test)]
mod tests {
    use super::{group_accounts, next_host_choices, redacted};
    use serde_json::json;

    #[test]
    fn redaction_keeps_the_shape() {
        let hidden = redacted("octo-cat@example.com");
        assert_eq!(hidden.len(), "octo-cat@example.com".len());
        assert_eq!(hidden.chars().nth(4), Some('-'));
        assert_eq!(hidden.chars().nth(8), Some('@'));
        assert_ne!(hidden, "octo-cat@example.com");
        assert_eq!(redacted("octo-cat@example.com"), hidden);
    }

    #[test]
    fn host_choices_match_the_web() {
        let hosts = json!({"github.com": {"enabled": false}});
        assert_eq!(next_host_choices(&hosts, "github.com", Some(true), None), json!({}));
        assert_eq!(
            next_host_choices(&json!({}), "ghe.io", None, Some(Some("me".into()))),
            json!({"ghe.io": {"enabled": true, "account": "me"}})
        );
        let groups = group_accounts(&[
            json!({"host": "github.com", "account": "a", "active": false, "authenticated": true}),
            json!({"host": "github.com", "account": "b", "active": true, "authenticated": true}),
            json!({"host": "github.com", "account": "c", "active": false, "authenticated": false, "error": "expired"}),
        ]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].active.as_deref(), Some("b"));
        assert_eq!(groups[0].selectable, vec!["a", "b"]);
        assert_eq!(groups[0].broken, vec![("c".to_owned(), Some("expired".to_owned()))]);
    }
}
