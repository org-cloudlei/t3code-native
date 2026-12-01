//! `WorktreeSetupCard.tsx`: the stages of preparing a thread's worktree, from
//! `subscribeWorktreeSetup`, with the setup script's last lines and Cancel while it runs.

use super::{Ctx, Size, button, work_log_row};
use crate::i18n::t;
use crate::model::timeline::{format_duration, now_ms};
use crate::model::timestamp_ms;
use crate::theme;
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::ui::dialog::Variant;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `worktreeSetupAgentStarted`.
pub fn agent_started(snapshot: &Value) -> bool {
    stages(snapshot)
        .iter()
        .any(|s| text(s, "id") == Some("agent") && text(s, "status") == Some("done"))
}

fn stages(snapshot: &Value) -> Vec<Value> {
    snapshot.get("stages").and_then(Value::as_array).cloned().unwrap_or_default()
}

fn any_failed(snapshot: &Value) -> bool {
    stages(snapshot).iter().any(|s| text(s, "status") == Some("failed"))
}

/// `resolveVisibleWorktreeSetup` for the live snapshot: a finished setup stays while the
/// thread has not started, or while a stage failed.
pub fn visible(snapshot: &Value, any_run_started: bool, follow_up_sent: bool) -> bool {
    match text(snapshot, "phase") {
        Some("running") => true,
        _ if follow_up_sent => false,
        Some("done") => !any_run_started || any_failed(snapshot),
        _ => true,
    }
}

fn header_label(snapshot: &Value) -> String {
    match text(snapshot, "phase") {
        Some("running") => t("Setting up worktree…"),
        Some("done") if any_failed(snapshot) => t("Worktree ready, setup script failed"),
        Some("done") => t("Worktree ready"),
        Some("failed") => t("Worktree setup failed"),
        _ => t("Worktree setup cancelled"),
    }
}

/// `worktreeSetupStageLabel`.
fn stage_label(id: &str) -> String {
    match id {
        "fetch" => t("Fetch base branch"),
        "checkout" => t("Check out files"),
        "submodules" => t("Init submodules"),
        "setup-script" => t("Run setup script"),
        _ => t("Start agent"),
    }
}

/// A finished duration, or the running one.
fn elapsed(started: Option<&str>, ended: Option<&str>, live: bool) -> Option<String> {
    let start = timestamp_ms(started)?;
    let end = match timestamp_ms(ended) {
        Some(end) => end,
        None if live => now_ms(),
        None => return None,
    };
    Some(format_duration((end - start).max(0)))
}

fn stage_icon(status: &str) -> Lucide {
    match status {
        "done" => Lucide::Check,
        // `Spinner` turns; here the glyph holds still, since nothing repaints at rest.
        "running" => Lucide::LoaderCircle,
        "failed" => Lucide::X,
        "warning" => Lucide::CircleAlert,
        "skipped" => Lucide::Minus,
        _ => Lucide::Circle,
    }
}

fn stage_color(status: &str, cx: &App) -> Hsla {
    let theme = cx.theme();
    let extra = theme::extra(cx);
    match status {
        "failed" => extra.error_foreground,
        "warning" => extra.warning_foreground,
        "pending" => theme.background.blend(extra.secondary_label.opacity(0.4)),
        _ => extra.secondary_label,
    }
}

