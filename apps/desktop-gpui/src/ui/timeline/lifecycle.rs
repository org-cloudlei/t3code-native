//! `V2LifecycleRow.tsx` and `TimelineV2EventRow.tsx`'s subagent group: "Run interrupted",
//! forks, context handoffs, subagent links, and the dividers a user message can open with
//! ("New session", a model switch).

use super::{Ctx, Detail, Divider, info_color, success_color};
use crate::i18n::{t, t_with};
use crate::model::activity;
use crate::model::thread::{ThreadDetail, TurnItem};
use crate::model::timeline::now_ms;
use crate::theme;
use crate::ui::widgets::{Typography, lucide, provider_logo};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;

/// The row a lifecycle item draws; `None` for kinds the web draws nothing for.
pub fn render(ctx: &Ctx, detail: &ThreadDetail, item: &TurnItem, cx: &App) -> Option<AnyElement> {
    match item.kind.as_str() {
        "run_interrupt_result" => Some(
            Divider {
                wrap: true,
                ..Divider::new(format!("interrupt-{}", item.id), t("Run interrupted"))
                    .icon(Lucide::CircleStop)
                    .detail(Detail::Text(activity::stop_reason_label(
                        item.str("message").unwrap_or(""),
                    )))
            }
            .render(cx),
        ),
        "fork" => {
            let from_run = item.raw.pointer("/source/type").and_then(Value::as_str) == Some("run");
            let related = if from_run {
                item.raw.pointer("/source/threadId").and_then(Value::as_str)
            } else {
                item.str("targetThreadId")
            }
            .unwrap_or("")
            .to_owned();
            let (stores, current) = (ctx.stores.clone(), ctx.thread_id.clone());
            Some(
                Divider::new(
                    format!("fork-{}", item.id),
                    if from_run { t("Forked from conversation") } else { t("Conversation fork") },
                )
                .icon(Lucide::GitFork)
                .action(
                    if from_run { t("Open source conversation") } else { t("Open fork") },
                    move |_, cx| super::open_thread(&stores, &current, &related, false, cx),
                )
                .render(cx),
            )
        }
        "handoff" => {
            let (from, to) = activity::handoff_endpoints(item, &detail.runs);
            Some(handoff_row(&item.id, &from, &to, false, item.status == "failed", cx))
        }
        "subagent" => Some(subagent_link(ctx, detail, item, cx)),
        _ => None,
    }
}

/// `HandoffRow`: "Context handoff" with the models before and after.
pub fn handoff_row(
    id: &str,
    from: &[activity::Endpoint],
    to: &activity::Endpoint,
    pending: bool,
    failed: bool,
    cx: &App,
) -> AnyElement {
    let endpoint = |endpoint: &activity::Endpoint, cx: &App| {
        let config = &crate::state::Stores::get(cx).config.read(cx).config;
        let provider = config.provider(&endpoint.instance_id);
        let driver = provider
            .map(|p| p.driver.clone())
            .unwrap_or_else(|| endpoint.instance_id.clone());
        let model = endpoint.model.as_deref().map(str::trim).filter(|m| !m.is_empty());
        let label = match (model, provider) {
            (Some(slug), Some(provider)) => provider
                .models
                .iter()
                .find(|m| m.slug == slug)
                .map(|m| {
                    m.short_name.clone().unwrap_or_else(|| {
                        crate::ui::model_picker::model_display_name(
                            &m.name,
                            m.sub_provider.as_deref(),
                        )
                    })
                })
                .unwrap_or_else(|| slug.to_owned()),
            (Some(slug), None) => slug.to_owned(),
            (None, Some(provider)) => provider.display_name.clone(),
            (None, None) => endpoint.instance_id.clone(),
        };
        h_flex()
            .min_w_0()
            .gap(px(6.))
            .child(provider_logo(&driver, 12., cx))
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(cx.theme().foreground.opacity(0.9))
                    .child(label),
            )
    };
    let mut parts = h_flex().min_w_0().flex_wrap().justify_center().gap(px(6.));
    let count = from.len();
    for (index, side) in from.iter().enumerate() {
        parts = parts.child(
            h_flex()
                .min_w_0()
                .child(endpoint(side, cx))
                .when(index + 1 < count, |h| h.child(div().ml(px(2.)).child(","))),
        );
    }
    if !from.is_empty() {
        parts = parts.child(lucide(Lucide::ArrowRight).size(px(12.)).flex_none());
    }
    parts = parts.child(endpoint(to, cx));
    Divider {
        danger: failed,
        separator: false,
        ..Divider::new(
            format!("handoff-{id}"),
            if pending { t("Context handoff pending") } else { t("Context handoff") },
        )
        .icon(Lucide::ArrowRightLeft)
        .detail(Detail::Element(parts.into_any_element()))
    }
    .render(cx)
}

