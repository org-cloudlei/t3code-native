//! `SimlockDeviceHostEditor.tsx` and `simlockDeviceHostsSettings.logic.ts`: a Simlock gateway's
//! shared fields once, then one agent token per environment, since Simlock counts leases per
//! token.

use super::fields;
use super::token::{self, Entry, Flavor, TokenEvent, TokenField};
use crate::environment::EnvId;
use crate::i18n::{Rich, t, t_jsx, t_parts, t_with};
use crate::model::str_field;
use crate::state::Stores;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::form;
use crate::ui::settings::providers::form::SecretSource;
use crate::ui::settings::providers::layout;
use crate::ui::widgets::Typography;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Map, Value, json};

/// `newSimlockDeviceHost`.
pub fn new_simlock_host(id: &str) -> Value {
    json!({
        "kind": "simlock",
        "id": id,
        "label": "Simlock",
        "gatewayUrl": "",
        "agentToken": "",
        "maxLeases": 2,
        "maxLeaseMinutes": 60,
    })
}

/// `^https?:\/\/[^\s/]+\/?$`.
fn gateway_origin(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")) else {
        return false;
    };
    let host = rest.strip_suffix('/').unwrap_or(rest);
    !host.is_empty() && !host.chars().any(|c| c.is_whitespace() || c == '/')
}

/// Whether the server's `SimlockDeviceHostConfig` accepts the host.
fn valid_simlock_host(host: &Value) -> bool {
    str_field(host, "kind") == Some("simlock")
        && str_field(host, "id").is_some_and(fields::valid_host_id)
        && fields::non_empty(host.get("label"))
        && str_field(host, "gatewayUrl").is_some_and(|url| gateway_origin(url.trim()))
        && host.get("agentToken").is_none_or(|token| fields::secret_value(Some(token)))
        && fields::int_between(host.get("maxLeases"), 1, 20)
        && fields::int_between(host.get("maxLeaseMinutes"), 5, 240)
}

/// `updateSimlockDeviceHosts`: adds, replaces or removes one Simlock host.
pub fn update_simlock_hosts(hosts: &[Value], host: &Value, remove: bool) -> Vec<Value> {
    let id = host.get("id");
    if remove {
        return hosts.iter().filter(|h| h.get("id") != id).cloned().collect();
    }
    if hosts.iter().any(|h| h.get("id") == id) {
        hosts.iter().map(|h| if h.get("id") == id { host.clone() } else { h.clone() }).collect()
    } else {
        hosts.iter().cloned().chain(std::iter::once(host.clone())).collect()
    }
}

/// `simlockDeviceHostProblem`: why the shared fields keep a draft from saving; tokens are
/// checked per environment.
pub fn simlock_problem(host: &Value) -> Option<String> {
    let mut with_token = host.clone();
    with_token["agentToken"] = json!("token");
    if valid_simlock_host(&with_token) {
        return None;
    }
    if !fields::non_empty(host.get("label")) {
        return Some(t("Give the host a label."));
    }
    // With in-range limits, a draft that still fails has a bad gateway URL.
    with_token["maxLeases"] = json!(1);
    with_token["maxLeaseMinutes"] = json!(60);
    Some(if valid_simlock_host(&with_token) {
        t("Keep the limits within the ranges shown.")
    } else {
        t("Enter the gateway's origin, such as https://gateway.example.ts.net:4700.")
    })
}

/// `simlockLeaseLimits`.
pub fn lease_limits(host: &Value) -> String {
    let number = |key: &str| host.get(key).and_then(Value::as_u64).unwrap_or(0).to_string();
    t_with(
        "{count, plural, one {Up to {count} device at once, each released after {minutes} min} other {Up to {count} devices at once, each released after {minutes} min}}",
        &[("count", &number("maxLeases")), ("minutes", &number("maxLeaseMinutes"))],
    )
}

