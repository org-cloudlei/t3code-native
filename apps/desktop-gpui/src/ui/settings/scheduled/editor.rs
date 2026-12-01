//! `ScheduledTaskEditorDialog` and `ScheduledTaskEditorForm`: a task's name, destination,
//! project, workspace, prompt, model and schedule. The form owns its draft so a keystroke
//! re-renders the dialog, not the settings page under it.

use super::logic::{
    self, Draft, FilterDraft, FilterOp, ScheduleMode, ThreadMode, WorkspaceMode,
};
use crate::i18n::intl;
use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use crate::model::str_field;
use crate::model::toast::Toast;
use crate::model::vcs::{EnvMode, VcsRef, trigger_label};
use crate::state::{Connection, Stores};
use crate::ui::dialog::{self, Variant};
use crate::ui::popup;
use crate::ui::settings::form;
use crate::ui::settings::kit;
use crate::ui::widgets::{Typography, lucide, tip};
use chrono::{Datelike, NaiveDate};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::{TimeField, TimeFieldState, TimeSegment};
use gpui_kit::component::input::{self, Input, InputEvent, InputState, TextareaState};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use std::rc::Rc;

/// The settings stream the list renders from; the form reads the live task from it too.
pub const STREAM_KEY: &str = "settings:scheduled-tasks";

/// (name, isDefault) for each ref of the selected project.
type RefNames = Vec<(String, bool)>;

pub enum EditorEvent {
    Close,
}

struct FilterRow {
    id: u64,
    op: FilterOp,
    path: Entity<InputState>,
    value: Entity<InputState>,
}

