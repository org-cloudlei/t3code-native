//! Asking before a project's own worktree commands run (`worktreeLayoutApproval.ts`,
//! `WorktreeLayoutApprovalDialogHost.tsx`): a send that creates a worktree first reads the
//! commands the checkout's `t3.json` declares, and any whose text nobody approved yet are shown
//! for approval. They run on the environment's machine with the user's permissions, outside any
//! agent sandbox, so a changed text asks again.

use crate::i18n::{t, t_text};
use crate::i18n::t_jsx;
use crate::state::Stores;
use crate::ui::details::overlay;
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;

/// `WorktreeLayoutApprovalOutcome`.
pub enum Outcome {
    Proceed,
    Cancelled,
    Blocked(String),
}

type Done = Rc<RefCell<Option<Box<dyn FnOnce(Outcome, &mut Window, &mut App)>>>>;

/// `WORKTREE_LAYOUT_COMMAND_LABELS`, as English catalog sources.
pub fn command_label(kind: &str) -> &'static str {
    match kind {
        "remove" => "Runs when a thread's worktree is removed",
        _ => "Runs when a worktree thread starts, and when its folder is restored",
    }
}

/// `ensureWorktreeLayoutApproved`: reads the project's commands and, when some need approval,
/// asks; a refused read proceeds, as the server decides then.
pub fn ensure_approved(
    stores: &Stores,
    project_id: &str,
    project_title: &str,
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(Outcome, &mut Window, &mut App) + 'static,
) {
    let done: Done = Rc::new(RefCell::new(Some(Box::new(done))));
    let reply = stores.client.call_with_reply(
        "workspace.layoutCommands",
        json!({"projectId": project_id}),
    );
    let (stores, project_id, title) = (stores.clone(), project_id.to_owned(), project_title.to_owned());
    window
        .spawn(cx, async move |cx| {
            let result = reply.recv().await;
            let commands: Vec<Value> = match result {
                Ok(Ok(value)) => value
                    .get("commands")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|c| c.get("approved") != Some(&json!(true)))
                    .cloned()
                    .collect(),
                _ => Vec::new(),
            };
            let _ = cx.update(|window, cx| {
                // An approval would change nothing under a policy that turns them off; the
                // server's refusal names it.
                let denied = stores
                    .config
                    .read(cx)
                    .config
                    .raw
                    .pointer("/managedPolicy/limits/worktreeLayoutCommands")
                    == Some(&json!(false));
                if commands.is_empty() || denied {
                    finish(&done, Outcome::Proceed, window, cx);
                    return;
                }
                let view = cx.new(|cx| ApprovalView {
                    stores: stores.clone(),
                    project_id: project_id.clone(),
                    title: title.clone(),
                    commands: commands.clone(),
                    approving: false,
                    focus: cx.focus_handle(),
                    done: done.clone(),
                });
                let focus = view.read(cx).focus.clone();
                overlay::open(view.into(), &focus, window, cx);
            });
        })
        .detach();
}

fn finish(done: &Done, outcome: Outcome, window: &mut Window, cx: &mut App) {
    if let Some(done) = done.borrow_mut().take() {
        done(outcome, window, cx);
    }
}

struct ApprovalView {
    stores: Stores,
    project_id: String,
    title: String,
    commands: Vec<Value>,
    approving: bool,
    focus: FocusHandle,
    done: Done,
}

impl ApprovalView {
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        overlay::close(window, cx);
        finish(&self.done, Outcome::Cancelled, window, cx);
    }

    /// Approves the text this dialog shows, not whatever the file says by now.
    fn approve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.approving {
            return;
        }
        self.approving = true;
        cx.notify();
        let approvals: Vec<Value> = self
            .commands
            .iter()
            .map(|c| json!({"kind": c.get("kind"), "command": c.get("command")}))
            .collect();
        let reply = self.stores.client.call_with_reply(
            "workspace.approveLayoutCommands",
            json!({"projectId": self.project_id, "approvals": approvals}),
        );
        let done = self.done.clone();
        cx.spawn_in(window, async move |_, cx| {
            let result = reply.recv().await;
            let _ = cx.update(|window, cx| {
                overlay::close(window, cx);
                let outcome = match result {
                    Ok(Ok(_)) => Outcome::Proceed,
                    Ok(Err(error)) => Outcome::Blocked(crate::model::vcs::error_message(&error)),
                    Err(_) => Outcome::Blocked(t("Could not approve the worktree layout command.")),
                };
                finish(&done, outcome, window, cx);
            });
        })
        .detach();
    }
}

impl Render for ApprovalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let description = t_text(
            "{1} sets up worktree threads with its own commands from <code>t3.json</code>. They run on this environment's machine with your permissions, outside any agent sandbox. You are asked again whenever their text changes.",
            &[&self.title],
            None,
        );
        let commands = self.commands.iter().map(|command| {
            let kind = command.get("kind").and_then(Value::as_str).unwrap_or_default();
            let text = command
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            v_flex()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(t(command_label(kind))),

                )
                .child(
                    div()
                        .id(SharedString::from(format!("layout-approval-{kind}")))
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
                )
        });
        let approving = self.approving;
        dialog::overlay("layout-approval", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel(window, cx);
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx)))
            .child(
                dialog::popup("layout-approval-popup", 672., cx)
                    .child(
                        dialog::header(
                            t_jsx("Let this project run its worktree commands?"),
                            Some(description.into()),
                            cx,
                        )
                        .child(v_flex().gap_3().pt_2().children(commands)),
                    )
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button("layout-approval-cancel", None, t_jsx("Cancel"), Variant::Outline, cx)
                                    .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
                            )
                            .child(
                                dialog::button_with(
                                    "layout-approval-approve",
                                    None,
                                    t_jsx("Approve and continue"),

                                    Variant::Primary,
                                    !approving,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, window, cx| this.approve(window, cx))),
                            ),
                    ),
            )
    }
}
