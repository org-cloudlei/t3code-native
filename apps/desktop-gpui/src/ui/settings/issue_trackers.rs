//! Issue trackers on Source control & issues (`IssueTrackerSettings.tsx`): each standalone
//! tracker the server reports (Linear, Jira), connected with its credential, and this
//! environment's projects bound to the tracker's scopes. Generic over the trackers; nothing here
//! names one but its icon.

use crate::i18n::{t, t_with};
use crate::ui::settings::kit::jsx;
use super::providers::drafts::DraftOptions;
use super::{SettingsView, kit};
use crate::ui::dialog::Variant;
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// `MAX_ISSUE_TRACKER_ADDITIONAL_SCOPES`.
const MAX_ADDITIONAL_SCOPES: usize = 250;

#[derive(Default)]
pub(super) struct TrackersState {
    pub list: Option<Result<Value, String>>,
    pub pending: bool,
    pub expanded: HashSet<String>,
    busy: HashSet<String>,
    /// Which form of a row failed (the new account's or the saved one's), and why.
    failure: HashMap<String, (bool, String)>,
    /// Credential field drafts per row, and per row's new-account form.
    fields: HashMap<String, HashMap<String, String>>,
    adding: HashSet<String>,
    /// Scope picks waiting for the list to confirm them, per row and project.
    picks: HashMap<(String, String), Vec<String>>,
    saving: bool,
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// A tracker account's row key: its tracker and, for an added account, its id.
fn row_key(tracker: &Value) -> String {
    format!("{}:{}", text(tracker, "tracker"), text(tracker, "accountId"))
}

/// `issueTrackerBindings`: every project's binding, whichever account made it.
fn bindings(list: &Value) -> serde_json::Map<String, Value> {
    let mut all = list
        .get("bindings")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(extra) = list.get("accountBindings").and_then(Value::as_object) {
        all.extend(extra.clone());
    }
    all
}

fn binding_is_for(binding: &Value, tracker: &Value) -> bool {
    text(binding, "tracker") == text(tracker, "tracker")
        && binding.get("accountId") == tracker.get("accountId")
}

/// `boundIssueTrackerScopes`.
fn bound_scopes(tracker: &Value, binding: Option<&Value>) -> Vec<String> {
    match binding.filter(|b| binding_is_for(b, tracker)) {
        Some(binding) => std::iter::once(text(binding, "scope").to_owned())
            .chain(
                binding
                    .get("additionalScopes")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned),
            )
            .collect(),
        None => Vec::new(),
    }
}

/// `issueTrackerBindingFor`: kept picks first, the scope agents file in at the front.
fn binding_for(tracker: &Value, current: &[String], scopes: &[String]) -> Option<Value> {
    let kept: Vec<&String> = current.iter().filter(|k| scopes.contains(k)).collect();
    let mut order: Vec<String> = kept.iter().map(|k| (*k).clone()).collect();
    order.extend(scopes.iter().filter(|k| !kept.contains(k)).cloned());
    let (scope, additional) = order.split_first()?;
    let mut binding = json!({"tracker": text(tracker, "tracker"), "scope": scope});
    if let Some(account) = tracker.get("accountId") {
        binding["accountId"] = account.clone();
    }
    if !additional.is_empty() {
        binding["additionalScopes"] = json!(additional);
    }
    Some(binding)
}

