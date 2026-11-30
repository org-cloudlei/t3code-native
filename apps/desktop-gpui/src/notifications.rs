//! Thread notifications (`apps/web/src/components/ThreadNotificationCoordinator.tsx`, its
//! `.logic.ts`, and `threadNotifications.ts`): thread status changes from the shell stream turn
//! into sounds, in-app toasts for other threads while the window has focus, and system
//! notifications while it does not, with the dock badge counting the unread ones.

use crate::model::ThreadShell;
use crate::model::shell::ThreadStatus;
use crate::model::toast::{ThemeColor, Toast, ToastId};
use crate::sound::{self, Sound};
use crate::state::{Connection, Route, Stores};
use crate::theme;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// `RELEASED_COMPLETION_GRACE_MS`: a final wake can start right after a progress wake.
const RELEASE_GRACE: Duration = Duration::from_secs(5);

/// `ClientSettings.notificationMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    Notifications,
    Sound,
    NotificationsAndSound,
}

impl Mode {
    pub fn parse(value: &Value) -> Self {
        match value.as_str() {
            Some("notifications") => Self::Notifications,
            Some("sound") => Self::Sound,
            Some("notifications-and-sound") => Self::NotificationsAndSound,
            _ => Self::Off,
        }
    }

    /// `hasNotificationSound`.
    pub fn sound(self) -> bool {
        matches!(self, Self::Sound | Self::NotificationsAndSound)
    }

    /// `hasDesktopNotifications`.
    pub fn desktop(self) -> bool {
        matches!(self, Self::Notifications | Self::NotificationsAndSound)
    }
}

/// `threadNotificationTag`: Windows drops toasts tagged with the 73-character key, so the key is
/// hashed (FNV-1a over its UTF-16 code units).
pub fn tag(environment_id: &str, thread_id: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for unit in format!("{environment_id}:{thread_id}").encode_utf16() {
        hash ^= u64::from(unit);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Input,
    Completion,
}

fn ms(value: Option<&str>) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value?)
        .ok()
        .map(|at| at.timestamp_millis())
}

fn request(thread: &ThreadShell) -> Option<(&str, Option<&str>, Option<&str>)> {
    let request = thread.pending_runtime_request.as_ref()?;
    Some((
        request.get("kind").and_then(Value::as_str).unwrap_or(""),
        request.get("id").and_then(Value::as_str),
        request.get("createdAt").and_then(Value::as_str),
    ))
}

/// `hasPendingApprovals`: any request but a question or a sign-in refresh.
fn has_approval(thread: &ThreadShell) -> bool {
    request(thread).is_some_and(|(kind, ..)| kind != "user_input" && kind != "auth_refresh")
}

fn has_question(thread: &ThreadShell) -> bool {
    request(thread).is_some_and(|(kind, ..)| kind == "user_input")
}

/// `shellRuntime`'s status: awaited background work parks the thread at idle; otherwise the run
/// doing work, else the latest one. `None` for a thread that never ran.
fn runtime_status(thread: &ThreadShell) -> Option<&str> {
    let holds = thread.pending_background_tasks.iter().any(|task| {
        task.awaited == Some(true) || matches!(task.kind.as_str(), "subagent" | "background_task")
    });
    let park = holds && thread.status != "failed";
    if thread.latest_run_id.is_none() && !park {
        return None;
    }
    Some(if park {
        "idle"
    } else {
        thread
            .activity_run_status
            .as_deref()
            .unwrap_or(&thread.status)
    })
}

/// `latestRun.status` as `presentThreadShell` derives it.
fn run_status(thread: &ThreadShell) -> Option<&str> {
    thread.latest_run_id.as_ref()?;
    Some(if thread.status == "idle" {
        "completed"
    } else {
        &thread.status
    })
}

