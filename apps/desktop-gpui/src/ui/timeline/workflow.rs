//! `WorkflowOpeningBlock.tsx`: a workflow coordinator's thread opens with its script, shown as
//! the workflow's plan: what it is, its agents by phase, and the script, folded when long.

use super::Ctx;
use crate::model::activity;
use crate::model::subagent_workflow::{self as workflow, Member, Opening};
use crate::model::timeline::now_ms;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// The folds clip with `max-h-44`.
const FOLDED_HEIGHT: f32 = 176.;
/// `useTallEnoughToFold`: the content is at least twice the folded height.
const TALL_ENOUGH: f32 = FOLDED_HEIGHT * 2.;
/// What a fenced code block takes around its lines in the timeline's markdown, and per line.
const CODE_CHROME: f32 = 56.;
const CODE_LINE: f32 = 20.;
/// `FOLDED_SCRIPT_MASK`: the folded script fades out over its last 1.75rem.
const MASK: f32 = 28.;

/// `scriptMarkdown`: the script as a fenced block, its fence longer than any run of backticks in it.
fn script_markdown(script: &str) -> String {
    let mut longest = 2;
    let mut run = 0;
    for c in script.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(longest + 1);
    format!("{fence}javascript\n{}\n{fence}", script.trim_end())
}

/// Whether the script is tall enough to fold. GPUI lays a row out once, so the height is
/// read from its lines, which a code block does not wrap.
fn tall_enough(script: &str) -> bool {
    let lines = script.trim_end().lines().count().max(1) as f32;
    CODE_CHROME + lines * CODE_LINE >= TALL_ENOUGH
}

/// What a member says under its title: its outcome once it ended, else its progress.
fn member_detail(member: &Member) -> Option<String> {
    let raw = if workflow::is_terminal(&member.status) {
        member.error.clone().or(member.result.clone()).or(member.progress.clone())
    } else {
        member.progress.clone()
    }?;
    let text = raw.replace('`', "").split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

/// `WorkflowMemberRow`: the agent's avatar and status, its title and latest word, how long it
/// took, and a chevron when its thread opens.
fn member_row(ctx: &Ctx, member: &Member, driver: &str, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let failed = member.status == "failed";
    let elapsed = member.started_ms.and_then(|_| {
        activity::elapsed_ms(&member.status, member.started_ms, member.completed_ms, now_ms())
            .map(activity::format_elapsed_seconds)
    });
    let id = SharedString::from(format!("workflow-member-{}", member.id));
    let row = h_flex()
        .id(id.clone())
        .group(id.clone())
        .w_full()
        .min_w_0()
        .gap(px(10.))
        .px_2()
        .py_1p5()
        .rounded(px(6.))
        .child(super::lifecycle::avatar(driver, Some(&member.status), cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(member.title.clone()),
                )
                .children(member_detail(member).map(|detail| {
                    div()
                        .truncate()
                        .tw_2xs()
                        .line_height(relative(1.625))
                        .text_color(if failed { theme.danger } else { theme.muted_foreground })
                        .child(detail)
                })),
        )
        .children(elapsed.map(|text| {
            div().flex_none().tw_xs().text_color(theme.muted_foreground).child(text)
        }));
    let Some(child) = member.child_thread_id.clone() else {
        return row.into_any_element();
    };
    let (stores, current) = (ctx.stores.clone(), ctx.thread_id.clone());
    let accent = theme.accent;
    let foreground = theme.foreground;
    row.cursor_pointer()
        .hover(move |s| s.bg(accent.opacity(0.2)))
        .child(
            div()
                .id(SharedString::from(format!("workflow-member-chevron-{}", member.id)))
                .flex_none()
                .text_color(theme.muted_foreground.opacity(0.6))
                .group_hover(id, move |s| s.text_color(foreground))
                .child(lucide(Lucide::ChevronRight).size(px(14.))),
        )
        .on_click(move |event, _, cx| {
            let alternate = event.modifiers().secondary(cx);
            super::open_thread(&stores, &current, &child, alternate, cx)
        })
        .into_any_element()
}

/// `WorkflowOpeningBlock`.
/// `find` marks the script's matches; while find is open the script shows whole, as a match
/// inside the fold opens it (`findRevealRef`).
pub fn opening_block(
    ctx: &Ctx,
    opening: &Opening,
    find: Option<crate::ui::markdown::FindMarks>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let headline = workflow::headline(opening);
    let driver = opening.driver.clone().unwrap_or_default();
    // Members open only once the coordinator, and so its provider, is known.
    let rows = |members: &[Member]| -> Vec<AnyElement> {
        if opening.provider_instance_id.is_none() {
            return Vec::new();
        }
        members.iter().map(|m| member_row(ctx, m, &driver, cx)).collect()
    };
    let header = h_flex()
        .min_w_0()
        .items_start()
        .gap_2()
        .child(
            lucide(Lucide::Workflow)
                .mt_0p5()
                .size(px(14.))
                .flex_none()
                .text_color(theme.muted_foreground),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .tw_2xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .child(crate::i18n::t_jsx("Workflow started")),
                )
                .child(
                    div()
                        .truncate()
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(headline.title.clone()),
                )
                .children(headline.description.map(|description| {
                    div().tw_xs().text_color(theme.muted_foreground).child(description)
                })),
        )
        .children(headline.agents.map(|agents| {
            div()
                .flex_none()
                .tw_2xs()
                .text_color(theme.muted_foreground)
                .child(agents)
        }));
    let phases = opening.group.iter().flat_map(|g| &g.phases).filter(|p| !p.members.is_empty());
    let phases: Vec<AnyElement> = phases
        .map(|phase| {
            v_flex()
                .child(
                    h_flex()
                        .items_baseline()
                        .gap_2()
                        .px_2()
                        .pb_0p5()
                        .tw_2xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .child(div().min_w_0().truncate().child(phase.title.clone()))
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::NORMAL)
                                .child(format!("{}/{}", phase.settled, phase.members.len())),
                        ),
                )
                .child(v_flex().children(rows(&phase.members)))
                .into_any_element()
        })
        .collect();
    let unphased = opening
        .group
        .as_ref()
        .filter(|g| !g.unphased.is_empty())
        .map(|g| v_flex().children(rows(&g.unphased)));
    v_flex()
        .min_w_0()
        .gap_3()
        .px_1()
        .py_0p5()
        .child(header)
        .children(phases)
        .children(unphased)
        .child(script(ctx, &opening.message_id, &opening.script, find, cx))
        .into_any_element()
}