/// `FreshSessionRow` and `ModelSwitchRow`, which a user message can open with.
pub fn user_preamble(item: &TurnItem, cx: &App) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    if item.raw.get("freshContext").and_then(Value::as_bool) == Some(true) {
        rows.push(
            Divider::new(format!("fresh-{}", item.id), t("New session"))
                .icon(Lucide::Eraser)
                .render(cx),
        );
    }
    if let Some(switch) = item.raw.get("modelSwitch")
        && let Some(label) = model_switch_label(switch, cx)
    {
        rows.push(Divider::new(format!("switch-{}", item.id), label).render(cx));
    }
    rows
}

/// `resolveModelSwitchChange` and the label `ModelSwitchRow` draws: only what changed.
fn model_switch_label(switch: &Value, cx: &App) -> Option<String> {
    let config = &crate::state::Stores::get(cx).config.read(cx).config;
    let side = |key: &str| switch.get(key).cloned().unwrap_or(Value::Null);
    let (from, to) = (side("from"), side("to"));
    let model = |s: &Value| s.get("model").and_then(Value::as_str).unwrap_or("").to_owned();
    let effort = |s: &Value| {
        s.get("options").and_then(Value::as_array).and_then(|options| {
            options.iter().find_map(|o| {
                let id = o.get("id").and_then(Value::as_str)?;
                matches!(id, "reasoningEffort" | "effort" | "reasoning" | "thinking")
                    .then(|| o.get("value").and_then(Value::as_str).map(str::to_owned))
                    .flatten()
            })
        })
    };
    let model_changed = model(&from) != model(&to);
    let efforts = effort(&from).zip(effort(&to)).filter(|(a, b)| a != b);
    if !model_changed && efforts.is_none() {
        return None;
    }
    let describe = |selection: &Value, effort: Option<String>| {
        let instance = selection.get("instanceId").and_then(Value::as_str).unwrap_or("");
        let slug = model(selection);
        let name = config
            .provider(instance)
            .and_then(|p| p.models.iter().find(|m| m.slug == slug))
            .map(|m| {
                m.short_name.clone().unwrap_or_else(|| {
                    crate::ui::model_picker::model_display_name(&m.name, m.sub_provider.as_deref())
                })
            })
            .unwrap_or(slug);
        [model_changed.then_some(name), effort]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (from_effort, to_effort) = efforts.unzip();
    Some(format!("{} → {}", describe(&from, from_effort), describe(&to, to_effort)))
}

/// The subagent's live record in the projection, which outlives the turn item's snapshot.
fn live_agent<'a>(detail: &'a ThreadDetail, item: &TurnItem) -> Option<&'a Value> {
    let id = item.str("subagentId")?;
    detail
        .entities
        .subagents
        .iter()
        .find(|agent| agent.get("id").and_then(Value::as_str) == Some(id))
}

struct Agent {
    status: String,
    started_ms: Option<i64>,
    completed_ms: Option<i64>,
    result: Option<String>,
    progress: Option<String>,
    driver: String,
    remote_label: Option<String>,
}

