//! Scheduled tasks (`ScheduledTasksSettings.tsx`): the environment's tasks with their schedule,
//! last run and an on/off switch, the editor dialog, and a webhook task's deliveries.

mod deliveries;
mod editor;
pub mod logic;

use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use super::SettingsView;
use super::kit;
use super::panes::PaneDialog;
use crate::model::str_field;
use crate::model::toast::Toast;
use crate::state::{Connection, Route};
use crate::ui::dialog;
use crate::ui::popup;
use crate::ui::widgets::{lucide, tip};
use deliveries::{Deliveries, DeliveriesEvent};
use editor::{EditorEvent, TaskEditor};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use logic::{ThreadMode, Tone};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::rc::Rc;

pub use editor::STREAM_KEY;

type MenuAction = Rc<dyn Fn(&mut SettingsView, &mut Window, &mut Context<SettingsView>)>;
pub const STREAM_TAG: &str = "scheduledTasks.subscribe";

/// What the page keeps between renders: the open dialog, tasks with a request in flight, and
/// a task link waiting for the list.
#[derive(Default)]
pub(super) struct TasksState {
    editor: Option<(Entity<TaskEditor>, Subscription)>,
    deliveries: Option<(Entity<Deliveries>, Subscription)>,
    busy: HashSet<String>,
    /// `?taskId=`: opens that task's editor once, the first time the list has it.
    link: Option<String>,
}

/// A task link waiting for Settings to open (`/settings/scheduled-tasks?taskId=`).
#[derive(Default)]
struct TaskLink(Option<String>);

impl Global for TaskLink {}

/// Opens Settings on Scheduled tasks with one task's editor, as the web's task links do; an
/// empty id opens the page alone.
pub fn open_task_link(stores: &crate::state::Stores, task_id: String, cx: &mut App) {
    cx.set_global(TaskLink(Some(task_id)));
    stores.navigate(Route::Settings, cx);
}

impl SettingsView {
    /// Takes a pending task link as Settings opens: the page switches to Scheduled tasks and
    /// the task's editor opens once the list has it.
    pub(super) fn take_task_link(&mut self, cx: &mut App) {
        let Some(link) = cx.try_global::<TaskLink>().and_then(|link| link.0.clone()) else {
            return;
        };
        cx.set_global(TaskLink(None));
        self.pane = super::Pane::ScheduledTasks;
        self.tasks.link = (!link.is_empty()).then_some(link);
    }

    pub(super) fn open_task_editor(&mut self, task: Option<Value>, window: &mut Window, cx: &mut Context<Self>) {
        let editor = cx.new(|cx| TaskEditor::new(task, window, cx));
        let subscription = cx.subscribe_in(&editor, window, |this, _, event, window, cx| match event {
            EditorEvent::Close => {
                this.tasks.editor = None;
                this.tasks.link = None;
                this.focus.focus(window, cx);
                cx.notify();
            }
        });
        let focus = editor.read(cx).focus.clone();
        focus.focus(window, cx);
        self.tasks.editor = Some((editor, subscription));
        cx.notify();
    }

    pub(super) fn open_deliveries(&mut self, task: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = cx.new(|cx| Deliveries::new(task, cx));
        let subscription = cx.subscribe_in(&dialog, window, |this, _, event, window, cx| match event {
            DeliveriesEvent::Close => {
                this.tasks.deliveries = None;
                this.focus.focus(window, cx);
                cx.notify();
            }
        });
        let focus = dialog.read(cx).focus.clone();
        focus.focus(window, cx);
        self.tasks.deliveries = Some((dialog, subscription));
        cx.notify();
    }

    /// The editor or deliveries dialog over the page.
    pub(super) fn render_tasks_dialog(&self) -> Option<AnyElement> {
        self.tasks
            .editor
            .as_ref()
            .map(|(editor, _)| editor.clone().into_any_element())
            .or_else(|| {
                self.tasks
                    .deliveries
                    .as_ref()
                    .map(|(dialog, _)| dialog.clone().into_any_element())
            })
    }