/// `WorktreeSetupCard`; `embedded` once the agent took over and only a summary line remains.
pub fn render(ctx: &Ctx, snapshot: &Value, embedded: bool, details_open: bool, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let extra = theme::extra(cx);
    let phase = text(snapshot, "phase").unwrap_or("running");
    let running = phase == "running";
    let collapsed = embedded && !running;
    let show_header = !embedded && !running && phase != "done";
    let small = |s: Option<String>| {
        s.map(|s| {
            div()
                .flex_none()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(s)
                .into_any_element()
        })
    };
    let icon = |status: &str| {
        lucide(stage_icon(status))
            .size(px(16.))
            .text_color(if status == "pending" {
                theme.background.blend(extra.icon_muted.opacity(0.4))
            } else {
                extra.icon_muted
            })
    };
    let mut card = v_flex().min_w_0();
    if show_header {
        let failed = phase == "failed";
        card = card.child(
            h_flex()
                .h(px(24.))
                .px_1()
                .pt_1()
                .pb_2()
                .border_b_1()
                .border_color(theme.border.opacity(0.6))
                .gap_2()
                .tw_sm()
                .text_color(if failed { extra.error_foreground } else { theme.muted_foreground })
                .child(div().min_w_0().truncate().child(header_label(snapshot)))
                .child(div().flex_1())
                .children(small(elapsed(text(snapshot, "startedAt"), text(snapshot, "endedAt"), false))),
        );
    }
    if collapsed {
        let status = if matches!(phase, "failed" | "cancelled") || any_failed(snapshot) {
            "failed"
        } else {
            "done"
        };
        card = card.child(work_log_row(
            icon(status),
            div().text_color(stage_color(status, cx)).child(header_label(snapshot)),
            small(elapsed(text(snapshot, "startedAt"), text(snapshot, "endedAt"), false)),
            false,
            cx,
        ));
    } else {
        let script = snapshot.pointer("/setupScript/name").and_then(Value::as_str);
        let mut list = v_flex().when(show_header, |l| l.pt_1p5());
        for stage in stages(snapshot) {
            let id = text(&stage, "id").unwrap_or("");
            let status = text(&stage, "status").unwrap_or("pending");
            let label = match (id, script) {
                ("setup-script", Some(name)) => name.to_owned(),
                _ => stage_label(id),
            };
            let trailing = match status {
                "pending" => None,
                "skipped" => Some(text(&stage, "detail").map_or_else(
                    || crate::i18n::t_ctx("skipped", "worktree setup stage status"),
                    str::to_owned,
                )),
                "running" if id == "checkout" => stage
                    .get("percent")
                    .and_then(Value::as_i64)
                    .map(|p| format!("{p}%"))
                    .or_else(|| text(&stage, "detail").map(str::to_owned)),
                _ => text(&stage, "detail").map(str::to_owned),
            };
            let time = (!matches!(status, "skipped" | "pending"))
                .then(|| {
                    elapsed(
                        text(&stage, "startedAt"),
                        text(&stage, "endedAt").or(text(snapshot, "endedAt")),
                        running,
                    )
                })
                .flatten();
            let trailing = h_flex()
                .gap_1p5()
                .children(trailing.map(|t| {
                    div()
                        .max_w(px(240.))
                        .min_w_0()
                        .truncate()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(t)
                }))
                .children(small(time));
            list = list.child(work_log_row(
                icon(status),
                div().text_color(stage_color(status, cx)).child(label),
                Some(trailing.into_any_element()),
                false,
                cx,
            ));
            let tail: Vec<String> = stage
                .get("tail")
                .and_then(Value::as_array)
                .map(|t| t.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default();
            if id == "setup-script" && (status == "failed" || (status == "running" && !tail.is_empty())) {
                let failed = status == "failed";
                let lines: Vec<String> = (0..4)
                    .map(|slot| {
                        tail.len()
                            .checked_sub(4 - slot)
                            .and_then(|i| tail.get(i))
                            .cloned()
                            .filter(|l| !l.is_empty())
                            .unwrap_or_else(|| "\u{a0}".into())
                    })
                    .collect();
                list = list.child(
                    v_flex()
                        .mb_1()
                        .ml_8()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(if failed { theme.danger.opacity(0.2) } else { theme.border })
                        .bg(if failed {
                            theme.background.blend(theme.danger.opacity(0.06))
                        } else {
                            extra.code_block_bg
                        })
                        .font_family(theme.mono_font_family.clone())
                        .tw_2xs()
                        .line_height(relative(1.625))
                        .text_color(if failed { extra.error_foreground } else { theme.muted_foreground })
                        .children(lines.into_iter().map(|l| div().truncate().child(l))),
                );
            }
        }
        card = card.child(list);
    }
    if phase == "failed"
        && let Some(error) = text(snapshot, "error")
    {
        card = card.child(div().mt_1().ml_8().tw_xs().text_color(theme.muted_foreground).child(error.to_owned()));
    }
    let toggle = {
        let cards = ctx.cards.clone();
        button(
            "worktree-details",
            Some(if details_open { Lucide::ChevronDown } else { Lucide::ChevronRight }),
            t_jsx("Details"),
            Variant::GhostMuted,
            Size::Xs,
            true,
            cx,
        )
        .on_click(move |_, _, cx| {
            cards.update(cx, |cards, cx| {
                cards.worktree_details = !cards.worktree_details;
                cx.notify();
            })
        })
    };
    let cancel = (running && !embedded).then(|| {
        let (stores, thread) = (ctx.stores.clone(), text(snapshot, "threadId").unwrap_or(&ctx.thread_id).to_owned());
        button("worktree-cancel", Some(Lucide::X), t_jsx("Cancel"), Variant::GhostMuted, Size::Xs, true, cx)
            .on_click(move |_, _, _| stores.client.call("worktreeSetup.cancel", json!({"threadId": thread})))
    });
    card = card.child(h_flex().mt_0p5().ml(px(25.)).flex_wrap().gap_0p5().child(toggle).children(cancel));
    if details_open {
        let row = |label: String, value: Option<&str>| {
            value.map(|value| {
                h_flex()
                    .gap_3()
                    .child(div().w(px(48.)).flex_none().text_color(theme.foreground.opacity(0.8)).child(label))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(theme.mono_font_family.clone())
                            .child(value.to_owned()),
                    )
            })
        };
        card = card.child(
            v_flex()
                .mt_1()
                .mb_1p5()
                .ml_8()
                .gap_0p5()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .children(row(t_jsx("Branch"), text(snapshot, "branch")))
                .children(row(t_jsx_ctx("Base", "git base branch"), text(snapshot, "baseRef")))
                .children(row(t_jsx("Path"), text(snapshot, "worktreePath")))
                .children(row(
                    t_jsx_ctx("Setup", "setup script"),
                    snapshot.pointer("/setupScript/command").and_then(Value::as_str),
                )),
        );
    }
    card.into_any_element()
}
