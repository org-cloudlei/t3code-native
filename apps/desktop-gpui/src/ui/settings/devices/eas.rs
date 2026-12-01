//! `EasDeviceHostEditor.tsx` and `easDeviceHostsSettings.logic.ts`: an Expo Simulators host,
//! its access token, the Expo account it signs in to and the project sessions bill.

use super::fields;
use super::token::{self, Entry, Flavor, TokenEvent, TokenField};
use crate::i18n::{t, t_jsx, t_with};
use crate::model::str_field;
use crate::state::Stores;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::form;
use crate::ui::settings::kit;
use crate::ui::settings::providers::layout;
use crate::ui::settings::providers::form::SecretSource;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Map, Value, json};
use std::rc::Rc;

pub const FROM_THREAD_PROJECT: &str = "thread-project";

/// `newEasDeviceHost`.
pub fn new_eas_host(id: &str) -> Value {
    json!({
        "kind": "eas",
        "id": id,
        "label": t("Expo Simulators"),
        "accessToken": "",
        "maxSessionMinutes": 30,
        "idleMinutes": 10,
        "maxConcurrentSessions": 2,
    })
}

/// `parseEasDeviceHostDraft`: whether the server's `EasDeviceHostConfig` accepts the draft.
pub fn valid_eas_host(host: &Value) -> bool {
    let idle = host.get("idleMinutes").and_then(Value::as_f64);
    let session = host.get("maxSessionMinutes").and_then(Value::as_f64);
    str_field(host, "kind") == Some("eas")
        && str_field(host, "id").is_some_and(fields::valid_host_id)
        && fields::non_empty(host.get("label"))
        && host.get("appId").is_none_or(|app| fields::non_empty(Some(app)))
        && host.get("accessToken").is_none_or(|token| fields::secret_value(Some(token)))
        && fields::int_between(host.get("maxSessionMinutes"), 1, 115)
        && fields::int_between(host.get("idleMinutes"), 1, 60)
        && fields::int_between(host.get("maxConcurrentSessions"), 1, 20)
        && idle.zip(session).is_some_and(|(idle, session)| idle < session)
}

/// `updateEasDeviceHosts`: adds, replaces or removes one Expo host. With `keep_token`, the
/// environment keeps the token it holds, since a saved token arrives redacted.
pub fn update_eas_hosts(hosts: &[Value], host: &Value, remove: bool, keep_token: bool) -> Vec<Value> {
    let id = host.get("id");
    if remove {
        return hosts.iter().filter(|h| h.get("id") != id).cloned().collect();
    }
    let existing = hosts.iter().find(|h| h.get("id") == id);
    let mut next = host.clone();
    if keep_token {
        next["accessToken"] = existing.and_then(|e| e.get("accessToken")).cloned().unwrap_or(json!(""));
    }
    match existing {
        Some(_) => hosts.iter().map(|h| if h.get("id") == id { next.clone() } else { h.clone() }).collect(),
        None => hosts.iter().cloned().chain(std::iter::once(next)).collect(),
    }
}

/// `easSessionLimits`.
pub fn session_limits(host: &Value) -> String {
    let number = |key: &str| host.get(key).and_then(Value::as_u64).unwrap_or(0).to_string();
    t_with(
        "Up to {sessions, plural, one {{sessions} session} other {{sessions} sessions}} at once, each stopped after {maxMinutes} min or {idleMinutes} idle min",
        &[
            ("sessions", &number("maxConcurrentSessions")),
            ("maxMinutes", &number("maxSessionMinutes")),
            ("idleMinutes", &number("idleMinutes")),
        ],
    )
}

#[derive(Clone)]
struct App_ {
    id: String,
    full_name: String,
}

#[derive(Clone)]
enum Account {
    Idle,
    Checking,
    SignedIn { signed_in_as: String, source: String, apps: Vec<App_> },
    Failed(String),
}

fn account_from(result: Result<Value, String>) -> Account {
    match result {
        Ok(account) => Account::SignedIn {
            signed_in_as: str_field(&account, "signedInAs").unwrap_or_default().to_owned(),
            source: str_field(&account, "credentialSource").unwrap_or_default().to_owned(),
            apps: account
                .get("apps")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|app| {
                    Some(App_ {
                        id: str_field(app, "id")?.to_owned(),
                        full_name: str_field(app, "fullName").unwrap_or_default().to_owned(),
                    })
                })
                .collect(),
        },
        Err(error) => Account::Failed(crate::model::vcs::error_message(&error)),
    }
}

