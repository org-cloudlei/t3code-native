//! `AcpSessionManagementSection.tsx`: a registry agent's native sessions (list, import and
//! delete them per project), logging out, and its configurable model providers.

use super::InstanceRow;
use super::form::sm_input;
use crate::i18n::t_jsx;
use super::jsx::confirm_answers;
use crate::i18n::{t, t_ctx, t_with};
use super::models::{Item, LiveInputs, small_select};
use crate::model::str_field;
use crate::model::toast::Toast;
use crate::ui::dialog::Variant;
use crate::ui::settings::panes::{sm_button, xs_button};
use crate::ui::settings::{SettingsView, kit};
use crate::ui::widgets::Typography;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// A provider's unsaved routing (`providerDrafts`).
#[derive(Clone, Debug, Default, PartialEq)]
struct ProviderDraft {
    api_type: String,
    base_url: String,
    headers: String,
}

/// One instance's section; a new instance, or a new project, starts it over.
#[derive(Default)]
struct Scope {
    instance: String,
    selected_project: Option<String>,
    /// The project the lists below belong to.
    project: Option<String>,
    /// Bumped when the project changes, so late replies for the old one are dropped.
    generation: u64,
    sessions: Vec<Value>,
    next_cursor: Option<String>,
    loading: bool,
    importing: Option<String>,
    deleting: Option<String>,
    logging_out: bool,
    providers: Vec<Value>,
    loading_providers: bool,
    saving_provider: Option<String>,
    drafts: HashMap<String, ProviderDraft>,
    /// Sessions deleted while a list was pending, which its snapshot may still hold.
    deleted_during_list: Option<HashSet<String>>,
}

impl Scope {
    fn reset_lists(&mut self) {
        self.generation += 1;
        self.sessions.clear();
        self.next_cursor = None;
        self.loading = false;
        self.importing = None;
        self.deleting = None;
        self.providers.clear();
        self.loading_providers = false;
        self.saving_provider = None;
        self.drafts.clear();
        self.deleted_during_list = None;
    }

    fn pending(&self) -> bool {
        self.loading
            || self.importing.is_some()
            || self.deleting.is_some()
            || self.loading_providers
            || self.saving_provider.is_some()
    }
}

#[derive(Default)]
pub struct AcpSessionsState {
    scope: Scope,
    inputs: LiveInputs,
}

impl AcpSessionsState {
    /// The fields the section owns, so "/" types into them.
    pub fn inputs(&self) -> Vec<Entity<InputState>> {
        self.inputs.inputs()
    }
}

/// `needsImport`: never imported, or imported before its history arrived.
fn needs_import(session: &Value) -> bool {
    session.get("importedThreadId").is_none_or(Value::is_null)
        || session.get("nativeHistoryPending").and_then(Value::as_bool) == Some(true)
}

/// `parseProviderHeaders`: empty, or a JSON object of strings.
fn parse_headers(text: &str) -> Result<Option<Value>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let parsed: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    match parsed.as_object() {
        Some(map) if map.values().all(Value::is_string) => Ok(Some(parsed)),
        _ => Err(t("Headers must be a JSON object with string values.")),
    }
}

/// A provider's draft as `loadProviders` seeds it from the listed routing.
fn seeded_draft(provider: &Value) -> ProviderDraft {
    let current = provider.get("current").filter(|c| !c.is_null());
    ProviderDraft {
        api_type: current
            .and_then(|c| str_field(c, "apiType"))
            .or_else(|| {
                provider
                    .get("supported")
                    .and_then(Value::as_array)
                    .and_then(|s| s.first())
                    .and_then(Value::as_str)
            })
            .unwrap_or_default()
            .to_owned(),
        base_url: current
            .and_then(|c| str_field(c, "baseUrl"))
            .unwrap_or_default()
            .to_owned(),
        headers: String::new(),
    }
}

impl SettingsView {
    fn acp_toast_failure(&self, title: &str, error: String, cx: &mut App) {
        self.stores
            .show_toast(Toast::error(title.to_owned()).error_description(error), cx);
    }