    /// `act`: one request per task at a time; a failure says so in a toast.
    fn task_action(&mut self, id: String, tag: &'static str, payload: Value, cx: &mut Context<Self>) {
        if !self.tasks.busy.insert(id.clone()) {
            return;
        }
        cx.notify();
        let reply = self.stores.client.call_with_reply(tag, payload);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.tasks.busy.remove(&id);
                if let Err(error) = result {
                    this.stores.show_toast(
                        Toast::error(t("Could not update scheduled task"))
                            .error_description(crate::model::vcs::error_message(&error)),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_delete(&mut self, id: String, title: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        self.panes.dialog = Some(PaneDialog::Confirm(dialog::Confirm {
            title: t_with("Delete \"{title}\"?", &[("title", &title)]).into(),
            description: Some(t("This cannot be undone.").into()),
            destructive: true,
            on_confirm: Rc::new(move |_, cx| {
                let id = id.clone();
                let _ = view.update(cx, |this, cx| {
                    this.task_action(id.clone(), "scheduledTasks.delete", json!({"id": id}), cx)
                });
            }),
        }));
        self.panes.dialog_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn render_scheduled_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let state = self.stream_value(cx);
        let tasks = state.as_ref().and_then(|s| s.get("tasks")).and_then(Value::as_array);
        if let (Some(link), Some(tasks)) = (self.tasks.link.clone(), tasks)
            && self.tasks.editor.is_none()
            && let Some(task) = tasks.iter().find(|t| str_field(t, "id") == Some(link.as_str()))
        {
            let task = task.clone();
            self.open_task_editor(Some(task), window, cx);
        }
        let theme = cx.theme().clone();
        let connected = self.stores.shell.read(cx).connection == Connection::Connected;
        let label = self.environment_label(cx);
        let empty = |title: &'static str, description: Option<String>| {
            kit::row(SharedString::from(format!("scheduled-tasks-{title}")), t(title))
                .when_some(description, |row, d| row.desc(d))
                .into_any_element()
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        let link_missing = self.tasks.link.as_ref().is_some_and(|link| {
            tasks.is_some_and(|tasks| !tasks.iter().any(|t| str_field(t, "id") == Some(link.as_str())))
        });
        match (connected, state.as_ref().and_then(|s| str_field(s, "error")), tasks) {
            (false, _, _) => rows.push(empty(
                "Environment disconnected",
                Some(t_with("Reconnect {label} to view its scheduled tasks.", &[("label", &label)])),
            )),
            (_, Some(error), _) => {
                rows.push(empty("Could not load scheduled tasks", Some(error.to_owned())))
            }
            (_, _, None) => rows.push(skeleton_rows(cx)),
            (_, _, Some(tasks)) => {
                if link_missing {
                    rows.push(empty(
                        "Task unavailable",
                        Some(t("This task was deleted or belongs to a different project. Check your project filter.")),
                    ));
                }
                if tasks.is_empty() {
                    rows.push(empty(
                        "No scheduled tasks",
                        Some(t("No tasks match this environment and project selection.")),
                    ));
                }
                let time_zone = state.as_ref().and_then(|s| str_field(s, "timeZone")).map(str::to_owned);
                for task in tasks {
                    rows.push(self.task_row(task, time_zone.as_deref(), cx));
                }
            }
        }
        let kind = {
            let config = &self.stores.config.read(cx).config;
            crate::environment::machine_kind(config.raw.get("environment"), Some(&config.settings))
        };
        let can_create = connected;
        let new_task = kit::ghost_button("new-task", Some(Lucide::Plus), 12., t("New task"), cx)
            .map(|b| {
                if can_create {
                    b.on_click(cx.listener(|this, _, window, cx| this.open_task_editor(None, window, cx)))
                } else {
                    b.opacity(0.64)
                }
            });
        vec![
            kit::section(t("Scheduled tasks"))
                .plain()
                .header_action(new_task)
                .child(
                    kit::section(label)
                        .hidden_title()
                        .icon(
                            super::panes::machine_icon(kind)
                                .size(px(14.))
                                .text_color(theme.muted_foreground),
                        )
                        .children(rows),
                )
                .into_any_element(),
        ]
    }

    fn task_row(&self, task: &Value, time_zone: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let id = str_field(task, "id").unwrap_or_default().to_owned();
        let title = str_field(task, "title").unwrap_or_default().to_owned();
        let enabled = task.get("enabled").and_then(Value::as_bool).unwrap_or(false);
        let webhook = task.pointer("/schedule/type").and_then(Value::as_str) == Some("webhook");
        let busy = self.tasks.busy.contains(&id);
        let format = crate::i18n::intl::TimestampFormat::parse(self.client("timestampFormat", cx).as_str());
        let tz = jiff::tz::TimeZone::system();
        let next_run = str_field(task, "nextRunAt");
        let schedule = task
            .get("schedule")
            .map(|s| logic::schedule_label(s, format, time_zone, next_run, &tz))
            .unwrap_or_default();
        let phase = if let Some(reason) = str_field(task, "blockedByPolicy") {
            reason.to_owned()
        } else if !enabled {
            t("Paused")
        } else if webhook {
            t("Listening")
        } else if next_run.is_some() {
            let relative = logic::relative_label(next_run, jiff::Timestamp::now());
            let mut text = String::new();
            for part in crate::i18n::t_parts("Next run <ScheduledRelativeLabel/>") {
                match part {
                    crate::i18n::Rich::Text(piece) => text.push_str(&piece),
                    _ => text.push_str(&relative),
                }
            }
            text
        } else {
            t("Not scheduled")
        };
        let badge = match str_field(task, "lastRunStatus") {
            Some("running") => Some((t_ctx("Running", "scheduled task run status"), Tone::Info)),
            Some("succeeded") => Some((t("Succeeded"), Tone::Success)),
            Some("failed") => Some((t_ctx("Failed", "scheduled task run status"), Tone::Error)),
            _ => None,
        };
        let thread_link = str_field(task, "threadId")
            .filter(|_| logic::task_thread_mode(task) != ThreadMode::NewThread)
            .map(|thread_id| {
                let label = self
                    .stores
                    .shell
                    .read(cx)
                    .shell
                    .thread(thread_id)
                    .map(|t| t.title.trim().to_owned())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| t("Open thread"));
                let (stores, thread_id) = (self.stores.clone(), thread_id.to_owned());
                let foreground = theme.foreground;
                div()
                    .id(SharedString::from(format!("task-thread-{id}")))
                    .max_w(px(256.))
                    .truncate()
                    .underline()
                    .cursor_pointer()
                    .hover(move |s| s.text_color(foreground))
                    .child(label)
                    .on_click(move |_, _, cx| stores.navigate(Route::Thread(thread_id.clone()), cx))
            });
        let status = h_flex()
            .flex_wrap()
            .gap_2()
            .child(format!("{schedule} · {phase}"))
            .children(badge.map(|(label, tone)| deliveries::badge(label, tone, cx)))
            .children(thread_link)
            .children(
                str_field(task, "lastRunError")
                    .map(|error| div().text_color(theme.danger).child(error.to_owned())),
            );
        let toggle = {
            let (view, id) = (cx.entity().downgrade(), id.clone());
            kit::switch(
                SharedString::from(format!("enable-task-{id}")),
                enabled,
                !busy,
                move |_, _, cx| {
                    let id = id.clone();
                    let _ = view.update(cx, |this, cx| {
                        this.task_action(
                            id.clone(),
                            "scheduledTasks.setEnabled",
                            json!({"id": id, "enabled": !enabled}),
                            cx,
                        )
                    });
                },
                cx,
            )
        };
        kit::row(format!("task-{id}"), title.clone())
            .desc(
                div()
                    .line_clamp(2)
                    .child(str_field(task, "prompt").unwrap_or_default().to_owned()),
            )
            .status(status)
            .control(
                h_flex()
                    .gap_2()
                    .child(toggle)
                    .child(self.task_menu(task, &id, &title, busy, cx)),
            )
            .into_any_element()
    }

    fn task_menu(&self, task: &Value, id: &str, title: &str, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let trigger = kit::ghost_icon_button(
            SharedString::from(format!("task-actions-{id}")),
            Lucide::Ellipsis,
            28.,
            16.,
            cx,
        )
        .tooltip(tip(t_with("Actions for {title}", &[("title", title)])));
        if busy {
            return div().opacity(0.64).child(trigger).into_any_element();
        }
        let webhook = task.pointer("/schedule/type").and_then(Value::as_str) == Some("webhook");
        let view = cx.entity().downgrade();
        let (task, id, title) = (task.clone(), id.to_owned(), title.to_owned());
        Popover::new(SharedString::from(format!("task-menu-{id}")))
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(popup::trigger(trigger))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let theme = cx.theme().clone();
                let item = |key: &'static str,
                            glyph: Icon,
                            label: String,
                            run: MenuAction| {
                    let (view, popover) = (view.clone(), popover.clone());
                    popup::item(key, cx)
                        .child(glyph.size(px(16.)).text_color(theme.muted_foreground))
                        .child(label)
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            let run = run.clone();
                            let _ = view.update(cx, |this, cx| run(this, window, cx));
                        })
                };
                let edit_task = task.clone();
                let edit = item(
                    "edit-task",
                    lucide(Lucide::Pencil),
                    jsx("Edit"),
                    Rc::new(move |this, window, cx| this.open_task_editor(Some(edit_task.clone()), window, cx)),
                );
                let second = if webhook {
                    let task = task.clone();
                    item(
                        "task-deliveries",
                        lucide(Lucide::Inbox),
                        jsx("Deliveries"),
                        Rc::new(move |this, window, cx| this.open_deliveries(&task, window, cx)),
                    )
                } else {
                    let id = id.clone();
                    item(
                        "run-now",
                        lucide(Lucide::Play),
                        jsx("Run now"),
                        Rc::new(move |this, _, cx| {
                            this.task_action(id.clone(), "scheduledTasks.runNow", json!({"id": id}), cx)
                        }),
                    )
                };
                let (id, title) = (id.clone(), title.clone());
                let delete = item(
                    "delete-task",
                    super::providers::layout::trash_2(),
                    kit::jsx_ctx("Delete", "verb, delete the scheduled task"),
                    Rc::new(move |this, window, cx| this.confirm_delete(id.clone(), title.clone(), window, cx)),
                );
                popup::menu(cx)
                    .child(edit)
                    .child(second)
                    .child(popup::separator(cx))
                    .child(delete)
            })
            .into_any_element()
    }
}

/// `ScheduledTaskRowsSkeleton`: two rows of muted pills, held still (no shimmer, which would
/// repaint every frame).
fn skeleton_rows(cx: &App) -> AnyElement {
    let theme = cx.theme();
    let fill = theme.muted_foreground.opacity(0.15);
    let pill = |w: Option<f32>, h: f32| {
        div()
            .h(px(h))
            .rounded_full()
            .bg(fill)
            .map(|d| match w {
                Some(w) => d.w(px(w)),
                None => d.w_full().max_w(px(384.)),
            })
    };
    let divider = theme.border.opacity(0.5);
    v_flex()
        .children((0..2).map(|index| {
            h_flex()
                .when(index > 0, |d| d.border_t_1().border_color(divider))
                .justify_between()
                .gap_3()
                .px_4()
                .py_3()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .child(pill(Some(160.), 16.))
                        .child(pill(None, 12.))
                        .child(pill(Some(192.), 12.)),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .child(pill(Some(36.), 20.))
                        .child(div().size(px(28.)).rounded(px(4.)).bg(fill)),
                )
        }))
        .into_any_element()
}