pub enum EasEvent {
    Close,
    /// The host to save, and whether the environment keeps the token it holds.
    Save { host: Value, keep_token: bool },
}

pub struct EasEditor {
    pub focus: FocusHandle,
    host: Value,
    is_new: bool,
    label: Entity<InputState>,
    token: Entity<TokenField>,
    app_id: Option<String>,
    sessions: Entity<InputState>,
    session_minutes: Entity<InputState>,
    idle_minutes: Entity<InputState>,
    account: Account,
    latest_check: u64,
    pub busy: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EasEvent> for EasEditor {}

impl EasEditor {
    pub fn new(host: Value, is_new: bool, sources: Vec<SecretSource>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = |key: &str| fields::number_text(host.get(key));
        let input = |value: String, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).default_value(value))
        };
        let label = input(str_field(&host, "label").unwrap_or_default().to_owned(), window, cx);
        let sessions = input(text("maxConcurrentSessions"), window, cx);
        let session_minutes = input(text("maxSessionMinutes"), window, cx);
        let idle_minutes = input(text("idleMinutes"), window, cx);
        let saved = host.get("accessToken").cloned().unwrap_or(json!(""));
        let token = cx.new(|cx| {
            TokenField::new("eas-token", Flavor::Eas, saved.clone(), Some(t("Optional")), sources, window, cx)
        });
        let mut subscriptions: Vec<Subscription> = [&label, &sessions, &session_minutes, &idle_minutes]
            .into_iter()
            .map(|state| {
                cx.subscribe_in(state, window, |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    _ => {}
                })
            })
            .collect();
        subscriptions.push(cx.subscribe_in(&token, window, |this, _, event: &TokenEvent, window, cx| match event {
            TokenEvent::Changed => {
                this.latest_check += 1;
                this.account = Account::Idle;
                cx.notify();
            }
            TokenEvent::Submit => this.save(window, cx),
        }));
        let focus = label.read(cx).focus_handle(cx);
        let mut this = Self {
            focus,
            app_id: str_field(&host, "appId").map(str::to_owned),
            is_new,
            label,
            token,
            sessions,
            session_minutes,
            idle_minutes,
            account: Account::Checking,
            latest_check: 0,
            busy: false,
            host,
            _subscriptions: subscriptions,
        };
        // Checking on open names the saved project and shows a rejected credential before
        // anything is changed.
        let input = if token::initial_entry(&saved) == Entry::Saved {
            if is_new { json!({}) } else { json!({"hostId": str_field(&this.host, "id")}) }
        } else {
            json!({"accessToken": ""})
        };
        this.run_check(input, cx);
        this
    }

    fn run_check(&mut self, input: Value, cx: &mut Context<Self>) {
        self.latest_check += 1;
        let run = self.latest_check;
        self.account = Account::Checking;
        let reply = Stores::get(cx).client.call_with_reply("device.easAccount", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                if run == this.latest_check {
                    this.account = account_from(result);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// `requestCheck`: a cleared token is sent as empty, so the check does not fall back to the
    /// saved one Save is about to drop.
    fn check_account(&mut self, cx: &mut Context<Self>) {
        let entry = self.token.read(cx).entry.clone();
        let mut input = Map::new();
        if entry == Entry::Saved && !self.is_new {
            input.insert("hostId".into(), self.host.get("id").cloned().unwrap_or_default());
        }
        match &entry {
            Entry::New(value) => {
                input.insert("accessToken".into(), token::entry_value(&entry, value));
            }
            Entry::Cleared => {
                input.insert("accessToken".into(), json!(""));
            }
            Entry::Saved => {}
        }
        self.run_check(Value::Object(input), cx);
    }

    fn next(&self, cx: &App) -> Value {
        let mut next = self.host.clone();
        next["label"] = json!(self.label.read(cx).value().trim());
        let token = self.token.read(cx);
        next["accessToken"] = token::entry_value(&token.entry, self.host.get("accessToken").unwrap_or(&json!("")));
        next["maxConcurrentSessions"] = fields::number_json(fields::number(&self.sessions, cx));
        next["maxSessionMinutes"] = fields::number_json(fields::number(&self.session_minutes, cx));
        next["idleMinutes"] = fields::number_json(fields::number(&self.idle_minutes, cx));
        match &self.app_id {
            Some(app) => next["appId"] = json!(app),
            None => {
                if let Some(object) = next.as_object_mut() {
                    object.remove("appId");
                }
            }
        }
        next
    }

    fn valid(&self, cx: &App) -> bool {
        self.token.read(cx).valid && valid_eas_host(&self.next(cx))
    }

    /// Why Save is off, for the limits the fields' ranges do not show.
    fn problem(&self, cx: &App) -> Option<String> {
        if self.valid(cx) {
            return None;
        }
        let session = fields::number(&self.session_minutes, cx);
        let idle = fields::number(&self.idle_minutes, cx);
        Some(if !self.token.read(cx).valid {
            t("Enter a valid secret reference.")
        } else if session.is_some_and(|s| s > 0.) && idle.zip(session).is_some_and(|(i, s)| i >= s) {
            t("Idle minutes must be smaller than session minutes.")
        } else {
            t("Give the host a label and limits within the ranges shown.")
        })
    }

    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.valid(cx) {
            return;
        }
        self.busy = true;
        let keep_token = !self.is_new && self.token.read(cx).entry == Entry::Saved;
        let host = self.next(cx);
        cx.emit(EasEvent::Save { host, keep_token });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(EasEvent::Close);
        }
    }

    fn status(&self) -> String {
        match &self.account {
            Account::SignedIn { signed_in_as, source, .. } => {
                let message = match source.as_str() {
                    "env" => "Signed in as {account} with EXPO_TOKEN on the server.",
                    "eas-login" => "Signed in as {account} with the server's eas login.",
                    _ => "Signed in as {account} with the access token saved here.",
                };
                t_with(message, &[("account", signed_in_as)])
            }
            Account::Failed(error) => error.clone(),
            Account::Checking => t("Checking the Expo account…"),
            Account::Idle => t("Check the Expo account before choosing a project."),
        }
    }

    fn project_select(&self, cx: &mut Context<Self>) -> AnyElement {
        let apps = match &self.account {
            Account::SignedIn { apps, .. } => apps.clone(),
            _ => Vec::new(),
        };
        let from_thread = t("From the thread's project");
        let current = self.app_id.clone().unwrap_or_else(|| FROM_THREAD_PROJECT.to_owned());
        let shown = if current == FROM_THREAD_PROJECT {
            from_thread.clone()
        } else {
            apps.iter().find(|a| a.id == current).map_or_else(|| current.clone(), |a| a.full_name.clone())
        };
        let mut items: Vec<(SharedString, SharedString)> = vec![(FROM_THREAD_PROJECT.into(), t_jsx("From the thread's project").into())];
        if let Some(app) = self.app_id.as_ref().filter(|id| !apps.iter().any(|a| a.id == **id)) {
            items.push((app.clone().into(), app.clone().into()));
        }
        items.extend(apps.into_iter().map(|a| (a.id.into(), a.full_name.into())));
        let view = cx.entity().downgrade();
        form::select_with(
            "eas-project",
            div().child(shown),
            items,
            &current,
            !self.busy,
            Rc::new(move |value, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.app_id = (value.as_ref() != FROM_THREAD_PROJECT).then(|| value.to_string());
                    cx.notify();
                });
            }),
            cx,
        )
    }
}