    /// The section for a registry agent's instance, or `None` while it has nothing to show.
    pub(crate) fn render_acp_sessions(
        &mut self,
        row: &InstanceRow,
        live: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let instance_id = row.instance_id.clone();
        let can_list = live.pointer("/nativeSessions/canList").and_then(Value::as_bool) == Some(true);
        let can_import = live.pointer("/nativeSessions/canLoad").and_then(Value::as_bool) == Some(true)
            || live.pointer("/nativeSessions/canResume").and_then(Value::as_bool) == Some(true);
        let can_logout = live.pointer("/auth/canLogout").and_then(Value::as_bool) == Some(true)
            && live.pointer("/setup/canAuthenticate").and_then(Value::as_bool) != Some(true);
        let can_delete = live.pointer("/nativeSessions/canDelete").and_then(Value::as_bool) == Some(true);
        let can_configure = live.get("configurableProviders").and_then(Value::as_bool) == Some(true);
        if !can_list && !can_logout && !can_configure {
            return None;
        }
        let projects: Vec<(String, String)> = self
            .stores
            .shell
            .read(cx)
            .shell
            .projects
            .iter()
            .map(|p| (p.id.clone(), p.title.clone()))
            .collect();
        {
            let scope = &mut self.providers.acp.scope;
            if scope.instance != instance_id {
                *scope = Scope {
                    instance: instance_id.clone(),
                    ..Default::default()
                };
            }
            let project = projects
                .iter()
                .find(|(id, _)| Some(id) == scope.selected_project.as_ref())
                .or(projects.first())
                .map(|(id, _)| id.clone());
            scope.selected_project = project.clone();
            if scope.project != project {
                scope.project = project;
                scope.reset_lists();
            }
        }
        self.providers.acp.inputs.mark();
        let view = cx.entity().downgrade();
        let scope = &self.providers.acp.scope;
        let project_id = scope.project.clone();
        let pending = scope.pending();
        let project_title = projects
            .iter()
            .find(|(id, _)| Some(id) == project_id.as_ref())
            .map(|(_, t)| t.clone())
            .unwrap_or_default();
        let project_items: Vec<Item> = projects
            .iter()
            .map(|(id, title)| super::models::item(id.clone(), title.clone()))
            .collect();
        let pick_project = {
            let view = view.clone();
            move |id: String, _: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    this.providers.acp.scope.selected_project = Some(id);
                    cx.notify();
                });
            }
        };

        // Native sessions.
        let mut controls = h_flex().flex_wrap().gap_2();
        if can_logout {
            let view = view.clone();
            let logging_out = scope.logging_out;
            controls = controls.child(
                sm_button(
                    SharedString::from(format!("{instance_id}-acp-logout")),
                    if logging_out { t("Logging out") } else { t("Log out") },
                    Variant::Outline,
                    !logging_out,
                    cx,
                )
                .when(!logging_out, |b| {
                    b.on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.acp_logout(cx));
                    })
                }),
            );
        }
        if can_list && !projects.is_empty() {
            let pick = pick_project.clone();
            let select = kit::select(
                SharedString::from(format!("{instance_id}-acp-sessions-project")),
                projects
                    .iter()
                    .map(|(id, title)| kit::choice(id.clone(), title.clone()))
                    .collect(),
                project_id.clone().unwrap_or_default(),
                move |value, window, cx| pick(value.to_string(), window, cx),
            )
            .width(160.)
            .enabled(!pending);
            let list_label = if scope.loading {
                t("Loading")
            } else if scope.sessions.is_empty() {
                t("List sessions")
            } else {
                t("Refresh")
            };
            let (view, loading) = (view.clone(), scope.loading);
            controls = controls.child(select).child(
                sm_button(
                    SharedString::from(format!("{instance_id}-acp-list-sessions")),
                    list_label,
                    Variant::Outline,
                    !loading && project_id.is_some(),
                    cx,
                )
                .when(!loading && project_id.is_some(), |b| {
                    b.on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.acp_load_sessions(None, cx));
                    })
                }),
            );
        }
        let mut sessions_row = kit::row(format!("{instance_id}-acp-sessions"), t("Native sessions"))
            .desc(t("Resume agent-owned conversations as T3 threads."))
            .control(controls);
        if can_list && projects.is_empty() {
            sessions_row = sessions_row.status(t("Add a project before importing sessions."));
        }
        if can_list && (!scope.sessions.is_empty() || scope.next_cursor.is_some()) {
            let divider = theme.border.opacity(0.6);
            let rows: Vec<AnyElement> = scope
                .sessions
                .iter()
                .enumerate()
                .map(|(index, session)| {
                    let session_id = str_field(session, "sessionId").unwrap_or_default().to_owned();
                    let title = str_field(session, "title").unwrap_or(&session_id).to_owned();
                    let import_enabled = can_import && needs_import(session) && scope.importing.is_none();
                    let import_label = if !needs_import(session) {
                        t("Imported")
                    } else if scope.importing.as_deref() == Some(session_id.as_str()) {
                        t("Importing")
                    } else {
                        t_ctx("Import", "verb")
                    };
                    let imported = !session.get("importedThreadId").is_none_or(Value::is_null);
                    let delete_enabled = !imported && scope.deleting.is_none();
                    let delete_label = if scope.deleting.as_deref() == Some(session_id.as_str()) {
                        t("Deleting")
                    } else {
                        t_ctx("Delete", "verb, deletes a session")
                    };
                    let (import_view, import_session) = (view.clone(), session.clone());
                    let (delete_view, delete_session) = (view.clone(), session.clone());
                    h_flex()
                        .min_w_0()
                        .justify_between()
                        .gap_3()
                        .py_2()
                        .when(index > 0, |d| d.border_t_1().border_color(divider))
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(div().truncate().tw_xs().text_color(theme.foreground).child(title))
                                .child(
                                    div()
                                        .truncate()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_size(px(10.))
                                        .line_height(px(14.))
                                        .text_color(theme.muted_foreground)
                                        .child(session_id.clone()),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .gap_1()
                                .child(
                                    xs_button(
                                        SharedString::from(format!("acp-import-{session_id}")),
                                        None,
                                        import_label,
                                        Variant::GhostMuted,
                                        import_enabled,
                                        cx,
                                    )
                                    .when(import_enabled, |b| {
                                        b.on_click(move |_, _, cx| {
                                            let session = import_session.clone();
                                            let _ = import_view.update(cx, |this, cx| this.acp_import(&session, cx));
                                        })
                                    }),
                                )
                                .when(can_delete, |d| {
                                    d.child(
                                        xs_button(
                                            SharedString::from(format!("acp-delete-{session_id}")),
                                            None,
                                            delete_label,
                                            Variant::GhostMuted,
                                            delete_enabled,
                                            cx,
                                        )
                                        .when(delete_enabled, |b| {
                                            b.on_click(move |_, window, cx| {
                                                let session = delete_session.clone();
                                                let _ = delete_view
                                                    .update(cx, |this, cx| this.acp_delete(&session, window, cx));
                                            })
                                        }),
                                    )
                                }),
                        )
                        .into_any_element()
                })
                .collect();
            if !rows.is_empty() {
                sessions_row = sessions_row.child(
                    v_flex()
                        .border_t_1()
                        .border_b_1()
                        .border_color(divider)
                        .children(rows),
                );
            }
            if let Some(cursor) = scope.next_cursor.clone() {
                let (view, loading) = (view.clone(), scope.loading);
                sessions_row = sessions_row.child(
                    div().flex().child(
                        xs_button(
                            SharedString::from(format!("{instance_id}-acp-load-more")),
                            None,
                            if loading { t("Loading") } else { t("Load more") },
                            Variant::GhostMuted,
                            !loading,
                            cx,
                        )
                        .when(!loading, |b| {
                            b.on_click(move |_, _, cx| {
                                let cursor = cursor.clone();
                                let _ = view.update(cx, |this, cx| this.acp_load_sessions(Some(cursor), cx));
                            })
                        }),
                    ),
                );
            }
        }

        // Agent providers.
        let providers_block = can_configure.then(|| {
            let scope = &self.providers.acp.scope;
            let list_label = if scope.loading_providers {
                t("Loading")
            } else if scope.providers.is_empty() {
                t("List providers")
            } else {
                t("Refresh")
            };
            let list_enabled =
                !scope.loading_providers && scope.saving_provider.is_none() && project_id.is_some();
            let list_view = view.clone();
            let header = h_flex()
                .flex_wrap()
                .justify_between()
                .gap_2()
                .child(
                    v_flex()
                        .child(
                            div()
                                .tw_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(t_jsx("Agent providers")),
                        )
                        .child(
                            div()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(t_jsx("Configure non-secret routing. Headers are write-only.")),
                        ),
                )
                .child(
                    xs_button(
                        SharedString::from(format!("{instance_id}-acp-list-providers")),
                        None,
                        list_label,
                        Variant::Outline,
                        list_enabled,
                        cx,
                    )
                    .when(list_enabled, |b| {
                        b.on_click(move |_, _, cx| {
                            let _ = list_view.update(cx, |this, cx| this.acp_load_providers(None, cx));
                        })
                    }),
                );
            let project_select = (!can_list && projects.len() > 1).then(|| {
                let pick = pick_project.clone();
                small_select(
                    format!("{instance_id}-acp-providers-project"),
                    project_items.clone(),
                    project_id.as_deref().unwrap_or_default(),
                    project_title.clone(),
                    24.,
                    None,
                    false,
                    !pending,
                    pick,
                    cx,
                )
            });
            let saving = scope.saving_provider.clone();
            let loading_providers = scope.loading_providers;
            let entries: Vec<(Value, ProviderDraft)> = scope
                .providers
                .iter()
                .map(|p| {
                    let id = str_field(p, "providerId").unwrap_or_default();
                    (p.clone(), scope.drafts.get(id).cloned().unwrap_or_else(|| seeded_draft(p)))
                })
                .collect();
            let divider = theme.border.opacity(0.6);
            let mut rows: Vec<AnyElement> = Vec::new();
            for (index, (provider, draft)) in entries.into_iter().enumerate() {
                let provider_id = str_field(&provider, "providerId").unwrap_or_default().to_owned();
                let required = provider.get("required").and_then(Value::as_bool) == Some(true);
                let configured = !provider.get("current").is_none_or(Value::is_null);
                let mut status = if configured {
                    t("Configured")
                } else {
                    t_ctx("Disabled", "ACP provider status")
                };
                if required {
                    status = format!("{status} · {}", t("Required"));
                }
                let editable = saving.is_none();
                let save_enabled = editable
                    && !loading_providers
                    && !draft.api_type.is_empty()
                    && !draft.base_url.is_empty();
                let (save_view, save_provider) = (view.clone(), provider.clone());
                let (disable_view, disable_provider) = (view.clone(), provider.clone());
                let update = |field: fn(&mut ProviderDraft, String)| {
                    let (view, provider, draft) = (view.clone(), provider.clone(), draft.clone());
                    move |value: String, _: &mut Window, cx: &mut App| {
                        let id = str_field(&provider, "providerId").unwrap_or_default().to_owned();
                        let _ = view.update(cx, |this, cx| {
                            let entry = this
                                .providers
                                .acp
                                .scope
                                .drafts
                                .entry(id)
                                .or_insert_with(|| draft.clone());
                            field(entry, value);
                            cx.notify();
                        });
                    }
                };
                let protocols: Vec<kit::Choice> = provider
                    .get("supported")
                    .and_then(Value::as_array)
                    .map(|s| {
                        s.iter()
                            .filter_map(Value::as_str)
                            .map(|p| kit::choice(p.to_owned(), p.to_owned()))
                            .collect()
                    })
                    .unwrap_or_default();
                let set_api = update(|d, v| d.api_type = v);
                let protocol = kit::select(
                    SharedString::from(format!("{instance_id}-acp-{provider_id}-protocol")),
                    protocols,
                    draft.api_type.clone(),
                    move |value, window, cx| set_api(value.to_string(), window, cx),
                )
                .width(144.)
                .menu_width(144.)
                .label(draft.api_type.clone())
                .enabled(editable);
                let base_url = self.providers.acp.inputs.input(
                    &format!("{instance_id}-acp-{provider_id}-base-url"),
                    &draft.base_url,
                    "https://api.example.com",
                    false,
                    window,
                    cx,
                    update(|d, v| d.base_url = v),
                    None,
                );
                let headers = self.providers.acp.inputs.input(
                    &format!("{instance_id}-acp-{provider_id}-headers"),
                    &draft.headers,
                    &t_with(
                        "Write-only headers JSON, e.g. {example}",
                        &[("example", "{\"Authorization\":\"Bearer …\"}")],
                    ),
                    true,
                    window,
                    cx,
                    update(|d, v| d.headers = v),
                    None,
                );
                rows.push(
                    v_flex()
                        .gap_2()
                        .py_3()
                        .when(index > 0, |d| d.border_t_1().border_color(divider))
                        .child(
                            h_flex()
                                .justify_between()
                                .gap_2()
                                .child(
                                    v_flex()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .truncate()
                                                .tw_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.foreground)
                                                .child(provider_id.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .line_height(px(14.))
                                                .text_color(theme.muted_foreground)
                                                .child(status),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .child(
                                            xs_button(
                                                SharedString::from(format!("{instance_id}-acp-{provider_id}-save")),
                                                None,
                                                if saving.as_deref() == Some(provider_id.as_str()) {
                                                    t("Saving")
                                                } else {
                                                    t_ctx("Save", "verb")
                                                },
                                                Variant::Outline,
                                                save_enabled,
                                                cx,
                                            )
                                            .when(save_enabled, |b| {
                                                b.on_click(move |_, _, cx| {
                                                    let provider = save_provider.clone();
                                                    let _ = save_view
                                                        .update(cx, |this, cx| this.acp_save_provider(&provider, cx));
                                                })
                                            }),
                                        )
                                        .when(!required && configured, |d| {
                                            let enabled = editable && !loading_providers;
                                            d.child(
                                                xs_button(
                                                    SharedString::from(format!(
                                                        "{instance_id}-acp-{provider_id}-disable"
                                                    )),
                                                    None,
                                                    t_jsx("Disable"),
                                                    Variant::GhostMuted,
                                                    enabled,
                                                    cx,
                                                )
                                                .when(enabled, |b| {
                                                    b.on_click(move |_, window, cx| {
                                                        let provider = disable_provider.clone();
                                                        let _ = disable_view.update(cx, |this, cx| {
                                                            this.acp_disable_provider(&provider, window, cx)
                                                        });
                                                    })
                                                }),
                                            )
                                        }),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(protocol)
                                .child(h_flex().flex_1().min_w_0().child(sm_input(&base_url, false, false, cx))),
                        )
                        .child(h_flex().child(sm_input(&headers, false, false, cx)))
                        .into_any_element(),
                );
            }
            v_flex()
                .gap_3()
                .border_t_1()
                .border_color(theme.border.opacity(0.6))
                .px_4()
                .py_3()
                .child(header)
                .children(project_select)
                .when(!rows.is_empty(), |d| {
                    d.child(
                        v_flex()
                            .border_t_1()
                            .border_b_1()
                            .border_color(divider)
                            .children(rows),
                    )
                })
        });
        self.providers.acp.inputs.sweep();
        Some(
            v_flex()
                .gap_3()
                .child(sessions_row)
                .children(providers_block)
                .into_any_element(),
        )
    }

    /// `loadSessions`: the first page, or the page after `cursor`.
    fn acp_load_sessions(&mut self, cursor: Option<String>, cx: &mut Context<Self>) {
        let scope = &mut self.providers.acp.scope;
        let Some(project_id) = scope.project.clone() else { return };
        if scope.loading {
            return;
        }
        scope.loading = true;
        scope.deleted_during_list = Some(HashSet::new());
        let generation = scope.generation;
        let mut input = json!({"instanceId": scope.instance, "projectId": project_id});
        if let Some(cursor) = &cursor {
            input["cursor"] = json!(cursor);
        }
        let reply = self
            .stores
            .client
            .call_with_reply("server.listAcpRegistrySessions", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let scope = &mut this.providers.acp.scope;
                if scope.generation != generation {
                    return;
                }
                let deleted = scope.deleted_during_list.take().unwrap_or_default();
                scope.loading = false;
                match result {
                    Ok(Ok(value)) => {
                        let listed: Vec<Value> = value
                            .get("sessions")
                            .and_then(Value::as_array)
                            .map(|s| {
                                s.iter()
                                    .filter(|s| !deleted.contains(str_field(s, "sessionId").unwrap_or_default()))
                                    .cloned()
                                    .collect()
                            })
                            .unwrap_or_default();
                        if cursor.is_none() {
                            scope.sessions = listed;
                        } else {
                            scope.sessions.extend(listed);
                        }
                        scope.next_cursor = str_field(&value, "nextCursor").map(str::to_owned);
                    }
                    Ok(Err(error)) => this.acp_toast_failure(&t("Could not list ACP sessions"), error, cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `importNativeSession`.
    fn acp_import(&mut self, session: &Value, cx: &mut Context<Self>) {
        let scope = &mut self.providers.acp.scope;
        let Some(project_id) = scope.project.clone() else { return };
        if scope.importing.is_some() {
            return;
        }
        let session_id = str_field(session, "sessionId").unwrap_or_default().to_owned();
        scope.importing = Some(session_id.clone());
        let generation = scope.generation;
        let reply = self.stores.client.call_with_reply(
            "server.importAcpRegistrySession",
            json!({
                "instanceId": scope.instance,
                "projectId": project_id,
                "sessionId": session_id,
                "title": session.get("title").cloned().unwrap_or(Value::Null),
                "updatedAt": session.get("updatedAt").cloned().unwrap_or(Value::Null),
            }),
        );
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let scope = &mut this.providers.acp.scope;
                if scope.generation != generation {
                    return;
                }
                scope.importing = None;
                match result {
                    Ok(Ok(value)) => {
                        for candidate in scope.sessions.iter_mut() {
                            if str_field(candidate, "sessionId") == Some(session_id.as_str()) {
                                candidate["importedThreadId"] = value.get("threadId").cloned().unwrap_or(Value::Null);
                                candidate["nativeHistoryPending"] = json!(false);
                            }
                        }
                        let imported = value.get("imported").and_then(Value::as_bool) == Some(true);
                        this.stores.show_toast(
                            Toast::success(if imported {
                                t("ACP session imported")
                            } else {
                                t("ACP session already imported")
                            }),
                            cx,
                        );
                    }
                    Ok(Err(error)) => this.acp_toast_failure(&t("Could not import ACP session"), error, cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `deleteNativeSession`: confirms, then deletes the agent's own copy.
    fn acp_delete(&mut self, session: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let scope = &self.providers.acp.scope;
        let Some(project_id) = scope.project.clone() else { return };
        if scope.deleting.is_some() || !session.get("importedThreadId").is_none_or(Value::is_null) {
            return;
        }
        let session_id = str_field(session, "sessionId").unwrap_or_default().to_owned();
        let title = str_field(session, "title").unwrap_or(&session_id).to_owned();
        let generation = scope.generation;
        let instance = scope.instance.clone();
        let answer = window.prompt(
            PromptLevel::Warning,
            &t_with("Permanently delete native ACP session \"{session}\"?", &[("session", &title)]),
            None,
            &confirm_answers(),
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let reply = this.update(cx, |this, cx| {
                let scope = &mut this.providers.acp.scope;
                if scope.generation != generation || scope.deleting.is_some() {
                    return None;
                }
                scope.deleting = Some(session_id.clone());
                cx.notify();
                Some(this.stores.client.call_with_reply(
                    "server.deleteAcpRegistrySession",
                    json!({"instanceId": instance, "projectId": project_id, "sessionId": session_id}),
                ))
            });
            let Ok(Some(reply)) = reply else { return };
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let scope = &mut this.providers.acp.scope;
                if scope.generation != generation {
                    return;
                }
                scope.deleting = None;
                match result {
                    Ok(Ok(_)) => {
                        if let Some(deleted) = scope.deleted_during_list.as_mut() {
                            deleted.insert(session_id.clone());
                        }
                        scope
                            .sessions
                            .retain(|s| str_field(s, "sessionId") != Some(session_id.as_str()));
                    }
                    Ok(Err(error)) => this.acp_toast_failure(&t("Could not delete ACP session"), error, cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `loadProviders`: keeps other providers' drafts when `reset` names the one just saved.
    fn acp_load_providers(&mut self, reset: Option<String>, cx: &mut Context<Self>) {
        let scope = &mut self.providers.acp.scope;
        let Some(project_id) = scope.project.clone() else { return };
        if scope.loading_providers {
            return;
        }
        scope.loading_providers = true;
        let generation = scope.generation;
        let reply = self.stores.client.call_with_reply(
            "server.listAcpRegistryProviders",
            json!({"instanceId": scope.instance, "projectId": project_id}),
        );
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let scope = &mut this.providers.acp.scope;
                if scope.generation != generation {
                    return;
                }
                scope.loading_providers = false;
                match result {
                    Ok(Ok(value)) => {
                        let providers: Vec<Value> = value
                            .get("providers")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();
                        let drafts = providers
                            .iter()
                            .map(|p| {
                                let id = str_field(p, "providerId").unwrap_or_default().to_owned();
                                let kept = reset
                                    .as_ref()
                                    .filter(|r| **r != id)
                                    .and_then(|_| scope.drafts.get(&id).cloned());
                                (id, kept.unwrap_or_else(|| seeded_draft(p)))
                            })
                            .collect();
                        scope.providers = providers;
                        scope.drafts = drafts;
                    }
                    Ok(Err(error)) => this.acp_toast_failure(&t("Could not list ACP providers"), error, cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `saveProvider`.
    fn acp_save_provider(&mut self, provider: &Value, cx: &mut Context<Self>) {
        let provider_id = str_field(provider, "providerId").unwrap_or_default().to_owned();
        let scope = &self.providers.acp.scope;
        let Some(project_id) = scope.project.clone() else { return };
        if scope.saving_provider.is_some() || scope.loading_providers {
            return;
        }
        let draft = scope
            .drafts
            .get(&provider_id)
            .cloned()
            .unwrap_or_else(|| seeded_draft(provider));
        if draft.api_type.is_empty() || draft.base_url.is_empty() {
            return;
        }
        let headers = match parse_headers(&draft.headers) {
            Ok(headers) => headers,
            Err(error) => {
                self.stores.show_toast(
                    Toast::error(t("Invalid provider headers")).description(error),
                    cx,
                );
                return;
            }
        };
        let mut input = json!({
            "instanceId": scope.instance,
            "projectId": project_id,
            "providerId": provider_id,
            "apiType": draft.api_type,
            "baseUrl": draft.base_url,
        });
        if let Some(headers) = headers {
            input["headers"] = headers;
        }
        let generation = scope.generation;
        self.providers.acp.scope.saving_provider = Some(provider_id.clone());
        let reply = self
            .stores
            .client
            .call_with_reply("server.setAcpRegistryProvider", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                if this.providers.acp.scope.generation != generation {
                    return;
                }
                this.providers.acp.scope.saving_provider = None;
                match result {
                    Ok(Ok(_)) => this.acp_load_providers(Some(provider_id), cx),
                    Ok(Err(error)) => this.acp_toast_failure(&t("Could not configure ACP provider"), error, cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `disableConfiguredProvider`: confirms, then turns a provider's routing off.
    fn acp_disable_provider(&mut self, provider: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let provider_id = str_field(provider, "providerId").unwrap_or_default().to_owned();
        let scope = &self.providers.acp.scope;
        let Some(project_id) = scope.project.clone() else { return };
        if scope.saving_provider.is_some()
            || scope.loading_providers
            || provider.get("required").and_then(Value::as_bool) == Some(true)
        {
            return;
        }
        let (generation, instance) = (scope.generation, scope.instance.clone());
        let answer = window.prompt(
            PromptLevel::Warning,
            &t_with("Disable ACP provider \"{provider}\"?", &[("provider", &provider_id)]),
            None,
            &confirm_answers(),
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let reply = this.update(cx, |this, cx| {
                let scope = &mut this.providers.acp.scope;
                if scope.generation != generation || scope.saving_provider.is_some() {
                    return None;
                }
                scope.saving_provider = Some(provider_id.clone());
                cx.notify();
                Some(this.stores.client.call_with_reply(
                    "server.disableAcpRegistryProvider",
                    json!({"instanceId": instance, "projectId": project_id, "providerId": provider_id}),
                ))
            });
            let Ok(Some(reply)) = reply else { return };
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                if this.providers.acp.scope.generation != generation {
                    return;
                }
                this.providers.acp.scope.saving_provider = None;
                match result {
                    Ok(Ok(_)) => this.acp_load_providers(Some(provider_id), cx),
                    Ok(Err(error)) => this.acp_toast_failure(&t("Could not disable ACP provider"), error, cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `logoutProvider`.
    fn acp_logout(&mut self, cx: &mut Context<Self>) {
        let scope = &mut self.providers.acp.scope;
        if scope.logging_out {
            return;
        }
        scope.logging_out = true;
        let instance = scope.instance.clone();
        let reply = self
            .stores
            .client
            .call_with_reply("server.logoutAcpRegistry", json!({"instanceId": instance}));
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let scope = &mut this.providers.acp.scope;
                if scope.instance != instance {
                    return;
                }
                scope.logging_out = false;
                match result {
                    Ok(Ok(_)) => {
                        scope.sessions.clear();
                        scope.next_cursor = None;
                    }
                    Ok(Err(error)) => this.acp_toast_failure(&t("Could not log out of ACP agent"), error, cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_acp_dialog(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // Every ACP confirmation is a system prompt, as `dialogs.confirm` is on desktop.
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{needs_import, parse_headers, seeded_draft};
    use serde_json::json;

    #[test]
    fn sessions_need_import_until_their_history_arrives() {
        assert!(needs_import(&json!({"importedThreadId": null})));
        assert!(needs_import(&json!({"importedThreadId": "t", "nativeHistoryPending": true})));
        assert!(!needs_import(&json!({"importedThreadId": "t"})));
    }

    #[test]
    fn headers_must_be_an_object_of_strings() {
        assert_eq!(parse_headers("  "), Ok(None));
        assert_eq!(
            parse_headers(r#"{"Authorization":"Bearer x"}"#),
            Ok(Some(json!({"Authorization": "Bearer x"})))
        );
        assert!(parse_headers(r#"{"a": 1}"#).is_err());
        assert!(parse_headers("[").is_err());
    }

    #[test]
    fn drafts_seed_from_the_current_routing() {
        let draft = seeded_draft(&json!({"providerId": "p", "supported": ["openai", "anthropic"], "current": null}));
        assert_eq!(draft.api_type, "openai");
        let draft = seeded_draft(&json!({"supported": ["openai"], "current": {"apiType": "anthropic", "baseUrl": "https://x"}}));
        assert_eq!((draft.api_type.as_str(), draft.base_url.as_str()), ("anthropic", "https://x"));
    }
}
