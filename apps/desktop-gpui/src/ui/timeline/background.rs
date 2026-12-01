//! `BackgroundWorkDetails.tsx` with `CommandOutputPanel.tsx`: the "Background work" dialog,
//! each task's command and, while it runs, its streamed output.

use super::Ctx;
use crate::client::StreamItem;
use crate::model::activity;
use crate::model::shell::BackgroundTask;
use crate::model::thread::ThreadDetail;
use crate::i18n::t_jsx;
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

/// The task's turn item: by id when it names one, else by its native item id.
fn task_item<'a>(detail: &'a ThreadDetail, task: &BackgroundTask) -> Option<&'a crate::model::thread::TurnItem> {
    detail.items.iter().rev().find(|item| match &task.item_id {
        Some(id) => item.id == *id,
        None => {
            let native = item
                .raw
                .pointer("/nativeItemRef/nativeId")
                .and_then(Value::as_str)
                .filter(|n| !n.is_empty())
                .unwrap_or(&item.id);
            Some(native) == task.native_item_id.as_deref().or(Some(task.task_id.as_str()))
        }
    })
}

/// `OrchestrationV2CommandOutputFrame`s folded into the text so far.
#[derive(Default)]
struct Output {
    text: String,
    truncated: bool,
    running: bool,
    loaded: bool,
    error: Option<String>,
}

/// One task's section.
struct Section {
    task_id: String,
    title: String,
    waiting: bool,
    command: Option<String>,
    child_thread_id: Option<String>,
    output: Option<Entity<OutputPanel>>,
}

pub struct BackgroundDialog {
    ctx: Ctx,
    focus: FocusHandle,
    sections: Vec<Section>,
}

/// `CommandOutputPanel`: subscribes only while the dialog shows it.
struct OutputPanel {
    output: Output,
    scroll: ScrollHandle,
    _task: Task<()>,
}

impl OutputPanel {
    fn new(ctx: &Ctx, thread_id: &str, item_id: &str, cx: &mut Context<Self>) -> Self {
        let items = ctx.stores.client.stream(
            "orchestration.subscribeCommandOutput",
            json!({"threadId": thread_id, "itemId": item_id}),
        );
        let task = cx.spawn(async move |this, cx| {
            while let Ok(item) = items.recv().await {
                let alive = this.update(cx, |this, cx| {
                    match item {
                        StreamItem::Item(frame) => {
                            let text = frame.get("text").and_then(Value::as_str).unwrap_or("");
                            if frame.get("kind").and_then(Value::as_str) == Some("append") {
                                this.output.text.push_str(text);
                            } else {
                                this.output.text = text.to_owned();
                            }
                            this.output.truncated = frame.get("truncated").and_then(Value::as_bool) == Some(true);
                            this.output.running = frame.get("running").and_then(Value::as_bool) == Some(true);
                            this.output.loaded = true;
                            // Follow the output while it grows.
                            this.scroll.scroll_to_bottom();
                        }
                        StreamItem::End(result) => {
                            this.output.loaded = true;
                            if let Err(error) = result {
                                this.output.error = Some(crate::model::vcs::error_message(&error));
                            }
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Self {
            output: Output::default(),
            scroll: ScrollHandle::new(),
            _task: task,
        }
    }
}

/// Escape sequences dropped: the panel shows the output's text.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.peek() == Some(&'\\')) {
                            break;
                        }
                    }
                }
                _ => {
                    chars.next();
                }
            }
        } else if c != '\r' {
            out.push(c);
        }
    }
    out
}

impl Render for OutputPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let output = &self.output;
        let note = |text: String| div().italic().text_color(theme.muted_foreground).child(text);
        if output.text.is_empty() {
            return match (&output.error, output.loaded) {
                (Some(error), _) => div()
                    .text_color(theme.danger)
                    .child(crate::i18n::t_text("Couldn't load output: {1}", &[error.as_str()], None))
                    .into_any_element(),
                (None, false) => note(t_jsx("Loading output…")).into_any_element(),
                (None, true) if output.running => div().into_any_element(),
                (None, true) => note(t_jsx("No output.")).into_any_element(),
            };
        }
        div()
            .id("command-output")
            .max_h(px(320.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .text_color(theme.muted_foreground)
            .when(output.truncated, |d| d.child(note(t_jsx("Earlier output not shown"))))
            .child(div().whitespace_normal().child(plain(&output.text)))
            .into_any_element()
    }
}

