//! Side chats: a fork of the panel's thread that lives in its right panel rather than the
//! sidebar. Starting one is `chat/useSideChat.ts`, its tab is `chat/SideThreadPane.tsx` and
//! `RightPanelTabs.tsx`'s `SideChatTabIcon`, and an unused one goes with its tab as in
//! `hooks/useRightPanelSurfaceClose.ts`.

use crate::i18n::t_jsx;
use crate::i18n::{t, t_with};
use crate::commands::{self, DispatchMode};
use crate::model::ThreadShell;
use crate::model::right_panel::Surface;
use crate::state::{Stores, ThreadStore, ToastKind};
use crate::ui::chat::ChatView;
use crate::ui::composer::ComposerView;
use crate::ui::dialog;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

/// `--info` and `--success` (`blue-500`, `emerald-500`), which the palettes leave alone.
pub const INFO: Rgba = Rgba {
    r: 0x2b as f32 / 255.,
    g: 0x7f as f32 / 255.,
    b: 1.,
    a: 1.,
};
pub const SUCCESS: Rgba = Rgba {
    r: 0.,
    g: 0xbc as f32 / 255.,
    b: 0x7d as f32 / 255.,
    a: 1.,
};

/// `waitForThreadShell`'s patience.
const SHELL_WAIT: Duration = Duration::from_secs(10);

/// What `/side <text>` sends as the side chat's first message (`SideChatMessage`).
pub struct Message {
    pub text: String,
    pub attachments: Vec<Value>,
    pub context: Option<Value>,
    pub title_seed: String,
}

#[derive(Default)]
struct Pending {
    /// `pendingRef`: one side chat starts at a time.
    starting: bool,
    /// The parent composer's model, for a side chat opened without a message
    /// (`setModelSelection` on the new draft).
    models: HashMap<String, Value>,
}

impl Global for Pending {}

/// `sideChatDisabledReason`: why the routed thread cannot start a side chat, if it cannot.
pub fn disabled_reason(stores: &Stores, thread_id: Option<&str>, cx: &App) -> Option<&'static str> {
    let shell = &stores.shell.read(cx).shell;
    let thread = thread_id.and_then(|id| shell.thread(id));
    if thread.is_some_and(|t| t.lineage.side_chat == Some(true)) {
        return Some("Side chats cannot start side chats.");
    }
    if thread.is_some_and(|t| t.lineage.relationship_to_parent.as_deref() == Some("subagent")) {
        return Some("Subagent threads cannot start side chats.");
    }
    let config = &stores.config.read(cx).config;
    if config.raw.is_null() {
        return Some("Side chats are not ready yet. Try again in a moment.");
    }
    if !config.capability("sideChats") {
        return Some("Update this environment's T3 Code server to use side chats.");
    }
    // A draft, or a thread the server has not listed yet.
    let Some(thread) = thread else {
        return Some("Side chats start after the first message.");
    };
    if thread.worktree_path.is_none() && worktree_pending(stores, &thread.id, cx) {
        return Some("Available once the thread's worktree is set up.");
    }
    None
}

/// The route's thread can start a side chat (`sideChat.available` with no disabled reason).
pub fn available(stores: &Stores, thread_id: Option<&str>, cx: &App) -> bool {
    disabled_reason(stores, thread_id, cx).is_none()
}

/// `orchestrationV2WorktreePending` on the open thread's runs: its first run still sets up the
/// worktree it asked for.
fn worktree_pending(stores: &Stores, thread_id: &str, cx: &App) -> bool {
    let store = stores.thread.read(cx);
    if store.thread_id.as_deref() != Some(thread_id) {
        return false;
    }
    let latest = store
        .detail
        .runs
        .iter()
        .filter(|run| run.status != "queued")
        .filter(|run| {
            run.status != "cancelled" || run.raw.get("startedAt").is_some_and(|v| !v.is_null())
        })
        .max_by_key(|run| run.ordinal);
    latest.is_some_and(|run| {
        matches!(run.status.as_str(), "preparing" | "failed" | "interrupted")
            && run.raw.get("startedAt").is_none_or(Value::is_null)
            && run
                .raw
                .pointer("/workspacePreparation/type")
                .and_then(Value::as_str)
                == Some("worktree")
    })
}