pub struct TaskEditor {
    stores: Stores,
    view: WeakEntity<Self>,
    pub focus: FocusHandle,
    confirm: Option<dialog::Confirm>,
    confirm_focus: FocusHandle,
    task: Option<Value>,
    draft: Draft,
    tz: TimeZone,
    saving: bool,
    /// Set before the save goes out, and kept after a create succeeds, so a second click
    /// cannot save twice.
    submitted: bool,
    title: Entity<InputState>,
    prompt: Entity<TextareaState>,
    checkout: Entity<InputState>,
    interval: Entity<InputState>,
    time: Entity<TimeFieldState>,
    run_time: Entity<TimeFieldState>,
    run_date: Option<NaiveDate>,
    run_month: NaiveDate,
    max_age: Entity<InputState>,
    replay_key: Entity<InputState>,
    coalesce_key: Entity<InputState>,
    coalesce_window: Entity<InputState>,
    signature_header: Entity<InputState>,
    signature_prefix: Entity<InputState>,
    signature_secret: Entity<InputState>,
    filters: Vec<FilterRow>,
    thread_query: Entity<InputState>,
    branch_query: Entity<InputState>,
    /// The picker's refs for (cwd, query); the automatic base reads the unfiltered list.
    refs: Option<(String, String, Result<Vec<VcsRef>, String>)>,
    refs_seq: u64,
    automatic_refs: Option<(String, Option<RefNames>)>,
    rotating: bool,
    copied: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for TaskEditor {}

fn time_of(text: &str) -> jiff::civil::Time {
    let (hour, minute) = text.split_once(':').unwrap_or(("9", "0"));
    jiff::civil::Time::new(
        hour.parse().unwrap_or(9),
        minute.parse().unwrap_or(0),
        0,
        0,
    )
    .unwrap_or(jiff::civil::Time::midnight())
}

impl TaskEditor {
    pub fn new(task: Option<Value>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let tz = TimeZone::system();
        let draft = match &task {
            Some(task) => logic::task_to_draft(task, &tz),
            None => Draft {
                project_id: default_project(&stores, cx),
                ..Draft::default()
            },
        };
        let text = |value: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            let (value, placeholder) = (value.to_owned(), placeholder.to_owned());
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        };
        let title = text(&draft.title, &t("e.g. Check for Sentry issues"), window, cx);
        let prompt = {
            let value = draft.prompt.clone();
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(3, 12)
                    .placeholder(t("What should the agent do each time this runs?"))
                    .default_value(value)
            })
        };
        let checkout = text(&draft.existing_worktree_path, "/path/to/checkout", window, cx);
        let interval = text(&draft.interval_minutes, "", window, cx);
        let cycle = crate::ui::widgets::time_input_cycle();
        let time = {
            let clock = time_of(&draft.time_of_day);
            cx.new(|cx| {
                let mut state = TimeFieldState::new(window, cx).hour_cycle(cycle);
                state.set_time(clock, window, cx);
                state
            })
        };
        let civil_run_at = draft
            .run_at
            .parse::<jiff::civil::DateTime>()
            .ok();
        let run_time = {
            let clock = civil_run_at
                .map(|at| at.time())
                .unwrap_or(jiff::civil::Time::midnight());
            cx.new(|cx| {
                let mut state = TimeFieldState::new(window, cx).hour_cycle(cycle);
                state.set_time(clock, window, cx);
                state
            })
        };
        let run_date = civil_run_at.and_then(|at| {
            NaiveDate::from_ymd_opt(at.year() as i32, at.month() as u32, at.day() as u32)
        });
        let max_age = text(&draft.max_delivery_age_minutes, &t("Run every request"), window, cx);
        let replay_key = text(&draft.replay_key, "{{headers.delivery-id}}", window, cx);
        let coalesce_key = text(&draft.coalesce_key, "{{body.id}}", window, cx);
        let coalesce_window = text(&draft.coalesce_window_seconds, "120", window, cx);
        let signature_header = text(&draft.signature_header, "", window, cx);
        let signature_prefix = text(&draft.signature_prefix, &t("None"), window, cx);
        let has_secret = task
            .as_ref()
            .and_then(|t| t.pointer("/webhook/hasSecret"))
            .and_then(Value::as_bool)
            == Some(true);
        let signature_secret = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(if has_secret { t("Unchanged") } else { t("Shared secret") })
        });
        let thread_query = text("", &t("Search all threads..."), window, cx);
        let branch_query = text("", &t("Search refs..."), window, cx);
        let mut subscriptions = vec![
            cx.subscribe(&interval, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            cx.subscribe(&thread_query, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            cx.subscribe(&branch_query, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.load_refs(cx);
                }
            }),
            cx.observe(&stores.streams, |_, _, cx| cx.notify()),
            cx.observe(&stores.shell, |_, _, cx| cx.notify()),
            cx.observe(&stores.config, |_, _, cx| cx.notify()),
        ];
        subscriptions.push(cx.subscribe_in(
            &title,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.submit(window, cx);
                }
            },
        ));
        let today = chrono::Local::now().date_naive();
        let mut editor = Self {
            stores,
            view: cx.entity().downgrade(),
            focus: cx.focus_handle(),
            confirm: None,
            confirm_focus: cx.focus_handle(),
            filters: Vec::new(),
            task,
            tz,
            saving: false,
            submitted: false,
            title,
            prompt,
            checkout,
            interval,
            time,
            run_time,
            run_month: run_date.unwrap_or(today),
            run_date,
            max_age,
            replay_key,
            coalesce_key,
            coalesce_window,
            signature_header,
            signature_prefix,
            signature_secret,
            thread_query,
            branch_query,
            refs: None,
            refs_seq: 0,
            automatic_refs: None,
            rotating: false,
            copied: false,
            _subscriptions: subscriptions,
            draft,
        };
        let filters = editor.draft.filters.clone();
        editor.filters = filters.iter().map(|f| editor.filter_row(f, window, cx)).collect();
        editor
    }

    fn filter_row(&self, filter: &FilterDraft, window: &mut Window, cx: &mut Context<Self>) -> FilterRow {
        let (path, value) = (filter.path.clone(), filter.value.clone());
        FilterRow {
            id: filter.id,
            op: filter.op,
            path: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("body.action")
                    .default_value(path)
            }),
            value: cx.new(|cx| InputState::new(window, cx).default_value(value)),
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            cx.emit(EditorEvent::Close);
        }
    }

    fn tasks<'a>(&self, cx: &'a App) -> Option<&'a Value> {
        self.stores.streams.read(cx).items.get(STREAM_KEY)
    }

    fn connected(&self, cx: &App) -> bool {
        self.stores.shell.read(cx).connection == Connection::Connected
    }

    /// The edited task as the list has it now; `None` once it is gone.
    fn live_task(&self, cx: &App) -> Option<Value> {
        match self.tasks(cx).and_then(|t| t.get("tasks")).and_then(Value::as_array) {
            Some(tasks) => tasks
                .iter()
                .find(|t| self.draft.editing_id.as_deref().is_some_and(|id| str_field(t, "id") == Some(id)))
                .cloned(),
            None => self.task.clone(),
        }
    }

    fn editing_missing(&self, cx: &App) -> bool {
        self.draft.editing_id.is_some()
            && self.tasks(cx).and_then(|t| t.get("tasks")).is_some()
            && self.live_task(cx).is_none()
    }

    /// The text fields' values, read into the draft.
    fn collected(&self, cx: &App) -> Draft {
        let text = |state: &Entity<InputState>| state.read(cx).value().to_string();
        let mut draft = self.draft.clone();
        draft.title = text(&self.title);
        draft.prompt = self.prompt.read(cx).value().to_string();
        draft.existing_worktree_path = text(&self.checkout);
        draft.interval_minutes = text(&self.interval);
        let time = self.time.read(cx).time();
        draft.time_of_day = format!("{:02}:{:02}", time.hour(), time.minute());
        draft.run_at = self
            .run_date
            .map(|date| {
                let time = self.run_time.read(cx).time();
                format!("{}T{:02}:{:02}", date.format("%Y-%m-%d"), time.hour(), time.minute())
            })
            .unwrap_or_default();
        draft.max_delivery_age_minutes = text(&self.max_age);
        draft.replay_key = text(&self.replay_key);
        draft.coalesce_key = text(&self.coalesce_key);
        draft.coalesce_window_seconds = text(&self.coalesce_window);
        draft.signature_header = text(&self.signature_header);
        draft.signature_prefix = text(&self.signature_prefix);
        draft.signature_secret = text(&self.signature_secret);
        draft.filters = self
            .filters
            .iter()
            .map(|row| FilterDraft {
                id: row.id,
                op: row.op,
                path: text(&row.path),
                value: text(&row.value),
            })
            .collect();
        draft
    }

    fn projects<'a>(&self, cx: &'a App) -> Vec<&'a crate::model::shell::Project> {
        let shell = &self.stores.shell.read(cx).shell;
        let main = shell.main.clone();
        let mut projects: Vec<&crate::model::shell::Project> = shell
            .projects
            .iter()
            .filter(|p| p.environment_id == main)
            .filter(|p| {
                p.archived_at.is_none()
                    || p.id == self.draft.project_id
                    || self
                        .task
                        .as_ref()
                        .is_some_and(|t| str_field(t, "projectId") == Some(p.id.as_str()))
            })
            .collect();
        projects.sort_by_key(|p| p.pinned_at.is_none());
        projects
    }

    fn selected_project<'a>(&self, cx: &'a App) -> Option<&'a crate::model::shell::Project> {
        let projects = self.projects(cx);
        if self.draft.project_id.is_empty() {
            projects.first().copied()
        } else {
            projects.into_iter().find(|p| p.id == self.draft.project_id)
        }
    }

    fn selected_project_id(&self, cx: &App) -> String {
        self.selected_project(cx).map(|p| p.id.clone()).unwrap_or_default()
    }

    fn automatic_base(&self) -> bool {
        self.draft.workspace_mode == WorkspaceMode::Worktree && self.draft.base_ref.trim().is_empty()
    }

    /// Loads the refs the automatic base resolves from, once per project.
    fn ensure_automatic_refs(&mut self, cx: &mut Context<Self>) {
        if !self.automatic_base() {
            return;
        }
        let Some(cwd) = self.selected_project(cx).map(|p| p.workspace_root.clone()) else {
            return;
        };
        if self.automatic_refs.as_ref().is_some_and(|(at, _)| *at == cwd) {
            return;
        }
        self.automatic_refs = Some((cwd.clone(), None));
        let reply = self
            .stores
            .client
            .call_with_reply("vcs.listRefs", json!({"cwd": cwd, "limit": 100}));
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                if this.automatic_refs.as_ref().is_some_and(|(at, _)| *at == cwd) {
                    let refs = match result {
                        Ok(Ok(value)) => refs_of(&value)
                            .into_iter()
                            .map(|r| (r.name, r.is_default))
                            .collect(),
                        // A failed lookup falls back to `main`.
                        _ => Vec::new(),
                    };
                    this.automatic_refs = Some((cwd, Some(refs)));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn automatic_loading(&self, cx: &App) -> bool {
        self.automatic_base()
            && self.selected_project(cx).is_some_and(|p| {
                !matches!(&self.automatic_refs, Some((at, Some(_))) if *at == p.workspace_root)
            })
    }

    fn worktree_base_ref(&self) -> String {
        let refs = self
            .automatic_refs
            .as_ref()
            .and_then(|(_, refs)| refs.clone())
            .unwrap_or_default();
        logic::worktree_base_ref(&self.draft.base_ref, &refs)
    }

    fn load_refs(&mut self, cx: &mut Context<Self>) {
        let Some(cwd) = self.selected_project(cx).map(|p| p.workspace_root.clone()) else {
            return;
        };
        let query = self.branch_query.read(cx).value().trim().to_owned();
        self.refs_seq += 1;
        let seq = self.refs_seq;
        let mut input = json!({"cwd": cwd, "limit": 100});
        if !query.is_empty() {
            input["query"] = json!(query);
        }
        let reply = self.stores.client.call_with_reply("vcs.listRefs", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                if this.refs_seq != seq {
                    return;
                }
                let refs = match result {
                    Ok(Ok(value)) => Ok(refs_of(&value)),
                    Ok(Err(error)) => Err(crate::model::vcs::error_message(&error)),
                    Err(_) => Err(t("Failed to load refs.")),
                };
                this.refs = Some((cwd, query, refs));
                cx.notify();
            });
        })
        .detach();
    }

    fn report(&self, title: impl Into<SharedString>, description: impl Into<SharedString>, cx: &mut App) {
        let description: SharedString = description.into();
        self.stores
            .show_toast(Toast::error(title).error_description(description.to_string()), cx);
    }

    fn offers_once(&self, cx: &App) -> bool {
        self.stores.config.read(cx).config.capability("oneTimeSchedules")
            || self
                .task
                .as_ref()
                .and_then(|t| t.pointer("/schedule/type"))
                .and_then(Value::as_str)
                == Some("once")
    }

    fn offers_thread_modes(&self, cx: &App) -> bool {
        self.stores
            .config
            .read(cx)
            .config
            .capability("scheduledTaskThreadModes")
    }

    /// `managedCapabilityDenial(policy, "webhookTasks")`.
    fn webhook_denial(&self, cx: &App) -> Option<String> {
        let raw = &self.stores.config.read(cx).config.raw;
        (raw.pointer("/managedPolicy/limits/webhookTasks") == Some(&json!(false))).then(|| {
            let organization = raw
                .pointer("/managedPolicy/organization")
                .and_then(Value::as_str)
                .unwrap_or("Your organization");
            t_with("{organization}'s policy does not allow webhook tasks.", &[("organization", organization)])
        })
    }

    /// The selection a save sends: the draft's while its provider is enabled, else the default.
    fn active_selection(&self, cx: &App) -> Option<Value> {
        let config = &self.stores.config.read(cx).config;
        if let Some(selection) = &self.draft.model_selection
            && config
                .provider(str_field(selection, "instanceId").unwrap_or_default())
                .is_some_and(|p| p.enabled)
        {
            return Some(selection.clone());
        }
        let entries: Vec<logic::Entry> = config
            .providers
            .iter()
            .map(|p| logic::Entry {
                instance_id: &p.instance_id,
                ready: p.enabled
                    && p.installed
                    && p.is_available
                    && p.raw.pointer("/auth/status").and_then(Value::as_str) != Some("unauthenticated"),
                models: p
                    .models
                    .iter()
                    .map(|m| (m.slug.as_str(), m.is_default, m.is_legacy))
                    .collect(),
            })
            .collect();
        let project = self.selected_project(cx);
        logic::default_model(
            project.and_then(|p| p.default_model_selection.as_ref()),
            config.settings.get("defaultModelSelection").filter(|v| !v.is_null()),
            &entries,
        )
    }

    fn submit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.submitted
            || self.saving
            || self.editing_missing(cx)
            || !self.connected(cx)
            || self.tasks(cx).is_none()
            || self.automatic_loading(cx)
        {
            return;
        }
        let draft = self.collected(cx);
        let project_id = self.selected_project_id(cx);
        let selection = self.active_selection(cx);
        let Some(selection) = selection.filter(|_| {
            !draft.title.trim().is_empty() && !draft.prompt.trim().is_empty() && !project_id.is_empty()
        }) else {
            self.report(t("Scheduled task is incomplete"), t("Add a title, prompt, project, and model."), cx);
            return;
        };
        if draft.schedule_mode == ScheduleMode::Webhook
            && let Err(error) = logic::parse_filters(&draft.filters)
        {
            self.report(t("Invalid filter"), error, cx);
            return;
        }
        let Some(schedule) = logic::schedule_from_draft(&draft, &self.tz) else {
            for (title, description) in logic::schedule_errors(&draft, &self.tz) {
                self.report(title, description, cx);
            }
            return;
        };
        let live = self.live_task(cx);
        let stored_secret = live.as_ref().is_some_and(|t| {
            t.pointer("/schedule/type").and_then(Value::as_str) == Some("webhook")
                && t.pointer("/webhook/hasSecret").and_then(Value::as_bool) == Some(true)
        });
        if schedule["type"] == "webhook"
            && schedule["signature"].is_object()
            && (str_field(&schedule["signature"], "header").unwrap_or_default().is_empty()
                || (schedule["signature"].get("secret").is_none() && !stored_secret))
        {
            self.report(t("Signing secret is required"), t("Enter the signature header and secret."), cx);
            return;
        }
        if schedule["type"] == "interval"
            && schedule["everyMs"]
                .as_f64()
                .is_none_or(|ms| ms.fract() != 0. || ms < logic::MIN_INTERVAL_MS as f64 || ms > 9.0e15)
        {
            self.report(t("Invalid interval"), t("Enter an interval of at least one minute."), cx);
            return;
        }
        if schedule["type"] == "once" && !self.offers_once(cx) {
            self.report(
                t("Once is not available here"),
                t("This environment runs an older T3 Code. Update it to schedule a one-time task, or pick another schedule."),
                cx,
            );
            return;
        }
        if draft.workspace_mode == WorkspaceMode::ExistingWorktree
            && draft.existing_worktree_path.trim().is_empty()
        {
            self.report(t("Checkout path is required"), t("Enter the path of the checkout to run in."), cx);
            return;
        }
        let workspace = match draft.workspace_mode {
            WorkspaceMode::Root => json!({"type": "root"}),
            WorkspaceMode::ExistingWorktree => json!({
                "type": "existing_worktree",
                "worktreePath": draft.existing_worktree_path.trim(),
            }),
            WorkspaceMode::Worktree => json!({
                "type": "worktree",
                "baseRef": self.worktree_base_ref(),
                "startFromOrigin": draft.start_from_origin,
            }),
        };
        let ceiling = self
            .stores
            .config
            .read(cx)
            .config
            .raw
            .pointer("/managedPolicy/limits/maxRuntimeMode")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let mut input = json!({
            "title": draft.title.trim(),
            "prompt": draft.prompt.trim(),
            "enabled": draft.enabled,
            "schedule": schedule,
            "projectId": project_id,
            "threadId": if draft.thread_id.is_empty() { Value::Null } else { json!(draft.thread_id) },
            "workspaceStrategy": workspace,
            "modelSelection": selection,
            // Tasks have no mode picker; a mode above the ceiling would fail every run.
            "runtimeMode": logic::clamp_runtime_mode(&draft.runtime_mode, ceiling.as_deref()),
            "interactionMode": draft.interaction_mode,
            "creationSource": "web",
        });
        if let Some(id) = &draft.editing_id {
            input["id"] = json!(id);
            input["requireExisting"] = json!(true);
        }
        if draft.thread_id.is_empty() && !draft.saved_thread_id.is_empty() {
            input["unbindThread"] = json!(true);
        }
        if self.offers_thread_modes(cx) {
            input["threadMode"] = json!(draft.thread_mode.as_str());
        }
        self.submitted = true;
        self.saving = true;
        cx.notify();
        let reply = self.stores.client.call_with_reply("scheduledTasks.upsert", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err(t("Not connected")));
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(_) => cx.emit(EditorEvent::Close),
                    Err(error) => {
                        this.submitted = false;
                        this.report(
                            t("Could not save scheduled task"),
                            crate::model::vcs::error_message(&error),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_draft(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        let refresh = draft.project_id != self.draft.project_id;
        if draft.existing_worktree_path != self.draft.existing_worktree_path {
            let path = draft.existing_worktree_path.clone();
            self.checkout
                .update(cx, |state, cx| state.set_value(path, window, cx));
        }
        self.draft = draft;
        if refresh {
            self.refs = None;
        }
        self.ensure_automatic_refs(cx);
        cx.notify();
    }

    fn set_schedule_mode(&mut self, mode: ScheduleMode, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.schedule_mode = mode;
        if mode == ScheduleMode::Once && self.run_date.is_none() {
            // The next whole hour; the saved instant keeps a repeated hour exact.
            let now = jiff::Timestamp::now().as_millisecond();
            let next = (now + 3_599_999) / 3_600_000 * 3_600_000;
            if let Ok(at) = jiff::Timestamp::from_millisecond(next) {
                let local = self.tz.to_datetime(at);
                self.run_date =
                    NaiveDate::from_ymd_opt(local.year() as i32, local.month() as u32, local.day() as u32);
                if let Some(date) = self.run_date {
                    self.run_month = date;
                }
                self.run_time
                    .update(cx, |state, cx| state.set_time(local.time(), window, cx));
                self.draft.saved_run_at = logic::iso(at);
            }
        }
        if mode == ScheduleMode::Webhook && self.prompt.read(cx).value().trim().is_empty() {
            self.prompt.update(cx, |state, cx| {
                state.set_value(logic::DEFAULT_WEBHOOK_PROMPT, window, cx)
            });
        }
        cx.notify();
    }

    fn add_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filters.len() >= logic::MAX_FILTERS {
            return;
        }
        let row = self.filter_row(&logic::empty_filter(), window, cx);
        self.filters.push(row);
        cx.notify();
    }

    fn rotate(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        self.confirm = Some(dialog::Confirm {
            title: t("Rotate this webhook URL?").into(),
            description: Some(t("The current URL stops working.").into()),
            destructive: true,
            on_confirm: Rc::new(move |_, cx| {
                let _ = view.update(cx, |this, cx| this.rotate_now(id.clone(), cx));
            }),
        });
        self.confirm_focus.focus(window, cx);
        cx.notify();
    }

    fn rotate_now(&mut self, id: String, cx: &mut Context<Self>) {
        self.rotating = true;
        cx.notify();
        let reply = self
            .stores
            .client
            .call_with_reply("scheduledTasks.rotateWebhookToken", json!({"id": id}));
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err(t("Not connected")));
            let _ = this.update(cx, |this, cx| {
                this.rotating = false;
                if let Err(error) = result {
                    this.report(
                        t("Could not rotate webhook URL"),
                        crate::model::vcs::error_message(&error),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn refs_of(value: &Value) -> Vec<VcsRef> {
    value
        .get("refs")
        .and_then(Value::as_array)
        .map(|refs| refs.iter().filter_map(VcsRef::parse).collect())
        .unwrap_or_default()
}

fn default_project(stores: &Stores, cx: &App) -> String {
    let shell = &stores.shell.read(cx).shell;
    logic::default_project_id(
        shell
            .projects
            .iter()
            .filter(|p| p.environment_id == shell.main)
            .map(|p| (p.id.as_str(), p.pinned_at.is_some(), p.archived_at.is_some())),
        false,
    )
}

/// `NEW_THREAD_DESTINATION`: thread ids are trimmed, so the space keeps it from matching one.
const NEW_THREAD: &str = " new-thread";

impl TaskEditor {
    fn render_destination(&self, enabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let draft = &self.draft;
        let shell = &self.stores.shell.read(cx).shell;
        let project_id = self.selected_project_id(cx);
        let bound = (!draft.thread_id.is_empty()).then(|| draft.thread_id.clone());
        let current_label = match &bound {
            Some(id) => shell
                .thread(id)
                .map(|t| t.title.trim().to_owned())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| t_with("Thread {id}", &[("id", id)])),
            None if draft.thread_mode == ThreadMode::NewThread => t("New thread each run"),
            None => t("Started by the first run"),
        };
        let modes = self.offers_thread_modes(cx);
        let view = cx.entity().downgrade();
        let mode_select = modes.then(|| {
            let view = view.clone();
            form::select(
                "scheduled-task-destination",
                ThreadMode::ALL
                    .iter()
                    .map(|m| (SharedString::from(m.as_str()), SharedString::from(t(m.label()))))
                    .collect(),
                draft.thread_mode.as_str(),
                enabled,
                move |value, window, cx| {
                    let Some(mode) = ThreadMode::parse(&value) else {
                        return;
                    };
                    let _ = view.update(cx, |this, cx| {
                        let base = if mode == ThreadMode::NewThread {
                            logic::unbind_draft_from_thread(&this.draft)
                        } else {
                            this.draft.clone()
                        };
                        this.set_draft(Draft { thread_mode: mode, ..base }, window, cx);
                    });
                },
                cx,
            )
        });
        let query = self.thread_query.read(cx).value().trim().to_lowercase();
        let main = shell.main.clone();
        let mut threads: Vec<&crate::model::shell::ThreadShell> = shell
            .threads
            .iter()
            .filter(|t| {
                t.environment_id == main
                    && t.project_id == project_id
                    && Some(&t.id) != bound.as_ref()
                    && t.is_listed()
                    && t.title.to_lowercase().contains(&query)
            })
            .collect();
        threads.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        let mut items: Vec<(String, String)> = Vec::new();
        if query.is_empty() {
            items.push((NEW_THREAD.into(), t("New thread each run")));
        }
        if let Some(id) = &bound
            && current_label.to_lowercase().contains(&query)
        {
            items.push((id.clone(), current_label.clone()));
        }
        items.extend(threads.iter().map(|thread| {
            (
                thread.id.clone(),
                if thread.title.is_empty() {
                    t("Untitled thread")
                } else {
                    thread.title.clone()
                },
            )
        }));
        let picks: Vec<(String, String)> = threads
            .iter()
            .map(|t| (t.id.clone(), t.project_id.clone()))
            .collect();
        let selected = bound.clone().unwrap_or_else(|| {
            if draft.thread_mode == ThreadMode::NewThread {
                NEW_THREAD.into()
            } else {
                String::new()
            }
        });
        let combobox = (!modes || draft.thread_mode != ThreadMode::NewThread).then(|| {
            let trigger = kit::outline_button("scheduled-task-destination-thread", None, "", enabled, cx)
                .w_full()
                .justify_between()
                .child(
                    lucide(Lucide::MessageSquare)
                        .size(px(14.))
                        .flex_none()
                        .text_color(theme.muted_foreground),
                )
                .child(div().flex_1().min_w_0().truncate().child(current_label.clone()))
                .child(
                    lucide(Lucide::ChevronDown)
                        .size(px(14.))
                        .flex_none()
                        .text_color(theme.muted_foreground),
                );
            if !enabled {
                return trigger.into_any_element();
            }
            let search = self.thread_query.clone();
            let search_focus = search.read(cx).focus_handle(cx);
            let items = Rc::new(items);
            let picks = Rc::new(picks);
            let view = view.clone();
            Popover::new("scheduled-task-destination-popover")
                .anchor(Anchor::TopLeft)
                .appearance(false)
                .track_focus(&search_focus)
                .trigger(popup::trigger(trigger))
                .trigger_style(StyleRefinement::default().w_full())
                .content(move |_, _, cx| {
                    let popover = cx.entity();
                    let theme = cx.theme().clone();
                    let list: Vec<AnyElement> = if items.is_empty() {
                        vec![div()
                            .py_6()
                            .text_center()
                            .tw_sm()
                            .text_color(theme.muted_foreground)
                            .child(jsx("No threads found."))
                            .into_any_element()]
                    } else {
                        items
                            .iter()
                            .enumerate()
                            .map(|(index, (value, label))| {
                                let (value, view, popover, picks) =
                                    (value.clone(), view.clone(), popover.clone(), picks.clone());
                                popup::item(SharedString::from(format!("thread-{index}")), cx)
                                    .when(*value == selected, |d| d.bg(theme.foreground.opacity(0.08)))
                                    .child(div().truncate().child(label.clone()))
                                    .on_click(move |_, window, cx| {
                                        popover.update(cx, |state, cx| state.dismiss(window, cx));
                                        let _ = view.update(cx, |this, cx| {
                                            this.thread_query
                                                .update(cx, |s, cx| s.set_value("", window, cx));
                                            if value == NEW_THREAD {
                                                let next = Draft {
                                                    thread_mode: ThreadMode::NewThread,
                                                    ..logic::unbind_draft_from_thread(&this.draft)
                                                };
                                                this.set_draft(next, window, cx);
                                            } else if let Some((id, project)) =
                                                picks.iter().find(|(id, _)| *id == value)
                                            {
                                                let next = logic::move_draft_to_thread(&this.draft, id, project);
                                                this.set_draft(next, window, cx);
                                            }
                                        });
                                    })
                                    .into_any_element()
                            })
                            .collect()
                    };
                    popup::surface(cx)
                        .w(px(320.))
                        .child(
                            h_flex()
                                .h(px(36.))
                                .px_3()
                                .gap_2()
                                .border_b_1()
                                .border_color(theme.border.opacity(0.6))
                                .child(lucide(Lucide::Search).size(px(14.)).text_color(theme.muted_foreground))
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&search).appearance(false).text_size(px(14.))),
                                ),
                        )
                        .child(
                            v_flex()
                                .id("scheduled-task-thread-list")
                                .max_h(px(288.))
                                .overflow_y_scroll()
                                .p_1()
                                .children(list),
                        )
                })
                .into_any_element()
        });
        let detail = match (draft.thread_mode, &bound) {
            (ThreadMode::NewThread, _) => t("Each run starts a new thread with the workspace and model below."),
            (ThreadMode::Continue, None) => t("The first run starts a thread with the workspace and model below. Later runs continue that conversation."),
            (ThreadMode::FreshSession, None) => t("The first run starts a thread with the workspace and model below. Later runs post there, each in a fresh session without earlier runs' context."),
            (ThreadMode::Continue, Some(_)) => t("Each run continues this conversation, in its workspace and with its current model."),
            (ThreadMode::FreshSession, Some(_)) => t("Each run starts a fresh session in this thread, without earlier runs' context."),
        };
        form::field(
            t("Destination"),
            None,
            v_flex()
                .gap_1p5()
                .children(mode_select)
                .children(combobox)
                .child(
                    v_flex()
                        .gap_1()
                        .child(form::muted(detail, cx))
                        .when(draft.thread_mode != ThreadMode::NewThread, |d| {
                            d.child(form::muted(jsx("Deleting the thread also deletes this task."), cx))
                        }),
                ),
            cx,
        )
        .into_any_element()
    }

    fn render_base_branch(&self, enabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let project = self.selected_project(cx);
        let cwd = project.map(|p| p.workspace_root.clone());
        let value = if self.automatic_loading(cx) {
            String::new()
        } else {
            self.worktree_base_ref()
        };
        let refs: Vec<VcsRef> = match (&self.refs, &cwd) {
            (Some((at, _, Ok(refs))), Some(cwd)) if at == cwd => refs.clone(),
            _ => Vec::new(),
        };
        let is_remote = refs.iter().find(|r| r.name == value).map(|r| r.is_remote);
        let label = trigger_label(
            EnvMode::Worktree,
            None,
            (!value.is_empty()).then_some(value.as_str()),
            is_remote,
            self.draft.start_from_origin,
        );
        let enabled = enabled && cwd.is_some();
        let trigger = kit::outline_button("scheduled-task-base-ref", None, "", enabled, cx)
            .w_full()
            .justify_between()
            .child(
                lucide(Lucide::GitBranch)
                    .size(px(14.))
                    .flex_none()
                    .text_color(theme.muted_foreground),
            )
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(
                lucide(Lucide::ChevronDown)
                    .size(px(14.))
                    .flex_none()
                    .text_color(theme.muted_foreground),
            );
        if !enabled {
            return trigger.into_any_element();
        }
        let status = match &self.refs {
            Some((at, _, Err(error))) if Some(at) == cwd.as_ref() => Some(error.clone()),
            Some((at, _, _)) if Some(at) == cwd.as_ref() => None,
            _ => Some(t("Loading refs...")),
        };
        let view = cx.entity().downgrade();
        let search = self.branch_query.clone();
        let search_focus = search.read(cx).focus_handle(cx);
        let refs = Rc::new(refs);
        let origin = self.draft.start_from_origin;
        let trigger = trigger.on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.load_refs(cx)),
        );
        Popover::new("scheduled-task-base-ref-popover")
            .anchor(Anchor::TopLeft)
            .appearance(false)
            .track_focus(&search_focus)
            .trigger(popup::trigger(trigger))
            .trigger_style(StyleRefinement::default().w_full())
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let theme = cx.theme().clone();
                let rows = refs.iter().enumerate().map(|(index, r)| {
                    let (name, view, popover) = (r.name.clone(), view.clone(), popover.clone());
                    popup::item(SharedString::from(format!("ref-{index}")), cx)
                        .when(r.name == value, |d| d.bg(theme.foreground.opacity(0.08)))
                        .child(div().flex_1().min_w_0().truncate().child(r.name.clone()))
                        .when(r.is_default, |d| {
                            d.child(div().tw_xs().text_color(theme.muted_foreground).child("default"))
                        })
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            let _ = view.update(cx, |this, cx| {
                                this.draft.base_ref = name.clone();
                                this.branch_query.update(cx, |s, cx| s.set_value("", window, cx));
                                cx.notify();
                            });
                        })
                });
                let toggle_view = view.clone();
                popup::surface(cx)
                    .w(px(320.))
                    .child(
                        h_flex()
                            .h(px(36.))
                            .px_3()
                            .gap_2()
                            .border_b_1()
                            .border_color(theme.border.opacity(0.6))
                            .child(lucide(Lucide::Search).size(px(14.)).text_color(theme.muted_foreground))
                            .child(
                                div()
                                    .flex_1()
                                    .child(Input::new(&search).appearance(false).text_size(px(14.))),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("scheduled-task-ref-list")
                            .max_h(px(260.))
                            .overflow_y_scroll()
                            .p_1()
                            .children(rows),
                    )
                    .children(status.clone().map(|text| {
                        div()
                            .px_3()
                            .py_2()
                            .tw_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.muted_foreground)
                            .child(text)
                    }))
                    .child(
                        h_flex()
                            .id("scheduled-task-origin")
                            .justify_between()
                            .gap_3()
                            .px_3()
                            .py_2()
                            .border_t_1()
                            .border_color(theme.border.opacity(0.6))
                            .tw_xs()
                            .cursor_pointer()
                            .tooltip(tip(
                                t("Uses the latest commit of the base branch’s tracked remote branch, even if its name differs. Otherwise uses the same-named branch on origin. Uses your local branch if that remote branch is missing."),
                            ))
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .gap_1p5()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.muted_foreground)
                                    .child(lucide(Lucide::RefreshCw).size_3().flex_none())
                                    .child(div().truncate().child(t("Start from remote"))),
                            )
                            .child(kit::switch("scheduled-task-origin-switch", origin, true, {
                                let view = toggle_view.clone();
                                move |checked, _, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.draft.start_from_origin = checked;
                                        cx.notify();
                                    });
                                }
                            }, cx)),
                    )
            })
            .into_any_element()
    }

    fn render_webhook(&self, live: Option<&Value>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let view = cx.entity().downgrade();
        let endpoint = live.and_then(|t| t.get("webhook")).filter(|e| e.is_object());
        let url_field: AnyElement = match (live, endpoint) {
            (Some(task), Some(endpoint)) => {
                let base = crate::backend::http_base();
                let (address, copyable, note) = logic::webhook_address(endpoint, base.as_deref());
                let id = str_field(task, "id").unwrap_or_default().to_owned();
                let copy = {
                    let (view, address) = (view.clone(), address.clone());
                    kit::outline_button(
                        "webhook-copy",
                        Some(Lucide::Copy),
                        if self.copied { t("Copied") } else { t("Copy") },
                        copyable,
                        cx,
                    )
                    .when(copyable, |b| {
                        b.on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(address.clone()));
                            let _ = view.update(cx, |this, cx| {
                                this.copied = true;
                                cx.notify();
                            });
                        })
                    })
                };
                let rotate = {
                    let view = view.clone();
                    let enabled = !self.rotating;
                    kit::outline_button("webhook-rotate", None, jsx("Rotate"), enabled, cx).when(enabled, |b| {
                        b.on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| this.rotate(id.clone(), window, cx));
                        })
                    })
                };
                v_flex()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(form::readonly(address, cx)))
                            .child(copy)
                            .child(rotate),
                    )
                    .children(note.map(|note| form::note(t(note), cx)))
                    .into_any_element()
            }
            _ => form::muted(jsx("The URL appears after you save."), cx).into_any_element(),
        };
        let filters = self.filters.iter().enumerate().map(|(index, row)| {
            let number = index + 1;
            let remove = {
                let (view, id) = (view.clone(), row.id);
                form::ghost_icon(
                    SharedString::from(format!("remove-filter-{id}")),
                    crate::ui::settings::providers::layout::trash_2(),
                    cx,
                )
                .tooltip(tip(t_with("Remove filter {number}", &[("number", &number.to_string())])))
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.filters.retain(|row| row.id != id);
                        cx.notify();
                    });
                })
            };
            let op = {
                let (view, id) = (view.clone(), row.id);
                form::select(
                    SharedString::from(format!("filter-op-{id}")),
                    FilterOp::ALL
                        .iter()
                        .map(|op| (SharedString::from(op.as_str()), SharedString::from(t(op.label()))))
                        .collect(),
                    row.op.as_str(),
                    true,
                    move |value, _, cx| {
                        let Some(op) = FilterOp::parse(&value) else {
                            return;
                        };
                        let _ = view.update(cx, |this, cx| {
                            if let Some(row) = this.filters.iter_mut().find(|r| r.id == id) {
                                row.op = op;
                            }
                            cx.notify();
                        });
                    },
                    cx,
                )
            };
            v_flex()
                .gap_2()
                .pt_1()
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(form::input(&row.path, cx)))
                        .child(remove),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().w(px(176.)).flex_none().child(op))
                        .when(row.op != FilterOp::Exists, |d| {
                            d.child(div().flex_1().min_w_0().child(form::input(&row.value, cx)))
                        }),
                )
                .into_any_element()
        });
        let add_filter = {
            let view = view.clone();
            let enabled = self.filters.len() < logic::MAX_FILTERS;
            kit::outline_button("add-filter", Some(Lucide::Plus), jsx("Add filter"), enabled, cx).when(
                enabled,
                |b| {
                    b.on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.add_filter(window, cx));
                    })
                },
            )
        };
        let has_secret = live.is_some_and(|t| {
            t.pointer("/schedule/type").and_then(Value::as_str) == Some("webhook")
                && t.pointer("/webhook/hasSecret").and_then(Value::as_bool) == Some(true)
        });
        let _ = has_secret;
        let signature_switch = {
            let view = view.clone();
            kit::switch(
                "scheduled-task-signature",
                self.draft.signature_enabled,
                true,
                move |checked, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.draft.signature_enabled = checked;
                        cx.notify();
                    });
                },
                cx,
            )
        };
        let encoding = {
            let view = view.clone();
            form::select(
                "scheduled-task-signature-encoding",
                vec![("hex".into(), "hex".into()), ("base64".into(), "base64".into())],
                &self.draft.signature_encoding,
                true,
                move |value, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.draft.signature_encoding =
                            if value.as_ref() == "base64" { "base64" } else { "hex" }.into();
                        cx.notify();
                    });
                },
                cx,
            )
        };
        let _ = &theme;
        v_flex()
            .gap_4()
            .child(url_field)
            .child(form::note(
                t_with(
                    "Each request runs the prompt. Use {bodyPath}, {headerName}, {queryName}, {body} or {request} in the prompt; only what it names reaches the agent.",
                    &[
                        ("bodyPath", "{{body.path}}"),
                        ("headerName", "{{headers.name}}"),
                        ("queryName", "{{query.name}}"),
                        ("body", "{{body}}"),
                        ("request", "{{request}}"),
                    ],
                ),
                cx,
            ))
            .child(form::field(
                t("Skip requests older than"),
                Some(&t("minutes, optional")),
                form::input(&self.max_age, cx),
                cx,
            ))
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .gap_1()
                                    .child(form::label(jsx("Filters"), None, cx))
                                    .child(form::muted(
                                        jsx("Run only when every filter matches. Other requests are logged as filtered. Separate “is one of” values with commas; a value can't contain a comma."),
                                        cx,
                                    )),
                            )
                            .child(add_filter),
                    )
                    .children(filters),
            )
            .child(form::field(
                t("Duplicate request key"),
                Some(&t("template, optional")),
                form::input(&self.replay_key, cx),
                cx,
            ))
            .child(form::note(jsx("Requests with the same key run only once within 7 days."), cx))
            .child(form::field(
                t("Coalesce key"),
                Some(&t("template, optional")),
                form::input(&self.coalesce_key, cx),
                cx,
            ))
            .child(form::field(
                t("Coalesce window"),
                Some(&t("seconds, 10–3600")),
                form::input(&self.coalesce_window, cx),
                cx,
            ))
            .child(form::note(
                jsx("Coalescing runs the latest payload once when the window from the first delivery closes. Empty keys run normally."),
                cx,
            ))
            .child(form::switch_row(
                jsx("Require signature"),
                jsx("Reject requests without a valid HMAC-SHA256 signature of the body."),
                signature_switch,
                cx,
            ))
            .when(self.draft.signature_enabled, |d| {
                d.child(
                    v_flex()
                        .gap_3()
                        .child(
                            h_flex()
                                .gap_3()
                                .child(div().flex_1().child(form::field(
                                    t("Header"),
                                    None,
                                    form::input(&self.signature_header, cx),
                                    cx,
                                )))
                                .child(div().flex_1().child(form::field(
                                    t("Prefix"),
                                    None,
                                    form::input(&self.signature_prefix, cx),
                                    cx,
                                ))),
                        )
                        .child(
                            h_flex()
                                .gap_3()
                                .child(div().flex_1().child(form::field(t("Encoding"), None, encoding, cx)))
                                .child(div().flex_1().child(form::field(
                                    t("Secret"),
                                    None,
                                    form::input(&self.signature_secret, cx),
                                    cx,
                                ))),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_calendar(&self, popover: Entity<PopoverState>, cx: &App) -> Div {
        let theme = cx.theme().clone();
        let view = self.view.clone();
        let month = self.run_month;
        let selected = self.run_date;
        let today = chrono::Local::now().date_naive();
        let cell = 32.;
        let nav = |id: &'static str, icon: Lucide, delta: i32| {
            let view = view.clone();
            let accent = theme.accent;
            div()
                .id(id)
                .size(px(cell))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(accent))
                .child(lucide(icon).size(px(16.)).opacity(0.8))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = view.update(cx, |this, cx| {
                        let index = this.run_month.year() * 12 + this.run_month.month0() as i32 + delta;
                        if let Some(next) =
                            NaiveDate::from_ymd_opt(index.div_euclid(12), index.rem_euclid(12) as u32 + 1, 1)
                        {
                            this.run_month = next;
                        }
                        cx.notify();
                    });
                })
        };
        let weekday = |label: String| {
            div()
                .size(px(cell))
                .flex()
                .items_center()
                .justify_center()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(label)
        };
        let mut grid = v_flex().child(h_flex().children((0..7).map(|day| weekday(weekday_short(day)))));
        for week in crate::model::snooze::calendar_weeks(month, chrono::Weekday::Sun) {
            let mut row = h_flex();
            for day in week {
                let outside = day.month() != month.month();
                let is_selected = Some(day) == selected;
                let accent = theme.accent;
                let (view, popover) = (view.clone(), popover.clone());
                row = row.child(
                    div()
                        .id(SharedString::from(format!("run-day-{day}")))
                        .size(px(cell))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .tw_sm()
                        .cursor_pointer()
                        .map(|b| {
                            if is_selected {
                                b.bg(theme.primary).text_color(theme.primary_foreground)
                            } else if outside {
                                b.text_color(theme.muted_foreground.opacity(0.72))
                                    .hover(move |s| s.bg(accent))
                            } else {
                                b.text_color(theme.foreground).hover(move |s| s.bg(accent))
                            }
                        })
                        .when(day == today && !is_selected, |b| b.font_weight(FontWeight::SEMIBOLD))
                        .child(day.day().to_string())
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            let _ = view.update(cx, |this, cx| {
                                this.run_date = Some(day);
                                this.run_month = day;
                                cx.notify();
                            });
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                        }),
                );
            }
            grid = grid.child(row);
        }
        popup::surface(cx).rounded(px(12.)).p_2().child(
            v_flex()
                .child(
                    h_flex()
                        .relative()
                        .h(px(cell))
                        .mb_1()
                        .justify_center()
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(intl::date(intl::DateStyle::MonthYear, month, crate::i18n::locale()))
                        .child(
                            h_flex()
                                .absolute()
                                .inset_0()
                                .justify_between()
                                .child(nav("run-month-previous", Lucide::ChevronLeft, -1))
                                .child(nav("run-month-next", Lucide::ChevronRight, 1)),
                        ),
                )
                .child(grid),
        )
    }

    fn time_field(&self, id: &'static str, state: &Entity<TimeFieldState>, width: f32, cx: &App) -> Div {
        let theme = cx.theme();
        let (selection, selection_text) = (theme.primary, theme.primary_foreground);
        form::frame(cx).w(px(width)).flex_none().child(
            h_flex()
                .h(px(30.))
                .px(px(11.))
                .tw_sm()
                .child(
                    TimeField::new(id, state)
                        .flex()
                        .flex_1()
                        .items_center()
                        .render_segment(move |segment, state, _, _| {
                            segment
                                .when(state.segment() == TimeSegment::Period, |s| s.ml_1())
                                .rounded(px(2.))
                                .when(state.is_selected(), |s| s.bg(selection).text_color(selection_text))
                                .into_any_element()
                        }),
                ),
        )
    }

    fn render_schedule_fields(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let view = cx.entity().downgrade();
        match self.draft.schedule_mode {
            ScheduleMode::Once => {
                let date_label = self
                    .run_date
                    .map(|d| d.format("%m/%d/%Y").to_string())
                    .unwrap_or_else(|| "mm/dd/yyyy".into());
                let this = cx.entity();
                let date = Popover::new("scheduled-task-run-date")
                    .appearance(false)
                    .anchor(Anchor::TopLeft)
                    .trigger(popup::trigger(
                        h_flex()
                            .id("scheduled-task-run-date-trigger")
                            .h(px(30.))
                            .px(px(11.))
                            .gap_2()
                            .cursor_pointer()
                            .tw_sm()
                            .child(date_label)
                            .child(lucide(Lucide::Calendar).size(px(14.)).text_color(theme.muted_foreground)),
                    ))
                    .content(move |_, _, cx| {
                        let popover = cx.entity();
                        this.read(cx).render_calendar(popover, cx)
                    });
                h_flex()
                    .gap_2()
                    .child(form::label(t("Run on"), None, cx))
                    .child(
                        form::frame(cx)
                            .w(px(224.))
                            .flex_none()
                            .child(
                                h_flex()
                                    .child(date)
                                    .child(div().flex_1().child(
                                        TimeField::new("scheduled-task-run-time", &self.run_time)
                                            .flex()
                                            .items_center()
                                            .tw_sm()
                                            .render_segment({
                                                let (selection, selection_text) =
                                                    (theme.primary, theme.primary_foreground);
                                                move |segment, state, _, _| {
                                                    segment
                                                        .when(state.segment() == TimeSegment::Period, |s| s.ml_1())
                                                        .rounded(px(2.))
                                                        .when(state.is_selected(), |s| {
                                                            s.bg(selection).text_color(selection_text)
                                                        })
                                                        .into_any_element()
                                                }
                                            }),
                                    )),
                            ),
                    )
                    .into_any_element()
            }
            ScheduleMode::Fixed => {
                let zone = logic::time_zone_label(
                    self.tasks(cx).and_then(|t| str_field(t, "timeZone")),
                    None,
                );
                const ORDER: [u8; 7] = [1, 2, 3, 4, 5, 6, 0];
                let days = ORDER
                    .iter()
                    .map(|day| {
                        let day = *day;
                        let view = view.clone();
                        let toggle: form::Action = Rc::new(move |_, cx| {
                            let _ = view.update(cx, |this, cx| {
                                let mut days = this.draft.weekdays.clone();
                                if !days.remove(&day) {
                                    days.insert(day);
                                }
                                if !days.is_empty() {
                                    this.draft.weekdays = days;
                                }
                                cx.notify();
                            });
                        });
                        (
                            SharedString::from(weekday_short(day)),
                            self.draft.weekdays.contains(&day),
                            toggle,
                        )
                    })
                    .collect();
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(form::label(jsx("Run at"), None, cx))
                            .child(self.time_field("scheduled-task-time", &self.time, 128., cx))
                            .children(zone.map(|zone| form::note(zone, cx)))
                            .child(form::note("on", cx)),
                    )
                    .child(form::joined_toggles(days, cx))
                    .into_any_element()
            }
            ScheduleMode::Interval => {
                let count = self.interval.read(cx).value().trim().parse::<f64>().unwrap_or(f64::NAN);
                h_flex()
                    .gap_2()
                    .child(form::label(jsx("Run every"), None, cx))
                    .child(div().w(px(96.)).flex_none().child(form::input(&self.interval, cx)))
                    .child(form::note(if count == 1. { "minute" } else { "minutes" }, cx))
                    .into_any_element()
            }
            ScheduleMode::Webhook => {
                let live = self.live_task(cx);
                self.render_webhook(live.as_ref(), cx)
            }
        }
    }
}

