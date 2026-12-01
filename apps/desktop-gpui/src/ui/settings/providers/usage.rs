//! `UsageProviderSettings.tsx` and `AddUsageLimitSourceDialog.tsx`: usage limit sources, the
//! CLIProxyAPI hubs and HTTP quota endpoints whose quotas Usage shows beside the providers.

use super::form;
use crate::i18n::t_jsx;
use crate::i18n::{t, t_text, t_with};
use super::secret_fields::{self, Key};
use crate::model::str_field;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::panes::xs_button;
use crate::ui::settings::{SettingsView, kit, patch};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::rc::Rc;

const CLI_PROXY_NAME: &str = "CLI Proxy";

#[derive(Default)]
pub struct UsageState {
    adding: Option<Adding>,
    /// The source a Remove is asking about: its id and label.
    removing: Option<(String, String)>,
    focus: Option<FocusHandle>,
    serial: u64,
    watched: HashMap<EntityId, Subscription>,
}

struct Adding {
    http: bool,
    serial: u64,
    provider: Option<String>,
    autofocus: bool,
}

/// `sourceIdFromUrl`: a saved source's id for the same URL, else a new `{kind}-{host}` id that
/// no other source holds, as settings merge by id.
pub fn source_id(url: &str, sources: &Map<String, Value>, kind: &str) -> String {
    if let Some((id, _)) = sources
        .iter()
        .find(|(_, s)| str_field(s, "kind") == Some(kind) && str_field(s, "url") == Some(url))
    {
        return id.clone();
    }
    let host = url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str().map(|host| match u.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            })
        })
        .unwrap_or_else(|| url.to_owned());
    let mut slug = String::new();
    let mut in_run = false;
    for c in host.to_lowercase().chars() {
        let keep = c.is_ascii_alphanumeric() || c == '.' || c == '-';
        if keep {
            slug.push(c);
        } else if !in_run {
            slug.push('-');
        }
        in_run = !keep;
    }
    let slug = slug.trim_matches('-');
    let base = format!("{kind}-{}", if slug.is_empty() { "source" } else { slug });
    let mut id = base.clone();
    let mut suffix = 2;
    while sources.contains_key(&id) {
        id = format!("{base}-{suffix}");
        suffix += 1;
    }
    id
}

/// An HTTP quota endpoint: an `http:` or `https:` URL without credentials.
fn valid_endpoint(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https") && u.username().is_empty() && u.password().is_none()
    })
}

fn close_adding(this: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>) {
    this.providers.usage.adding = None;
    this.providers.usage.watched.clear();
    this.focus.focus(window, cx);
    cx.notify();
}

fn close_removing(this: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>) {
    this.providers.usage.removing = None;
    this.focus.focus(window, cx);
    cx.notify();
}

fn confirm_removing(this: &mut SettingsView, window: &mut Window, cx: &mut Context<SettingsView>) {
    if let Some((id, _)) = this.providers.usage.removing.take() {
        patch(&this.stores, json!({"usageLimitSources": { id: null }}));
    }
    close_removing(this, window, cx);
}

/// The dialog's fields as they stand.
struct Fields {
    url: Entity<gpui_kit::component::input::InputState>,
    label: Entity<gpui_kit::component::input::InputState>,
    key: secret_fields::KeyField,
}