/// Waits until the shell lists `thread_id`, or gives up after `SHELL_WAIT`.
async fn wait_for_shell(stores: &Stores, thread_id: &str, cx: &mut AsyncApp) -> bool {
    let (found, arrived) = async_channel::bounded::<()>(1);
    let id = thread_id.to_owned();
    let _subscription = cx.update(|cx| {
        if stores.shell.read(cx).shell.thread(&id).is_some() {
            return None;
        }
        Some(cx.observe(&stores.shell, move |shell, cx| {
            if shell.read(cx).shell.thread(&id).is_some() {
                let _ = found.try_send(());
            }
        }))
    });
    if _subscription.is_none() {
        return true;
    }
    let timeout = cx.background_executor().timer(SHELL_WAIT);
    matches!(
        futures_util::future::select(Box::pin(arrived.recv()), Box::pin(timeout)).await,
        futures_util::future::Either::Left((Ok(()), _))
    )
}

async fn dispatch(stores: &Stores, command: Value) -> Result<(), String> {
    match stores
        .client
        .call_with_reply("orchestration.dispatchCommand", command)
        .recv()
        .await
    {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(error)) => Err(error),
        Err(_) => Err("Connection lost".into()),
    }
}

/// `forkSideChat`: the thread's latest stable point as a hidden side chat titled "Side chat".
fn fork_command(source: &str, target: &str) -> Value {
    json!({
        "type": "thread.fork",
        "commandId": crate::client::new_id(),
        "createdBy": "user",
        "creationSource": "web",
        "sourceThreadId": source,
        "targetThreadId": target,
        "sourcePoint": {"type": "latest_stable"},
        "sideChat": true,
        "title": "Side chat",
    })
}

/// `deleteThread`; `only_if_unused` keeps a side chat that has a run or a message.
fn delete_command(thread_id: &str, only_if_unused: bool) -> Value {
    let mut command = commands::delete(thread_id);
    if only_if_unused {
        command["onlyIfUnused"] = json!(true);
    }
    command
}

/// `useSideChat().open`: forks `parent_id`, sends `message` there with the parent composer's
/// mode and model, then shows the tab. Resolves false when nothing started, or another side
/// chat is still starting.
pub fn start(
    stores: &Stores,
    parent_id: &str,
    message: Option<Message>,
    runtime_mode: String,
    model: Option<Value>,
    cx: &mut App,
) -> Task<bool> {
    let pending = cx.default_global::<Pending>();
    if pending.starting {
        return Task::ready(false);
    }
    pending.starting = true;
    let stores = stores.clone();
    let parent_id = parent_id.to_owned();
    cx.spawn(async move |cx| {
        let started = run_start(&stores, &parent_id, message, runtime_mode, model, cx).await;
        cx.update(|cx| cx.default_global::<Pending>().starting = false);
        if let Err(error) = &started {
            let error = error.clone();
            cx.update(|cx| stores.notify_error(error, cx));
        }
        started.is_ok()
    })
}