/// `resolveSidebarThreadStatus` over `presentThreadShell`, then a failed latest run reads as
/// failed. Subagent requests and tag-hidden threads are not modeled by this client.
pub fn status(thread: &ThreadShell) -> ThreadStatus {
    if has_approval(thread) {
        return ThreadStatus::Approval;
    }
    if has_question(thread) {
        return ThreadStatus::Input;
    }
    if thread.pending_guest_message_count.unwrap_or(0) > 0 {
        return ThreadStatus::Request;
    }
    let status = match runtime_status(thread) {
        Some("running") if thread.blocked_on_thread_wait == Some(true) => ThreadStatus::Waiting,
        Some("preparing") => ThreadStatus::Preparing,
        Some("queued" | "starting" | "running" | "waiting") => ThreadStatus::Working,
        Some("idle") => ThreadStatus::Waiting,
        Some("failed") if thread.last_error_class.as_deref() == Some("usage_limit") => {
            ThreadStatus::Limited
        }
        Some("failed") => ThreadStatus::Failed,
        _ => ThreadStatus::Ready,
    };
    if status == ThreadStatus::Ready && run_status(thread) == Some("failed") {
        ThreadStatus::Failed
    } else {
        status
    }
}

/// `ThreadNotificationObservation`.
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub status: ThreadStatus,
    /// Status and request key, or status and run, while the thread needs attention.
    pub attention: Option<String>,
    pub request_id: Option<String>,
    /// Idle with its latest run completed.
    pub settled: bool,
    pub completed_at: Option<i64>,
    pub background_wake: bool,
    pub quiet: bool,
}

impl Observation {
    pub fn of(thread: &ThreadShell) -> Self {
        let status = status(thread);
        let needs_attention = matches!(
            status,
            ThreadStatus::Input
                | ThreadStatus::Request
                | ThreadStatus::Approval
                | ThreadStatus::Failed
                | ThreadStatus::Limited
        );
        // `resolveBackgroundThreadRequest`: only the thread's own request carries an id.
        let request_id = (needs_attention && (has_approval(thread) || has_question(thread)))
            .then(|| request(thread).and_then(|(_, id, _)| id).map(str::to_owned))
            .flatten();
        let label = match status {
            ThreadStatus::Approval => "approval",
            ThreadStatus::Input => "input",
            ThreadStatus::Request => "request",
            ThreadStatus::Failed => "failed",
            ThreadStatus::Limited => "limited",
            _ => "",
        };
        // Queued messages become the latest run while a request stays pending, so a request
        // with an id is keyed by that id alone and announces once.
        let attention = needs_attention.then(|| match &request_id {
            Some(id) => format!("{label}:{id}"),
            None => format!("{}:{label}", thread.latest_run_id.as_deref().unwrap_or("")),
        });
        let completed = status == ThreadStatus::Ready && run_status(thread) == Some("completed");
        // `monitorHoldsWakeCompletion`: a monitor's progress wake completes when it ends.
        let monitor_holds = thread.latest_run_background_wake == Some(true)
            && thread.pending_background_tasks.iter().any(|task| {
                task.kind == "monitor" && !task.task_id.starts_with("pull-request-watch:")
            });
        let settled = completed && !monitor_holds;
        Self {
            status,
            attention,
            request_id,
            settled,
            completed_at: settled
                .then(|| ms(thread.latest_run_completed_at.as_deref()))
                .flatten(),
            background_wake: thread.latest_run_background_wake == Some(true),
            quiet: thread.latest_run_stop_requested == Some(true),
        }
    }
}

/// `failureEdgeAt`: when a failed runtime failed; `Some(None)` when it cannot tell.
fn failure_edge(thread: &ThreadShell) -> Option<Option<i64>> {
    if runtime_status(thread) != Some("failed") {
        return None;
    }
    Some(if run_status(thread) == Some("failed") {
        ms(thread.latest_run_completed_at.as_deref())
    } else {
        ms(thread.updated_at.as_deref())
    })
}