/// One environment the editor saves to, and the Simlock hosts it holds.
pub struct HostEnvironment<'a> {
    pub environment_id: &'a str,
    pub hosts: &'a [Value],
}

/// `planSimlockDeviceHostSave`: the host list each environment saves, with the shared fields
/// everywhere and each environment's own token, which may stay blank until later. Saved tokens
/// arrive redacted; sending one back keeps it.
pub fn plan_simlock_save(
    environments: &[HostEnvironment],
    draft: &Value,
    tokens: &[(&str, Entry)],
) -> Result<Vec<(String, Vec<Value>)>, String> {
    if let Some(problem) = simlock_problem(draft) {
        return Err(problem);
    }
    Ok(environments
        .iter()
        .map(|environment| {
            let saved = environment
                .hosts
                .iter()
                .find(|h| h.get("id") == draft.get("id"))
                .and_then(|h| h.get("agentToken"))
                .cloned()
                .unwrap_or(json!(""));
            let entry = tokens
                .iter()
                .find(|(id, _)| *id == environment.environment_id)
                .map_or(Entry::Cleared, |(_, entry)| entry.clone());
            let mut host = draft.clone();
            host["agentToken"] = token::entry_value(&entry, &saved);
            (environment.environment_id.to_owned(), update_simlock_hosts(environment.hosts, &host, false))
        })
        .collect())
}

enum Identity {
    Checking,
    Accepted { signed_in_as: String, from_env: bool },
    Failed(String),
}

pub enum SimlockEvent {
    Close,
    Save { host: Value, tokens: Vec<(EnvId, Entry)> },
}

/// An environment the editor saves to (`SimlockHostEnvironment`): its label, the Simlock hosts
/// it holds, and the secret sources its token can come from.
pub struct Member {
    pub environment: EnvId,
    pub label: String,
    pub hosts: Vec<Value>,
    pub sources: Vec<SecretSource>,
}

/// One environment's agent token field and what its gateway says of it.
struct EnvToken {
    environment: EnvId,
    label: String,
    field: Entity<TokenField>,
    /// The identity check's input, and its answer.
    identity: Option<(Value, Identity)>,
}