async fn run_start(
    stores: &Stores,
    parent_id: &str,
    message: Option<Message>,
    runtime_mode: String,
    model: Option<Value>,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let target = crate::client::new_id();
    dispatch(stores, fork_command(parent_id, &target))
        .await
        .map_err(|error| failure(&t("Could not start a side chat."), error))?;
    // Drops the empty side chat a failed start leaves behind; one that got its message stays.
    let discard = |cx: &mut AsyncApp| {
        cx.update(|_| stores.dispatch(delete_command(&target, true)));
    };
    if !wait_for_shell(stores, &target, cx).await {
        discard(cx);
        return Err(t("The side chat was created, but it did not reach this client."));
    }
    let shell_mode = cx.update(|cx| {
        stores
            .shell
            .read(cx)
            .shell
            .thread(&target)
            .map(|t| t.runtime_mode.clone())
    });
    let Some(shell_mode) = shell_mode else {
        discard(cx);
        return Err(t("The side chat is no longer available."));
    };
    if shell_mode.as_deref() != Some(runtime_mode.as_str())
        && let Err(error) =
            dispatch(stores, commands::set_runtime_mode(&target, &runtime_mode)).await
    {
        discard(cx);
        return Err(failure(&t("Could not set the side chat's permission mode."), error));
    }
    // Send before showing the tab: closing a tab whose side chat has no run deletes it.
    match message {
        Some(message) => {
            let mut command = commands::send_message(
                &target,
                &message.text,
                &message.attachments,
                DispatchMode::Auto,
                model.as_ref(),
                false,
            );
            command["titleSeed"] = json!(message.title_seed);
            if let Some(context) = message.context {
                command["context"] = context;
            }
            if let Err(error) = dispatch(stores, command).await {
                discard(cx);
                return Err(failure(&t("Could not send the side chat message."), error));
            }
        }
        None => {
            if let Some(model) = model {
                cx.update(|cx| {
                    cx.default_global::<Pending>()
                        .models
                        .insert(target.clone(), model)
                });
            }
        }
    }
    cx.update(|cx| open_tab(stores, parent_id, &target, cx));
    Ok(())
}

/// `thrownErrorMessage(error) ?? fallback`.
fn failure(fallback: &str, error: String) -> String {
    if error.trim().is_empty() {
        fallback.to_owned()
    } else {
        error
    }
}

/// Opens a side chat as a tab of its parent's panel (`openThread`).
pub fn open_tab(stores: &Stores, parent_id: &str, thread_id: &str, cx: &mut App) {
    super::update(stores, parent_id, cx, |panel| panel.open_thread(thread_id));
}

/// The panel's "Side chat" row and shortcut: a side chat without a first message, on the
/// routed composer's mode and model.
pub fn launch(stores: &Stores, parent_id: &str, cx: &mut App) {
    let (mode, model) = match ComposerView::main(cx) {
        Some(composer) => composer.read(cx).send_settings(cx),
        None => (stores.config.read(cx).config.default_runtime_mode(), None),
    };
    start(stores, parent_id, None, mode, model, cx).detach();
}

/// `releaseSurfaceResources` for side chats: one the shell still lists is deleted with its tab
/// unless it has a run or a message; the server keeps those.
pub fn release_closed(stores: &Stores, surfaces: &[Surface], cx: &mut App) {
    for surface in surfaces {
        let Surface::Thread { thread_id } = surface else {
            continue;
        };
        let listed = stores
            .shell
            .read(cx)
            .shell
            .thread(thread_id)
            .is_some_and(|t| t.lineage.side_chat == Some(true));
        if listed {
            stores.dispatch(delete_command(thread_id, true));
        }
    }
}

/// The tab's title: the side chat's own, "Thread" until it loads.
pub fn title(stores: &Stores, thread_id: &str, cx: &App) -> String {
    stores
        .shell
        .read(cx)
        .shell
        .thread(thread_id)
        .map(|thread| thread.title.clone())
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| t("Thread"))
}

/// `sideChatTabState`: what the tab's dot says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabState {
    NeedsApproval,
    NeedsInput,
    Running,
}

fn tab_state(thread: &ThreadShell) -> Option<TabState> {
    let kind = thread
        .pending_runtime_request
        .as_ref()
        .and_then(|r| r.get("kind"))
        .and_then(Value::as_str);
    match kind {
        Some("user_input") => Some(TabState::NeedsInput),
        Some(_) => Some(TabState::NeedsApproval),
        None => thread.is_live().then_some(TabState::Running),
    }
}

/// `SideChatTabIcon`: 12px, with a static dot while it runs or waits on the user.
pub fn tab_icon(stores: &Stores, thread_id: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let thread = stores.shell.read(cx).shell.thread(thread_id);
    let icon = if thread.is_some_and(|t| t.lineage.side_chat != Some(true)) {
        Lucide::Bot
    } else {
        Lucide::MessagesSquare
    };
    let dot = thread.and_then(tab_state).map(|state| {
        let color = if state == TabState::Running {
            theme.muted_foreground
        } else {
            INFO.into()
        };
        div()
            .absolute()
            .top(px(-2.))
            .right(px(-2.))
            .size(px(6.))
            .rounded_full()
            .bg(color)
    });
    div()
        .relative()
        .size(px(12.))
        .flex_none()
        .child(lucide(icon).size(px(12.)))
        .children(dot)
        .into_any_element()
}

