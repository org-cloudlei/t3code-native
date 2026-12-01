//! `CloudVoiceConfiguration.tsx`: turning on a cloud provider for dictation on an environment,
//! with its API key (and, for OpenRouter, the exact model).

use crate::i18n::{t, t_text, t_with};
use crate::ui::settings::kit::jsx;
use crate::environment::EnvId;
use crate::state::Stores;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::kit;
use crate::ui::widgets::Typography;
use crate::voice::consent::Destination;
use crate::voice::speech::{CloudProvider, is_cloud_api_key, is_cloud_model_id};
use crate::voice::{VoiceSession, wire};
use crate::model::str_field;
use crate::ui::settings::providers::form::{SecretSource, is_one_password_reference, secret_sources_in};
use crate::ui::settings::providers::secret_fields::source_select;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::rc::Rc;

enum Load<T> {
    Loading,
    Ready(T),
    Failed,
}

pub struct CloudDialog {
    pub provider: CloudProvider,
    pub env: EnvId,
    pub active: bool,
    presence: Load<Value>,
    models: Load<Vec<(String, String)>>,
    remove: bool,
    busy: bool,
    error: Option<String>,
    model: String,
    current_model: Option<String>,
    key: Entity<InputState>,
    /// The key's reference in `source`, unmasked like the web's reference `Input`.
    reference: Entity<InputState>,
    /// The secret provider the key is read from, or `None` for a typed key.
    source: Option<String>,
    sources: Vec<SecretSource>,
    /// The saved key's reference, when it names one of `sources`.
    saved_reference: Option<Value>,
    clear_fields: bool,
    key_placeholder: SharedString,
    search: Entity<InputState>,
    listing: bool,
    focus: FocusHandle,
    on_close: Rc<dyn Fn(&mut App)>,
    _subscriptions: Vec<Subscription>,
}