impl Render for TaskEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_automatic_refs(cx);
        let theme = cx.theme().clone();
        let connected = self.connected(cx);
        let saving = self.saving;
        let enabled = !saving;
        let editing = self.draft.editing_id.is_some();
        let missing = self.editing_missing(cx);
        let tasks_error = self.tasks(cx).and_then(|t| str_field(t, "error")).map(str::to_owned);
        let (environment_label, kind) = {
            let config = &self.stores.config.read(cx).config;
            (
                config.environment_label(),
                crate::environment::machine_kind(config.raw.get("environment"), Some(&config.settings)),
            )
        };
        let view = cx.entity().downgrade();
        let runs_on = form::select_with(
            "scheduled-task-environment",
            h_flex()
                .gap_2()
                .child(
                    super::super::panes::machine_icon(kind)
                        .size(px(16.))
                        .text_color(theme.muted_foreground),
                )
                .child(environment_label.clone()),
            vec![(SharedString::from("main"), SharedString::from(environment_label))],
            "main",
            self.task.is_none() && enabled,
            Rc::new(|_, _, _| {}),
            cx,
        );
        let projects = self.projects(cx);
        let selected_project = self.selected_project(cx).map(|p| (p.id.clone(), p.title.clone()));
        // A project that shares its name with another, here or on another environment, shows
        // its path under it.
        let all = &self.stores.shell.read(cx).shell.projects;
        let project_items: Vec<(SharedString, SharedString, Option<SharedString>)> = projects
            .iter()
            .map(|p| {
                let shared = all
                    .iter()
                    .any(|o| o.title == p.title && (o.environment_id != p.environment_id || o.id != p.id));
                (
                    SharedString::from(p.id.clone()),
                    SharedString::from(p.title.clone()),
                    shared.then(|| SharedString::from(p.workspace_root.clone())),
                )
            })
            .collect();
        let project_select = {
            let view = view.clone();
            let shown = selected_project
                .as_ref()
                .map(|(_, title)| div().child(title.clone()))
                .unwrap_or_else(|| div().text_color(theme.muted_foreground).child(t("Select a project")));
            form::select_described(
                "scheduled-task-project",
                shown,
                project_items,
                &selected_project.as_ref().map(|(id, _)| id.clone()).unwrap_or_default(),
                enabled,
                Rc::new(move |value, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let next = logic::change_draft_project(&this.draft, &value);
                        this.set_draft(next, window, cx);
                    });
                }),
                cx,
            )
        };
        let workspace_select = {
            let view = view.clone();
            form::select(
                "scheduled-task-workspace",
                [WorkspaceMode::Worktree, WorkspaceMode::Root, WorkspaceMode::ExistingWorktree]
                    .iter()
                    .map(|m| (SharedString::from(m.as_str()), SharedString::from(t(m.label()))))
                    .collect(),
                self.draft.workspace_mode.as_str(),
                enabled,
                move |value, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let next = Draft {
                            workspace_mode: WorkspaceMode::parse(&value),
                            ..this.draft.clone()
                        };
                        this.set_draft(next, window, cx);
                    });
                },
                cx,
            )
        };
        let bound = !self.draft.thread_id.is_empty();
        let active = self.active_selection(cx);
        let shown_selection = if bound {
            self.stores
                .shell
                .read(cx)
                .shell
                .thread(&self.draft.thread_id)
                .and_then(|t| t.model_selection.clone())
        } else {
            active.clone()
        };
        let model = {
            let view = view.clone();
            super::super::agents::model_picker(
                "scheduled-task-model".into(),
                shown_selection,
                enabled && connected && !bound,
                !bound && active.is_some(),
                Rc::new(move |selection, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.draft.model_selection = Some(selection);
                        cx.notify();
                    });
                }),
                cx,
            )
        };
        let legacy_interval = self.task.as_ref().is_some_and(|t| {
            t.pointer("/schedule/type").and_then(Value::as_str) == Some("interval")
                && t
                    .pointer("/schedule/everyMs")
                    .and_then(Value::as_f64)
                    .is_some_and(|ms| ms < logic::MIN_INTERVAL_MS as f64)
        });
        let denial = self.webhook_denial(cx);
        let offers_once = self.offers_once(cx);
        let mode = self.draft.schedule_mode;
        let segment = |id: &'static str, label: String, value: ScheduleMode, allowed: bool| {
            let view = view.clone();
            form::segment(id, label, mode == value, allowed, cx)
                .when(allowed && mode != value, |s| {
                    s.on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.set_schedule_mode(value, window, cx));
                    })
                })
                .into_any_element()
        };
        let mut segments = vec![segment("schedule-fixed", jsx("At a time"), ScheduleMode::Fixed, true)];
        if offers_once || mode == ScheduleMode::Once {
            segments.push(segment("schedule-once", jsx("Once"), ScheduleMode::Once, true));
        }
        segments.push(segment("schedule-interval", jsx("Every interval"), ScheduleMode::Interval, true));
        segments.push(segment(
            "schedule-webhook",
            t("On webhook"),
            ScheduleMode::Webhook,
            denial.is_none() || mode == ScheduleMode::Webhook,
        ));
        let hide_webhook = mode == ScheduleMode::Webhook && denial.is_some() && self.draft.enabled;
        let schedule_fields = (!hide_webhook).then(|| self.render_schedule_fields(cx));
        let enabled_switch = {
            let view = view.clone();
            kit::switch(
                "scheduled-task-enabled",
                self.draft.enabled,
                true,
                move |checked, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.draft.enabled = checked;
                        cx.notify();
                    });
                },
                cx,
            )
        };
        let can_save = !saving
            && !missing
            && connected
            && self.tasks(cx).is_some()
            && !self.automatic_loading(cx)
            && !(self.draft.enabled && mode == ScheduleMode::Webhook && denial.is_some());
        let save = dialog::button_with(
            "scheduled-task-save",
            None,
            if editing { t("Save task") } else { t("Create task") },
            Variant::Primary,
            can_save,
            cx,
        )
        .h(px(28.))
        .px(px(9.))
        .when(can_save, |b| {
            b.on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
        });
        let cancel = dialog::button_with("scheduled-task-cancel", None, t("Cancel"), Variant::Outline, !saving, cx)
            .h(px(28.))
            .px(px(9.))
            .when(!saving, |b| b.on_click(cx.listener(|this, _, _, cx| this.close(cx))));
        let fields = v_flex()
            .gap_5()
            .when(!connected, |d| d.child(form::error(jsx("Reconnect this environment before saving."), cx)))
            .child(form::field(t("Runs on"), None, runs_on, cx))
            .children(tasks_error.map(|error| form::error(error, cx)))
            .when(missing, |d| {
                d.child(
                    div()
                        .tw_xs()
                        .text_color(theme.danger)
                        .child(jsx("This scheduled task no longer exists.")),
                )
            })
            .child(form::field(t("Name"), None, form::input(&self.title, cx), cx))
            .child(self.render_destination(enabled && connected, cx))
            .child(
                h_flex()
                    .gap_3()
                    .child(div().flex_1().min_w_0().child(form::field(t("Project"), None, project_select, cx)))
                    .child(div().flex_1().min_w_0().child(form::field(t("Workspace"), None, workspace_select, cx))),
            )
            .when(self.draft.workspace_mode == WorkspaceMode::Worktree, |d| {
                d.child(form::field(
                    t("Base branch"),
                    None,
                    self.render_base_branch(enabled && connected, cx),
                    cx,
                ))
            })
            .when(self.draft.workspace_mode == WorkspaceMode::ExistingWorktree, |d| {
                d.child(form::field(t("Checkout path"), None, form::input(&self.checkout, cx), cx))
            })
            .child(form::field(t("Prompt"), None, form::textarea(&self.prompt, cx), cx))
            .child(form::field(t("Model"), None, model, cx))
            .child(
                v_flex()
                    .gap_3()
                    .when(legacy_interval, |d| {
                        d.child(form::muted(
                            jsx("This task uses a legacy interval below one minute. Saving updates it to at least one minute."),
                            cx,
                        ))
                    })
                    .child(
                        h_flex()
                            .flex_wrap()
                            .justify_between()
                            .gap_2()
                            .child(form::label(jsx("Schedule"), None, cx))
                            .child(form::segmented(segments, cx)),
                    )
                    .children(denial.map(|denial| {
                        managed_notice(
                            if mode == ScheduleMode::Webhook {
                                format!(
                                    "{denial} Switch this task to a time or an interval, or turn it off, to save it."
                                )
                            } else {
                                denial
                            },
                            cx,
                        )
                    }))
                    .children(schedule_fields),
            )
            .child(form::switch_row(
                t("Enabled"),
                jsx("Disabled tasks stay saved but do not run."),
                enabled_switch,
                cx,
            ))
            .when(saving, |d| d.opacity(0.64));
        let focus = self.focus.clone();
        dialog::overlay("scheduled-task-editor", cx)
            .track_focus(&focus)
            .capture_action(cx.listener(|this, _: &input::Escape, _, cx| {
                cx.stop_propagation();
                this.close(cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                }
                cx.stop_propagation();
            }))
            .child(
                dialog::popup("scheduled-task-editor-popup", 576., cx)
                    .child(
                        dialog::header(
                            if editing { t("Edit task") } else { t("New task") },
                            Some(
                                jsx("Run a prompt automatically on an interval, at a fixed time, once at a set date, or when a webhook is called.")
                                    .into(),
                            ),
                            cx,
                        )
                        .pb_3(),
                    )
                    .child(
                        div()
                            .id("scheduled-task-editor-panel")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px_6()
                            .pt_1()
                            .pb_6()
                            .child(fields),
                    )
                    .child(dialog::footer(cx).child(cancel).child(save))
                    .child(
                        dialog::close_button("scheduled-task-editor-close", cx)
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    ),
            )
            .children(self.confirm.as_ref().map(|confirm| {
                let view = cx.entity().downgrade();
                dialog::confirm(
                    confirm,
                    &self.confirm_focus,
                    move |window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.confirm = None;
                            this.focus.focus(window, cx);
                            cx.notify();
                        });
                    },
                    cx,
                )
            }))
    }
}

/// `ManagedNotice`: an administrator's rule, in a muted callout with a lock.
fn managed_notice(text: String, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .items_start()
        .gap_2()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted.opacity(0.5))
        .px_3()
        .py_2()
        .tw_xs()
        .text_color(theme.muted_foreground)
        .child(lucide(Lucide::Building2).size(px(14.)).mt_0p5().flex_none())
        .child(div().flex_1().child(text))
}

/// `WEEKDAY_SHORT`: Sunday is 0.
fn weekday_short(day: u8) -> String {
    let (label, context) = match day {
        0 => ("Su", "two-letter Sunday"),
        1 => ("Mo", "two-letter Monday"),
        2 => ("Tu", "two-letter Tuesday"),
        3 => ("We", "two-letter Wednesday"),
        4 => ("Th", "two-letter Thursday"),
        5 => ("Fr", "two-letter Friday"),
        _ => ("Sa", "two-letter Saturday"),
    };
    t_ctx(label, context)
}
