//! Settings > Projects beyond the list: the actions list (`ProjectActionsSettings.tsx`,
//! `ProjectActionsList.tsx`) editing either every project's default actions or one project's,
//! and one project's page (`ProjectSettingsPanel.tsx`): its name, icon file
//! (`ProjectFaviconPickerDialog.tsx`), pin and archive, actions, the worktree layout commands
//! its `t3.json` declares (`ProjectWorktreeLayoutSettings.tsx`), and removing it.

use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use super::panes::{PaneDialog, sm_outline, xs_button};
use super::{SettingsView, kit};
use crate::model::shell::Project;
use crate::ui::details::scripts::{DEFAULT_SCRIPTS, ScriptEditor, resolve_scripts, script_icon};
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::rc::Rc;

/// `SCRATCH_PROJECT_TITLE`.
const SCRATCH_TITLE: &str = "Scratch";

pub(super) struct ProjectPageState {
    /// The project whose page shows; `None` lists every project.
    pub selected: Option<String>,
    pub name: Entity<InputState>,
    name_edited: bool,
    organizing: bool,
    saving_icon: bool,
    /// `workspace.layoutCommands` per project.
    layout: HashMap<String, Result<Value, String>>,
    layout_saving: Option<String>,
    pub favicon_query: Entity<InputState>,
    favicon_results: Option<Result<Vec<String>, String>>,
    favicon_seq: u64,
    /// `ProjectIconPickerDialog`, while open.
    pub icon_picker: Option<(Entity<super::icon_picker::IconPicker>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl ProjectPageState {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let favicon_query =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search image files…"));
        let subscriptions = vec![
            cx.subscribe(&name, |this, state, event: &InputEvent, cx| match event {
                InputEvent::Change => this.projects.name_edited = true,
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    let title = state.read(cx).value().trim().to_owned();
                    let edited = std::mem::take(&mut this.projects.name_edited);
                    this.rename_project(title, edited, cx);
                }
                InputEvent::Focus => {}
            }),
            cx.subscribe(&favicon_query, |this, state, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    let query = state.read(cx).value().trim().to_owned();
                    this.search_favicons(query, cx);
                }
            }),
        ];
        Self {
            selected: None,
            name,
            name_edited: false,
            organizing: false,
            saving_icon: false,
            layout: HashMap::new(),
            layout_saving: None,
            favicon_query,
            favicon_results: None,
            favicon_seq: 0,
            icon_picker: None,
            _subscriptions: subscriptions,
        }
    }
}

/// `projects.mutate`'s `project.update`.
fn update(project_id: &str, fields: Value) -> Value {
    let mut command = json!({
        "type": "project.update",
        "commandId": crate::client::new_id(),
        "projectId": project_id,
    });
    if let (Some(command), Some(fields)) = (command.as_object_mut(), fields.as_object()) {
        command.extend(fields.clone());
    }
    command
}