/// A side chat's tab (`SideThreadPane`): the header with its actions over the thread's own
/// timeline and composer.
pub struct SideChatView {
    stores: Stores,
    parent_id: String,
    thread_id: String,
    chat: Entity<ChatView>,
    deleting: bool,
    _subscriptions: Vec<Subscription>,
}

impl SideChatView {
    pub fn new(
        parent_id: String,
        thread_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = Stores::get(cx);
        let store: Entity<ThreadStore> = stores.open_side_thread(&thread_id, cx);
        let composer = cx.new(|cx| {
            let mut composer =
                ComposerView::for_thread(thread_id.clone(), store.clone(), window, cx);
            if let Some(model) = cx.default_global::<Pending>().models.remove(&thread_id) {
                composer.set_model_choice(model);
            }
            composer
        });
        let chat = cx.new(|cx| ChatView::embedded(composer, store, window, cx));
        let subscriptions = vec![cx.observe(&stores.shell, |_, _, cx| cx.notify())];
        Self {
            stores,
            parent_id,
            thread_id,
            chat,
            deleting: false,
            _subscriptions: subscriptions,
        }
    }

    /// Ends the side chat's stream once its tab is gone.
    pub fn release(&self, cx: &mut App) {
        self.stores.release_side_thread(&self.thread_id, cx);
    }