pub struct SimlockEditor {
    pub focus: FocusHandle,
    host: Value,
    is_new: bool,
    label: Entity<InputState>,
    gateway: Entity<InputState>,
    url_edited: bool,
    /// The gateway each environment's own agent-device points at, in the members' order.
    detected: Vec<Option<String>>,
    tokens: Vec<EnvToken>,
    leases: Entity<InputState>,
    lease_minutes: Entity<InputState>,
    pub busy: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SimlockEvent> for SimlockEditor {}

impl SimlockEditor {
    pub fn new(
        host: Value,
        is_new: bool,
        members: Vec<Member>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = |key: &str| fields::number_text(host.get(key));
        let input = |value: String, placeholder: Option<&str>, window: &mut Window, cx: &mut Context<Self>| {
            let placeholder = placeholder.map(str::to_owned);
            cx.new(|cx| {
                let state = InputState::new(window, cx).default_value(value);
                match placeholder {
                    Some(placeholder) => state.placeholder(placeholder),
                    None => state,
                }
            })
        };
        let label = input(str_field(&host, "label").unwrap_or_default().to_owned(), None, window, cx);
        let gateway = input(
            str_field(&host, "gatewayUrl").unwrap_or_default().to_owned(),
            Some("https://gateway.example.ts.net:4700"),
            window,
            cx,
        );
        let leases = input(text("maxLeases"), None, window, cx);
        let lease_minutes = input(text("maxLeaseMinutes"), None, window, cx);
        let tokens: Vec<EnvToken> = members
            .iter()
            .enumerate()
            .map(|(index, member)| {
                let saved = member
                    .hosts
                    .iter()
                    .find(|h| h.get("id") == host.get("id"))
                    .and_then(|h| h.get("agentToken"))
                    .cloned()
                    .unwrap_or(json!(""));
                let sources = member.sources.clone();
                let environment = member.environment.clone();
                let field = cx.new(|cx| {
                    let mut field = TokenField::new(
                        SharedString::from(format!("simlock-token-{index}")),
                        Flavor::Simlock,
                        saved,
                        None,
                        sources,
                        window,
                        cx,
                    );
                    field.environment = Some(environment);
                    field
                });
                EnvToken {
                    environment: member.environment.clone(),
                    label: member.label.clone(),
                    field,
                    identity: None,
                }
            })
            .collect();
        let mut subscriptions: Vec<Subscription> = [&label, &leases, &lease_minutes]
            .into_iter()
            .map(|state| {
                cx.subscribe_in(state, window, |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.changed(cx),
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    _ => {}
                })
            })
            .collect();
        subscriptions.push(cx.subscribe_in(&gateway, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                this.url_edited = true;
                this.changed(cx);
            }
            InputEvent::PressEnter { .. } => this.save(window, cx),
            _ => {}
        }));
        for token in &tokens {
            subscriptions.push(cx.subscribe_in(&token.field, window, |this, _, event: &TokenEvent, window, cx| match event {
                TokenEvent::Changed => this.changed(cx),
                TokenEvent::Submit => this.save(window, cx),
            }));
        }
        let focus = label.read(cx).focus_handle(cx);
        let mut this = Self {
            focus,
            host,
            is_new,
            label,
            gateway,
            url_edited: false,
            detected: vec![None; members.len()],
            tokens,
            leases,
            lease_minutes,
            busy: false,
            _subscriptions: subscriptions,
        };
        if is_new {
            // A new host starts at the gateway an environment's agent-device already uses.
            for (index, member) in members.iter().enumerate() {
                let reply = Stores::get(cx)
                    .client
                    .on(&member.environment)
                    .call_with_reply("device.simlockIdentity", json!({}));
                cx.spawn_in(window, async move |this, cx| {
                    let Ok(Ok(identity)) = reply.recv().await else { return };
                    let _ = this.update_in(cx, |this, window, cx| {
                        let url = str_field(&identity, "gatewayUrl").filter(|u| !u.is_empty());
                        let before = this.detected.iter().flatten().next().cloned();
                        if let Some(slot) = this.detected.get_mut(index) {
                            *slot = url.map(str::to_owned);
                        }
                        let first = this.detected.iter().flatten().next().cloned();
                        let shown = this.gateway.read(cx).value().to_string();
                        if let Some(first) = first.filter(|_| !this.url_edited)
                            && (shown.is_empty() || Some(&shown) == before.as_ref())
                        {
                            this.gateway.update(cx, |state, cx| state.set_value(first, window, cx));
                            this.url_edited = false;
                            this.changed(cx);
                        }
                    });
                })
                .detach();
            }
        }
        this.changed(cx);
        this
    }

    fn next(&self, cx: &App) -> Value {
        let mut next = self.host.clone();
        next["label"] = json!(self.label.read(cx).value().trim());
        next["gatewayUrl"] = json!(self.gateway.read(cx).value().trim());
        next["maxLeases"] = fields::number_json(fields::number(&self.leases, cx));
        next["maxLeaseMinutes"] = fields::number_json(fields::number(&self.lease_minutes, cx));
        next
    }

    /// The identity check's input for an environment's token field: a cleared field asks about
    /// the machine's own token, which a blank one falls back to.
    fn identity_input(&self, token: &EnvToken, cx: &App) -> Option<Value> {
        let next = self.next(cx);
        if simlock_problem(&next).is_some() {
            return None;
        }
        let gateway = str_field(&next, "gatewayUrl").unwrap_or_default().to_owned();
        let entry = token.field.read(cx).entry.clone();
        let mut input = Map::new();
        input.insert("gatewayUrl".into(), json!(gateway));
        let entered = match &entry {
            Entry::New(Value::String(text)) => Some(json!(text.trim())).filter(|v| v != &json!("")),
            Entry::New(reference) => Some(reference.clone()),
            _ => None,
        };
        match entered {
            Some(token) => {
                input.insert("agentToken".into(), token);
            }
            None if entry == Entry::Saved && !self.is_new => {
                input.insert("hostId".into(), self.host.get("id").cloned().unwrap_or_default());
            }
            None => {}
        }
        Some(Value::Object(input))
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        for index in 0..self.tokens.len() {
            let wanted = self.identity_input(&self.tokens[index], cx);
            let token = &self.tokens[index];
            if wanted.as_ref() == token.identity.as_ref().map(|(input, _)| input) {
                continue;
            }
            let client = Stores::get(cx).client.on(&token.environment);
            let identity = wanted.map(|input| {
                let reply = client.call_with_reply("device.simlockIdentity", input.clone());
                let asked = input.clone();
                cx.spawn(async move |this, cx| {
                    let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
                    let _ = this.update(cx, |this, cx| {
                        if let Some((input, identity)) = this.tokens.get_mut(index).and_then(|t| t.identity.as_mut())
                            && *input == asked
                        {
                            *identity = match result {
                                Ok(found) => Identity::Accepted {
                                    signed_in_as: str_field(&found, "signedInAs").unwrap_or_default().to_owned(),
                                    from_env: str_field(&found, "tokenSource") == Some("env"),
                                },
                                Err(error) => Identity::Failed(crate::model::vcs::error_message(&error)),
                            };
                            cx.notify();
                        }
                    });
                })
                .detach();
                (input, Identity::Checking)
            });
            self.tokens[index].identity = identity;
        }
        cx.notify();
    }

    fn problem(&self, cx: &App) -> Option<String> {
        simlock_problem(&self.next(cx)).or_else(|| {
            self.tokens
                .iter()
                .any(|token| !token.field.read(cx).valid)
                .then(|| t("Enter a valid secret reference."))
        })
    }

    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.problem(cx).is_some() {
            return;
        }
        self.busy = true;
        let tokens = self
            .tokens
            .iter()
            .map(|token| (token.environment.clone(), token.field.read(cx).entry.clone()))
            .collect();
        cx.emit(SimlockEvent::Save { host: self.next(cx), tokens });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(SimlockEvent::Close);
        }
    }

    fn token_status(&self, token: &EnvToken, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let (_, identity) = token.identity.as_ref()?;
        let cleared = token.field.read(cx).entry == Entry::Cleared;
        let (text, color) = match identity {
            Identity::Checking => (t_jsx("Checking…"), theme.muted_foreground),
            Identity::Accepted { signed_in_as, from_env: true } => (
                t_with("Using this machine's agent-device token ({signedInAs}).", &[("signedInAs", signed_in_as)]),
                theme.muted_foreground,
            ),
            Identity::Accepted { signed_in_as, .. } => {
                (t_with("Accepted as {signedInAs}.", &[("signedInAs", signed_in_as)]), theme.muted_foreground)
            }
            Identity::Failed(error) => (error.clone(), if cleared { theme.muted_foreground } else { theme.danger }),
        };
        Some(div().tw_xs().text_color(color).child(text).into_any_element())
    }

    /// The token help, with its commands in the mono font wherever the language puts them.
    fn token_help(&self, several: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (mut text, mut runs) = (String::new(), Vec::new());
        let run = |len: usize, family: SharedString| TextRun {
            len,
            font: font(family),
            color: theme.muted_foreground,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let mut push = |piece: &str, family: SharedString| {
            if !piece.is_empty() {
                runs.push(run(piece.len(), family));
                text.push_str(piece);
            }
        };
        let parts = if several {
            t_parts(
                "Leases, drives, and streams devices. Create one per environment with <code>simlock --gateway token create --role agent</code>, or leave it blank to add it later. A blank token uses the machine's <code>AGENT_DEVICE_DAEMON_AUTH_TOKEN</code> when its <code>AGENT_DEVICE_DAEMON_BASE_URL</code> is this gateway.",
            )
        } else {
            t_parts(
                "Leases, drives, and streams devices. Create one with <code>simlock --gateway token create --role agent</code>, or leave it blank to add it later. A blank token uses the machine's <code>AGENT_DEVICE_DAEMON_AUTH_TOKEN</code> when its <code>AGENT_DEVICE_DAEMON_BASE_URL</code> is this gateway.",
            )
        };
        for part in parts {
            match part {
                Rich::Text(piece) => push(&piece, theme.font_family.clone()),
                Rich::Element { children, .. } => {
                    for child in children {
                        if let Rich::Text(piece) = child {
                            push(&piece, theme.mono_font_family.clone());
                        }
                    }
                }
                Rich::Value(_) => {}
            }
        }
        div().tw_xs().child(StyledText::new(text).with_runs(runs)).into_any_element()
    }
}