/// `issueTrackerSummary`: the line under a tracker's name.
fn summary(tracker: &Value, all: &serde_json::Map<String, Value>) -> String {
    if tracker.get("connected") != Some(&json!(true)) {
        let credential = tracker
            .pointer("/credential/label")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .split(' ')
            .map(|word| {
                if word == word.to_uppercase() {
                    word.to_owned()
                } else {
                    word.to_lowercase()
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        let english = format!("Not connected. Add your {credential} to list its issues.");
        return known_sentence(
            &english,
            &[
                ("Not connected. Add your personal API key to list its issues.", None),
                ("Not connected. Add your API token to list its issues.", None),
            ],
        );
    }
    let Some(account) = tracker.get("account").and_then(Value::as_str) else {
        return tracker
            .get("detail")
            .and_then(Value::as_str)
            .map_or_else(|| t("The saved credential was rejected."), str::to_owned);
    };
    let linked = all.values().filter(|b| binding_is_for(b, tracker)).count();
    match linked {
        0 => known_sentence(
            &format!(
                "Connected as {account} · no projects linked yet. Link one to a {} {} to list its issues.",
                text(tracker, "displayName"),
                text(tracker, "scopeNoun")
            ),
            &[
                (
                    "Connected as {account} · no projects linked yet. Link one to a Linear team to list its issues.",
                    Some(account),
                ),
                (
                    "Connected as {account} · no projects linked yet. Link one to a Jira project to list its issues.",
                    Some(account),
                ),
            ],
        ),
        n => t_with(
            "{count, plural, one {Connected as {account} · {count} project linked} other {Connected as {account} · {count} projects linked}}",
            &[("account", account), ("count", &crate::i18n::number(n))],
        ),
    }
}

/// `knownTrackerSentence`: the server's English line, translated when it is one the web knows.
fn known_sentence(english: &str, candidates: &[(&str, Option<&str>)]) -> String {
    candidates
        .iter()
        .find(|(source, account)| match account {
            Some(account) => source.replace("{account}", account) == english,
            None => *source == english,
        })
        .map_or_else(
            || english.to_owned(),
            |(source, account)| match account {
                Some(account) => t_with(source, &[("account", account)]),
                None => t(source),
            },
        )
}

/// `issueTrackerScopeOptions`: every offered scope and any bound one it no longer offers.
fn scope_options(tracker: &Value, bound: &[String]) -> Vec<(String, String, bool)> {
    let offered: Vec<(String, String)> = tracker
        .get("scopes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|s| (text(s, "key").to_owned(), text(s, "name").to_owned()))
        .collect();
    let full = bound.len() > MAX_ADDITIONAL_SCOPES;
    let mut options = offered.clone();
    options.extend(
        bound
            .iter()
            .filter(|key| !offered.iter().any(|(k, _)| k == *key))
            .map(|key| (key.clone(), key.clone())),
    );
    options
        .into_iter()
        .map(|(key, name)| {
            let addable = !full || bound.contains(&key);
            (key, name, addable)
        })
        .collect()
}

/// Why connecting failed, in the tracker's own words (`issueTrackerConnectFailure`).
fn connect_failure(error: &str) -> String {
    match crate::model::vcs::failure_error(error) {
        Some(e) if e.get("_tag").and_then(Value::as_str) == Some("IssueTrackerConnectionError") => {
            text(&e, "detail").to_owned()
        }
        _ => crate::model::vcs::error_message(error),
    }
}

/// `CheckboxMark`.
fn checkbox_mark(checked: bool, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .size_4()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(if checked { theme.primary } else { theme.input })
        .bg(if checked {
            theme.primary
        } else {
            theme.background
        })
        .when(checked, |d| {
            d.child(
                lucide(Lucide::Check)
                    .size_3()
                    .text_color(theme.primary_foreground),
            )
        })
}

impl SettingsView {
    pub(super) fn load_issue_trackers(&mut self, cx: &mut Context<Self>) {
        self.trackers.pending = true;
        let reply = self
            .stores
            .client
            .call_with_reply("issueTrackers.list", json!({}));
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                let trackers = &mut this.trackers;
                trackers.pending = false;
                match result {
                    Ok(list) => {
                        trackers.list = Some(Ok(list));
                        // A confirmed list releases the picks that waited for it.
                        if !trackers.saving {
                            trackers.picks.clear();
                        }
                    }
                    Err(error) => {
                        if !matches!(trackers.list, Some(Ok(_))) {
                            trackers.list =
                                Some(Err(crate::model::vcs::error_message(&error)));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Saves a credential (or removes it with `None`), then reads the list again.
    fn connect_tracker(
        &mut self,
        tracker: &Value,
        token: Option<String>,
        values: HashMap<String, String>,
        adding: bool,
        cx: &mut Context<Self>,
    ) {
        let key = row_key(tracker);
        let fields: Vec<(String, String)> = tracker
            .pointer("/credential/fields")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|f| (text(f, "key").to_owned(), text(f, "label").to_owned()))
            .collect();
        if token.is_some()
            && let Some((_, label)) = fields
                .iter()
                .find(|(k, _)| values.get(k).is_none_or(|v| v.trim().is_empty()))
        {
            self.trackers.failure.insert(
                key,
                (adding, t_with("Enter the {field} first.", &[("field", &label.to_lowercase())])),
            );
            cx.notify();
            return;
        }
        let mut input = json!({"tracker": text(tracker, "tracker"), "token": token});
        if adding {
            input["addAccount"] = json!(true);
        } else if let Some(account) = tracker.get("accountId") {
            input["accountId"] = account.clone();
        }
        if token.is_some() && !fields.is_empty() {
            input["fields"] = Value::Object(
                fields
                    .iter()
                    .map(|(k, _)| (k.clone(), json!(values.get(k).map(|v| v.trim()).unwrap_or(""))))
                    .collect(),
            );
        }
        self.trackers.busy.insert(key.clone());
        self.trackers.failure.remove(&key);
        let reply = self
            .stores
            .client
            .call_with_reply("issueTrackers.connect", input);
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err(t("The request failed.")));
            let _ = this.update(cx, |this, cx| {
                this.trackers.busy.remove(&key);
                match result {
                    Ok(_) => {
                        if adding {
                            this.trackers.adding.remove(&key);
                            this.trackers.fields.remove(&format!("{key}:add"));
                        }
                    }
                    Err(error) => {
                        this.trackers
                            .failure
                            .insert(key.clone(), (adding, connect_failure(&error)));
                    }
                }
                this.load_issue_trackers(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn bind_tracker_project(
        &mut self,
        tracker: &Value,
        project_id: String,
        current: Vec<String>,
        scopes: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if self.trackers.saving {
            return;
        }
        let binding = binding_for(tracker, &current, &scopes);
        let key = (row_key(tracker), project_id.clone());
        let before = self.trackers.picks.get(&key).cloned();
        self.trackers.saving = true;
        self.trackers
            .picks
            .insert(key.clone(), bound_scopes(tracker, binding.as_ref()));
        let mut input = json!({"projectId": project_id, "binding": binding});
        if binding.is_none()
            && let Some(account) = tracker.get("accountId")
        {
            input["accountId"] = account.clone();
        }
        let reply = self
            .stores
            .client
            .call_with_reply("issueTrackers.bindProject", input);
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.trackers.saving = false;
                if let Err(error) = result {
                    match before {
                        Some(before) => this.trackers.picks.insert(key, before),
                        None => this.trackers.picks.remove(&key),
                    };
                    this.stores
                        .notify_error(crate::model::vcs::error_message(&error), cx);
                }
                this.load_issue_trackers(cx);
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_issue_trackers(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let list = match &self.trackers.list {
            None if self.trackers.pending => {
                let pill = |w: Length, h: f32| {
                    div()
                        .w(w)
                        .h(px(h))
                        .rounded(px(6.))
                        .bg(theme.muted_foreground.opacity(0.12))
                };
                return vec![
                    kit::section(t("Issue trackers"))
                        .child(
                            v_flex()
                                .gap_3()
                                .px_4()
                                .py_3()
                                .child(pill(px(160.).into(), 16.))
                                .child(pill(relative(1.).into(), 32.)),
                        )
                        .into_any_element(),
                ];
            }
            None => return Vec::new(),
            Some(Err(error)) => {
                let error = error.clone();
                return vec![
                    kit::section(t("Issue trackers"))
                        .child(
                            kit::row("issue-trackers-error", t("Could not load issue trackers"))
                                .desc(error)
                                .control(
                                    super::panes::xs_button(
                                        "issue-trackers-retry",
                                        None,
                                        jsx("Retry"),
                                        Variant::Outline,
                                        true,
                                        cx,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| this.load_issue_trackers(cx))),
                                ),
                        )
                        .into_any_element(),
                ];
            }
            Some(Ok(list)) => list.clone(),
        };
        let trackers = list
            .get("trackers")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if trackers.is_empty() {
            return Vec::new();
        }
        let accounts = list
            .get("accounts")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let all = bindings(&list);
        let can_add_accounts = self
            .stores
            .config
            .read(cx)
            .config
            .raw
            .pointer("/environment/capabilities/issueTrackerAccounts")
            == Some(&json!(true));
        let mut rows = Vec::new();
        for tracker in &trackers {
            let added: Vec<&Value> = accounts
                .iter()
                .filter(|a| text(a, "tracker") == text(tracker, "tracker"))
                .collect();
            let can_add = can_add_accounts
                && (tracker.get("connected") == Some(&json!(true)) || !added.is_empty());
            rows.push(self.render_tracker_row(tracker, &all, can_add, window, cx));
            for account in added {
                rows.push(self.render_tracker_row(account, &all, false, window, cx));
            }
        }
        vec![kit::section(t("Issue trackers")).children(rows).into_any_element()]
    }

    fn render_tracker_row(
        &mut self,
        tracker: &Value,
        all: &serde_json::Map<String, Value>,
        can_add: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let key = row_key(tracker);
        let name = text(tracker, "displayName").to_owned();
        let connected = tracker.get("connected") == Some(&json!(true));
        let account = tracker.get("account").and_then(Value::as_str);
        let usable = connected && account.is_some();
        let expanded = self.trackers.expanded.contains(&key);
        let icon = match text(tracker, "tracker") {
            "linear" => Some("app-icons/LinearIcon.svg"),
            "jira" => Some("app-icons/JiraIcon.svg"),
            _ => None,
        };
        let mark = div()
            .relative()
            .size(px(20.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .children(icon.map(|path| {
                svg()
                    .path(path)
                    .size(px(18.))
                    .text_color(theme.foreground.opacity(0.8))
            }))
            .child(
                div()
                    .absolute()
                    .top(px(-2.))
                    .left(px(-2.))
                    .size(px(8.))
                    .rounded_full()
                    .border_2()
                    .border_color(theme.background)
                    .bg(if usable {
                        super::diagnostics::success()
                    } else {
                        theme.muted_foreground.opacity(0.35)
                    }),
            );
        let toggle_key = key.clone();
        let hover = theme.background.blend(extra.card.opacity(0.4)).blend(theme.muted.opacity(0.2));
        let header = h_flex()
            .justify_between()
            .gap_3()
            .px_4()
            .py_3()
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap_1()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .min_w_0()
                            .gap_2()
                            .child(mark)
                            .child(
                                div()
                                    .truncate()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(name.clone()),
                            )
                            .when_some(tracker.get("workspace").and_then(Value::as_str), |d, ws| {
                                d.child(
                                    div()
                                        .truncate()
                                        .tw_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(ws.to_owned()),
                                )
                            })
                            .when(connected && account.is_none(), |d| {
                                d.child(kit::badge(
                                    jsx("Credential rejected"),
                                    11.,
                                    white(),
                                    theme.danger,
                                ))
                            }),
                    )
                    .child(
                        div()
                            .tw(12., 18.)
                            .text_color(theme.muted_foreground.opacity(0.8))
                            .child(summary(tracker, all)),
                    ),
            )
            .child(
                kit::ghost_icon_button(
                    SharedString::from(format!("tracker-toggle-{key}")),
                    if expanded {
                        Lucide::ChevronUp
                    } else {
                        Lucide::ChevronDown
                    },
                    24.,
                    14.,
                    cx,
                )
                .tooltip(tip(t_with("Toggle {tracker} details", &[("tracker", &name)])))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let open = &mut this.trackers.expanded;
                    if !open.remove(&toggle_key) {
                        open.insert(toggle_key.clone());
                    }
                    cx.notify();
                })),
            );
        let body = expanded.then(|| self.render_tracker_body(tracker, all, can_add, window, cx));
        v_flex()
            .id(SharedString::from(format!("tracker-{key}")))
            .hover(move |s| s.bg(hover))
            .child(header)
            .children(body)
            .into_any_element()
    }

    fn render_tracker_body(
        &mut self,
        tracker: &Value,
        all: &serde_json::Map<String, Value>,
        can_add: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let key = row_key(tracker);
        let can_edit = self.panes.access.can("settings:write")
            || self.panes.access.session.is_none();
        let busy = self.trackers.busy.contains(&key);
        let enabled = can_edit && !busy;
        let connected = tracker.get("connected") == Some(&json!(true));
        let usable = connected && tracker.get("account").and_then(Value::as_str).is_some();
        let failure = self.trackers.failure.get(&key).cloned();
        let mut rows = self.render_credential_fields(tracker, &key, enabled, window, cx);
        let label = tracker
            .pointer("/credential/label")
            .and_then(Value::as_str)
            .unwrap_or("Credential")
            .to_owned();
        let help = tracker
            .pointer("/credential/helpUrl")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let description = v_flex()
            .child(
                h_flex()
                    .flex_wrap()
                    .child(jsx("Stored on the server."))
                    .when_some(help, |d, url| {
                        d.child("\u{a0}").child(super::integrations::external_link(
                            SharedString::from(format!("tracker-help-{key}")),
                            jsx("Create one"),
                            url,
                            cx,
                        ))
                    }),
            )
            .when_some(failure.clone().filter(|(adding, _)| !adding), |d, (_, text)| {
                d.child(div().text_color(theme.danger).child(text))
            });
        let submit_tracker = tracker.clone();
        let fields_key = key.clone();
        let view = cx.entity().downgrade();
        let token = self.integrations.drafts.input(
            format!("tracker-token-{key}"),
            "",
            &t(if connected {
                "Stored secret, enter a new value to replace"
            } else {
                "Not set"
            }),
            DraftOptions {
                masked: true,
                ..Default::default()
            },
            window,
            cx,
            move |next, _, cx| {
                let next = next.trim().to_owned();
                if !next.is_empty() {
                    let tracker = submit_tracker.clone();
                    let key = fields_key.clone();
                    let _ = view.update(cx, |this, cx| {
                        let values = this.tracker_values(&tracker, &key);
                        this.connect_tracker(&tracker, Some(next), values, false, cx)
                    });
                }
                true
            },
        );
        let disconnect_tracker = tracker.clone();
        let disconnect = connected.then(|| {
            let danger = theme.danger;
            kit::ghost_icon_button(
                SharedString::from(format!("tracker-disconnect-{key}")),
                Lucide::X,
                28.,
                14.,
                cx,
            )
            .text_color(danger.opacity(0.8))
            .tooltip(tip(t_with("Disconnect {tracker}", &[("tracker", text(tracker, "displayName"))])))
            .when(enabled, |b| {
                b.on_click(cx.listener(move |this, _, _, cx| {
                    this.connect_tracker(&disconnect_tracker, None, HashMap::new(), false, cx)
                }))
            })
        });
        rows.push(
            kit::row(format!("tracker-credential-{key}"), label.clone())
                .desc(description)
                .control(
                    h_flex()
                        .w(px(224.))
                        .gap_2()
                        .when(!enabled, |d| d.opacity(0.64))
                        .child(
                            super::providers::form::sm_input(&token, false, false, cx)
                                .flex_1()
                                .min_w_0(),
                        )
                        .children(disconnect),
                )
                .into_any_element(),
        );
        if usable {
            rows.extend(self.render_project_bindings(tracker, all, cx));
        }
        if can_add {
            rows.extend(self.render_add_account(tracker, &key, failure, enabled, window, cx));
        }
        v_flex().px_4().pb_4().pt_1().children(rows).into_any_element()
    }

    /// What was typed, else what was saved, for each of a tracker's `credential.fields`.
    fn tracker_values(&self, tracker: &Value, key: &str) -> HashMap<String, String> {
        let mut values: HashMap<String, String> = tracker
            .get("fields")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(drafts) = self.trackers.fields.get(key) {
            values.extend(drafts.clone());
        }
        values
    }

    /// `CredentialFieldRows`: what the tracker needs beside its secret, such as a Jira site.
    fn render_credential_fields(
        &mut self,
        tracker: &Value,
        key: &str,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let values = if key.ends_with(":add") {
            self.trackers.fields.get(key).cloned().unwrap_or_default()
        } else {
            self.tracker_values(tracker, key)
        };
        let fields = tracker
            .pointer("/credential/fields")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        fields
            .iter()
            .map(|field| {
                let field_key = text(field, "key").to_owned();
                let value = values.get(&field_key).cloned().unwrap_or_default();
                let view = cx.entity().downgrade();
                let (row, commit_field) = (key.to_owned(), field_key.clone());
                let input = self.integrations.drafts.input(
                    format!("tracker-field-{key}-{field_key}"),
                    &value,
                    text(field, "placeholder"),
                    DraftOptions::default(),
                    window,
                    cx,
                    move |next, _, cx| {
                        let (row, field) = (row.clone(), commit_field.clone());
                        let _ = view.update(cx, |this, cx| {
                            this.trackers
                                .fields
                                .entry(row)
                                .or_default()
                                .insert(field, next);
                            cx.notify();
                        });
                        true
                    },
                );
                kit::row(
                    format!("tracker-field-{key}-{field_key}"),
                    text(field, "label").to_owned(),
                )
                .control(
                    div()
                        .w(px(224.))
                        .when(!enabled, |d| d.opacity(0.64))
                        .child(super::providers::form::sm_input(&input, false, false, cx).w_full()),
                )
                .into_any_element()
            })
            .collect()
    }

    /// `ProjectBindings`: per project of this environment, the tracker scopes it reads.
    fn render_project_bindings(
        &mut self,
        tracker: &Value,
        all: &serde_json::Map<String, Value>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let projects: Vec<(String, String)> = self
            .stores
            .shell
            .read(cx)
            .shell
            .projects
            .iter()
            .filter(|p| p.archived_at.is_none())
            .map(|p| (p.id.clone(), p.title.clone()))
            .collect();
        let has_teams = tracker
            .get("scopes")
            .and_then(Value::as_array)
            .is_some_and(|s| !s.is_empty())
            || all.values().any(|b| binding_is_for(b, tracker));
        if projects.is_empty() || !has_teams {
            return Vec::new();
        }
        let key = row_key(tracker);
        let held = self.trackers.picks.keys().any(|(row, _)| *row == key);
        let busy = self.trackers.saving || (held && self.trackers.pending);
        let name = text(tracker, "displayName");
        let noun = text(tracker, "scopeNoun");
        let mut rows = vec![
            kit::row(format!("tracker-projects-{key}"), t("Projects"))
                .desc(t_with(
                    "Pick one or more {tracker} {scope}s for each project. Their issues list beside the repository's own, and agents file new issues in the first one unless asked for another.",
                    &[("tracker", name), ("scope", noun)],
                ))
                .into_any_element(),
        ];
        for (project_id, title) in projects {
            let value = self
                .trackers
                .picks
                .get(&(key.clone(), project_id.clone()))
                .cloned()
                .unwrap_or_else(|| bound_scopes(tracker, all.get(&project_id)));
            let options = scope_options(tracker, &value);
            let names: Vec<String> = value
                .iter()
                .map(|k| {
                    options
                        .iter()
                        .find(|(key, ..)| key == k)
                        .map(|(_, n, _)| n.clone())
                        .unwrap_or_else(|| k.clone())
                })
                .collect();
            let label = if value.is_empty() {
                t("Not bound")
            } else {
                names.join(", ")
            };
            let select = self.multi_select(
                format!("tracker-bind-{key}-{project_id}"),
                label,
                options,
                value,
                tracker.clone(),
                project_id.clone(),
                !busy,
                cx,
            );
            rows.push(
                kit::row(format!("tracker-project-{key}-{project_id}"), title)
                    .control(select)
                    .into_any_element(),
            );
        }
        rows
    }

    /// `Select multiple` at `size="sm"`: a check per scope, staying open across picks.
    #[allow(clippy::too_many_arguments)]
    fn multi_select(
        &self,
        id: String,
        label: String,
        options: Vec<(String, String, bool)>,
        value: Vec<String>,
        tracker: Value,
        project_id: String,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let trigger = h_flex()
            .id(SharedString::from(format!("{id}-trigger")))
            .h(px(28.))
            .w(px(224.))
            .pl(px(9.))
            .pr(px(5.))
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.input)
            .bg(crate::ui::dialog::control_fill(cx))
            .shadow(kit::shadow_xs())
            .tw_sm()
            .text_color(theme.foreground)
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(
                lucide(Lucide::ChevronDown)
                    .size(px(14.))
                    .flex_none()
                    .text_color(theme.muted_foreground.opacity(0.7)),
            );
        if !enabled {
            return div().opacity(0.64).child(trigger).into_any_element();
        }
        let accent = theme.accent;
        let trigger = trigger.cursor_pointer().hover(move |s| s.bg(accent.opacity(0.5)));
        let view = cx.entity().downgrade();
        let options = Rc::new(options);
        let value = Rc::new(value);
        Popover::new(SharedString::from(format!("{id}-popover")))
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(popup::trigger(trigger))
            .content(move |_, _, cx| {
                let theme = cx.theme().clone();
                popup::surface(cx)
                    .min_w(px(224.))
                    .p_1()
                    .children(options.iter().enumerate().map(|(index, (key, name, addable))| {
                        let checked = value.contains(key);
                        let (view, tracker, project_id) =
                            (view.clone(), tracker.clone(), project_id.clone());
                        let current = (*value).clone();
                        let key = key.clone();
                        popup::item(SharedString::from(format!("scope-{index}")), cx)
                            .when(!addable, |d| d.opacity(0.64))
                            .child(checkbox_mark(checked, cx))
                            .child(
                                div()
                                    .text_color(theme.foreground)
                                    .child(format!("{name} ({key})")),
                            )
                            .when(*addable, |d| {
                                d.on_click(move |_, _, cx| {
                                    let mut next = current.clone();
                                    if let Some(at) = next.iter().position(|k| *k == key) {
                                        next.remove(at);
                                    } else {
                                        next.push(key.clone());
                                    }
                                    let _ = view.update(cx, |this, cx| {
                                        this.bind_tracker_project(
                                            &tracker,
                                            project_id.clone(),
                                            current.clone(),
                                            next,
                                            cx,
                                        )
                                    });
                                })
                            })
                    }))
            })
            .into_any_element()
    }

    /// `AddAccountRow`: a credential for another account of the tracker.
    fn render_add_account(
        &mut self,
        tracker: &Value,
        key: &str,
        failure: Option<(bool, String)>,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let name = text(tracker, "displayName").to_owned();
        if !self.trackers.adding.contains(key) {
            let add_key = key.to_owned();
            return vec![
                kit::row(format!("tracker-add-{key}"), t("Another account"))
                    .desc(t_with("Connect a second {tracker} workspace or user.", &[("tracker", &name)]))
                    .control(
                        super::panes::xs_button(
                            SharedString::from(format!("tracker-add-{key}")),
                            Some(Lucide::Plus),
                            jsx("Add account"),
                            Variant::Outline,
                            enabled,
                            cx,
                        )
                        .when(enabled, |b| {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.trackers.adding.insert(add_key.clone());
                                cx.notify();
                            }))
                        }),
                    )
                    .into_any_element(),
            ];
        }
        let add_key = format!("{key}:add");
        let mut rows = self.render_credential_fields(tracker, &add_key, enabled, window, cx);
        let label = tracker
            .pointer("/credential/label")
            .and_then(Value::as_str)
            .unwrap_or("Credential")
            .to_owned();
        let view = cx.entity().downgrade();
        let submit_tracker = tracker.clone();
        let values_key = add_key.clone();
        let token = self.integrations.drafts.input(
            format!("tracker-token-{add_key}"),
            "",
            &t("Not set"),
            DraftOptions {
                masked: true,
                ..Default::default()
            },
            window,
            cx,
            move |next, _, cx| {
                let next = next.trim().to_owned();
                if !next.is_empty() {
                    let tracker = submit_tracker.clone();
                    let key = values_key.clone();
                    let _ = view.update(cx, |this, cx| {
                        let values = this.trackers.fields.get(&key).cloned().unwrap_or_default();
                        this.connect_tracker(&tracker, Some(next), values, true, cx)
                    });
                }
                true
            },
        );
        rows.push(
            kit::row(format!("tracker-add-credential-{key}"), label)
                .desc(
                    v_flex()
                        .child(t_with("For the new {tracker} account.", &[("tracker", &name)]))
                        .when_some(failure.filter(|(adding, _)| *adding), |d, (_, text)| {
                            d.child(div().text_color(theme.danger).child(text))
                        }),
                )
                .control(
                    div()
                        .w(px(224.))
                        .when(!enabled, |d| d.opacity(0.64))
                        .child(super::providers::form::sm_input(&token, false, false, cx).w_full()),
                )
                .into_any_element(),
        );
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::{binding_for, bound_scopes, scope_options, summary};
    use serde_json::json;

    #[test]
    fn bindings_and_summaries_match_the_web() {
        let tracker = json!({"tracker": "linear", "displayName": "Linear", "scopeNoun": "team",
            "connected": true, "account": "me@x.dev", "credential": {"label": "Personal API key"},
            "scopes": [{"key": "ENG", "name": "Engineering"}]});
        let all = serde_json::Map::new();
        assert_eq!(
            summary(&tracker, &all),
            "Connected as me@x.dev · no projects linked yet. Link one to a Linear team to list its issues."
        );
        let off = json!({"connected": false, "credential": {"label": "Personal API key"}});
        assert_eq!(
            summary(&off, &all),
            "Not connected. Add your personal API key to list its issues."
        );
        let binding = binding_for(&tracker, &["ENG".into()], &["OPS".into(), "ENG".into()]).unwrap();
        assert_eq!(binding["scope"], "ENG");
        assert_eq!(binding["additionalScopes"], json!(["OPS"]));
        assert_eq!(bound_scopes(&tracker, Some(&binding)), vec!["ENG", "OPS"]);
        assert!(binding_for(&tracker, &[], &[]).is_none());
        let options = scope_options(&tracker, &["OLD".into()]);
        assert_eq!(options.len(), 2);
        assert_eq!(options[1].0, "OLD");
    }
}