    fn shell<'a>(&self, cx: &'a App) -> Option<&'a ThreadShell> {
        self.stores.shell.read(cx).shell.thread(&self.thread_id)
    }

    /// "Add to chat": the side chat as a thread chip in the parent's next message.
    fn add_to_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self
            .shell(cx)
            .filter(|t| t.latest_user_message_at.is_some())
            .map(|t| t.title.clone())
        else {
            return;
        };
        let Some(composer) = ComposerView::main(cx) else {
            return;
        };
        let (parent, thread) = (self.parent_id.clone(), self.thread_id.clone());
        composer.update(cx, |composer, cx| {
            composer.add_thread_context(&parent, &thread, &title, window, cx)
        });
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let surface = Surface::Thread {
            thread_id: self.thread_id.clone(),
        };
        super::close_surfaces(&self.stores, &self.parent_id, vec![surface], window, cx);
    }

    /// `deleteSideChat`: asks first unless Settings turned that off, then closes the tab.
    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self.shell(cx).map(|t| t.title.clone()) else {
            return;
        };
        if self.deleting {
            return;
        }
        let view = cx.entity().downgrade();
        let delete = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.confirmed_delete(cx));
        };
        if !self.stores.prefs.read(cx).prefs.confirm_thread_delete {
            delete(window, cx);
            return;
        }
        open_confirm(
            dialog::Confirm {
                title: t_with("Delete side chat \"{title}\"?", &[("title", &title)]).into(),
                description: Some(t("This permanently clears its conversation history.").into()),
                destructive: true,
                on_confirm: Rc::new(delete),
            },
            window,
            cx,
        );
    }

    fn confirmed_delete(&mut self, cx: &mut Context<Self>) {
        self.deleting = true;
        cx.notify();
        let reply = self.stores.client.call_with_reply(
            "orchestration.dispatchCommand",
            delete_command(&self.thread_id, false),
        );
        let stores = self.stores.clone();
        let (parent, thread) = (self.parent_id.clone(), self.thread_id.clone());
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.deleting = false;
                cx.notify();
            });
            cx.update(|cx| match result {
                Ok(Ok(_)) => {
                    let id = format!("thread:{thread}");
                    super::update(&stores, &parent, cx, |panel| panel.close(&[id]));
                }
                Ok(Err(error)) => stores.toast(
                    ToastKind::Error,
                    t("Could not delete the side chat"),
                    Some(error.into()),
                    Some(5),
                    cx,
                ),
                Err(_) => {}
            });
        })
        .detach();
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let shell = self.shell(cx);
        let title = shell
            .map(|thread| thread.title.clone())
            .unwrap_or_else(|| t("Side chat"));
        // Closing an unused side chat deletes it, which would leave the link unreadable.
        let can_add = shell.is_some_and(|t| t.latest_user_message_at.is_some());
        let can_delete = shell.is_some() && !self.deleting;
        let (fg, accent, page) = (theme.foreground, theme.accent, theme.background);
        // `aria-disabled:opacity-64`, precomposed: GPUI fades each primitive on its own.
        let faded = |color: Hsla| page.blend(color.opacity(0.64));
        let add = div()
            .id("side-chat-add")
            .debug_selector(|| "Add to chat".into())
            .h(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .px_2()
            .rounded(px(6.))
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(if can_add { fg } else { faded(fg) })
            .map(|b| {
                if can_add {
                    b.cursor_pointer().hover(move |b| b.bg(accent))
                } else {
                    let hover = faded(accent);
                    b.cursor(CursorStyle::OperationNotAllowed)
                        .hover(move |b| b.bg(hover))
                }
            })
            .tooltip(tip(if can_add {
                t("Adds this side chat to the main thread's next message.")
            } else {
                t("Available after the first message.")
            }))
            .child(t_jsx("Add to chat"))
            .on_click(cx.listener(|this, _, window, cx| this.add_to_chat(window, cx)));
        let icon_button = |id: &'static str, label: &'static str, icon: Icon, enabled: bool| {
            let muted = crate::theme::extra(cx).icon_muted;
            div()
                .id(id)
                .debug_selector(|| label.into())
                .size(px(24.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .map(|b| {
                    if enabled {
                        b.cursor_pointer().hover(move |b| b.bg(accent))
                    } else {
                        b
                    }
                })
                .child(
                    icon.size(px(14.))
                        .text_color(if enabled { muted } else { faded(muted) }),
                )
        };
        let delete = icon_button(
            "side-chat-delete",
            "Delete side chat",
            Icon::empty().path("icons/trash-2.svg"),
            can_delete,
        )
        .when(can_delete, |b| {
            b.on_click(cx.listener(|this, _, window, cx| this.delete(window, cx)))
        });
        let close = icon_button(
            "side-chat-close",
            "Close side chat",
            lucide(Lucide::X),
            true,
        )
        .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)));
        h_flex()
            .h(px(36.))
            .flex_none()
            .gap_1()
            .pl_3()
            .pr_1()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .child(add)
            .child(delete)
            .child(close)
            .into_any_element()
    }
}

/// "This side chat was deleted." where its thread used to be.
pub fn deleted(cx: &App) -> AnyElement {
    div()
        .p_3()
        .tw_xs()
        .text_color(cx.theme().muted_foreground)
        .child(t_jsx("This side chat was deleted."))
        .into_any_element()
}

impl Render for SideChatView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = &self.stores.shell.read(cx).shell;
        // `renderState === "missing"`: the shell has loaded and no longer lists it.
        let missing = shell.thread(&self.thread_id).is_none() && shell.sequence > 0;
        let body = if missing {
            deleted(cx)
        } else {
            self.chat
                .clone()
                .cached(StyleRefinement::default().flex_1().min_h_0().w_full())
                .into_any_element()
        };
        v_flex()
            .id(SharedString::from(format!(
                "side-chat-pane-{}",
                self.thread_id
            )))
            .size_full()
            .min_h_0()
            .child(self.render_header(cx))
            .child(body)
    }
}

/// `api.dialogs.confirm` from the panel, in the window's dialog layer.
fn open_confirm(confirm: dialog::Confirm, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ConfirmView {
        confirm,
        focus: cx.focus_handle(),
    });
    let focus = view.read(cx).focus.clone();
    crate::ui::details::overlay::open(view.into(), &focus, window, cx);
}

struct ConfirmView {
    confirm: dialog::Confirm,
    focus: FocusHandle,
}

impl Render for ConfirmView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        dialog::confirm(
            &self.confirm,
            &self.focus,
            crate::ui::details::overlay::close,
            cx,
        )
    }
}