/// The icon row's description: the chosen icon, the chosen file, or automatic.
fn icon_description(project: &Project) -> String {
    let icon = project.project_icon.as_ref();
    let field = |key: &str| {
        icon.and_then(|i| i.get(key))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    match icon.and_then(|i| i.get("kind")).and_then(Value::as_str) {
        Some("lucide") => format!("{} · {}", field("name"), field("color")),
        Some("monogram") => format!("{} · {}", field("text"), field("color")),
        Some("emoji") => field("emoji"),
        _ => project
            .favicon_path
            .clone()
            .unwrap_or_else(|| t("Automatic")),
    }
}

impl SettingsView {
    /// The sidebar's "Project settings".
    pub fn open_project_page(&mut self, project_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_project(project_id, window, cx);
    }

    /// Opens one project's page.
    pub(super) fn open_project(&mut self, project_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let title = self
            .stores
            .shell
            .read(cx)
            .shell
            .project(&project_id)
            .map(|p| p.title.clone())
            .unwrap_or_default();
        self.projects
            .name
            .update(cx, |state, cx| state.set_value(title, window, cx));
        self.projects.name_edited = false;
        self.projects.selected = Some(project_id.clone());
        self.load_layout_commands(project_id, cx);
        self.body_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn selected_project(&self, cx: &App) -> Option<Project> {
        let id = self.projects.selected.as_ref()?;
        self.stores.shell.read(cx).shell.project(id).cloned()
    }

    fn mutate_project(
        &mut self,
        input: Value,
        failure: impl Into<SharedString>,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let failure: SharedString = failure.into();
        let reply = self.stores.client.call_with_reply("projects.mutate", input);
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.stores.show_toast(
                        crate::model::toast::Toast::error(failure)
                            .error_description(crate::model::vcs::error_message(&error)),
                        cx,
                    );
                }
                done(this, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// `renameGroup`: an empty name goes back, an unchanged one is not sent.
    fn rename_project(&mut self, title: String, edited: bool, cx: &mut Context<Self>) {
        let Some(project) = self.selected_project(cx) else {
            return;
        };
        if title.is_empty() {
            self.stores.show_toast(
                crate::model::toast::Toast::warning(t("Project title cannot be empty")),
                cx,
            );
            // The field shows the saved name again on the next render.
            self.projects.name_edited = false;
            cx.notify();
            return;
        }
        if !edited || title == project.title {
            return;
        }
        self.mutate_project(
            update(&project.id, json!({"title": title})),
            t("Failed to rename project"),
            |_, _| {},
            cx,
        );
    }

    fn set_project_icon(&mut self, fields: Value, cx: &mut Context<Self>) {
        let Some(project) = self.selected_project(cx) else {
            return;
        };
        if self.projects.saving_icon {
            return;
        }
        self.projects.saving_icon = true;
        self.mutate_project(
            update(&project.id, fields),
            t("Failed to update project icon"),
            |this, _| this.projects.saving_icon = false,
            cx,
        );
        cx.notify();
    }

    fn organize_project(&mut self, fields: Value, failure: String, cx: &mut Context<Self>) {
        let Some(project) = self.selected_project(cx) else {
            return;
        };
        self.projects.organizing = true;
        self.mutate_project(
            update(&project.id, fields),
            failure,
            |this, _| this.projects.organizing = false,
            cx,
        );
        cx.notify();
    }

    /// `planProjectRemoval`'s confirmation, then `project.delete` with its threads.
    fn confirm_remove_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.selected_project(cx) else {
            return;
        };
        let shell = &self.stores.shell.read(cx).shell;
        let threads = shell
            .threads
            .iter()
            .filter(|t| t.project_id == project.id)
            .count();
        let mut lines = vec![match threads {
            0 => t_with("Remove project \"{label}\"?", &[("label", &project.title)]),
            n => t_with(
                "{count, plural, one {Remove project \"{label}\" and delete its {count} thread?} other {Remove project \"{label}\" and delete its {count} threads?}}",
                &[("label", &project.title), ("count", &crate::i18n::number(n))],
            ),
        }];
        lines.push(t_with("Path: {path}", &[("path", &project.workspace_root)]));
        lines.push(t(if threads > 0 {
            "Those threads and any archived threads are deleted from T3 Code. Provider sessions are kept."
        } else {
            "Any archived threads are deleted from T3 Code. Provider sessions are kept."
        }));
        lines.push(t("This removes only the project entries, not the files on disk."));
        lines.push(t("This action cannot be undone."));
        let mut lines = lines.into_iter();
        let title = lines.next().unwrap_or_default();
        let description = lines.collect::<Vec<_>>().join("\n");
        let view = cx.entity().downgrade();
        let id = project.id.clone();
        let label = project.title.clone();
        self.panes.dialog = Some(PaneDialog::Confirm(dialog::Confirm {
            title: title.into(),
            description: Some(description.into()),
            destructive: true,
            on_confirm: Rc::new(move |_, cx| {
                let (id, label) = (id.clone(), label.clone());
                let _ = view.update(cx, |this, cx| {
                    let failure = t_with("Failed to remove \"{title}\"", &[("title", &label)]);
                    this.mutate_project(
                        json!({"type": "project.delete", "commandId": crate::client::new_id(), "projectId": id, "force": true}),
                        failure,
                        |this, _| this.projects.selected = None,
                        cx,
                    );
                });
            }),
        }));
        self.panes.dialog_focus.focus(window, cx);
        cx.notify();
    }

    fn load_layout_commands(&mut self, project_id: String, cx: &mut Context<Self>) {
        let reply = self.stores.client.call_with_reply(
            "workspace.layoutCommands",
            json!({"projectId": project_id}),
        );
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.projects.layout.insert(
                    project_id,
                    result.map_err(|e| crate::model::vcs::error_message(&e)),
                );
                cx.notify();
            });
        })
        .detach();
    }

    /// Approving sends the text on screen, so a file that changed since is not approved unseen.
    fn approve_layout_command(&mut self, project_id: String, command: Value, approved: bool, cx: &mut Context<Self>) {
        let kind = command.get("kind").and_then(Value::as_str).unwrap_or_default().to_owned();
        self.projects.layout_saving = Some(kind.clone());
        let text = approved.then(|| command.get("command").cloned()).flatten();
        let reply = self.stores.client.call_with_reply(
            "workspace.approveLayoutCommands",
            json!({"projectId": project_id, "approvals": [{"kind": kind, "command": text}]}),
        );
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.projects.layout_saving = None;
                if let Err(error) = result {
                    this.stores.show_toast(
                        crate::model::toast::Toast::error(t(if approved {
                            "Could not approve the command"
                        } else {
                            "Could not revoke the approval"
                        }))
                        .error_description(crate::model::vcs::error_message(&error)),
                        cx,
                    );
                }
                this.load_layout_commands(project_id, cx);
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn open_icon_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use super::icon_picker::{IconPicker, PickerEvent};
        let Some(project) = self.selected_project(cx) else {
            return;
        };
        let picker = cx.new(|cx| IconPicker::new(project.project_icon.as_ref(), &project.title, window, cx));
        let subscription = cx.subscribe_in(&picker, window, |this, _, event: &PickerEvent, window, cx| {
            if let PickerEvent::Select(icon) = event {
                this.set_project_icon(json!({"faviconPath": null, "projectIcon": icon}), cx);
            }
            this.projects.icon_picker = None;
            this.focus.focus(window, cx);
            cx.notify();
        });
        let focus = picker.read(cx).focus.clone();
        focus.focus(window, cx);
        self.projects.icon_picker = Some((picker, subscription));
        cx.notify();
    }

    fn open_favicon_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.projects
            .favicon_query
            .update(cx, |state, cx| {
                state.set_value("", window, cx);
                state.focus(window, cx);
            });
        self.panes.dialog = Some(PaneDialog::FaviconPicker);
        self.search_favicons(String::new(), cx);
        cx.notify();
    }

    /// `useProjectFilePickerQuery` with `imageOnly`.
    fn search_favicons(&mut self, query: String, cx: &mut Context<Self>) {
        let Some(project) = self.selected_project(cx) else {
            return;
        };
        self.projects.favicon_seq += 1;
        let seq = self.projects.favicon_seq;
        let reply = self.stores.client.call_with_reply(
            "projects.searchEntries",
            json!({"cwd": project.workspace_root, "query": query, "limit": 80, "kind": "file", "imageOnly": true}),
        );
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                if this.projects.favicon_seq != seq {
                    return;
                }
                this.projects.favicon_results = Some(
                    result
                        .map(|value| {
                            value
                                .get("entries")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .filter_map(|e| e.get("path").and_then(Value::as_str))
                                .map(str::to_owned)
                                .collect()
                        })
                        .map_err(|e| crate::model::vcs::error_message(&e)),
                );
                cx.notify();
            });
        })
        .detach();
    }

    /// `ProjectActionsList`: each action with its badges, command, shortcut and edit button;
    /// `project_id` is the project whose actions these are, or `DEFAULT_SCRIPTS`.
    pub(super) fn render_action_rows(
        &self,
        scripts: &[Value],
        project_id: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        if scripts.is_empty() {
            return vec![
                div()
                    .px_4()
                    .py_2()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .child(jsx("No actions configured."))
                    .into_any_element(),
            ];
        }
        let text = |script: &Value, key: &str| {
            script
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let flag = |script: &Value, key: &str| script.get(key).and_then(Value::as_bool) == Some(true);
        let badge = |label: String| {
            div()
                .flex_none()
                .rounded(px(2.))
                .border_1()
                .border_color(theme.border.opacity(0.6))
                .px(px(6.))
                .tw_2xs()
                .text_color(theme.muted_foreground)
                .child(label)
        };
        scripts
            .iter()
            .map(|script| {
                let id = text(script, "id");
                let row_id = format!("action-{project_id}-{id}");
                let group = SharedString::from(format!("settings-row-{row_id}"));
                let shortcut = crate::ui::keys::label_in(
                    &format!("script.{id}.run"),
                    crate::ui::keys::context(),
                    cx,
                );
                let title = h_flex()
                    .min_w_0()
                    .gap_2()
                    .child(
                        lucide(script_icon(script.get("icon").and_then(Value::as_str)))
                            .size(px(16.))
                            .flex_none()
                            .text_color(theme.muted_foreground),
                    )
                    .child(div().min_w_0().truncate().child(text(script, "name")))
                    .when(flag(script, "runOnWorktreeCreate"), |d| d.child(badge(t_ctx("setup", "badge, action runs when a worktree is created"))))
                    .when(flag(script, "runOnSettle"), |d| d.child(badge(jsx("on settle"))))
                    .when(!text(script, "previewUrl").is_empty(), |d| {
                        d.child(badge(jsx("preview · desktop only")))
                    });
                let stores = self.stores.clone();
                let (edit_project, edit_id) = (project_id.to_owned(), id.clone());
                let edit = kit::ghost_icon_button(
                    SharedString::from(format!("edit-{row_id}")),
                    Lucide::Settings,
                    24.,
                    14.,
                    cx,
                )
                .tooltip(tip(t_with("Edit {name}", &[("name", &text(script, "name"))])))
                .when(!enabled, |d| d.opacity(0.64))
                .when(enabled, |d| {
                    d.on_click(move |_, window, cx| {
                        ScriptEditor::open(&stores, &edit_project, Some(edit_id.clone()), window, cx)
                    })
                });
                kit::row(row_id, title)
                    .desc(
                        div()
                            .font_family(theme.mono_font_family.clone())
                            .truncate()
                            .child(text(script, "command")),
                    )
                    .control(
                        h_flex()
                            .gap_2()
                            .children(shortcut.map(|label| {
                                div().tw_xs().text_color(theme.muted_foreground).child(label)
                            }))
                            .child(
                                div()
                                    .flex_none()
                                    .opacity(0.)
                                    .group_hover(group, |s| s.opacity(1.))
                                    .child(edit),
                            ),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// The Actions row: its count marker on all projects, and Add action.
    pub(super) fn render_actions_section(&self, project_id: &str, scripts: &[Value], cx: &mut Context<Self>) -> AnyElement {
        let enabled = self.panes.access.can("settings:write") || self.panes.access.session.is_none();
        let stores = self.stores.clone();
        let add_project = project_id.to_owned();
        let add = kit::outline_button_xs("add-action", Some(Lucide::Plus), t("Add action"), enabled, cx)
            .when(enabled, |b| {
                b.on_click(move |_, window, cx| {
                    ScriptEditor::open(&stores, &add_project, None, window, cx)
                })
            });
        let mut row = kit::row("project-actions", t("Actions"))
            .desc(t("Commands that run in this project's checkout or its worktree, with optional shortcuts."))
            .control(add);
        if project_id == DEFAULT_SCRIPTS {
            let count = |value: &Value| match value.as_array().map(Vec::len) {
                Some(n) => t_with(
                    "{count, plural, one {{count} item} other {{count} items}}",
                    &[("count", &crate::i18n::number(n))],
                ),
                None => t("Not set"),
            };
            row = row.marker(self.marker("project-actions", "defaultProjectScripts", &count, cx));
        }
        kit::section(t("Actions"))
            .child(row)
            .children(self.render_action_rows(scripts, project_id, enabled, cx))
            .into_any_element()
    }

    /// One project's page.
    pub(super) fn render_project_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let Some(project) = self.selected_project(cx) else {
            let empty = self.stores.shell.read(cx).shell.projects.is_empty();
            return vec![
                div()
                    .p_8()
                    .text_center()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .child(t(if empty {
                        "Add a project from the sidebar to configure it here."
                    } else {
                        "This project is no longer available."
                    }))
                    .into_any_element(),
            ];
        };
        // The field follows the saved name while it is not being edited.
        let focused = self.projects.name.read(cx).focus_handle(cx).is_focused(window);
        if !focused && !self.projects.name_edited && self.projects.name.read(cx).value().as_ref() != project.title {
            let title = project.title.clone();
            self.projects
                .name
                .update(cx, |state, cx| state.set_value(title, window, cx));
        }
        let can_edit = self.panes.access.can("orchestration:operate") || self.panes.access.session.is_none();
        let info = crate::theme::extra(cx).info_foreground;
        let alert = h_flex()
            .items_start()
            .gap_2()
            .rounded(px(12.))
            .border_1()
            .border_color(info.opacity(0.32))
            .bg(theme.background.blend(info.opacity(0.04)))
            .px_3()
            .py_2()
            .tw_sm()
            .child(
                div()
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .child(lucide(Lucide::Info).size(px(16.)).text_color(info)),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(jsx("Can't find a setting? Keep this project picked above and hop to any other settings page.")),
            )
            .into_any_element();
        let mut overview = kit::section(t("Project")).hidden_title();
        if !can_edit {
            overview = overview.child(
                div()
                    .px_4()
                    .py_2()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .child(t("This connection cannot change this project.")),
            );
        }
        let scratch_reset = project.is_scratch == Some(true) && project.title != SCRATCH_TITLE;
        let name = kit::row("project-name", t("Name"))
            .desc(t("The shared name for this project group in the sidebar and thread lists."))
            .reset(scratch_reset && can_edit, {
                let view = cx.entity().downgrade();
                let id = project.id.clone();
                move |_, cx| {
                    let id = id.clone();
                    let _ = view.update(cx, |this, cx| {
                        this.mutate_project(
                            update(&id, json!({"title": SCRATCH_TITLE})),
                            t("Failed to rename project"),
                            |_, _| {},
                            cx,
                        )
                    });
                }
            })
            .control(
                div()
                    .when(!can_edit, |d| d.opacity(0.64))
                    .child(kit::input_field(&self.projects.name, 254., true, cx)),
            );
        let has_icon = project.project_icon.is_some() || project.favicon_path.is_some();
        let saving_icon = self.projects.saving_icon;
        let icon_enabled = can_edit && !saving_icon;
        let icon = kit::row("project-icon", t("Project icon"))
            .desc(icon_description(&project))
            .reset(has_icon && icon_enabled, {
                let view = cx.entity().downgrade();
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.set_project_icon(json!({"faviconPath": null, "projectIcon": null}), cx)
                    });
                }
            })
            .control(
                h_flex()
                    .gap_2()
                    .child(super::icon_picker::project_icon(
                        &project.title,
                        project.project_icon.as_ref(),
                        24.,
                        cx,
                    ))
                    .child(
                        sm_outline("project-choose-icon", t("Choose icon"), icon_enabled, cx)
                            .when(icon_enabled, |b| {
                                b.on_click(cx.listener(|this, _, window, cx| this.open_icon_picker(window, cx)))
                            }),
                    )
                    .child(
                        sm_outline("project-choose-file", jsx("Choose file"), icon_enabled, cx)
                            .when(icon_enabled, |b| {
                                b.on_click(cx.listener(|this, _, window, cx| this.open_favicon_picker(window, cx)))
                            }),
                    ),
            );
        overview = overview.child(name).child(icon);
        if can_edit {
            let organizing = self.projects.organizing;
            let pinned = project.pinned_at.is_some();
            let archived = project.archived_at.is_some();
            let view = cx.entity().downgrade();
            overview = overview
                .child(
                    kit::row("project-pin", t("Pin"))
                        .desc(t("Pinned projects come first in project pickers."))
                        .control(kit::switch(
                            "project-pin",
                            pinned,
                            !organizing,
                            move |checked, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.organize_project(
                                        json!({"pinned": checked}),
                                        t(if checked {
                                            "Failed to pin project"
                                        } else {
                                            "Failed to unpin project"
                                        }),
                                        cx,
                                    )
                                });
                            },
                            cx,
                        )),
                )
                .child(
                    kit::row("project-archive", t("Archive"))
                        .desc(t(if archived {
                            "Hidden from project pickers. Threads and files are kept."
                        } else {
                            "Hides the project from project pickers. Threads and files are kept."
                        }))
                        .control(
                            sm_outline(
                                "project-archive",
                                t(if archived { "Unarchive" } else { "Archive" }),
                                !organizing,
                                cx,
                            )
                            .when(!organizing, |b| {
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.organize_project(
                                        json!({"archived": !archived}),
                                        t(if archived {
                                            "Failed to unarchive project"
                                        } else {
                                            "Failed to archive project"
                                        }),
                                        cx,
                                    )
                                }))
                            }),
                        ),
                );
        }
        let settings = self.stores.view_config(cx).read(cx).config.settings.clone();
        let scripts = resolve_scripts(&settings, &project.id, &project.scripts);
        let mut sections = vec![
            alert,
            overview.into_any_element(),
            self.render_actions_section(&project.id, &scripts, cx),
        ];
        sections.extend(self.render_worktree_layout(&project, cx));
        sections.push(
            kit::section(t("Danger"))
                .child(
                    kit::row("project-remove", t("Remove project"))
                        .desc(t("Deletes the project entry and its threads. Files on disk are not touched."))
                        .control(
                            xs_like_sm(
                                dialog::button_with(
                                    "project-remove",
                                    None,
                                    "",
                                    Variant::DestructiveOutline,
                                    can_edit,
                                    cx,
                                )
                                .child(
                                    gpui_kit::component::Icon::empty()
                                        .path("icons/trash-2.svg")
                                        .size(px(16.))
                                        .mx(px(-2.))
                                        .text_color(theme.danger),
                                )
                                .child(t("Remove project")),
                            )
                            .when(can_edit, |b| {
                                b.on_click(cx.listener(|this, _, window, cx| this.confirm_remove_project(window, cx)))
                            }),
                        ),
                )
                .into_any_element(),
        );
        sections
    }

    /// `CheckoutWorktreeLayout`: the commands a checkout's `t3.json` declares, approved here.
    fn render_worktree_layout(&mut self, project: &Project, cx: &mut Context<Self>) -> Option<AnyElement> {
        if project.is_scratch == Some(true) {
            return None;
        }
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let can_approve = self.panes.access.can("terminal:operate") || self.panes.access.session.is_none();
        let result = self.projects.layout.get(&project.id)?.clone();
        let commands = match result {
            Err(error) => {
                let id = project.id.clone();
                return Some(
                    kit::section(t("Worktree layout"))
                        .child(
                            kit::row("layout-error", t("Could not load the worktree layout commands"))
                                .desc(error)
                                .control(
                                    xs_button("layout-retry", None, t("Retry"), Variant::Outline, true, cx)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.load_layout_commands(id.clone(), cx)
                                        })),
                                ),
                        )
                        .into_any_element(),
                );
            }
            Ok(value) => value
                .get("commands")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        };
        if commands.is_empty() {
            return None;
        }
        let saving = self.projects.layout_saving.is_some();
        let mut section = kit::section(t("Worktree layout")).child(
            div()
                .px_4()
                .py(px(10.))
                .tw_xs()
                .child(kit::rich(
                    "worktree-layout-intro",
                    "This project's <code>t3.json</code> sets up worktree threads with its own commands. They run on this environment's machine with your permissions, and only as approved here: a command whose text changes needs approval again.",
                    &[],
                    theme.muted_foreground,
                    |_, _, _| {},
                    cx,
                )),
        );
        for command in commands {
            let kind = command.get("kind").and_then(Value::as_str).unwrap_or_default().to_owned();
            let approved = command.get("approved") == Some(&json!(true));
            let title = t(if kind == "remove" {
                "Remove command"
            } else {
                "Create command"
            });
            let description = crate::ui::worktree_approval::command_label(&kind);
            let (badge_text, badge_color) = if approved {
                (jsx("Approved"), extra.success_foreground)
            } else {
                (t("Needs approval"), extra.warning_foreground)
            };
            let enabled = can_approve && !saving;
            let (id, target) = (project.id.clone(), command.clone());
            let text = command.get("command").and_then(Value::as_str).unwrap_or_default().to_owned();
            section = section.child(
                kit::row(format!("layout-{kind}"), title)
                    .after_title(kit::badge(badge_text, 11., badge_color, badge_color.opacity(0.08)))
                    .desc(description)
                    .control(
                        xs_button(
                            SharedString::from(format!("layout-{kind}-toggle")),
                            None,
                            t(if approved { "Revoke" } else { "Approve" }),
                            if approved { Variant::Ghost } else { Variant::Outline },
                            enabled,
                            cx,
                        )
                        .when(enabled, |b| {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.approve_layout_command(id.clone(), target.clone(), !approved, cx)
                            }))
                        }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("layout-{kind}-command")))
                            .mb_2()
                            .max_h(px(192.))
                            .overflow_y_scroll()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.muted.opacity(0.4))
                            .px_3()
                            .py_2()
                            .font_family(theme.mono_font_family.clone())
                            .tw_xs()
                            .child(text),
                    ),
            );
        }
        if !can_approve {
            section = section.child(
                div()
                    .px_4()
                    .py_2()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(jsx("This connection cannot approve commands. Use a client that can use the terminal.")),
            );
        }
        Some(section.into_any_element())
    }

    /// `ProjectFaviconPickerDialog`: the project's image files, filtered as typed.
    pub(super) fn render_favicon_picker(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let project = self.selected_project(cx);
        let query = self.projects.favicon_query.read(cx).value().trim().to_owned();
        let rows: Vec<AnyElement> = match &self.projects.favicon_results {
            Some(Ok(paths)) if !paths.is_empty() => paths
                .iter()
                .enumerate()
                .map(|(index, path)| {
                    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned();
                    let pick = path.clone();
                    crate::ui::popup::item(SharedString::from(format!("favicon-{index}")), cx)
                        .child(
                            lucide(Lucide::Image)
                                .size(px(16.))
                                .flex_none()
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(div().truncate().child(name))
                                .child(
                                    div()
                                        .truncate()
                                        .tw_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(path.clone()),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_pane_dialog(window, cx);
                            this.set_project_icon(json!({"faviconPath": pick, "projectIcon": null}), cx);
                        }))
                        .into_any_element()
                })
                .collect(),
            other => {
                let message = match other {
                    Some(Err(error)) => error.clone(),
                    None if query.is_empty() => t("Indexing project files…"),
                    None => t("Searching project files…"),
                    _ if query.is_empty() => t("No image files found."),
                    _ => t("No matching image files."),
                };
                vec![
                    div()
                        .py_8()
                        .text_center()
                        .tw_sm()
                        .text_color(theme.muted_foreground)
                        .child(message)
                        .into_any_element(),
                ]
            }
        };
        dialog::popup("favicon-picker", 576., cx)
            .h(px(480.))
            .child(
                h_flex()
                    .h(px(48.))
                    .flex_none()
                    .px_4()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(lucide(Lucide::Search).size(px(16.)).text_color(theme.muted_foreground))
                    .child(
                        div().flex_1().child(
                            gpui_kit::component::input::Input::new(&self.projects.favicon_query)
                                .appearance(false)
                                .text_size(px(14.)),
                        ),
                    ),
            )
            .child(
                v_flex()
                    .id("favicon-picker-results")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .children(project.map(|p| {
                        div()
                            .px_2()
                            .py_1()
                            .tw_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.muted_foreground)
                            .child(p.title)
                    }))
                    .children(rows),
            )
            .into_any_element()
    }
}

