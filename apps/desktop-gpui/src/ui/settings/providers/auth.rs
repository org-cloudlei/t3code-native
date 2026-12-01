//! Signing in from Providers: `ProviderAuthenticationSection.tsx` (with the terminal of
//! `ProviderAuthTerminal.tsx`), and the setup dispatch of `ProviderInstanceRow` in
//! `ProviderSettingsPanel.tsx`. Antigravity's `ProviderSetupSection.tsx` is in `auth_setup.rs`,
//! Codex's managed setup in `codex.rs`.

use super::InstanceRow;
use super::auth_setup::AntigravitySetup;
use super::auth_terminal::AuthTerminal;
use super::drivers;
use crate::i18n::t_jsx;
use super::jsx::confirm_answers;
use super::layout;
use crate::i18n::{Rich, t, t_parts, t_with};
use crate::model::str_field;
use crate::state::Stores;
use crate::ui::dialog::Variant;
use crate::ui::settings::panes::sm_button;
use crate::ui::settings::{SettingsView, kit};
use crate::ui::widgets::{Typography, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

/// The setup views of the instance Settings shows.
#[derive(Default)]
pub struct AuthState {
    sections: HashMap<String, Entity<AuthSection>>,
    setups: HashMap<String, Entity<AntigravitySetup>>,
}

/// A server stream for one instance (`provider.auth.subscribe`, `provider.install.subscribe`):
/// its latest value, kept current from the stream store.
pub(crate) struct Watch {
    pub value: Option<Value>,
}

/// Subscribes `tag` for `instance_id` while the entity lives, and re-renders it when the value
/// changes. `slot` picks the entity's `Watch`.
pub(crate) fn watch<T: 'static>(
    tag: &'static str,
    instance_id: &str,
    slot: fn(&mut T) -> &mut Watch,
    cx: &mut Context<T>,
) -> (Watch, Vec<Subscription>) {
    let stores = Stores::get(cx);
    let key = format!("provider-setup:{tag}:{instance_id}:{}", cx.entity_id());
    stores
        .client
        .subscribe(key.clone(), tag, json!({"instanceId": instance_id}));
    let observed = key.clone();
    let released = (stores.clone(), key.clone());
    let subscriptions = vec![
        cx.observe(&stores.streams, move |this, streams, cx| {
            let next = streams.read(cx).items.get(&observed).cloned();
            let watch = slot(this);
            if watch.value != next {
                watch.value = next;
                cx.notify();
            }
        }),
        cx.on_release(move |_, cx| {
            let (stores, key) = released;
            stores.client.unsubscribe(key.clone());
            stores.streams.update(cx, |store, _| store.items.remove(&key));
        }),
    ];
    let value = stores.streams.read(cx).items.get(&key).cloned();
    (Watch { value }, subscriptions)
}

/// The live `ServerProvider` for an instance.
pub(crate) fn live_provider(stores: &Stores, instance_id: &str, cx: &App) -> Option<Value> {
    stores
        .config
        .read(cx)
        .config
        .provider(instance_id)
        .map(|p| p.raw.clone())
}

/// A failed setup RPC's message, or `fallback` when the server sent none.
pub(crate) fn failure_text(error: &str, fallback: &str) -> String {
    let error = error.trim();
    if error.is_empty() {
        fallback.to_owned()
    } else {
        error.to_owned()
    }
}

/// `isWebUrl`.
pub(crate) fn is_web_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// `RedactedSensitiveText`: the email blurred into stand-in letters until clicked.
pub(crate) fn redacted_email(
    id: impl Into<ElementId>,
    email: &str,
    revealed: bool,
    on_toggle: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let foreground = theme.foreground;
    div()
        .id(id.into())
        .min_w_0()
        .truncate()
        .rounded(px(2.))
        .font_family(theme.mono_font_family.clone())
        .text_size(px(11.))
        .text_color(theme.muted_foreground)
        .cursor_pointer()
        .hover(move |s| s.text_color(foreground))
        .tooltip(tip(if revealed {
            t("Click to hide email")
        } else {
            t("Click to reveal email")
        }))
        .child(if revealed {
            email.to_owned()
        } else {
            drivers::redacted(email)
        })
        .on_click(move |_, window, cx| on_toggle(window, cx))
}