/// `threadRaisedHandWhileSnoozed`: only a request for the user or a fresh failure ends a
/// snooze early.
fn raised_hand(thread: &ThreadShell) -> bool {
    let request = request(thread);
    if has_approval(thread) || request.is_some_and(|(kind, ..)| kind != "user_input") {
        return true;
    }
    let snoozed_at = ms(thread.snoozed_at.as_deref());
    if let Some((_, _, created_at)) = request.filter(|(kind, ..)| *kind == "user_input") {
        let asked_at = ms(created_at);
        // Snoozing an existing question means "ask me later"; only a newer one wakes it.
        if !matches!((asked_at, snoozed_at), (Some(asked), Some(snoozed)) if asked <= snoozed) {
            return true;
        }
    }
    if thread.pending_guest_message_count.unwrap_or(0) > 0 {
        return true;
    }
    match failure_edge(thread) {
        None => false,
        Some(failed_at) => {
            thread.snoozed_at.is_none()
                || matches!((failed_at, snoozed_at), (Some(failed), Some(snoozed)) if failed > snoozed)
        }
    }
}

/// `effectiveSnoozed`.
fn effective_snoozed(thread: &ThreadShell, now_ms: i64) -> bool {
    ms(thread.snoozed_until.as_deref()).is_some_and(|wake| wake > now_ms) && !raised_hand(thread)
}

/// `isSnoozedForNotification`: a completion that landed during the snooze stays quiet even when
/// it is processed after the wake.
pub fn is_snoozed(thread: &ThreadShell, completed_at: Option<i64>, now_ms: i64) -> bool {
    if effective_snoozed(thread, now_ms) {
        return true;
    }
    let Some(completed_at) = completed_at else {
        return false;
    };
    if ms(thread.snoozed_at.as_deref()).is_some_and(|at| completed_at < at) {
        return false;
    }
    effective_snoozed(thread, completed_at)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub archived: bool,
    pub quiet: bool,
    pub snoozed: bool,
}

/// What the grace timer of a thread should do after an observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timer {
    Keep,
    Cancel,
    Arm,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Step {
    pub notify: Option<Kind>,
    pub timer: Timer,
}

/// `createThreadNotificationGate`, with its grace timers left to the caller: `Timer::Arm` asks
/// for `fire` after `RELEASE_GRACE`.
#[derive(Default)]
pub struct Gate {
    /// The newest completion already notified, or deliberately skipped.
    handled: HashMap<String, i64>,
    /// Wake completions waiting out the grace, by completion time, and whether a timer runs.
    releases: HashMap<String, (i64, bool)>,
    /// Attention keys with a request id seen since the thread last stopped needing attention.
    attended: HashMap<String, HashSet<String>>,
}

impl Gate {
    fn skip(&mut self, key: &str, at: Option<i64>) {
        if let Some(at) = at
            && self.handled.get(key).is_none_or(|handled| at > *handled)
        {
            self.handled.insert(key.to_owned(), at);
        }
    }

    fn attend(&mut self, key: &str, prior: Option<&Observation>, next: &Observation) -> bool {
        let Some(attention) = &next.attention else {
            self.attended.remove(key);
            return false;
        };
        if next.request_id.is_none() {
            return prior.and_then(|p| p.attention.as_ref()) != Some(attention);
        }
        self.attended
            .entry(key.to_owned())
            .or_default()
            .insert(attention.clone())
    }