impl SettingsView {
    /// The scope sentence's project menu. On Projects a project opens its page; the native
    /// client has no project-scoped settings elsewhere, which the menu says there.
    pub(super) fn project_scope_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let shell = &self.stores.shell.read(cx).shell;
        let projects: Vec<(String, String)> = shell
            .projects
            .iter()
            .filter(|p| p.archived_at.is_none())
            .map(|p| (p.id.clone(), p.title.clone()))
            .collect();
        let selected = self
            .projects
            .selected
            .clone()
            .filter(|_| self.pane == super::Pane::Projects);
        let label: SharedString = selected
            .as_ref()
            .and_then(|id| projects.iter().find(|(pid, _)| pid == id))
            .map(|(_, title)| title.clone())
            .unwrap_or_else(|| t("All projects"))
            .into();
        let on_projects = self.pane == super::Pane::Projects;
        let trigger = kit::outline_button("scope-project", None, "", true, cx)
            .pl(px(9.))
            .pr(px(7.))
            .gap_1()
            .child(label)
            .child(
                lucide(Lucide::ChevronDown)
                    .size(px(14.))
                    .text_color(theme.muted_foreground),
            );
        let view = cx.entity().downgrade();
        if on_projects && projects.len() > super::scope::search::SEARCH_AFTER {
            use super::scope::search::{Choice, Glyph, render};
            let options: Vec<Choice> = std::iter::once(Choice {
                value: "__all__".into(),
                label: t("All projects"),
                secondary: String::new(),
                glyph: Glyph::None,
                offline: false,
                checked: selected.is_none(),
            })
            .chain(projects.iter().map(|(id, title)| Choice {
                value: id.clone(),
                label: title.clone(),
                secondary: String::new(),
                glyph: Glyph::Project(title.clone()),
                offline: false,
                checked: selected.as_deref() == Some(id.as_str()),
            }))
            .collect();
            let ids: Vec<Option<String>> =
                std::iter::once(None).chain(projects.iter().map(|(id, _)| Some(id.clone()))).collect();
            let options = Rc::new(options);
            return gpui_kit::component::popover::Popover::new("scope-project-menu")
                .anchor(Anchor::TopLeft)
                .appearance(false)
                .trigger(crate::ui::popup::trigger(trigger))
                .content(move |_, window, cx| {
                    let view = view.clone();
                    let ids = ids.clone();
                    render(
                        "scope-project-search",
                        t("Search projects"),
                        options.clone(),
                        move |index, window, cx| {
                            let _ = view.update(cx, |this, cx| match ids.get(index).cloned().flatten() {
                                Some(id) => this.open_project(id, window, cx),
                                None => {
                                    this.projects.selected = None;
                                    cx.notify();
                                }
                            });
                        },
                        window,
                        cx,
                    )
                })
                .into_any_element();
        }
        let projects = Rc::new(projects);
        gpui_kit::component::popover::Popover::new("scope-project-menu")
            .anchor(Anchor::TopLeft)
            .appearance(false)
            .trigger(crate::ui::popup::trigger(trigger))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let muted = cx.theme().muted_foreground;
                let check = |checked: bool| {
                    div().size(px(16.)).flex_none().when(checked, |d| {
                        d.child(lucide(Lucide::Check).size(px(16.)))
                    })
                };
                let mut menu = crate::ui::popup::menu(cx);
                let (all_view, all_popover) = (view.clone(), popover.clone());
                menu = menu.child(
                    crate::ui::popup::item("scope-all-projects", cx)
                        .child(check(selected.is_none()))
                        .child(t("All projects"))
                        .on_click(move |_, window, cx| {
                            all_popover.update(cx, |state, cx| state.dismiss(window, cx));
                            let _ = all_view.update(cx, |this, cx| {
                                this.projects.selected = None;
                                cx.notify();
                            });
                        }),
                );
                if !on_projects {
                    return menu.child(
                        crate::ui::popup::label(
                            "Project settings are not available in the native desktop client yet.",
                            cx,
                        )
                        .max_w(px(240.))
                        .text_color(muted),
                    );
                }
                menu.children(projects.iter().enumerate().map(|(index, (id, title))| {
                    let (view, popover, id) = (view.clone(), popover.clone(), id.clone());
                    crate::ui::popup::item(SharedString::from(format!("scope-project-{index}")), cx)
                        .child(check(selected.as_deref() == Some(id.as_str())))
                        .child(title.clone())
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            let id = id.clone();
                            let _ = view.update(cx, |this, cx| this.open_project(id, window, cx));
                        })
                }))
            })
            .into_any_element()
    }
}

/// A destructive-outline button at `size="sm"`.
fn xs_like_sm(button: Stateful<Div>) -> Stateful<Div> {
    button.h(px(28.)).px(px(9.)).gap(px(6.))
}