impl Render for EasEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = self.busy;
        let token_valid = self.token.read(cx).valid;
        let token_cleared = self.token.read(cx).entry == Entry::Cleared;
        self.token.update(cx, |token, _| token.disabled = busy);
        let checking = matches!(self.account, Account::Checking);
        let check_enabled = !busy && token_valid && !checking;
        let check_button = kit::outline_button("eas-check-account", None, t_jsx("Check account"), check_enabled, cx)
            .when(checking, |b| b.child(layout::spinner(12., cx)))
            .when(check_enabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.check_account(cx))));
        let clear = (!token_cleared).then(|| {
            layout::ghost_destructive_icon("eas-token-clear", Lucide::X, 28., 14., cx)
                .tooltip(crate::ui::widgets::tip(t("Clear access token")))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.token.update(cx, |token, cx| token.clear(window, cx));
                }))
        });
        let problem = self.problem(cx);
        let valid = problem.is_none();
        let save_enabled = !busy && valid;
        let note = if self.is_new {
            t_jsx("Expo Simulators needs a paid Expo account. A session runs for up to 115 minutes and stops early when it is idle for the idle minutes, so idle minutes must be less than session minutes.")
        } else {
            format!(
                "{} {}",
                t_jsx("Expo Simulators needs a paid Expo account. A session runs for up to 115 minutes and stops early when it is idle for the idle minutes, so idle minutes must be less than session minutes."),
                t_jsx("Saving restarts this host and stops its running sessions.")
            )
        };
        dialog::overlay("eas-host-editor", cx)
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
                fields::popup("eas-host-editor-popup", cx)
                    .child(dialog::header(
                        t(if self.is_new { "Add Expo host" } else { "Edit Expo host" }),
                        Some(t_jsx("The environment's server signs in to Expo and starts the sessions. Without a token here it uses EXPO_TOKEN, then its eas login.").into()),
                        cx,
                    ).pb_3())
                    .child(
                        fields::panel()
                            .child(fields::field(t_jsx("Name"), form::input(&self.label, cx)))
                            .child(fields::field(
                                t_jsx("Expo access token"),
                                h_flex().items_center().gap_2().child(self.token.clone()).children(clear),
                            ))
                            .child(
                                h_flex()
                                    .justify_between()
                                    .gap_3()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(theme.border.opacity(0.6))
                                    .px_3()
                                    .py_2p5()
                                    .child(div().min_w_0().child(form::note(self.status(), cx)))
                                    .child(check_button),
                            )
                            .child(
                                fields::field(t_jsx("Expo project"), self.project_select(cx)).child(form::note(
                                    t_jsx("Sessions bill the project's Expo account. \"From the thread's project\" reads extra.eas.projectId from the project's app config."),
                                    cx,
                                )),
                            )
                            .child(
                                h_flex()
                                    .items_start()
                                    .gap_3()
                                    .child(fields::limit(t("Sessions at once"), &self.sessions, cx))
                                    .child(fields::limit(t("Session minutes"), &self.session_minutes, cx))
                                    .child(fields::limit(t("Idle minutes"), &self.idle_minutes, cx)),
                            )
                            .child(fields::note(note, cx))
                            .children(problem.map(|problem| fields::problem(problem, cx))),
                    )
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button_with("eas-host-cancel", None, t_jsx("Cancel"), Variant::Ghost, !busy, cx)
                                    .when(!busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.close(cx)))),
                            )
                            .child(
                                dialog::button_with("eas-host-save", None, t_jsx("Save host"), Variant::Primary, save_enabled, cx)
                                    .when(busy, |b| b.child(layout::spinner(12., cx)))
                                    .when(save_enabled, |b| {
                                        b.on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
                                    }),
                            ),
                    )
                    .when(!busy, |d| {
                        d.child(
                            dialog::close_button("eas-host-close", cx)
                                .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{new_eas_host, update_eas_hosts, valid_eas_host};
    use serde_json::json;

    fn with(key: &str, value: serde_json::Value) -> serde_json::Value {
        let mut host = new_eas_host("eas");
        host[key] = value;
        host
    }

    #[test]
    fn rejects_limits_expo_does_not_allow() {
        assert!(valid_eas_host(&new_eas_host("eas")));
        assert!(!valid_eas_host(&with("maxSessionMinutes", json!(10))));
        assert!(!valid_eas_host(&with("maxSessionMinutes", json!(600))));
        assert!(!valid_eas_host(&with("label", json!(" "))));
        assert!(!valid_eas_host(&with("idleMinutes", json!(null))));
        assert!(!valid_eas_host(&with("maxConcurrentSessions", json!(2.5))));
        assert!(!valid_eas_host(&with("accessToken", json!({"provider": "op"}))));
        assert!(valid_eas_host(&with("accessToken", json!({"provider": "op", "reference": "op://v/i/f"}))));
    }

    #[test]
    fn keeps_each_environments_own_token_when_a_save_leaves_the_token_unchanged() {
        let mut edited = new_eas_host("eas");
        edited["label"] = json!("Renamed");
        let mut elsewhere = new_eas_host("eas");
        elsewhere["accessToken"] = json!("••••••");
        let mut expected = edited.clone();
        expected["accessToken"] = json!("••••••");
        assert_eq!(update_eas_hosts(&[elsewhere], &edited, false, true), vec![expected]);
        let mut sent = edited.clone();
        sent["accessToken"] = json!("••••••");
        assert_eq!(update_eas_hosts(&[], &sent, false, true), vec![edited.clone()]);
        assert!(update_eas_hosts(&[edited.clone()], &edited, true, false).is_empty());
    }
}