    pub fn observe(
        &mut self,
        key: &str,
        prior: Option<&Observation>,
        next: &Observation,
        options: Options,
    ) -> Step {
        let silenced = options.archived || options.quiet || options.snoozed;
        // The grace survives updates that keep the wake's completion; anything else cancels it.
        if let Some((at, armed)) = self.releases.get_mut(key)
            && Some(*at) == next.completed_at
            && !silenced
        {
            let timer = if *armed { Timer::Keep } else { Timer::Arm };
            *armed = true;
            return Step {
                notify: None,
                timer,
            };
        }
        self.releases.remove(key);
        let step = |notify, timer| Step { notify, timer };
        // First sightings, archived or snoozed threads, and stopped runs never notify completion.
        if prior.is_none() || silenced {
            self.skip(key, next.completed_at);
        }
        let fresh = self.attend(key, prior, next);
        if prior.is_none() || options.archived {
            return step(None, Timer::Cancel);
        }
        if fresh {
            return step(Some(Kind::Input), Timer::Cancel);
        }
        let Some(at) = next.completed_at.filter(|_| next.settled) else {
            return step(None, Timer::Cancel);
        };
        if self.handled.get(key).is_some_and(|handled| at <= *handled) {
            return step(None, Timer::Cancel);
        }
        if next.background_wake {
            self.releases.insert(key.to_owned(), (at, true));
            return step(None, Timer::Arm);
        }
        self.handled.insert(key.to_owned(), at);
        step(Some(Kind::Completion), Timer::Cancel)
    }

    /// The grace ran out: a completion still waiting notifies.
    pub fn fire(&mut self, key: &str) -> Option<Kind> {
        let (at, _) = self.releases.remove(key)?;
        self.handled.insert(key.to_owned(), at);
        Some(Kind::Completion)
    }

    /// Stops grace timers while the snapshot is stale; the next observation restarts or drops them.
    pub fn pause(&mut self) {
        for (_, armed) in self.releases.values_mut() {
            *armed = false;
        }
    }

    /// Forgets threads that left the snapshot.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.handled.retain(|key, _| keep(key));
        self.releases.retain(|key, _| keep(key));
        self.attended.retain(|key, _| keep(key));
    }
}

fn mode_and_in_app(stores: &Stores, cx: &App) -> (Mode, bool) {
    let prefs = &stores.prefs.read(cx).prefs;
    let mode = Mode::parse(&crate::ui::settings::client_value(
        prefs,
        "notificationMode",
    ));
    let in_app = crate::ui::settings::client_value(prefs, "inAppNotificationsEnabled") == true;
    (mode, in_app)
}

fn route_thread(stores: &Stores, cx: &App) -> Option<String> {
    match &stores.nav.read(cx).route {
        Route::Thread(id) => Some(id.clone()),
        _ => None,
    }
}

/// `startThreadNotifications` for this window's environment.
pub struct ThreadNotifications {
    stores: Stores,
    window: AnyWindowHandle,
    window_active: bool,
    /// The mode whose listeners are in place (`appliedMode`).
    mode: Option<Mode>,
    /// Watching the shell at all: some mode is on, or in-app toasts are.
    watching: bool,
    /// The last observation of each listed thread, and the pass that saw it.
    previous: HashMap<String, (Observation, u64)>,
    pass: u64,
    reconnecting: bool,
    gate: Gate,
    releases: HashMap<String, Task<()>>,
    /// Toasts by thread, so opening the thread or turning notifications off closes them.
    toasts: HashMap<String, Vec<ToastId>>,
    /// System notifications on screen, by tag, with their thread.
    pending: HashMap<String, String>,
    _subscriptions: Vec<Subscription>,
}

impl ThreadNotifications {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let subscriptions = vec![
            cx.observe(&stores.shell, |this, _, cx| this.shell_changed(cx)),
            cx.observe(&stores.prefs, |this, _, cx| this.settings_changed(cx)),
            cx.observe(&stores.nav, |this, _, cx| {
                // `closeOpenedThreadToasts`.
                if let Some(opened) = route_thread(&this.stores, cx) {
                    this.close_toasts(cx, |key| key == opened);
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                this.window_active = window.is_window_active();
                // Coming back to the app reads the alerts that brought the user here.
                if this.window_active && this.mode.is_some_and(Mode::desktop) {
                    this.clear_pending(cx);
                }
            }),
        ];
        let view = cx.entity().downgrade();
        cx.on_system_notification_response(move |response, cx| {
            let _ = view.update(cx, |this, cx| this.clicked(&response.tag, cx));
        });
        let mut this = Self {
            stores,
            window: window.window_handle(),
            window_active: window.is_window_active(),
            mode: None,
            watching: false,
            previous: HashMap::new(),
            pass: 0,
            reconnecting: false,
            gate: Gate::default(),
            releases: HashMap::new(),
            toasts: HashMap::new(),
            pending: HashMap::new(),
            _subscriptions: subscriptions,
        };
        this.settings_changed(cx);
        this
    }