/// A `size="sm"` field that saves as it is typed, as the auth forms' controlled inputs do.
pub(crate) fn live_input<T: 'static>(
    inputs: &mut HashMap<String, Entity<InputState>>,
    key: &str,
    masked: bool,
    placeholder: &str,
    on_enter: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
    window: &mut Window,
    cx: &mut Context<T>,
) -> (Entity<InputState>, Option<Subscription>) {
    if let Some(input) = inputs.get(key) {
        return (input.clone(), None);
    }
    let placeholder = SharedString::from(placeholder.to_owned());
    let input = cx.new(|cx| InputState::new(window, cx).masked(masked).placeholder(placeholder));
    let subscription = cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, window, cx| {
        match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => on_enter(this, window, cx),
            _ => {}
        }
    });
    inputs.insert(key.to_owned(), input.clone());
    (input, Some(subscription))
}

/// `ProviderAuthenticationSection`: the Account row, with whatever the provider asks for while
/// signing in (a device code, a terminal, credentials, a pasted callback URL).
pub struct AuthSection {
    pub instance_id: String,
    /// Shown in the Add provider wizard rather than an instance's Setup section.
    pub wizard: bool,
    stores: Stores,
    auth: Watch,
    method_id: String,
    /// `flowId:interactionId` the typed values belong to.
    draft_id: String,
    inputs: HashMap<String, Entity<InputState>>,
    error: Option<String>,
    pending: bool,
    revealed: bool,
    terminal: Option<(String, Entity<AuthTerminal>)>,
    terminal_queue: Rc<RefCell<VecDeque<Value>>>,
    terminal_sending: Rc<Cell<bool>>,
    _subscriptions: Vec<Subscription>,
}

impl AuthSection {
    pub fn new(instance_id: String, wizard: bool, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let (auth, mut subscriptions) =
            watch("provider.auth.subscribe", &instance_id, |this: &mut Self| &mut this.auth, cx);
        subscriptions.push(cx.observe(&stores.config, |_, _, cx| cx.notify()));
        Self {
            instance_id,
            wizard,
            stores,
            auth,
            method_id: String::new(),
            draft_id: String::new(),
            inputs: HashMap::new(),
            error: None,
            pending: false,
            revealed: false,
            terminal: None,
            terminal_queue: Rc::new(RefCell::new(VecDeque::new())),
            terminal_sending: Rc::new(Cell::new(false)),
            _subscriptions: subscriptions,
        }
    }