impl CloudDialog {
    pub fn new(provider: CloudProvider, env: EnvId, active: bool, on_close: Rc<dyn Fn(&mut App)>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(t("Enter API key")));
        let stores = Stores::get(cx);
        let config_store = stores.config_for(&env, cx);
        let config = &config_store.read(cx).config;
        let sources = secret_sources_in(config);
        let saved_reference = config
            .settings
            .pointer(&format!("/cloudSpeechCredentials/{}", provider.id()))
            .filter(|existing| {
                existing.is_object()
                    && str_field(existing, "reference").is_some()
                    && str_field(existing, "provider").is_some_and(|id| sources.iter().any(|s| s.id == id))
            })
            .cloned();
        let initial_reference = saved_reference
            .as_ref()
            .and_then(|r| str_field(r, "reference"))
            .unwrap_or_default()
            .to_owned();
        let reference = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("op://vault/item/field")
                .default_value(initial_reference)
        });
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search transcription models")));
        let session = VoiceSession::global(cx);
        let current_model = session
            .read(cx)
            .grants()
            .audio
            .grant()
            .filter(|_| active)
            .and_then(|grant| match &grant.destination {
                Destination::Cloud { model, .. } => model.clone(),
                Destination::Environment { .. } | Destination::Device => None,
            });
        let subscriptions = vec![
            cx.subscribe(&key, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    this.error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.submit(cx),
                _ => {}
            }),
            cx.subscribe(&reference, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    this.error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.submit(cx),
                _ => {}
            }),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change | InputEvent::Focus => {
                    this.listing = true;
                    cx.notify();
                }
                _ => {}
            }),
        ];
        let mut this = Self {
            provider,
            env,
            active,
            presence: Load::Loading,
            models: Load::Loading,
            remove: false,
            busy: false,
            error: None,
            model: current_model.clone().unwrap_or_default(),
            current_model,
            key,
            source: saved_reference.as_ref().and_then(|r| str_field(r, "provider")).map(str::to_owned),
            reference,
            sources,
            saved_reference,
            clear_fields: false,
            key_placeholder: t("Enter API key").into(),
            search,
            listing: false,
            focus: cx.focus_handle(),
            on_close,
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        if this.routed() {
            this.refresh_models(cx);
        }
        this.focus.focus(window, cx);
        this
    }

    fn routed(&self) -> bool {
        self.provider == CloudProvider::OpenRouter
    }

    fn client(&self, cx: &App) -> crate::client::ClientHandle {
        Stores::get(cx).client.on(&self.env)
    }

    fn connected(&self, cx: &App) -> bool {
        Stores::get(cx).environments.read(cx).phase(&self.env) == crate::environment::Phase::Connected
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.connected(cx) {
            return;
        }
        self.presence = Load::Loading;
        let client = self.client(cx);
        cx.spawn(async move |this, cx| {
            let keys = wire::cloud_keys(&client).await;
            let _ = this.update(cx, |this, cx| {
                this.presence = match keys {
                    Ok(keys) => Load::Ready(keys),
                    Err(_) => Load::Failed,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_models(&mut self, cx: &mut Context<Self>) {
        if !self.connected(cx) {
            return;
        }
        self.models = Load::Loading;
        let client = self.client(cx);
        cx.spawn(async move |this, cx| {
            let models = wire::cloud_models(&client).await;
            let _ = this.update(cx, |this, cx| {
                this.models = match models {
                    Ok(models) => Load::Ready(models),
                    Err(_) => Load::Failed,
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether a key is saved; `None` until known, or on a server that predates the provider.
    fn saved(&self) -> Option<bool> {
        match &self.presence {
            Load::Ready(keys) => keys.get(self.provider.id()).and_then(Value::as_bool),
            _ => None,
        }
    }

    fn draft(&self, cx: &App) -> String {
        let field = if self.source.is_some() { &self.reference } else { &self.key };
        field.read(cx).value().trim().to_owned()
    }

    /// A typed key, or a reference the picked source accepts (`secretRequestReference`).
    fn credential(&self, cx: &App) -> Option<Value> {
        let draft = self.draft(cx);
        match &self.source {
            Some(source) => (self.sources.iter().any(|s| s.id == *source) && is_one_password_reference(&draft))
                .then(|| json!({"provider": source, "reference": draft})),
            None => is_cloud_api_key(&draft).then(|| json!(draft)),
        }
    }

    /// A credential other than the saved reference.
    fn key_changed(&self, cx: &App) -> bool {
        self.credential(cx).is_some_and(|credential| Some(&credential) != self.saved_reference.as_ref())
    }

    fn pick_source(&mut self, source: Option<String>, cx: &mut Context<Self>) {
        self.source = source;
        self.error = None;
        self.clear_fields = true;
        cx.notify();
    }

    /// Clears the fields after a source pick, and names a saved key in the typed field's
    /// placeholder (`SecretInput configured`).
    fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.clear_fields) {
            for field in [&self.key, &self.reference] {
                field.update(cx, |state, cx| state.set_value("", window, cx));
            }
        }
        let placeholder: SharedString = if self.saved() == Some(true) {
            t("Stored secret, enter a new value to replace").into()
        } else {
            t("Enter API key").into()
        };
        if placeholder != self.key_placeholder {
            self.key_placeholder = placeholder.clone();
            self.key.update(cx, |state, cx| state.set_placeholder(placeholder, window, cx));
        }
    }

    fn editing_key(&self) -> bool {
        self.saved().is_some() && (self.routed() || self.active || self.saved() == Some(false))
    }

    fn listed(&self) -> Option<&Vec<(String, String)>> {
        match &self.models {
            Load::Ready(models) => Some(models),
            _ => None,
        }
    }

    fn model_chosen(&self) -> bool {
        is_cloud_model_id(&self.model) && self.listed().is_some_and(|m| m.iter().any(|(id, _)| *id == self.model))
    }

    fn model_changed(&self) -> bool {
        self.model != self.current_model.clone().unwrap_or_default()
    }

    fn can_submit(&self, cx: &App) -> bool {
        let credential = self.credential(cx).is_some();
        if self.routed() {
            let key_ready = if self.draft(cx).is_empty() { self.saved() == Some(true) } else { credential };
            self.model_chosen() && key_ready && (!self.active || self.model_changed() || self.key_changed(cx))
        } else {
            credential
        }
    }

    fn destination(&self) -> Destination {
        Destination::Cloud {
            environment_id: self.env.as_str().to_owned(),
            provider: self.provider.id().to_owned(),
            model: (self.routed() && is_cloud_model_id(&self.model)).then(|| self.model.clone()),
        }
    }

    fn enable(&self, cx: &mut App) {
        let destination = self.destination();
        VoiceSession::global(cx).update(cx, |session, cx| session.choose_destination(Some(destination), cx));
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let close = self.on_close.clone();
        cx.defer(move |cx| close(cx));
    }

    fn save_key(&mut self, value: Value, then_enable: bool, cx: &mut Context<Self>) {
        if !self.connected(cx) || self.busy {
            return;
        }
        self.error = None;
        self.busy = true;
        let client = self.client(cx);
        let provider = self.provider;
        cx.spawn(async move |this, cx| {
            let saved = wire::set_cloud_key(&client, provider, value).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match saved {
                    Ok(_) => {
                        this.refresh(cx);
                        if then_enable {
                            this.enable(cx);
                        }
                        this.close(cx);
                    }
                    Err(_) => this.error = Some(t("Couldn’t save this change. Check your connection and try again.")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.can_submit(cx) || self.busy {
            return;
        }
        let grant_changes = !self.active || self.model_changed();
        if let Some(credential) = self.credential(cx).filter(|_| !self.routed() || self.key_changed(cx)) {
            return self.save_key(credential, grant_changes, cx);
        }
        if grant_changes {
            self.enable(cx);
        }
        self.close(cx);
    }

    fn render_key_field(&self, env_label: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let draft = self.draft(cx);
        let credential = self.credential(cx);
        let saved = self.saved();
        let hint = if !draft.is_empty() && credential.is_none() {
            if self.source.is_some() {
                t_with("Use a 1Password reference like {example}.", &[("example", "op://vault/item/field")])
            } else {
                t("Enter an API key, not a URL or secret reference.")
            }
        } else if self.active && !self.routed() {
            t("Updating the key keeps dictation enabled.")
        } else if self.routed() && saved == Some(true) {
            t("Leave blank to keep the saved key.")
        } else {
            t_with("Anyone with dictation access to {environment} can bill this key.", &[("environment", env_label)])
        };
        v_flex()
            .gap_2()
            .child(
                div()
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t(if self.routed() && saved == Some(true) { "Replace API key" } else { "API key" })),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap_2()
                    .when(!self.sources.is_empty(), |row| {
                        let view = cx.entity().downgrade();
                        row.child(source_select(
                            "voice-cloud-key-source".into(),
                            self.source.clone(),
                            &self.sources,
                            Rc::new(move |source, cx| {
                                let _ = view.update(cx, |this, cx| this.pick_source(source, cx));
                            }),
                            cx,
                        ))
                    })
                    .child(
                        div().flex_1().min_w_0().child(
                            kit::input_field(if self.source.is_some() { &self.reference } else { &self.key }, 396., false, cx)
                                .w_full(),
                        ),
                    ),
            )
            .child(div().tw_sm().text_color(theme.muted_foreground).child(hint))
            .into_any_element()
    }

    fn render_model_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(models) = self.listed() else {
            return match self.models {
                Load::Failed => kit::outline_button("voice-cloud-models-retry", None, jsx("Retry loading models"), true, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_models(cx)))
                    .into_any_element(),
                _ => div().tw_sm().text_color(theme.muted_foreground).child(jsx("Loading transcription models…")).into_any_element(),
            };
        };
        let query = self.search.read(cx).value().trim().to_lowercase();
        let selected = models.iter().find(|(id, _)| *id == self.model).cloned();
        let delisted = self.current_model.as_ref().filter(|current| !models.iter().any(|(id, _)| id == *current));
        let matches: Vec<(String, String)> = models
            .iter()
            .filter(|(id, name)| query.is_empty() || name.to_lowercase().contains(&query) || id.to_lowercase().contains(&query))
            .cloned()
            .collect();
        let list = self.listing.then(|| {
            v_flex()
                .id("voice-cloud-model-list")
                .max_h(px(256.))
                .overflow_y_scroll()
                .p_1()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .when(matches.is_empty(), |d| {
                    d.child(div().px_2().py(px(6.)).tw_sm().text_color(theme.muted_foreground).child(jsx("No transcription model matches.")))
                })
                .children(matches.into_iter().enumerate().map(|(index, (id, name))| {
                    let pick = id.clone();
                    crate::ui::popup::item(SharedString::from(format!("voice-cloud-model-{index}")), cx)
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(div().truncate().child(name))
                                .child(div().truncate().tw_xs().text_color(theme.muted_foreground).child(id)),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.model = pick.clone();
                            this.listing = false;
                            let label = this.listed().and_then(|m| m.iter().find(|(id, _)| *id == pick)).map(|(_, n)| n.clone()).unwrap_or_default();
                            this.search.update(cx, |state, cx| state.set_value(label, window, cx));
                            cx.notify();
                        }))
                }))
        });
        v_flex()
            .gap_1()
            .child(kit::input_field(&self.search, 396., true, cx).w_full())
            .children(list)
            .map(|d| match (delisted, &selected) {
                (Some(current), _) => d.child(
                    div()
                        .tw_sm()
                        .text_color(theme.danger)
                        .child(t_text(
                            "OpenRouter no longer lists {1}. Dictation stays off until you choose another model.",
                            &[current],
                            None,
                        )),
                ),
                (None, Some((id, _))) => d.child(div().truncate().tw_xs().text_color(theme.muted_foreground).child(id.clone())),
                _ => d,
            })
            .into_any_element()
    }
}

impl Render for CloudDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_fields(window, cx);
        let theme = cx.theme().clone();
        let stores = Stores::get(cx);
        let env_label = VoiceSession::env_label(&stores, &self.env, cx).unwrap_or_default();
        let name = self.provider.label();
        let company = self.provider.company();
        let routed = self.routed();
        let connected = self.connected(cx);
        let saved = self.saved();
        let title = if self.remove {
            t_with("Remove the {company} key?", &[("company", company)])
        } else if self.active {
            if routed {
                t("Manage OpenRouter dictation")
            } else {
                t_with("Manage {company} key", &[("company", company)])
            }
        } else {
            t_with("Use {name} for dictation?", &[("name", name)])
        };
        let description = if self.remove {
            t_with(
                "Everyone using {name} for dictation on {environment} will lose access.",
                &[("name", name), ("environment", &env_label)],
            )
        } else if self.active && !routed {
            t_with("Anyone with dictation access to {environment} can use this API key.", &[("environment", &env_label)])
        } else {
            self.provider.disclosure(&env_label)
        };
        let muted = |text: String| div().tw_sm().text_color(theme.muted_foreground).child(text).into_any_element();
        let body: Option<AnyElement> = (!self.remove).then(|| {
            if !connected {
                div().child(t_text("Connect to {1} with dictation access to continue.", &[&env_label], None)).into_any_element()
            } else if matches!(self.presence, Load::Failed) && saved.is_none() {
                kit::outline_button("voice-cloud-key-retry", None, jsx("Retry loading API key"), true, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                    .into_any_element()
            } else if routed && matches!(self.presence, Load::Ready(_)) && saved.is_none() {
                div().child(t_text("Update {1} to use OpenRouter dictation.", &[&env_label], None)).into_any_element()
            } else if saved.is_none() {
                div().child(jsx("Checking for an API key…")).into_any_element()
            } else if routed {
                v_flex()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap_2()
                            .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(t("Model")))
                            .child(self.render_model_picker(cx)),
                    )
                    .child(if self.editing_key() {
                        self.render_key_field(&env_label, cx)
                    } else if saved == Some(false) {
                        div().child(t_text("Ask an administrator on {1} to add an API key.", &[&env_label], None)).into_any_element()
                    } else {
                        muted(t_text(
                            "Uses the API key saved on {1}. This choice applies only to this device.",
                            &[&env_label],
                            None,
                        ))
                    })
                    .into_any_element()
            } else if self.editing_key() {
                self.render_key_field(&env_label, cx)
            } else if saved == Some(false) {
                div().child(t_text("Ask an administrator on {1} to add an API key.", &[&env_label], None)).into_any_element()
            } else {
                muted(jsx("This choice applies only to this device. Choose Off to stop sharing."))
            }
        });
        let busy = self.busy;
        let can_submit = self.can_submit(cx);
        let mut footer = dialog::footer(cx);
        if connected && saved == Some(true) && (self.active || routed) && !self.remove {
            footer = footer.child(
                div().mr_auto().child(
                    dialog::button_with("voice-cloud-remove-start", None, jsx("Remove key…"), Variant::Ghost, !busy, cx)
                        .h(px(28.))
                        .when(!busy, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.remove = true;
                                cx.notify();
                            }))
                        }),
                ),
            );
        }
        footer = footer.child(
            dialog::button_with("voice-cloud-cancel", None, t("Cancel"), Variant::Outline, !busy, cx)
                .h(px(28.))
                .when(!busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.close(cx)))),
        );
        if connected {
            let primary = if self.remove {
                Some(
                    dialog::button_with("voice-cloud-remove", None, jsx("Remove key"), Variant::Destructive, !busy, cx)
                        .when(!busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.save_key(Value::Null, false, cx)))),
                )
            } else if routed {
                (saved.is_some()).then(|| {
                    let label = t(if self.active { "Save" } else { "Save and enable" });
                    let enabled = !busy && can_submit;
                    dialog::button_with("voice-cloud-save", None, label, Variant::Primary, enabled, cx)
                        .when(enabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.submit(cx))))
                })
            } else if self.editing_key() {
                let label = t(if self.active { "Save key" } else { "Save and enable" });
                let enabled = !busy && self.credential(cx).is_some();
                Some(
                    dialog::button_with("voice-cloud-save", None, label, Variant::Primary, enabled, cx)
                        .when(enabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.submit(cx)))),
                )
            } else if saved == Some(true) && !self.active {
                Some(
                    dialog::button("voice-cloud-use", None, t_text("Use {1}", &[name], None), Variant::Primary, cx).on_click(cx.listener(|this, _, _, cx| {
                        this.enable(cx);
                        this.close(cx);
                    })),
                )
            } else {
                None
            };
            footer = footer.children(primary.map(|b| b.h(px(28.))));
        }
        let viewport = window.viewport_size();
        let popup = dialog::popup("voice-cloud-dialog", 448., cx)
            .child(dialog::header(title, Some(description.into()), cx))
            .children(body.map(|body| div().px_6().pt_1().pb_6().tw_sm().child(body)))
            .children(self.error.clone().map(|error| div().px_6().pb_4().tw_sm().text_color(theme.danger).child(error)))
            .child(footer)
            .when(!busy, |d| {
                d.child(dialog::close_button("voice-cloud-close", cx).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
            });
        deferred(
            anchored().position(point(px(0.), px(0.))).child(
                dialog::overlay("voice-cloud-overlay", cx)
                    .w(viewport.width)
                    .h(viewport.height)
                    .track_focus(&self.focus)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            this.close(cx);
                        }
                    }))
                    .child(popup),
            ),
        )
        .with_priority(3)
    }
}