impl SettingsView {
    fn usage_sources(&self, cx: &App) -> Map<String, Value> {
        self.settings(cx)
            .get("usageLimitSources")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    fn open_usage_dialog(&mut self, http: bool, window: &mut Window, cx: &mut Context<Self>) {
        let usage = &mut self.providers.usage;
        usage.serial += 1;
        usage.adding = Some(Adding {
            http,
            serial: usage.serial,
            provider: None,
            autofocus: true,
        });
        let focus = usage.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        focus.focus(window, cx);
        cx.notify();
    }

    /// The Add dialog's fields, kept in the draft pool while it is open.
    fn usage_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Fields> {
        let adding = self.providers.usage.adding.as_ref()?;
        let (http, serial, provider) = (adding.http, adding.serial, adding.provider.clone());
        let prefix = format!("usage-source-{serial}");
        let sources = form::secret_sources(&self.stores, cx);
        let drafts = &mut self.providers.drafts;
        let url = secret_fields::live(
            drafts,
            format!("{prefix}-url"),
            "",
            "https://hub.example.ts.net:8318",
            false,
            window,
            cx,
        );
        let view = cx.entity().downgrade();
        let key = secret_fields::key_field(
            drafts,
            &format!("{prefix}-key"),
            provider.as_deref(),
            "",
            &sources,
            false,
            Rc::new(move |next, cx| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(adding) = &mut this.providers.usage.adding {
                        adding.provider = next;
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
            "",
            &t("Defaults to the hub's host name"),
            false,
            window,
            cx,
        );
        let _ = http;
        Some(Fields { url, label, key })
    }

    /// Whether the dialog can save, and what it would save.
    fn usage_draft(&self, fields: &Fields, cx: &App) -> Option<(String, Value)> {
        let adding = self.providers.usage.adding.as_ref()?;
        let url = fields.url.read(cx).value().trim().to_owned();
        let label = fields.label.read(cx).value().trim().to_owned();
        let key_valid = fields.key.key != Key::Invalid;
        let management_key = fields.key.key.value();
        let can_save = key_valid
            && if adding.http {
                valid_endpoint(&url)
            } else {
                !url.is_empty() && management_key != json!("")
            };
        if !can_save {
            return None;
        }
        let kind = if adding.http { "http" } else { "cliproxy" };
        let id = source_id(&url, &self.usage_sources(cx), kind);
        let mut source = json!({"kind": kind, "url": url, "managementKey": management_key, "enabled": true});
        if !label.is_empty() {
            source["label"] = json!(label);
        }
        Some((id, source))
    }

    fn save_usage_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = self.usage_fields(window, cx) else {
            return;
        };
        let Some((id, source)) = self.usage_draft(&fields, cx) else {
            return;
        };
        patch(&self.stores, json!({"usageLimitSources": { id: source }}));
        close_adding(self, window, cx);
    }

    /// `UsageProviderSettings`: the Usage providers section after the Providers card.
    pub(crate) fn render_usage_sources(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        // The open dialog's fields join the draft pool during this render, so they outlive it.
        let _ = self.usage_fields(window, cx);
        let sources = self.usage_sources(cx);
        let rows: Vec<AnyElement> = if sources.is_empty() {
            vec![kit::row("usage-sources-empty", t("No usage sources configured.")).into_any_element()]
        } else {
            sources
                .iter()
                .map(|(id, source)| {
                    let url = str_field(source, "url").unwrap_or_default().to_owned();
                    let label = str_field(source, "label")
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .unwrap_or(&url)
                        .to_owned();
                    let kind = if str_field(source, "kind") == Some("http") {
                        t("HTTP quota source")
                    } else {
                        CLI_PROXY_NAME.to_owned()
                    };
                    let enabled = source.get("enabled").and_then(Value::as_bool) != Some(false);
                    let mut description = if enabled {
                        kind
                    } else {
                        t_with("{name} · Disabled", &[("name", &kind)])
                    };
                    if label != url {
                        description.push_str(&format!(" · {url}"));
                    }
                    let (remove_id, remove_label) = (id.clone(), label.clone());
                    kit::row(format!("usage-source-{id}"), label.clone())
                        .desc(div().child(description))
                        .control(
                            xs_button(
                                SharedString::from(format!("remove-usage-source-{id}")),
                                None,
                                t_jsx("Remove"),
                                Variant::Ghost,
                                true,
                                cx,
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.providers.usage.removing =
                                    Some((remove_id.clone(), remove_label.clone()));
                                let focus = this
                                    .providers
                                    .usage
                                    .focus
                                    .get_or_insert_with(|| cx.focus_handle())
                                    .clone();
                                focus.focus(window, cx);
                                cx.notify();
                            })),
                        )
                        .into_any_element()
                })
                .collect()
        };
        let add = |id: &'static str, label: String, http: bool, cx: &mut Context<Self>| {
            xs_button(id, Some(Lucide::Plus), label, Variant::Outline, true, cx)
                .on_click(cx.listener(move |this, _, window, cx| this.open_usage_dialog(http, window, cx)))
        };
        let header = gpui_kit::component::h_flex()
            .gap_2()
            .child(add("add-usage-hub", t_jsx("Add hub"), false, cx))
            .child(add("add-usage-http", t_jsx("Add HTTP source"), true, cx));
        let _ = theme;
        Some(
            kit::section(t("Usage providers"))
                .header_action(header)
                .children(rows)
                .into_any_element(),
        )
    }

    pub(super) fn render_usage_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let focus = self.providers.usage.focus.clone()?;
        if let Some((_, label)) = self.providers.usage.removing.clone() {
            let popup = secret_fields::alert(
                "remove-usage-source",
                t_text("Remove {1}?", &[&label], None),
                vec![secret_fields::alert_description(
                    t_jsx("The saved connection and its credentials are removed from this environment."),
                    cx,
                )],
                t_jsx("Remove"),
                close_removing,
                confirm_removing,
                cx,
            );
            return Some(secret_fields::overlay(
                "usage-remove-dialog",
                &focus,
                close_removing,
                popup,
                cx,
            ));
        }
        let fields = self.usage_fields(window, cx)?;
        let adding = self.providers.usage.adding.as_mut()?;
        let http = adding.http;
        if std::mem::take(&mut adding.autofocus) {
            fields.url.update(cx, |s, cx| s.focus(window, cx));
        }
        let submit: secret_fields::Action =
            Rc::new(|this, window, cx| this.save_usage_source(window, cx));
        let mut watched = std::mem::take(&mut self.providers.usage.watched);
        for state in [&fields.url, &fields.label]
            .into_iter()
            .chain(fields.key.inputs.iter())
        {
            secret_fields::watch(
                &mut watched,
                state,
                &focus,
                |this| this.providers.usage.adding.is_some(),
                submit.clone(),
                window,
                cx,
            );
        }
        self.providers.usage.watched = watched;
        let can_save = self.usage_draft(&fields, cx).is_some();
        let environment = self.environment_label(cx);
        let description = if http {
            t_text("Read quotas from an endpoint on {1}.", &[&environment], None)
        } else {
            t_text(
                "Show the quota of every Codex, Claude, and Grok account the hub pools, next to the providers on {1}. The key stays on that server.",
                &[&environment],
                None,
            )
        };
        let popup = dialog::popup("usage-source-popup", 448., cx)
            .child(secret_fields::header(
                if http {
                    t_jsx("Add an HTTP quota source")
                } else {
                    t_jsx("Add a CLIProxyAPI hub")
                },
                Some(div().child(description).into_any_element()),
                None,
                cx,
            ))
            .child(
                secret_fields::panel()
                    .child(secret_fields::field(
                        if http { t_jsx("Endpoint URL") } else { t_jsx("Hub URL") },
                        secret_fields::input(&fields.url, false, false, cx),
                        cx,
                    ))
                    .child(secret_fields::field(
                        if http {
                            t_jsx("Bearer token (optional)")
                        } else {
                            t_jsx("Management key")
                        },
                        fields.key.element,
                        cx,
                    ))
                    .child(secret_fields::field(
                        t_jsx("Label (optional)"),
                        secret_fields::input(&fields.label, false, false, cx),
                        cx,
                    )),
            )
            .child(
                secret_fields::bare_footer()
                    .child(
                        dialog::button("usage-source-cancel", None, t_jsx("Cancel"), Variant::Outline, cx)
                            .on_click(cx.listener(|this, _, window, cx| close_adding(this, window, cx))),
                    )
                    .child(
                        dialog::button_with(
                            "usage-source-save",
                            None,
                            if http { t_jsx("Add source") } else { t_jsx("Add hub") },
                            Variant::Primary,
                            can_save,
                            cx,
                        )
                        .when(can_save, |b| {
                            b.on_click(cx.listener(|this, _, window, cx| this.save_usage_source(window, cx)))
                        }),
                    ),
            )
            .child(
                dialog::close_button("usage-source-close", cx)
                    .on_click(cx.listener(|this, _, window, cx| close_adding(this, window, cx))),
            );
        Some(secret_fields::overlay(
            "usage-source-dialog",
            &focus,
            close_adding,
            popup,
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{source_id, valid_endpoint};
    use serde_json::{Map, Value, json};

    #[test]
    fn source_ids_follow_the_host_and_never_replace_another_source() {
        let mut sources: Map<String, Value> = Map::new();
        assert_eq!(
            source_id("https://hub.example.ts.net:8318", &sources, "cliproxy"),
            "cliproxy-hub.example.ts.net-8318"
        );
        sources.insert(
            "cliproxy-hub.example.ts.net-8318".into(),
            json!({"kind": "cliproxy", "url": "https://other:1"}),
        );
        assert_eq!(
            source_id("https://hub.example.ts.net:8318", &sources, "cliproxy"),
            "cliproxy-hub.example.ts.net-8318-2"
        );
        sources.insert(
            "mine".into(),
            json!({"kind": "http", "url": "https://quota.example.com"}),
        );
        assert_eq!(
            source_id("https://quota.example.com", &sources, "http"),
            "mine"
        );
        assert_eq!(source_id("not a url", &Map::new(), "http"), "http-not-a-url");
    }

    #[test]
    fn endpoints_need_http_without_credentials() {
        assert!(valid_endpoint("https://quota.example.com/v1"));
        assert!(!valid_endpoint("ftp://quota.example.com"));
        assert!(!valid_endpoint("https://user:pass@quota.example.com"));
        assert!(!valid_endpoint("quota.example.com"));
    }
}