    /// `run`: one command at a time; a failure shows under the row.
    fn run(
        &mut self,
        tag: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.error = None;
        let reply = self.stores.client.call_with_reply(tag, payload);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                match result {
                    Ok(Ok(_)) => then(this, cx),
                    Ok(Err(error)) => {
                        this.error = Some(failure_text(&error, &t("Provider sign-in failed. Try again.")))
                    }
                    Err(_) => this.error = Some(t("Provider sign-in failed. Try again.")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn flow(&self) -> Option<(String, String)> {
        let auth = self.auth.value.as_ref()?;
        let flow = str_field(auth, "flowId")?.to_owned();
        let interaction = auth.pointer("/interaction/id").and_then(Value::as_str)?.to_owned();
        Some((flow, interaction))
    }

    /// `send`: answers the current interaction.
    fn send(&mut self, response: Value, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static) {
        let Some((flow, interaction)) = self.flow() else { return };
        let payload = json!({"instanceId": self.instance_id, "flowId": flow, "interactionId": interaction, "response": response});
        self.run("provider.auth.respond", payload, cx, then);
    }

    fn url(&self) -> Option<String> {
        let auth = self.auth.value.as_ref()?;
        let interaction = auth.get("interaction").filter(|i| i.is_object());
        match interaction.and_then(|i| str_field(i, "type")) {
            Some("browser" | "deviceCode") => interaction.and_then(|i| str_field(i, "url")),
            _ => str_field(auth, "authorizationUrl"),
        }
        .map(str::to_owned)
    }

    fn requires_consent(&self) -> bool {
        let interaction = self.auth.value.as_ref().and_then(|a| a.get("interaction"));
        interaction.and_then(|i| str_field(i, "type")) == Some("browser")
            && interaction
                .and_then(|i| i.get("requiresConsent"))
                .and_then(Value::as_bool)
                == Some(true)
    }

    /// `openBrowser`: records consent first when the flow asks for it.
    fn open_browser(&mut self, cx: &mut Context<Self>) {
        let Some(url) = self.url() else { return };
        if !is_web_url(&url) {
            self.error = Some(t("This sign-in link is not a web address, so it was not opened."));
            cx.notify();
            return;
        }
        if self.requires_consent() {
            self.send(json!({"type": "browser", "action": "accept"}), cx, move |this, cx| {
                cx.open_url(&url);
                this.error = None;
            });
        } else {
            cx.open_url(&url);
            self.error = None;
            cx.notify();
        }
    }

    fn copy_link(&mut self, cx: &mut Context<Self>) {
        let Some(url) = self.url() else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(url));
        if self.requires_consent() {
            self.send(json!({"type": "browser", "action": "accept"}), cx, |_, _| {});
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let mut input = json!({"instanceId": self.instance_id});
        let methods = self.methods();
        if !self.method_id.is_empty() && methods.iter().any(|(id, _)| *id == self.method_id) {
            input["methodId"] = json!(self.method_id);
        }
        self.run("provider.auth.start", input, cx, |_, _| {});
    }

    fn methods(&self) -> Vec<(String, String)> {
        self.auth
            .value
            .as_ref()
            .and_then(|a| a.get("methods"))
            .and_then(Value::as_array)
            .map(|methods| {
                methods
                    .iter()
                    .filter_map(|m| Some((str_field(m, "id")?.to_owned(), str_field(m, "name")?.to_owned())))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn values(&self, cx: &App) -> HashMap<String, String> {
        self.inputs
            .iter()
            .map(|(name, input)| (name.clone(), input.read(cx).value().to_string()))
            .collect()
    }

    fn submit_credentials(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let interaction = self.auth.value.as_ref().and_then(|a| a.get("interaction")).cloned();
        let fields: Vec<String> = interaction
            .as_ref()
            .and_then(|i| i.get("fields"))
            .and_then(Value::as_array)
            .map(|f| f.iter().filter_map(|f| str_field(f, "name")).map(str::to_owned).collect())
            .unwrap_or_default();
        let values = self.values(cx);
        let mut map = serde_json::Map::new();
        for name in fields {
            if let Some(value) = values.get(&name).filter(|v| !v.is_empty()) {
                map.insert(name, json!(value));
            }
        }
        self.send(json!({"type": "credentials", "values": map}), cx, |this, _| {
            this.inputs.clear();
        });
    }

    fn submit_callback(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(flow) = self.auth.value.as_ref().and_then(|a| str_field(a, "flowId")).map(str::to_owned) else {
            return;
        };
        let callback = self
            .inputs
            .get("callback")
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default();
        if callback.trim().is_empty() {
            return;
        }
        self.run(
            "provider.auth.complete",
            json!({"instanceId": self.instance_id, "flowId": flow, "callbackUrl": callback}),
            cx,
            |this, _| this.inputs.clear(),
        );
    }

    /// `onResponse`: terminal input in 4 KiB pieces, sent one after another.
    fn terminal_respond(this: WeakEntity<Self>) -> super::auth_terminal::Respond {
        Rc::new(move |response: Value, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                let Some((flow, interaction)) = this.flow() else { return };
                let data = str_field(&response, "data").unwrap_or_default().to_owned();
                let chars: Vec<char> = data.chars().collect();
                let mut offset = 0;
                loop {
                    let piece: String = chars.iter().skip(offset).take(4096).collect();
                    let mut chunk = response.clone();
                    chunk["data"] = json!(piece);
                    this.terminal_queue.borrow_mut().push_back(json!({
                        "instanceId": this.instance_id, "flowId": flow, "interactionId": interaction, "response": chunk,
                    }));
                    offset += 4096;
                    if offset >= chars.len().max(1) {
                        break;
                    }
                }
                if this.terminal_sending.get() {
                    return;
                }
                this.terminal_sending.set(true);
                let (queue, sending, stores) =
                    (this.terminal_queue.clone(), this.terminal_sending.clone(), this.stores.clone());
                cx.spawn(async move |this, cx| {
                    loop {
                        let Some(input) = queue.borrow_mut().pop_front() else { break };
                        let result = stores.client.call_with_reply("provider.auth.respond", input).recv().await;
                        if !matches!(result, Ok(Ok(_))) {
                            queue.borrow_mut().clear();
                            let _ = this.update(cx, |this, cx| {
                                this.error = Some(t("The provider sign-in terminal is no longer available."));
                                cx.notify();
                            });
                            break;
                        }
                    }
                    sending.set(false);
                })
                .detach();
            });
        })
    }

    fn sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let provider = live_provider(&self.stores, &self.instance_id, cx);
        let name = provider
            .as_ref()
            .and_then(|p| str_field(p, "displayName").or(str_field(p, "driver")))
            .unwrap_or("this provider")
            .to_owned();
        let environment = self.stores.config.read(cx).config.environment_label();
        let answer = window.prompt(
            PromptLevel::Warning,
            &t_with(
                "Sign out of {provider} on {environment}? This stops running threads that share this sign-in. Thread history is kept.",
                &[("provider", &name), ("environment", &environment)],
            ),
            None,
            &confirm_answers(),
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, cx| {
                    let payload = json!({"instanceId": this.instance_id});
                    this.run("provider.auth.logout", payload, cx, |_, _| {});
                });
            }
        })
        .detach();
    }
}