fn agent(detail: &ThreadDetail, item: &TurnItem) -> Agent {
    let live = live_agent(detail, item);
    let pick = |key: &str| {
        live.and_then(|a| a.get(key))
            .filter(|v| !v.is_null())
            .or_else(|| item.raw.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    Agent {
        status: pick("status").unwrap_or_else(|| item.status.clone()),
        started_ms: crate::model::timestamp_ms(pick("startedAt").as_deref()),
        completed_ms: crate::model::timestamp_ms(pick("completedAt").as_deref()),
        result: pick("result"),
        progress: pick("progress"),
        driver: item.str("driver").unwrap_or("").to_owned(),
        remote_label: item
            .raw
            .pointer("/remoteChild/label")
            .or_else(|| live.and_then(|a| a.pointer("/remoteChild/label")))
            .and_then(Value::as_str)
            .map(str::to_owned),
    }
}

fn status_dot(status: &str, cx: &App) -> Hsla {
    let theme = cx.theme();
    match status {
        "pending" | "running" | "waiting" => info_color(),
        "completed" => success_color(),
        "failed" => theme.danger,
        "idle" => theme.muted_foreground.opacity(0.5),
        _ => theme.muted_foreground.opacity(0.6),
    }
}

/// `SubagentAvatar`: the provider's mark in a ringed circle, with a status dot.
pub fn avatar(driver: &str, status: Option<&str>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let ring = theme.background;
    div()
        .relative()
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(theme.border.opacity(0.7))
        .bg(theme.muted)
        .shadow(vec![BoxShadow {
            color: ring,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset: false,
        }])
        .child(if driver.is_empty() {
            lucide(Lucide::Bot)
                .size(px(14.))
                .text_color(theme.muted_foreground)
                .into_any_element()
        } else {
            provider_logo(driver, 14., cx)
        })
        .when_some(status, |d, status| {
            d.child(
                div()
                    .absolute()
                    .right(px(-1.))
                    .bottom(px(-1.))
                    .size(px(8.))
                    .rounded_full()
                    .border_2()
                    .border_color(ring)
                    .bg(ring.blend(status_dot(status, cx))),
            )
        })
        .into_any_element()
}

fn elapsed(status: &str, started: Option<i64>, completed: Option<i64>) -> Option<String> {
    activity::elapsed_ms(status, started, completed, now_ms()).map(activity::format_elapsed_seconds)
}

/// `SubagentTimelineLink`: the subagent's avatar, title, latest progress or result, status,
/// elapsed time, and a chevron when it opens.
fn subagent_link(ctx: &Ctx, detail: &ThreadDetail, item: &TurnItem, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let agent = agent(detail, item);
    let title = activity::display_title(&item.str("title").map_or_else(|| t("Subagent"), str::to_owned));
    let settled = activity::is_settled(&agent.status);
    let raw = if settled {
        agent.result.clone().filter(|r| !r.trim().is_empty()).or(agent.progress.clone())
    } else {
        agent.progress.clone().filter(|p| !p.trim().is_empty()).or(agent.result.clone())
    };
    let detail_text = activity::card_detail(raw.as_deref().map(str::trim));
    let failed = agent.status == "failed";
    let status_label = activity::status_label(&agent.status);
    let child = item.str("childThreadId").map(str::to_owned);
    let row = h_flex()
        .id(SharedString::from(format!("subagent-{}", item.id)))
        .group(SharedString::from(format!("subagent-{}", item.id)))
        .w_full()
        .min_w_0()
        .gap(px(10.))
        .px_2()
        .py_1p5()
        .rounded(px(6.))
        .child(avatar(&agent.driver, Some(&agent.status), cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .tw_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(title),
                        )
                        .when_some(agent.remote_label.clone(), |h, label| {
                            h.child(
                                div()
                                    .flex_none()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(t_with("on {environment}", &[("environment", &label)])),
                            )
                        }),
                )
                .child(
                    div()
                        .tw_2xs()
                        .line_height(relative(1.625))
                        .truncate()
                        .text_color(if failed { theme.danger } else { theme.muted_foreground })
                        .child(detail_text.clone().unwrap_or_else(|| status_label.to_owned())),
                ),
        )
        .when(detail_text.is_some() && agent.status != "completed", |h| {
            h.child(
                div()
                    .flex_none()
                    .tw_xs()
                    .text_color(if failed { theme.danger } else { theme.muted_foreground })
                    .child(status_label),
            )
        })
        .children(
            elapsed(&agent.status, agent.started_ms, agent.completed_ms).map(|text| {
                div()
                    .flex_none()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(text)
            }),
        );
    let Some(child) = child else {
        return row.into_any_element();
    };
    let (stores, current) = (ctx.stores.clone(), ctx.thread_id.clone());
    let accent = theme.accent;
    let group: SharedString = format!("subagent-{}", item.id).into();
    let foreground = theme.foreground;
    row.cursor_pointer()
        .hover(move |s| s.bg(accent.opacity(0.2)))
        .child(
            div()
                .id(SharedString::from(format!("subagent-chevron-{}", item.id)))
                .flex_none()
                .text_color(theme.muted_foreground.opacity(0.6))
                .group_hover(group, move |s| s.text_color(foreground))
                .child(lucide(Lucide::ChevronRight).size(px(14.))),
        )
        .on_click(move |event, _, cx| {
            let alternate = event.modifiers().secondary(cx);
            super::open_thread(&stores, &current, &child, alternate, cx)
        })
        .into_any_element()
}

/// `V2SubagentGroup`: avatars, "{n} subagents" and their statuses, folding the members.
pub fn subagent_group(
    ctx: &Ctx,
    detail: &ThreadDetail,
    key: &str,
    members: &[&TurnItem],
    cx: &App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let expanded = ctx.cards.read(cx).groups_expanded.contains(key);
    let agents: Vec<Agent> = members.iter().map(|item| agent(detail, item)).collect();
    let statuses: Vec<&str> = agents.iter().map(|a| a.status.as_str()).collect();
    let active = activity::group_active(&statuses);
    let failed = statuses.contains(&"failed");
    let summary = activity::status_summary(&statuses);
    let label = t_with(
        "{count, plural, one {{count} subagent} other {{count} subagents}}",
        &[("count", &crate::i18n::number(members.len()))],
    );
    let timing: Vec<(&str, Option<i64>, Option<i64>)> = agents
        .iter()
        .map(|a| (a.status.as_str(), a.started_ms, a.completed_ms))
        .collect();
    let (status, start, end) = activity::group_timing(&timing);
    let bright = expanded || active;
    let mut faces = h_flex().flex_none();
    for (index, agent) in agents.iter().take(3).enumerate() {
        faces = faces.child(
            div()
                .when(index > 0, |d| d.ml(px(-6.)))
                .child(avatar(
                    &agent.driver,
                    (agents.len() == 1).then_some(agent.status.as_str()),
                    cx,
                )),
        );
    }
    if agents.len() > 3 {
        faces = faces.child(
            div()
                .ml(px(-6.))
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.muted)
                .text_size(px(10.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(format!("+{}", agents.len() - 3)),
        );
    }
    // `opacity-55` until hovered, precomposed onto the page.
    let dim = |color: Hsla| {
        if bright {
            color
        } else {
            theme.background.blend(color.opacity(0.55))
        }
    };
    let cards = ctx.cards.clone();
    let toggle_key = key.to_owned();
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    let group: SharedString = format!("subagent-group-{key}").into();
    let header = h_flex()
        .id(SharedString::from(format!("subagent-group-{key}")))
        .group(group.clone())
        .w_full()
        .min_w_0()
        .gap(px(10.))
        .py_2()
        .pr(px(13.))
        .cursor_pointer()
        .child(faces)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .id(SharedString::from(format!("subagent-group-label-{key}")))
                        .tw_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(dim(if bright { fg } else { muted }))
                        .group_hover(group.clone(), move |s| s.text_color(if bright { fg } else { muted }))
                        .child(label),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(10.))
                        .line_height(px(14.))
                        .text_color(dim(if active {
                            theme::extra(cx).info_foreground
                        } else if failed {
                            theme.danger
                        } else {
                            muted
                        }))
                        .child(summary),
                ),
        )
        .children(elapsed(status, start, end).map(|text| {
            div().flex_none().tw_xs().text_color(dim(muted)).child(text)
        }))
        .child(
            lucide(if expanded { Lucide::ChevronUp } else { Lucide::ChevronDown })
                .size(px(14.))
                .flex_none()
                .text_color(dim(muted)),
        )
        .on_click(move |_, _, cx| {
            cards.update(cx, |cards, cx| {
                if !cards.groups_expanded.remove(&toggle_key) {
                    cards.groups_expanded.insert(toggle_key.clone());
                }
                cx.notify();
            })
        });
    let body = expanded.then(|| {
        v_flex()
            .mt_1()
            .mb_1()
            .p_1()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border.opacity(0.6))
            .bg(theme.background.blend(theme::extra(cx).card.opacity(0.3)))
            .children(members.iter().map(|item| subagent_link(ctx, detail, item, cx)))
    });
    v_flex().child(header).children(body).into_any_element()
}