impl BackgroundDialog {
    pub fn open(ctx: &Ctx, tasks: &[BackgroundTask], window: &mut Window, cx: &mut App) {
        let detail = ctx.stores.thread.read(cx).detail.clone();
        let streams = ctx.stores.config.read(cx).config.capability("commandOutputStreaming");
        let ctx = ctx.clone();
        let tasks = tasks.to_vec();
        let dialog = cx.new(|cx| {
            let sections = tasks
                .iter()
                .map(|task| {
                    let item = task_item(&detail, task);
                    let command = task.command.clone().or_else(|| {
                        item.filter(|i| i.kind == "command_execution")
                            .and_then(|i| i.str("input").map(str::to_owned))
                    });
                    let description = task.description.as_deref().map(str::trim).filter(|d| !d.is_empty());
                    let title = match (description, &command) {
                        (Some(d), Some(c)) if d != c.trim() => d.to_owned(),
                        (Some(d), None) => d.to_owned(),
                        (_, Some(_)) => crate::i18n::t_ctx("Command", "title of a background shell command"),
                        (None, None) => activity::kind_title(&task.kind),
                    };
                    let item_id = task.item_id.clone().or_else(|| {
                        item.filter(|i| i.kind == "command_execution").map(|i| i.id.clone())
                    });
                    let running = item.is_some_and(|i| i.status == "running");
                    let output = item_id.filter(|_| streams && running).map(|item_id| {
                        let thread = task
                            .source_thread_id
                            .clone()
                            .or_else(|| item.and_then(|i| i.str("threadId").map(str::to_owned)))
                            .unwrap_or_else(|| ctx.thread_id.clone());
                        cx.new(|cx| OutputPanel::new(&ctx, &thread, &item_id, cx))
                    });
                    Section {
                        task_id: task.task_id.clone(),
                        title,
                        waiting: activity::holds_completion(std::slice::from_ref(task)),
                        command,
                        child_thread_id: (task.kind == "subagent").then(|| task.child_thread_id.clone()).flatten(),
                        output,
                    }
                })
                .collect();
            Self {
                ctx: ctx.clone(),
                focus: cx.focus_handle(),
                sections,
            }
        });
        let focus = dialog.read(cx).focus.clone();
        crate::ui::details::overlay::open(dialog.into(), &focus, window, cx);
    }
}

impl Render for BackgroundDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let close = |window: &mut Window, cx: &mut App| crate::ui::details::overlay::close(window, cx);
        let sections = self.sections.iter().map(|section| {
            let open = section.child_thread_id.clone().map(|child| {
                let (stores, current) = (self.ctx.stores.clone(), self.ctx.thread_id.clone());
                super::button(
                    SharedString::from(format!("background-open-{}", section.task_id)),
                    None,
                    t_jsx("Open subagent"),
                    Variant::Outline,
                    super::Size::Sm,
                    true,
                    cx,
                )
                .on_click(move |_, window, cx| {
                    close(window, cx);
                    super::open_thread(&stores, &current, &child, false, cx);
                })
            });
            v_flex()
                .gap_2()
                .tw_sm()
                .child(
                    h_flex()
                        .justify_between()
                        .gap_3()
                        .child(div().font_weight(FontWeight::MEDIUM).child(section.title.clone()))
                        .child(
                            div()
                                .flex_none()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(if section.waiting {
                                    crate::i18n::t_ctx("Waiting", "status of background work")
                                } else {
                                    crate::i18n::t_ctx("Running", "status of background work")
                                }),
                        ),
                )
                .when_some(section.command.clone(), |d, command| {
                    d.child(
                        div()
                            .p_3()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.muted.opacity(0.2))
                            .font_family(theme.mono_font_family.clone())
                            .tw_xs()
                            .whitespace_normal()
                            .child(command),
                    )
                })
                .when_some(section.output.clone(), |d, output| {
                    d.child(
                        div()
                            .font_family(theme.mono_font_family.clone())
                            .tw_xs()
                            .child(output),
                    )
                })
                .children(open.map(|b| h_flex().child(b)))
        });
        dialog::overlay("background-work", cx)
            .track_focus(&self.focus)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    close(window, cx);
                }
            })
            .on_click(move |_, window, cx| close(window, cx))
            .child(
                dialog::popup("background-work-popup", 512., cx)
                    .child(dialog::header(t_jsx("Background work"), None, cx))
                    .child(
                        v_flex()
                            .id("background-work-panel")
                            .px_6()
                            .pt_1()
                            .pb_6()
                            .gap_5()
                            .overflow_y_scroll()
                            .children(sections),
                    )
                    .child(dialog::close_button("background-work-close", cx).on_click(move |_, window, cx| close(window, cx))),
            )
    }
}
