//! Environments (`ConnectionsSettings.tsx`'s environments view, in `more/`) and Archive
//! (`ArchivedThreadsPanel.tsx`).

use crate::i18n::{t, t_ctx, t_with};
use super::SettingsView;
use super::kit;
use crate::model::str_field;
use crate::ui::widgets::{lucide, project_badge, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::*;
use serde_json::{Value, json};

mod account;
mod add;
mod connect;
mod environments;
mod link_several;
mod linked;
mod map;
mod map_details;
mod pull_requests;

pub(crate) use environments::EnvironmentsPane;
pub(super) use account::{Page as AccountPage, T3CHAT_SUBSCRIPTION_URL, tunnel_meter};

/// The T3 Connect account pages, from outside this pane.
pub(super) fn open_account_page(stores: &crate::state::Stores, page: AccountPage, window: &mut Window, cx: &mut App) {
    account::AccountDialog::open(stores, page, window, cx);
}

/// The T3 Connect sign-in, from outside this pane.
pub(super) fn connect_sign_in(stores: &crate::state::Stores, window: &mut Window, cx: &mut App) {
    connect::SignInDialog::open(stores, window, cx);
}

/// One Environments page per window: it keeps its view, map and folds while Settings is open.
struct Panes(std::collections::HashMap<WindowId, Entity<EnvironmentsPane>>);

impl Global for Panes {}

/// `T3ConnectSidebarSignIn` at the foot of the settings navigation.
pub(super) fn render_connect_sign_in(cx: &App) -> Option<AnyElement> {
    connect::render_sidebar(cx)
}

impl SettingsView {
    pub(super) fn render_environments(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = window.window_handle().window_id();
        let existing = cx
            .try_global::<Panes>()
            .and_then(|panes| panes.0.get(&id).cloned());
        let pane = match existing {
            Some(pane) => pane,
            None => {
                let pane = cx.new(|cx| EnvironmentsPane::new(window, cx));
                if !cx.has_global::<Panes>() {
                    cx.set_global(Panes(Default::default()));
                }
                cx.global_mut::<Panes>().0.insert(id, pane.clone());
                pane
            }
        };
        vec![pane.into_any_element()]
    }

    pub(super) fn render_archive(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let empty = |icon: Lucide, title: String, description: String| {
            vec![
                kit::section(t("Archived threads"))
                    .child(
                        kit::row(
                            "archive-empty",
                            h_flex()
                                .gap_2()
                                .child(
                                    lucide(icon)
                                        .size(px(14.))
                                        .text_color(theme.muted_foreground),
                                )
                                .child(title),
                        )
                        .desc(description),
                    )
                    .into_any_element(),
            ]
        };
        let snapshot = match &self.archived {
            None => {
                return empty(
                    Lucide::LoaderCircle,
                    t("Loading archived threads"),
                    t("Checking connected environments."),
                );
            }
            Some(Err(error)) => {
                return empty(
                    Lucide::Archive,
                    t("Could not load archived threads"),
                    error.clone(),
                );
            }
            Some(Ok(snapshot)) => snapshot.clone(),
        };
        let list = |key: &str| {
            snapshot
                .get(key)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        let threads = list("threads");
        if threads.is_empty() {
            return empty(
                Lucide::Archive,
                t("No archived threads"),
                t("Archived threads will appear here."),
            );
        }
        let mut projects = list("projects");
        for project in self.stores.shell.read(cx).shell.projects.iter() {
            if !projects
                .iter()
                .any(|p| str_field(p, "id") == Some(project.id.as_str()))
            {
                projects.push(json!({"id": project.id, "title": project.title}));
            }
        }
        let confirm_delete = self.stores.prefs.read(cx).prefs.confirm_thread_delete;
        let mut sections = Vec::new();
        for project in &projects {
            let project_id = str_field(project, "id").unwrap_or_default();
            let mut group: Vec<&Value> = threads
                .iter()
                .filter(|t| str_field(t, "projectId") == Some(project_id))
                .collect();
            if group.is_empty() {
                continue;
            }
            let at = |t: &Value| {
                str_field(t, "archivedAt")
                    .or(str_field(t, "createdAt"))
                    .unwrap_or_default()
                    .to_owned()
            };
            group.sort_by(|a, b| {
                at(b)
                    .cmp(&at(a))
                    .then_with(|| str_field(b, "id").cmp(&str_field(a, "id")))
            });
            let title = str_field(project, "title").map_or_else(|| t("Project"), str::to_owned);
            let rows: Vec<AnyElement> = group
                .into_iter()
                .map(|thread| {
                    let id = str_field(thread, "id").unwrap_or_default().to_owned();
                    let name = str_field(thread, "title").map_or_else(|| t("New thread"), str::to_owned);
                    let created = str_field(thread, "createdAt").unwrap_or_default();
                    let view = cx.entity().downgrade();
                    let unarchive_id = id.clone();
                    let unarchive = kit::outline_icon_button(
                        SharedString::from(format!("unarchive-{id}")),
                        Lucide::ArchiveX,
                        14.,
                        None,
                        cx,
                    )
                    .tooltip(tip(t("Unarchive")))
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.stores.dispatch(json!({
                                "type": "thread.unarchive",
                                "commandId": crate::client::new_id(),
                                "threadId": unarchive_id,
                            }));
                            this.forget_archived(&unarchive_id, cx);
                        });
                    });
                    let view = cx.entity().downgrade();
                    let delete_id = id.clone();
                    let delete_name = name.clone();
                    let delete = kit::outline_icon_button(
                        SharedString::from(format!("delete-{id}")),
                        Lucide::Trash,
                        14.,
                        Some(theme.danger),
                        cx,
                    )
                    .tooltip(tip(t_ctx("Delete", "verb, deletes a thread")))
                    .on_click(move |_, window, cx| {
                        let (view, id) = (view.clone(), delete_id.clone());
                        let delete = move |cx: &mut App| {
                            let _ = view.update(cx, |this, cx| {
                                this.stores.dispatch(json!({
                                    "type": "thread.delete",
                                    "commandId": crate::client::new_id(),
                                    "threadId": id,
                                }));
                                this.forget_archived(&id, cx);
                            });
                        };
                        if !confirm_delete {
                            delete(cx);
                            return;
                        }
                        let (title, detail) = (
                            t_with("Delete thread \"{title}\"?", &[("title", &delete_name)]),
                            t("This permanently clears conversation history for this thread."),
                        );
                        let (confirm, cancel) = (t_ctx("Delete", "verb, deletes a thread"), t("Cancel"));
                        let answer = window.prompt(
                            PromptLevel::Warning,
                            &title,
                            Some(&detail),
                            &[confirm.as_str(), cancel.as_str()],
                            cx,
                        );
                        cx.spawn(async move |cx| {
                            if answer.await == Ok(0) {
                                cx.update(delete);
                            }
                        })
                        .detach();
                    });
                    kit::row(format!("archived-{id}"), name)
                        .desc(crate::i18n::t_text(
                            "Archived {1} · Created {2}",
                            &[&kit::ago(&at(thread)), &kit::ago(created)],
                            None,
                        ))
                        .control(h_flex().gap_2().child(unarchive).child(delete))
                        .into_any_element()
                })
                .collect();
            sections.push(
                kit::section(title.clone())
                    .icon(project_badge(&title, 16., cx))
                    .children(rows)
                    .into_any_element(),
            );
        }
        sections
    }

    fn forget_archived(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        if let Some(Ok(snapshot)) = &mut self.archived
            && let Some(threads) = snapshot.get_mut("threads").and_then(Value::as_array_mut)
        {
            threads.retain(|t| str_field(t, "id") != Some(thread_id));
        }
        cx.notify();
    }
}