impl Render for AuthSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let config = self.stores.config.read(cx).config.environment_label();
        let provider = live_provider(&self.stores, &self.instance_id, cx).unwrap_or(json!({}));
        let auth = self.auth.value.clone();
        let phase = auth.as_ref().and_then(|a| str_field(a, "phase")).unwrap_or("").to_owned();
        let interaction = auth
            .as_ref()
            .and_then(|a| a.get("interaction"))
            .filter(|i| i.is_object())
            .cloned();
        let interaction_type = interaction.as_ref().and_then(|i| str_field(i, "type")).map(str::to_owned);
        let active = matches!(phase.as_str(), "starting" | "waiting" | "verifying");
        let auth_status = provider.pointer("/auth/status").and_then(Value::as_str);
        let auth_type = provider.pointer("/auth/type").and_then(Value::as_str);
        let driver = str_field(&provider, "driver").unwrap_or_default();
        let methods = auth.as_ref().and_then(|a| a.get("methods")).and_then(Value::as_array).cloned();
        let signed_in = auth_status == Some("authenticated") || (auth_status == Some("unknown") && phase == "succeeded");
        let discovering = driver == "acpRegistry" && !active && !signed_in && methods.is_none();
        // The wizard's sign-in step offers sign-in whenever the agent advertises a method.
        let can_authenticate = if self.wizard {
            Some(methods.as_ref().is_some_and(|m| !m.is_empty()))
        } else {
            provider.pointer("/setup/canAuthenticate").and_then(Value::as_bool)
        };
        let needs_external = !active
            && !signed_in
            && (can_authenticate == Some(false)
                || (driver == "acpRegistry" && methods.as_ref().is_some_and(|m| m.is_empty())));
        let credentials = driver == "antigravity" && matches!(auth_type, Some("gemini-api-key" | "agent-platform"));
        let message = auth.as_ref().and_then(|a| str_field(a, "message")).map(str::to_owned);
        let description = if active {
            match phase.as_str() {
                "starting" => message.clone().unwrap_or_else(|| {
                    if credentials { t("Connecting…") } else { t("Starting sign-in…") }
                }),
                "verifying" => {
                    if credentials {
                        t("Checking credentials and loading models…")
                    } else {
                        t("Checking your account…")
                    }
                }
                _ => match interaction_type.as_deref() {
                    Some("terminal") => t("Complete sign-in in the terminal below."),
                    Some("credentials") => t("Enter your credentials below."),
                    _ => t("Finish signing in in your browser."),
                },
            }
        } else if signed_in {
            t("Signed in.")
        } else if discovering {
            t("Discovering sign-in methods…")
        } else if needs_external {
            t("No in-app sign-in advertised. Follow the provider's docs to finish setup.")
        } else if credentials {
            t_with("Connect on {environment} to load models.", &[("environment", &config)])
        } else {
            t_with("Sign in on {environment}.", &[("environment", &config)])
        };
        let status = (phase == "failed").then_some(message.clone()).flatten();
        let disabled = self.pending || discovering;
        let flow_id = auth.as_ref().and_then(|a| str_field(a, "flowId")).map(str::to_owned);
        let draft_id = format!(
            "{}:{}",
            flow_id.clone().unwrap_or_default(),
            interaction.as_ref().and_then(|i| str_field(i, "id")).unwrap_or_default()
        );
        if draft_id != self.draft_id {
            self.draft_id = draft_id.clone();
            self.inputs.clear();
        }
        let url = self.url();
        let email = provider
            .pointer("/auth/email")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(str::to_owned);
        let id = self.instance_id.clone();

        let description: AnyElement = match email.filter(|_| signed_in && !active) {
            Some(email) => {
                let mut link = Some(redacted_email(
                    SharedString::from(format!("{id}-auth-email")),
                    &email,
                    self.revealed,
                    {
                        let view = cx.entity().downgrade();
                        move |_, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.revealed = !this.revealed;
                                cx.notify();
                            });
                        }
                    },
                    cx,
                ));
                h_flex()
                    .min_w_0()
                    .children(t_parts("Signed in as <RedactedSensitiveText/>").into_iter().map(|part| match part {
                        Rich::Text(text) => div().flex_none().child(text.replace(' ', "\u{a0}")).into_any_element(),
                        _ => link.take().map_or_else(|| div().into_any_element(), IntoElement::into_any_element),
                    }))
                    .into_any_element()
            }
            None => div().child(description).into_any_element(),
        };

        // The controls: a method picker, the sign-in page, then start, cancel or docs, and sign out.
        let mut controls: Vec<AnyElement> = Vec::new();
        let method_list = methods.clone().unwrap_or_default();
        if !active && method_list.len() > 1 {
            let mut choices = vec![kit::choice("", t("Provider default"))];
            choices.extend(method_list.iter().filter_map(|m| {
                Some(kit::choice(str_field(m, "id")?.to_owned(), str_field(m, "name")?.to_owned()))
            }));
            let current = if method_list.iter().any(|m| str_field(m, "id") == Some(self.method_id.as_str())) {
                self.method_id.clone()
            } else {
                String::new()
            };
            let view = cx.entity().downgrade();
            controls.push(
                kit::select(SharedString::from(format!("{id}-auth-method")), choices, current, move |value, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.method_id = value.to_string();
                        cx.notify();
                    });
                })
                .width(176.)
                .enabled(!disabled)
                .into_any_element(),
            );
        }
        if url.is_some() {
            controls.push(
                kit::outline_button(SharedString::from(format!("{id}-open-browser")), None, t_jsx("Open browser"), !disabled, cx)
                    .when(!disabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.open_browser(cx))))
                    .into_any_element(),
            );
            controls.push(
                kit::ghost_icon_button(SharedString::from(format!("{id}-copy-link")), Lucide::Copy, 28., 16., cx)
                    .tooltip(tip(t_jsx("Copy sign-in link")))
                    .when(disabled, |b| b.opacity(0.64))
                    .when(!disabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.copy_link(cx))))
                    .into_any_element(),
            );
        }
        let documentation = provider.pointer("/setup/documentationUrl").and_then(Value::as_str).map(str::to_owned);
        if needs_external && let Some(docs) = documentation {
            controls.push(
                kit::outline_button(SharedString::from(format!("{id}-docs")), None, t_jsx("Open docs"), true, cx)
                    .on_click(move |_, _, cx| cx.open_url(&docs))
                    .into_any_element(),
            );
        } else if active && let Some(flow) = flow_id.clone() {
            controls.push(
                sm_button(SharedString::from(format!("{id}-auth-cancel")), t_jsx("Cancel"), Variant::GhostMuted, !disabled, cx)
                    .when(!disabled, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            let payload = json!({"instanceId": this.instance_id, "flowId": flow});
                            this.run("provider.auth.cancel", payload, cx, |_, _| {});
                        }))
                    })
                    .into_any_element(),
            );
        } else if !active && !needs_external && can_authenticate != Some(false) {
            let enabled = !disabled
                && provider.get("enabled").and_then(Value::as_bool) != Some(false)
                && provider.get("installed").and_then(Value::as_bool) != Some(false)
                && auth.is_some();
            let label = if signed_in {
                t("Change account")
            } else if matches!(phase.as_str(), "failed" | "cancelled") {
                if credentials { t("Retry connection") } else { t("Retry sign-in") }
            } else if credentials {
                t("Connect")
            } else {
                t("Sign in")
            };
            controls.push(
                kit::outline_button(SharedString::from(format!("{id}-auth-start")), None, label, enabled, cx)
                    .when(enabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.start(cx))))
                    .into_any_element(),
            );
        }
        let can_logout = provider
            .pointer("/auth/canLogout")
            .and_then(Value::as_bool)
            .or(can_authenticate)
            .unwrap_or(false);
        if !active && signed_in && can_logout {
            let enabled = !disabled && auth.is_some();
            controls.push(
                sm_button(SharedString::from(format!("{id}-sign-out")), t_jsx("Sign out"), Variant::Ghost, enabled, cx)
                    .when(enabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.sign_out(window, cx))))
                    .into_any_element(),
            );
        }

        // What the flow asks for, under the row.
        let accepts_callback = match interaction_type.as_deref() {
            Some("browser") => interaction
                .as_ref()
                .and_then(|i| i.get("acceptsCallback"))
                .and_then(Value::as_bool)
                == Some(true),
            None => true,
            _ => false,
        };
        let mut children: Vec<AnyElement> = Vec::new();
        if interaction_type.as_deref() == Some("deviceCode") {
            let code = interaction.as_ref().and_then(|i| str_field(i, "userCode")).unwrap_or_default().to_owned();
            children.push(
                h_flex()
                    .flex_wrap()
                    .py_2()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .children(t_parts("Enter code <code>{2}</code> in your browser.").into_iter().map(|part| match part {
                        Rich::Text(text) => div().child(text.replace(' ', "\u{a0}")).into_any_element(),
                        _ => layout::code(code.clone(), cx).text_color(theme.foreground).into_any_element(),
                    }))
                    .into_any_element(),
            );
        }
        if interaction_type.as_deref() == Some("terminal") {
            let output = interaction.as_ref().and_then(|i| str_field(i, "output")).unwrap_or_default().to_owned();
            let offset = interaction
                .as_ref()
                .and_then(|i| i.get("outputOffset"))
                .and_then(Value::as_u64)
                .map(|o| o as usize);
            if self.terminal.as_ref().is_none_or(|(key, _)| *key != draft_id) {
                let respond = Self::terminal_respond(cx.entity().downgrade());
                let terminal = cx.new(|cx| AuthTerminal::new(respond, cx));
                self.terminal = Some((draft_id.clone(), terminal));
            }
            if let Some((_, terminal)) = &self.terminal {
                terminal.update(cx, |t, cx| t.sync(&output, offset, cx));
                children.push(div().py_2().child(terminal.clone()).into_any_element());
            }
        } else {
            self.terminal = None;
        }
        if interaction_type.as_deref() == Some("credentials") {
            let fields = interaction
                .as_ref()
                .and_then(|i| i.get("fields"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut form = v_flex().gap_2().py_2().tw_sm().line_height(px(20.));
            for field in &fields {
                let name = str_field(field, "name").unwrap_or_default().to_owned();
                let secret = field.get("secret").and_then(Value::as_bool) == Some(true);
                let (input, subscription) =
                    live_input(&mut self.inputs, &name, secret, "", Self::submit_credentials, window, cx);
                if let Some(subscription) = subscription {
                    self._subscriptions.push(subscription);
                }
                form = form.child(
                    v_flex()
                        .gap_1()
                        .child(str_field(field, "label").unwrap_or_default().to_owned())
                        .child(h_flex().child(super::form::sm_input(&input, false, false, cx))),
                );
            }
            children.push(
                form.child(
                    kit::outline_button(SharedString::from(format!("{id}-credentials-connect")), None, t_jsx("Connect"), !disabled, cx)
                        .when(!disabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.submit_credentials(window, cx))))
                        .flex_none()
                        .self_start(),
                )
                .into_any_element(),
            );
        }
        if url.is_some() && accepts_callback {
            let (input, subscription) =
                live_input(&mut self.inputs, "callback", false, "", Self::submit_callback, window, cx);
            if let Some(subscription) = subscription {
                self._subscriptions.push(subscription);
            }
            let filled = !input.read(cx).value().trim().is_empty();
            let enabled = !disabled && filled;
            children.push(
                v_flex()
                    .gap_2()
                    .py_2()
                    .tw_sm()
                    .line_height(px(20.))
                    .child(
                        v_flex()
                            .gap_1()
                            .child(t_jsx("If the final localhost page does not load, paste its full URL here."))
                            .child(h_flex().child(super::form::sm_input(&input, false, false, cx))),
                    )
                    .child(
                        kit::outline_button(SharedString::from(format!("{id}-callback-continue")), None, t_jsx("Continue"), enabled, cx)
                            .when(enabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.submit_callback(window, cx))))
                            .self_start(),
                    )
                    .into_any_element(),
            );
        }
        if let Some(error) = &self.error {
            children.push(
                div()
                    .py_2()
                    .tw_xs()
                    .text_color(theme.danger)
                    .child(error.clone())
                    .into_any_element(),
            );
        }

        let mut row = kit::row(format!("{id}-account"), t("Account"))
            .desc(description)
            .control(h_flex().min_w_0().flex_wrap().gap(px(6.)).children(controls));
        if let Some(status) = status {
            row = row.status(status);
        }
        row.children(children)
    }
}

