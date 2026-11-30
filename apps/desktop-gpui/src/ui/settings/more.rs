//! Environments (`ConnectionsSettings.tsx`'s environments view, in `more/`) and Archive
//! (`ArchivedThreadsPanel.tsx`).

use super::SettingsView;
use super::kit;
use crate::model::str_field;
use crate::ui::widgets::{Typography, lucide, project_badge, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::*;
use serde_json::{Value, json};

mod add;
mod environments;
mod map;

pub(crate) use environments::EnvironmentsPane;

/// One Environments page per window: it keeps its view, map and folds while Settings is open.
struct Panes(std::collections::HashMap<WindowId, Entity<EnvironmentsPane>>);

impl Global for Panes {}

/// The build's T3 Connect sign-in (`VITE_CLERK_PUBLISHABLE_KEY` on the web); without it the app
/// shows no T3 Connect sign-in, as `hasCloudPublicConfig()` gates it.
const CLERK_PUBLISHABLE_KEY: Option<&str> = option_env!("T3CODE_CLERK_PUBLISHABLE_KEY");

/// `T3ConnectSidebarSignIn` at the foot of the settings navigation. Clerk's sign-in runs in a
/// browser view this client does not have, so the entry says so.
pub(super) fn render_connect_sign_in(cx: &App) -> Option<AnyElement> {
    CLERK_PUBLISHABLE_KEY.filter(|key| !key.trim().is_empty())?;
    let extra = crate::theme::extra(cx);
    let hover = extra.nav_row_hover;
    Some(
        h_flex()
            .id("t3-connect-sign-in")
            .h(px(32.))
            .px_2()
            .gap_2()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .tw_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(extra.nav_foreground)
            .child(
                lucide(Lucide::LogIn)
                    .size(px(16.))
                    .flex_none()
                    .text_color(extra.nav_muted.opacity(0.8)),
            )
            .child("Sign in to T3 Connect")
            .on_click(move |_, _, cx| {
                crate::state::Stores::get(cx).notify_error(
                    "T3 Connect sign-in is not available in the native desktop client yet.",
                    cx,
                )
            })
            .into_any_element(),
    )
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
                kit::section("Archived threads")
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
                    "Loading archived threads".into(),
                    "Checking connected environments.".into(),
                );
            }
            Some(Err(error)) => {
                return empty(
                    Lucide::Archive,
                    "Could not load archived threads".into(),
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
                "No archived threads".into(),
                "Archived threads will appear here.".into(),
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
            let title = str_field(project, "title").unwrap_or("Project").to_owned();
            let rows: Vec<AnyElement> = group
                .into_iter()
                .map(|thread| {
                    let id = str_field(thread, "id").unwrap_or_default().to_owned();
                    let name = str_field(thread, "title")
                        .unwrap_or("New thread")
                        .to_owned();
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
                    .tooltip(tip("Unarchive"))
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
                    .tooltip(tip("Delete"))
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
                        let answer = window.prompt(
                            PromptLevel::Warning,
                            &format!("Delete thread \"{delete_name}\"?"),
                            Some("This permanently clears conversation history for this thread."),
                            &["Delete", "Cancel"],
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
                        .desc(format!(
                            "Archived {} · Created {}",
                            kit::ago(&at(thread)),
                            kit::ago(created)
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