impl Render for SimlockEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy;
        let several = self.tokens.len() > 1;
        let mut token_fields = Vec::new();
        for (index, token) in self.tokens.iter().enumerate() {
            token.field.update(cx, |field, _| field.disabled = busy);
            let cleared = token.field.read(cx).entry == Entry::Cleared;
            let clear = (!cleared).then(|| {
                layout::ghost_destructive_icon(SharedString::from(format!("simlock-token-clear-{index}")), Lucide::X, 28., 14., cx)
                    .when(busy, |b| b.opacity(0.64))
                    .when(!busy, |b| {
                        b.on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(token) = this.tokens.get(index) {
                                token.field.clone().update(cx, |field, cx| field.clear(window, cx));
                            }
                        }))
                    })
            });
            let label = if several {
                t_with("Agent token · {label}", &[("label", &token.label)])
            } else {
                t("Agent token")
            };
            token_fields.push(
                fields::field(label, h_flex().items_center().gap_2().child(token.field.clone()).children(clear))
                    .children(self.token_status(token, cx)),
            );
        }
        let problem = self.problem(cx);
        let gateway_empty = self.gateway.read(cx).value().is_empty();
        let save_enabled = !busy && problem.is_none();
        dialog::overlay("simlock-host-editor", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                }
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &gpui_kit::component::input::Escape, _, cx| {
                cx.stop_propagation();
                this.close(cx);
            }))
            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
            .child(
                fields::popup("simlock-host-editor-popup", cx)
                    .child(
                        dialog::header(
                            t(if self.is_new { "Add Simlock host" } else { "Edit Simlock host" }),
                            Some(
                                if several {
                                    t("Each selected environment's server leases devices from your Simlock gateway with its own agent token, and releases them when they close.")
                                } else {
                                    t("The environment's server leases devices from your Simlock gateway and releases them when they close.")
                                }
                                .into(),
                            ),
                            cx,
                        )
                        .pb_3(),
                    )
                    .child(
                        fields::panel()
                            .child(fields::field(t_jsx("Name"), form::input(&self.label, cx)))
                            .child(fields::field(t_jsx("Gateway URL"), form::input(&self.gateway, cx)))
                            .child(v_flex().gap_3().children(token_fields).child(self.token_help(several, cx)))
                            .child(
                                h_flex()
                                    .items_start()
                                    .gap_3()
                                    .child(fields::limit(t("Devices at once"), &self.leases, cx))
                                    .child(fields::limit(t("Lease minutes"), &self.lease_minutes, cx)),
                            )
                            .child(fields::note(
                                if self.is_new {
                                    t("A lease ends after the lease minutes even while in use.")
                                } else {
                                    t("A lease ends after the lease minutes even while in use. Saving restarts this host, which releases its devices.")
                                },
                                cx,
                            ))
                            .children(problem.filter(|_| !gateway_empty).map(|problem| fields::problem(problem, cx))),
                    )
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button_with("simlock-host-cancel", None, t_jsx("Cancel"), Variant::Ghost, !busy, cx)
                                    .when(!busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.close(cx)))),
                            )
                            .child(
                                dialog::button_with("simlock-host-save", None, t_jsx("Save host"), Variant::Primary, save_enabled, cx)
                                    .when(busy, |b| b.child(layout::spinner(12., cx)))
                                    .when(save_enabled, |b| {
                                        b.on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
                                    }),
                            ),
                    )
                    .when(!busy, |d| {
                        d.child(
                            dialog::close_button("simlock-host-close", cx)
                                .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{HostEnvironment, new_simlock_host, plan_simlock_save, simlock_problem, update_simlock_hosts};
    use crate::ui::settings::devices::token::Entry;
    use serde_json::{Value, json};

    fn host() -> Value {
        let mut host = new_simlock_host("simlock");
        host["gatewayUrl"] = json!("https://gateway.example.ts.net:4700");
        host["agentToken"] = json!("agent");
        host
    }

    fn with(key: &str, value: Value) -> Value {
        let mut host = host();
        host[key] = value;
        host
    }

    #[test]
    fn names_what_keeps_a_draft_from_saving() {
        assert_eq!(simlock_problem(&host()), None);
        assert_eq!(simlock_problem(&with("label", json!(" "))).as_deref(), Some("Give the host a label."));
        assert!(simlock_problem(&with("gatewayUrl", json!("gateway:4700"))).unwrap().contains("origin"));
        assert!(simlock_problem(&with("gatewayUrl", json!("https://gateway.example/api"))).unwrap().contains("origin"));
        assert!(simlock_problem(&with("maxLeases", json!(21))).unwrap().contains("ranges"));
        assert!(simlock_problem(&with("maxLeaseMinutes", json!(4))).unwrap().contains("ranges"));
    }

    #[test]
    fn adds_replaces_and_removes_one_host() {
        let other = {
            let mut other = host();
            other["id"] = json!("other");
            other["label"] = json!("Other");
            other
        };
        let added = update_simlock_hosts(std::slice::from_ref(&other), &host(), false);
        assert_eq!(added.iter().map(|h| h["id"].clone()).collect::<Vec<_>>(), [json!("other"), json!("simlock")]);
        let renamed = update_simlock_hosts(&added, &with("label", json!("Renamed")), false);
        assert_eq!(renamed.iter().map(|h| h["label"].clone()).collect::<Vec<_>>(), [json!("Other"), json!("Renamed")]);
        assert_eq!(update_simlock_hosts(&renamed, &host(), true), vec![other]);
    }

    #[test]
    fn saves_the_shared_fields_everywhere_and_each_environments_own_token() {
        let mbp_hosts = vec![with("agentToken", json!("<redacted>"))];
        let environments = [
            HostEnvironment { environment_id: "mbp", hosts: &mbp_hosts },
            HostEnvironment { environment_id: "cups", hosts: &[] },
        ];
        let mut draft = with("label", json!("Pool"));
        draft["agentToken"] = json!("");
        let token = |value: Value| {
            let mut host = draft.clone();
            host["agentToken"] = value;
            host
        };
        assert_eq!(
            plan_simlock_save(&environments, &draft, &[("mbp", Entry::Saved)]).unwrap(),
            vec![("mbp".to_owned(), vec![token(json!("<redacted>"))]), ("cups".to_owned(), vec![token(json!(""))])]
        );
        assert_eq!(
            plan_simlock_save(&environments, &draft, &[("mbp", Entry::Saved), ("cups", Entry::New(json!(" cups-token ")))]).unwrap()[1],
            ("cups".to_owned(), vec![token(json!("cups-token"))])
        );
        let reference = json!({"provider": "homelab", "reference": "simlock#token"});
        assert_eq!(
            plan_simlock_save(&environments, &draft, &[("cups", Entry::New(reference.clone()))]).unwrap()[1],
            ("cups".to_owned(), vec![token(reference)])
        );
        assert!(plan_simlock_save(&environments, &with("label", json!("")), &[]).is_err());
    }
}