    /// `applyMode` and `syncEnvironments`.
    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let (mode, in_app) = mode_and_in_app(&self.stores, cx);
        if self.mode != Some(mode) {
            self.mode = Some(mode);
            self.clear_pending(cx);
        }
        let watching = mode != Mode::Off || in_app;
        if watching == self.watching {
            return;
        }
        self.watching = watching;
        if watching {
            self.shell_changed(cx);
        } else {
            self.close_toasts(cx, |_| true);
            self.previous.clear();
            self.gate = Gate::default();
            self.releases.clear();
        }
    }

    fn shell_changed(&mut self, cx: &mut Context<Self>) {
        if !self.watching {
            return;
        }
        if self.stores.shell.read(cx).connection != Connection::Connected {
            // A stale snapshot holds its grace timers until the stream is live again.
            self.reconnecting = true;
            self.gate.pause();
            self.releases.clear();
            return;
        }
        self.observe_threads(cx);
    }

    fn observe_threads(&mut self, cx: &mut Context<Self>) {
        let now_ms = chrono::Utc::now().timestamp_millis();
        self.pass += 1;
        let pass = self.pass;
        let mut changed = Vec::new();
        for thread in self.stores.shell.read(cx).shell.threads.iter() {
            // `isShownUnderParent`: subagents and side chats speak through their parent.
            if !thread.is_listed() {
                continue;
            }
            let state = Observation::of(thread);
            let prior = match self.previous.get_mut(&thread.id) {
                Some((seen, at)) if !self.reconnecting && *seen == state => {
                    *at = pass;
                    continue;
                }
                Some((seen, at)) => {
                    *at = pass;
                    Some(std::mem::replace(seen, state.clone()))
                }
                None => {
                    self.previous
                        .insert(thread.id.clone(), (state.clone(), pass));
                    None
                }
            };
            let options = Options {
                archived: false,
                quiet: state.quiet,
                snoozed: is_snoozed(thread, state.completed_at, now_ms),
            };
            changed.push((thread.id.clone(), prior, state, options));
        }
        self.reconnecting = false;
        self.previous.retain(|_, (_, at)| *at == pass);
        let previous = &self.previous;
        self.gate.retain(|key| previous.contains_key(key));
        self.releases.retain(|key, _| previous.contains_key(key));
        for (key, prior, state, options) in changed {
            let step = self.gate.observe(&key, prior.as_ref(), &state, options);
            match step.timer {
                Timer::Keep => {}
                Timer::Cancel => {
                    self.releases.remove(&key);
                }
                Timer::Arm => {
                    let thread = key.clone();
                    let task = cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(RELEASE_GRACE).await;
                        let _ = this.update(cx, |this, cx| {
                            this.releases.remove(&thread);
                            if let Some(kind) = this.gate.fire(&thread) {
                                this.present(&thread, kind, cx);
                            }
                        });
                    });
                    self.releases.insert(key.clone(), task);
                }
            }
            if let Some(kind) = step.notify {
                self.present(&key, kind, cx);
            }
        }
    }

    fn present(&mut self, thread_id: &str, kind: Kind, cx: &mut Context<Self>) {
        let Some((state, _)) = self.previous.get(thread_id).cloned() else {
            return;
        };
        let thread_title = self
            .stores
            .shell
            .read(cx)
            .shell
            .thread(thread_id)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        let (mode, in_app) = mode_and_in_app(&self.stores, cx);
        let title = crate::i18n::t(match (kind, state.status) {
            (Kind::Completion, _) => "Thread completed",
            (_, ThreadStatus::Approval) => "Approval needed",
            (_, ThreadStatus::Limited) => "Usage limit reached",
            (_, ThreadStatus::Failed) => "Thread failed",
            (_, ThreadStatus::Request) => "Guest request",
            _ => "Input needed",
        });
        if mode.sound() {
            sound::play(match kind {
                Kind::Completion => Sound::Completion,
                Kind::Input => Sound::Input,
            });
        }
        if in_app
            && self.window_active
            && route_thread(&self.stores, cx).as_deref() != Some(thread_id)
        {
            self.show_toast(thread_id, kind, &state, title, thread_title, cx);
            return;
        }
        if !mode.desktop() || self.window_active {
            return;
        }
        let environment_id = self
            .stores
            .config
            .read(cx)
            .config
            .raw
            .pointer("/environment/environmentId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let tag = tag(&environment_id, thread_id);
        // A newer alert for the thread replaces its older one.
        cx.show_system_notification(SystemNotification {
            tag: tag.clone().into(),
            title: title.into(),
            body: thread_title.into(),
            actions: Vec::new(),
        });
        self.pending.insert(tag, thread_id.to_owned());
        set_badge(self.pending.len());
    }

    fn show_toast(
        &mut self,
        thread_id: &str,
        kind: Kind,
        state: &Observation,
        title: String,
        thread_title: String,
        cx: &mut Context<Self>,
    ) {
        let completion = kind == Kind::Completion;
        let toast = match (completion, state.status) {
            (true, _) => Toast::success(title),
            (_, ThreadStatus::Failed) => Toast::error(title),
            _ => Toast::warning(title),
        };
        let (icon, color): (Lucide, ThemeColor) = match state.status {
            _ if completion => (Lucide::CircleCheck, |cx| {
                theme::extra(cx).success_foreground
            }),
            ThreadStatus::Approval => (Lucide::ShieldQuestionMark, |cx| {
                theme::extra(cx).warning_foreground
            }),
            ThreadStatus::Limited => (Lucide::CircleAlert, |cx| {
                theme::extra(cx).warning_foreground
            }),
            ThreadStatus::Failed => (Lucide::CircleAlert, |cx| theme::extra(cx).error_foreground),
            _ => (Lucide::MessageCircleQuestionMark, |cx| {
                theme::extra(cx).info_foreground
            }),
        };
        let toast = if thread_title.is_empty() {
            toast
        } else {
            toast.description(thread_title)
        };
        let stores = self.stores.clone();
        let thread = thread_id.to_owned();
        let toast = toast.hide_copy().leading_icon(icon, color).action(
            crate::i18n::t("Open thread"),
            move |id, _, cx| {
                stores.close_toast(id, cx);
                stores.navigate(Route::Thread(thread.clone()), cx);
            },
        );
        let id = self.stores.show_toast(toast, cx);
        let ids = self.toasts.entry(thread_id.to_owned()).or_default();
        // Toasts that already left need no closing later.
        let live: HashSet<ToastId> = self
            .stores
            .toasts
            .read(cx)
            .entries()
            .iter()
            .filter(|e| !e.ending)
            .map(|e| e.id)
            .collect();
        ids.retain(|id| live.contains(id));
        ids.push(id);
    }

    fn close_toasts(&mut self, cx: &mut Context<Self>, close: impl Fn(&str) -> bool) {
        let keys: Vec<String> = self
            .toasts
            .keys()
            .filter(|key| close(key))
            .cloned()
            .collect();
        for key in keys {
            for id in self.toasts.remove(&key).unwrap_or_default() {
                self.stores.close_toast(id, cx);
            }
        }
    }

    fn clear_pending(&mut self, cx: &mut Context<Self>) {
        for tag in self.pending.keys() {
            cx.dismiss_system_notification(tag).detach();
        }
        self.pending.clear();
        set_badge(0);
    }

    /// A system notification's click opens its thread in the raised window.
    fn clicked(&mut self, tag: &str, cx: &mut Context<Self>) {
        cx.dismiss_system_notification(tag).detach();
        let Some(thread_id) = self.pending.remove(tag) else {
            return;
        };
        set_badge(self.pending.len());
        let _ = self
            .window
            .update(cx, |_, window, _| window.activate_window());
        self.stores.navigate(Route::Thread(thread_id), cx);
    }
}