/// `WorkflowScript`: the script as a code block, folded to `max-h-44` when it is at least twice
/// that, with "Show full script" and "Show less".
fn script(
    ctx: &Ctx,
    message_id: &str,
    script: &str,
    find: Option<crate::ui::markdown::FindMarks>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let expanded = ctx.cards.read(cx).scripts_expanded.contains(message_id);
    let can_fold = tall_enough(script);
    let folded = can_fold && !expanded && find.is_none();
    let background = theme.background;
    let content = div()
        .relative()
        .when(folded, |d| d.max_h(px(FOLDED_HEIGHT)).overflow_hidden())
        .child(
            crate::ui::markdown::markdown(format!("workflow-script-{message_id}"), &script_markdown(script))
                .find(find),
        )
        .when(folded, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(MASK))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(background.opacity(0.), 0.),
                        linear_color_stop(background, 1.),
                    )),
            )
        });
    let toggle = can_fold.then(|| {
        let cards = ctx.cards.clone();
        let id = message_id.to_owned();
        h_flex().ml(px(-4.)).child(
            crate::ui::dialog::button(
                SharedString::from(format!("workflow-script-fold-{message_id}")),
                None,
                if expanded { crate::i18n::t("Show less") } else { crate::i18n::t("Show full script") },
                crate::ui::dialog::Variant::GhostMuted,
                cx,
            )
            // `size="xs"`: 24px tall, 7px across, `text-xs`.
            .h(px(24.))
            .px(px(7.))
            .gap(px(6.))
            .tw_xs()
            .on_click(move |_, _, cx| {
                cards.update(cx, |cards, cx| {
                    if !cards.scripts_expanded.remove(&id) {
                        cards.scripts_expanded.insert(id.clone());
                    }
                    cx.notify();
                })
            }),
        )
    });
    div().child(content).children(toggle).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{script_markdown, tall_enough};

    #[test]
    fn the_fence_outgrows_the_script_backticks() {
        assert_eq!(script_markdown("a\n"), "```javascript\na\n```");
        assert_eq!(script_markdown("x = ````y````"), "`````javascript\nx = ````y````\n`````");
    }

    #[test]
    fn long_scripts_fold() {
        assert!(!tall_enough("export const meta = {}\n"));
        assert!(tall_enough(&"line\n".repeat(20)));
    }
}