impl SettingsView {
    /// The Setup section's rows for an instance (`ProviderInstanceRow`'s `setup`): Antigravity's
    /// setup, Codex's managed setup, sign-in, or Cursor's API key note.
    pub(crate) fn render_provider_setup(
        &mut self,
        row: &InstanceRow,
        live: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let instance = row.instance();
        let id = row.instance_id.clone();
        // Only the selected instance's editor is mounted, as on the web.
        self.providers.auth.sections.retain(|key, _| *key == id);
        self.providers.auth.setups.retain(|key, _| *key == id);
        self.providers.codex.retain_setup(&id);
        if row.driver == "antigravity" {
            let setup = self
                .providers
                .auth
                .setups
                .entry(id.clone())
                .or_insert_with(|| cx.new(|cx| AntigravitySetup::new(id.clone(), window, cx)))
                .clone();
            return vec![setup.into_any_element()];
        }
        let managed =
            row.driver == "codex" && super::codex::setup_mode(instance.get("config")) == "managed";
        if managed {
            return self.render_codex_setup(row, live, window, cx);
        }
        let can_authenticate = live
            .and_then(|p| p.pointer("/setup/canAuthenticate"))
            .and_then(Value::as_bool);
        let installed_registry = live.is_some_and(|p| {
            str_field(p, "driver") == Some("acpRegistry")
                && p.get("installed").and_then(Value::as_bool) != Some(false)
        });
        if live.is_some() && (can_authenticate == Some(true) || installed_registry) {
            let section = self
                .providers
                .auth
                .sections
                .entry(id.clone())
                .or_insert_with(|| cx.new(|cx| AuthSection::new(id.clone(), false, window, cx)))
                .clone();
            return vec![section.into_any_element()];
        }
        if row.driver == "cursor" && can_authenticate == Some(false) {
            return vec![
                kit::row(format!("{id}-cursor-account"), t("Cursor account"))
                    .desc(t("Using CURSOR_API_KEY. Remove it from this provider's environment to use browser sign-in."))
                    .into_any_element(),
            ];
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{failure_text, is_web_url};

    #[test]
    fn sign_in_links_must_be_web_addresses() {
        assert!(is_web_url("https://auth.openai.com/authorize"));
        assert!(is_web_url("HTTP://localhost:1455/auth/callback"));
        assert!(!is_web_url("javascript:alert(1)"));
        assert_eq!(failure_text("  ", "Try again."), "Try again.");
    }
}