/// `setNotificationBadge`: the dock badge on macOS (`app.setBadgeCount`). Linux shells without
/// the Unity launcher API and Windows' taskbar overlay icon are not reached from here.
fn set_badge(count: usize) {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSApplication;
        use objc2_foundation::{MainThreadMarker, NSString};
        let Some(main_thread) = MainThreadMarker::new() else {
            return;
        };
        let label = (count > 0).then(|| NSString::from_str(&count.to_string()));
        NSApplication::sharedApplication(main_thread)
            .dockTile()
            .setBadgeLabel(label.as_deref());
    }
    #[cfg(not(target_os = "macos"))]
    let _ = count;
}

#[cfg(test)]
mod tests {
    use super::{Gate, Kind, Mode, Observation, Options, Step, Timer, is_snoozed, ms, status, tag};
    use crate::model::ThreadShell;
    use crate::model::shell::ThreadStatus;
    use serde_json::{Value, json};

    fn thread(fields: Value) -> ThreadShell {
        let mut base = json!({
            "id": "t", "projectId": "p", "title": "Fix the build", "status": "completed",
            "latestRunId": "run-1", "latestRunCompletedAt": "2026-01-01T00:00:10Z",
            "updatedAt": "2026-01-01T00:00:10Z",
        });
        base.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    fn running() -> ThreadShell {
        thread(json!({"status": "running", "latestRunCompletedAt": null}))
    }

    fn observe(gate: &mut Gate, prior: &ThreadShell, next: &ThreadShell) -> Step {
        let (prior, next) = (Observation::of(prior), Observation::of(next));
        gate.observe("t", Some(&prior), &next, Options::default())
    }

    #[test]
    fn tags_match_the_web_hash() {
        // FNV-1a 64 of "env:thread", as `threadNotificationTag` computes it.
        assert_eq!(tag("env", "thread"), "7dd2758dcc03860e");
        assert_eq!(tag("a", "b"), "e661911904a01160");
    }

    #[test]
    fn a_finished_run_notifies_completion_once() {
        let mut gate = Gate::default();
        let done = thread(json!({}));
        assert_eq!(
            observe(&mut gate, &running(), &done).notify,
            Some(Kind::Completion)
        );
        assert_eq!(observe(&mut gate, &done, &done).notify, None);
    }

    #[test]
    fn first_sightings_and_stopped_runs_stay_quiet() {
        let mut gate = Gate::default();
        let done = Observation::of(&thread(json!({})));
        assert_eq!(
            gate.observe("t", None, &done, Options::default()).notify,
            None
        );
        let mut gate = Gate::default();
        let quiet = Options {
            quiet: true,
            ..Options::default()
        };
        let prior = Observation::of(&running());
        assert_eq!(gate.observe("t", Some(&prior), &done, quiet).notify, None);
    }

    #[test]
    fn a_question_announces_once_per_request() {
        let mut gate = Gate::default();
        let asking = thread(json!({
            "status": "running",
            "pendingRuntimeRequest": {"id": "req-1", "kind": "user_input", "createdAt": "2026-01-01T00:00:05Z"},
        }));
        assert_eq!(Observation::of(&asking).status, ThreadStatus::Input);
        assert_eq!(
            observe(&mut gate, &running(), &asking).notify,
            Some(Kind::Input)
        );
        // A queued message becomes the latest run; the same request does not ring again.
        let requeued = thread(json!({
            "status": "running", "latestRunId": "run-2",
            "pendingRuntimeRequest": {"id": "req-1", "kind": "user_input", "createdAt": "2026-01-01T00:00:05Z"},
        }));
        assert_eq!(observe(&mut gate, &asking, &requeued).notify, None);
    }

    #[test]
    fn failures_and_limits_need_attention() {
        let failed = thread(json!({"status": "failed"}));
        assert_eq!(Observation::of(&failed).status, ThreadStatus::Failed);
        let limited = thread(json!({"status": "failed", "lastErrorClass": "usage_limit"}));
        assert_eq!(Observation::of(&limited).status, ThreadStatus::Limited);
        let mut gate = Gate::default();
        assert_eq!(
            observe(&mut gate, &running(), &failed).notify,
            Some(Kind::Input)
        );
    }

    #[test]
    fn a_progress_wake_waits_out_the_grace() {
        let mut gate = Gate::default();
        let woke = thread(json!({"latestRunBackgroundWake": true}));
        let step = observe(&mut gate, &running(), &woke);
        assert_eq!(
            step,
            Step {
                notify: None,
                timer: Timer::Arm
            }
        );
        // An unrelated update keeps the timer; the grace then notifies.
        assert_eq!(observe(&mut gate, &woke, &woke).timer, Timer::Keep);
        assert_eq!(gate.fire("t"), Some(Kind::Completion));
        assert_eq!(gate.fire("t"), None);
    }

    #[test]
    fn a_monitor_holds_its_wake_completion() {
        let held = thread(json!({
            "latestRunBackgroundWake": true,
            "pendingBackgroundTasks": [{"taskId": "m1", "kind": "monitor"}],
        }));
        assert!(!Observation::of(&held).settled);
        let watch = thread(json!({
            "latestRunBackgroundWake": true,
            "pendingBackgroundTasks": [{"taskId": "pull-request-watch:1", "kind": "monitor"}],
        }));
        assert!(Observation::of(&watch).settled);
    }

    #[test]
    fn awaited_work_parks_the_thread() {
        let parked = thread(json!({
            "status": "running",
            "pendingBackgroundTasks": [{"taskId": "a", "kind": "subagent"}],
        }));
        assert_eq!(status(&parked), ThreadStatus::Waiting);
    }

    #[test]
    fn snoozed_completions_stay_quiet_after_the_wake() {
        let snoozed = thread(json!({
            "snoozedAt": "2026-01-01T00:00:00Z", "snoozedUntil": "2026-01-01T00:01:00Z",
        }));
        let completed = Observation::of(&snoozed).completed_at;
        // Processed after the wake, the completion that landed during the snooze is quiet.
        let after_wake = ms(Some("2026-01-01T00:02:00Z")).unwrap();
        assert!(is_snoozed(&snoozed, completed, after_wake));
        // A question asked after snoozing wakes it.
        let asked = thread(json!({
            "snoozedAt": "2026-01-01T00:00:00Z", "snoozedUntil": "2026-01-01T00:01:00Z",
            "pendingRuntimeRequest": {"id": "r", "kind": "user_input", "createdAt": "2026-01-01T00:00:30Z"},
        }));
        assert!(!is_snoozed(
            &asked,
            None,
            ms(Some("2026-01-01T00:00:40Z")).unwrap()
        ));
    }

    #[test]
    fn modes_parse_like_the_settings() {
        assert_eq!(
            Mode::parse(&json!("notifications-and-sound")),
            Mode::NotificationsAndSound
        );
        assert!(Mode::parse(&json!("sound")).sound() && !Mode::parse(&json!("sound")).desktop());
        assert_eq!(Mode::parse(&Value::Null), Mode::Off);
    }
}
